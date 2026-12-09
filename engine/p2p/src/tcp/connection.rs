// Copyright 2025 Chainflip Labs GmbH
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// SPDX-License-Identifier: Apache-2.0

//! TLS over TCP: configuration, sockets, dialling, and the message framing.
//!
//! Each connection carries one direction of messages, each a 4-byte big-endian length followed
//! by the payload. Once it has identified the dialler, the listener writes [`ACCEPTED`], and from
//! then on only reads: in TLS 1.3 the dialler finishes its handshake before the listener has
//! checked its certificate, so without this a dialler the listener rejects would take its first
//! messages as sent.

use std::{
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	sync::{Arc, RwLock},
	time::Duration,
};

use anyhow::Context;
use cf_utilities::Port;
use socket2::{Domain, Protocol, SockRef, Socket, TcpKeepalive, Type};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
	net::{TcpListener, TcpStream},
};
use tokio_rustls::{client, TlsConnector};
use tracing::{debug, info, trace, warn};

use super::PeerInfo;
use crate::{
	dial::{DialError, DialFailure},
	message::MAX_MESSAGE_SIZE,
	tls::{
		auth::{server_name_for, AllowlistVerifier},
		cert::{identify_peer, unix_now, CertificateIdentity},
	},
};

/// An outgoing connection: we write messages to it and read nothing but its closing.
pub type OutgoingStream = client::TlsStream<TcpStream>;

/// How long dialling a peer may take, including the TLS handshake. A TCP connect to a host that
/// has gone away can otherwise hang for minutes.
pub const DIAL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a single inbound message has to arrive in full, once its first byte has. There is no
/// limit on the gap between messages.
pub const FRAME_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How much of a payload to allocate at a time while reading it.
const READ_CHUNK_SIZE: usize = 64 * 1024;

/// When the kernel starts probing a quiet connection, how often it probes, and how many probes
/// may go unanswered. A peer that has gone away without closing is noticed within a minute, and
/// connections stay known to middleboxes that forget quiet ones.
const KEEPALIVE_TIME: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_RETRIES: u32 = 3;

/// How long sent data may go unacknowledged before the kernel drops the connection. Without it a
/// peer that has gone away while we were sending is noticed only after the kernel's retransmissions
/// give up, which takes about 15 minutes; with it, as soon as a quiet connection would be.
#[cfg(target_os = "linux")]
const USER_TIMEOUT: Duration = Duration::from_secs(
	KEEPALIVE_TIME.as_secs() + KEEPALIVE_INTERVAL.as_secs() * KEEPALIVE_RETRIES as u64,
);

/// How long to keep trying to bind a port that is in use. The transport we replace may still be
/// releasing it.
const BIND_RETRY_TIMEOUT: Duration = Duration::from_secs(5);
const BIND_RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// What the listener writes once it has identified the dialler.
pub const ACCEPTED: u8 = 1;

/// Identifies Chainflip p2p connections.
const ALPN: &[u8] = b"cf-p2p";

/// The TLS configurations holding the certificate we currently present, and when its delegation
/// expires (in seconds since the Unix epoch).
#[derive(Clone)]
pub struct TlsConfigs {
	pub server: Arc<rustls::ServerConfig>,
	pub client: Arc<rustls::ClientConfig>,
	pub not_after: u64,
}

impl TlsConfigs {
	pub fn new(
		identity: &CertificateIdentity,
		verifier: Arc<AllowlistVerifier>,
	) -> anyhow::Result<Self> {
		let mut server =
			rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
				.with_client_cert_verifier(verifier.clone())
				.with_single_cert(vec![identity.cert_der.clone()], identity.key_der.clone_key())
				.context("Failed to configure server TLS")?;
		server.alpn_protocols = vec![ALPN.to_vec()];
		// A resumed session skips the client certificate verifier, so every connection must
		// authenticate in full against the current allow-list.
		server.send_tls13_tickets = 0;
		server.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});

		let mut client =
			rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
				.dangerous()
				.with_custom_certificate_verifier(verifier)
				.with_client_auth_cert(
					vec![identity.cert_der.clone()],
					identity.key_der.clone_key(),
				)
				.context("Failed to configure client TLS")?;
		client.alpn_protocols = vec![ALPN.to_vec()];
		client.resumption = rustls::client::Resumption::disabled();

		Ok(TlsConfigs {
			server: Arc::new(server),
			client: Arc::new(client),
			not_after: identity.not_after,
		})
	}
}

/// The configurations we accept and dial with, replaced together when the certificate is renewed.
#[derive(Clone)]
pub struct LocalIdentity(Arc<RwLock<TlsConfigs>>);

impl LocalIdentity {
	pub fn new(configs: TlsConfigs) -> Self {
		LocalIdentity(Arc::new(RwLock::new(configs)))
	}

	pub fn set(&self, configs: TlsConfigs) {
		*self.0.write().unwrap() = configs;
	}

	pub fn current(&self) -> TlsConfigs {
		self.0.read().unwrap().clone()
	}
}

/// Listen on `port`, waiting up to [`BIND_RETRY_TIMEOUT`] for it if it is in use.
pub async fn bind_listener(port: Port) -> anyhow::Result<TcpListener> {
	let started = tokio::time::Instant::now();
	loop {
		match try_bind_listener(port) {
			Err(e) if is_addr_in_use(&e) && started.elapsed() < BIND_RETRY_TIMEOUT => {
				tokio::time::sleep(BIND_RETRY_INTERVAL).await;
			},
			result => return result,
		}
	}
}

fn is_addr_in_use(error: &anyhow::Error) -> bool {
	error
		.downcast_ref::<std::io::Error>()
		.is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

/// Listen on a dual-stack socket, so peers can reach us over IPv4 and IPv6 whatever the host's
/// default for IPv6 sockets. Falls back to IPv4 only on a host without IPv6.
pub fn try_bind_listener(port: Port) -> anyhow::Result<TcpListener> {
	let listen = |domain, address: IpAddr| -> std::io::Result<TcpListener> {
		let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
		if domain == Domain::IPV6 {
			socket.set_only_v6(false)?;
		}
		// Lets the port be bound again straight after another transport, or an earlier run of
		// this one, has closed its connections on it.
		socket.set_reuse_address(true)?;
		socket.bind(&SocketAddr::new(address, port).into())?;
		socket.listen(1024)?;
		socket.set_nonblocking(true)?;
		TcpListener::from_std(socket.into())
	};
	let listener = listen(Domain::IPV6, Ipv6Addr::UNSPECIFIED.into()).or_else(|e| {
		// The port being taken isn't a sign of a host without IPv6, and falling back could leave
		// us reachable over IPv4 only, with nothing but a warning to show for it.
		if e.kind() == std::io::ErrorKind::AddrInUse {
			return Err(e).with_context(|| format!("TCP port {port} is already in use"));
		}
		warn!("Could not listen on a dual-stack socket on port {port} ({e}), using IPv4 only");
		listen(Domain::IPV4, Ipv4Addr::UNSPECIFIED.into())
			.with_context(|| format!("Failed to listen on TCP port {port}"))
	})?;
	info!("TCP listener on {}", listener.local_addr()?);
	Ok(listener)
}

/// Send each message as soon as it is written, and have the kernel probe quiet connections.
pub fn configure_socket(stream: &TcpStream) -> std::io::Result<()> {
	let socket = SockRef::from(stream);
	socket.set_tcp_nodelay(true)?;
	socket.set_tcp_keepalive(
		&TcpKeepalive::new()
			.with_time(KEEPALIVE_TIME)
			.with_interval(KEEPALIVE_INTERVAL)
			.with_retries(KEEPALIVE_RETRIES),
	)?;
	#[cfg(target_os = "linux")]
	socket.set_tcp_user_timeout(Some(USER_TIMEOUT))?;
	Ok(())
}

/// Connect to a peer. Returns the connection and when the delegation the peer authenticated
/// with expires, in seconds since the Unix epoch.
pub async fn connect_to_peer(
	client_config: Arc<rustls::ClientConfig>,
	peer: &PeerInfo,
) -> Result<(OutgoingStream, u64), DialError> {
	// Registered addresses are IPv6, with IPv4 as IPv4-mapped addresses. Dialling those as IPv4
	// works whether or not the host's IPv6 sockets accept IPv4.
	let addr = SocketAddr::new(IpAddr::V6(peer.ip).to_canonical(), peer.port);
	debug!("Connecting to peer {} at {}", peer.account_id, addr);

	let (stream, not_after) = tokio::time::timeout(DIAL_TIMEOUT, async {
		let tcp = TcpStream::connect(addr).await.map_err(|e| {
			let failure = match e.kind() {
				std::io::ErrorKind::ConnectionRefused => DialFailure::Refused,
				_ => DialFailure::Connect,
			};
			DialError::new(failure, e)
		})?;
		configure_socket(&tcp).map_err(|e| DialError::new(DialFailure::Connect, e))?;
		// The verifier checks the peer's certificate against the key in the server name, so this
		// account's private messages can never reach another, admitted, node.
		let mut stream = TlsConnector::from(client_config)
			.connect(server_name_for(&peer.ed_pubkey.to_bytes()), tcp)
			.await
			.map_err(|e| DialError::new(DialFailure::Handshake, e))?;

		// Identified again for when the peer's delegation expires.
		let cert = stream
			.get_ref()
			.1
			.peer_certificates()
			.and_then(|certs| certs.first())
			.ok_or_else(|| {
				DialError::new(
					DialFailure::Identity,
					anyhow::anyhow!("peer presented no certificate"),
				)
			})?;
		let (identity, ()) = identify_peer(cert, unix_now(), |node_key| {
			(*node_key == peer.ed_pubkey.to_bytes()).then_some(())
		})
		.map_err(|rejected| {
			DialError::new(
				DialFailure::Identity,
				anyhow::anyhow!(
					"Connected to unexpected peer at {addr}: expected node key {}, but {rejected}",
					hex::encode(peer.ed_pubkey.as_bytes()),
				),
			)
		})?;

		let mut accepted = [0u8; 1];
		stream.read_exact(&mut accepted).await.map_err(|e| {
			DialError::new(
				DialFailure::NotAccepted,
				anyhow::Error::new(e).context("The peer did not accept the connection"),
			)
		})?;
		if accepted != [ACCEPTED] {
			return Err(DialError::new(
				DialFailure::NotAccepted,
				anyhow::anyhow!("Unexpected acceptance byte {accepted:?}"),
			));
		}
		Ok((stream, identity.not_after))
	})
	.await
	.map_err(|_| {
		DialError::new(DialFailure::Timeout, anyhow::anyhow!("Timed out after {DIAL_TIMEOUT:?}"))
	})??;

	info!("Connected to peer {}", peer.account_id);
	Ok((stream, not_after))
}

/// Write one message, and flush it to the socket.
pub async fn write_message(
	stream: &mut (impl AsyncWrite + Unpin),
	payload: &[u8],
) -> anyhow::Result<()> {
	if payload.len() > MAX_MESSAGE_SIZE {
		anyhow::bail!("Message too large: {} bytes (max {})", payload.len(), MAX_MESSAGE_SIZE);
	}
	stream.write_all(&(payload.len() as u32).to_be_bytes()).await?;
	stream.write_all(payload).await?;
	stream.flush().await?;
	trace!("Sent {} bytes", payload.len());
	Ok(())
}

/// Close a connection once the peer has read everything written to it, or after `timeout`.
///
/// Closing our side tells the peer no more is coming. It closes its own once it has read up to
/// there, so the peer closing means it has read every message.
pub async fn close_once_read(mut stream: OutgoingStream, timeout: Duration) {
	let _ = tokio::time::timeout(timeout, async {
		stream.shutdown().await?;
		let mut discard = [0u8; 64];
		while stream.read(&mut discard).await? > 0 {}
		Ok::<_, std::io::Error>(())
	})
	.await;
}

/// Read the next message, or `None` once the peer has closed the connection between messages.
/// There is no limit on the wait for a message to start, but once it has it must arrive in full
/// within [`FRAME_READ_TIMEOUT`].
pub async fn read_message(
	stream: &mut (impl AsyncRead + Unpin),
) -> anyhow::Result<Option<Vec<u8>>> {
	let mut len_buf = [0u8; 4];
	if stream.read(&mut len_buf[..1]).await? == 0 {
		return Ok(None);
	}
	tokio::time::timeout(FRAME_READ_TIMEOUT, async {
		stream.read_exact(&mut len_buf[1..]).await?;
		let len = u32::from_be_bytes(len_buf) as usize;
		if len > MAX_MESSAGE_SIZE {
			anyhow::bail!("Message too large: {} bytes (max {})", len, MAX_MESSAGE_SIZE);
		}
		// Grow the buffer as the payload arrives rather than allocating `len` up front: the
		// length is peer-supplied.
		let mut payload = Vec::new();
		while payload.len() < len {
			let read_from = payload.len();
			payload.resize(std::cmp::min(read_from + READ_CHUNK_SIZE, len), 0);
			stream.read_exact(&mut payload[read_from..]).await?;
		}
		trace!("Received {} bytes", len);
		Ok(Some(payload))
	})
	.await
	.map_err(|_| anyhow::anyhow!("Timed out after {FRAME_READ_TIMEOUT:?}"))?
}
