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

//! QUIC endpoint and connection setup, and the message framing on streams.

use std::{
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
	sync::{Arc, RwLock},
	time::Duration,
};

use anyhow::Context;
use cf_utilities::Port;
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig};
use tracing::{debug, info, trace, warn};

use super::PeerInfo;
use crate::{
	dial::{DialError, DialFailure},
	handshake_limits::MAX_CONNECTIONS,
	message::MAX_MESSAGE_SIZE,
	tls::{
		auth::{server_name_for, AllowlistVerifier},
		cert::{identify_peer, unix_now, CertificateIdentity},
	},
};

/// How many messages a peer may be sending us at once on one connection. Each holds up to
/// `MAX_MESSAGE_SIZE` while it is read, so this bounds what one peer can make us buffer.
pub const MAX_CONCURRENT_INBOUND_STREAMS: u32 = 16;

/// How much unread data a peer may have buffered on one connection.
const CONNECTION_RECEIVE_WINDOW: u32 = 4 * MAX_MESSAGE_SIZE as u32;

/// What the listener sends once it has identified the dialler (see [`send_acceptance`]).
pub const ACCEPTED: u8 = 1;

/// How long a dialler waits to be accepted once its handshake is done.
const ACCEPTANCE_TIMEOUT: Duration = Duration::from_secs(5);

/// How much a peer we dialled may send us: only its acceptance.
const DIALLED_RECEIVE_WINDOW: u32 = 1024;

/// How much data connection attempts not yet accepted or refused may hold in all.
const INCOMING_BUFFER_SIZE_TOTAL: u64 = 16 * 1024 * 1024;

/// How long a connection may go without any packets before it is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How often the dialling side pings an otherwise quiet connection, well inside the idle
/// timeout, so the connection outlives gaps between ceremonies.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// How long a single inbound message has to arrive in full, so a stream that stalls
/// mid-message is cleaned up while the connection itself stays up.
pub const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How much of a payload to allocate at a time while reading it.
const READ_CHUNK_SIZE: usize = 64 * 1024;

/// What we dial with: the client configuration holding the certificate we currently present,
/// and when that certificate's delegation expires (in seconds since the Unix epoch). The two are
/// replaced together when the certificate is renewed, so a dialler never pairs a certificate
/// with another's expiry.
#[derive(Clone)]
pub struct LocalIdentity(Arc<RwLock<(ClientConfig, u64)>>);

impl LocalIdentity {
	pub fn new(client_config: ClientConfig, not_after: u64) -> Self {
		LocalIdentity(Arc::new(RwLock::new((client_config, not_after))))
	}

	pub fn set(&self, client_config: ClientConfig, not_after: u64) {
		*self.0.write().unwrap() = (client_config, not_after);
	}

	pub fn current(&self) -> (ClientConfig, u64) {
		self.0.read().unwrap().clone()
	}
}

/// Configure the QUIC server (for accepting incoming connections).
pub fn configure_server(
	identity: &CertificateIdentity,
	verifier: Arc<AllowlistVerifier>,
) -> anyhow::Result<ServerConfig> {
	let mut server_crypto = rustls::ServerConfig::builder()
		.with_client_cert_verifier(verifier)
		.with_single_cert(vec![identity.cert_der.clone()], identity.key_der.clone_key())
		.context("Failed to configure server TLS")?;

	// Identifies Chainflip p2p connections (QUIC itself mandates TLS 1.3).
	server_crypto.alpn_protocols = vec![b"cf-p2p".to_vec()];
	// A resumed session skips the client certificate verifier, so every connection must
	// authenticate in full against the current allow-list.
	server_crypto.send_tls13_tickets = 0;
	server_crypto.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});

	let mut server_config = ServerConfig::with_crypto(Arc::new(
		quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto)?,
	));

	// Peers send us messages on unidirectional streams only; refuse anything else.
	let mut transport_config = quinn::TransportConfig::default();
	transport_config
		.max_idle_timeout(Some(IDLE_TIMEOUT.try_into()?))
		.max_concurrent_bidi_streams(0u32.into())
		.max_concurrent_uni_streams(MAX_CONCURRENT_INBOUND_STREAMS.into())
		.receive_window(CONNECTION_RECEIVE_WINDOW.into())
		.datagram_receive_buffer_size(None);
	server_config.transport_config(Arc::new(transport_config));
	// Connection attempts not yet accepted or refused. The listener deals with each at once, so
	// these only build up if it falls behind.
	server_config
		.max_incoming(MAX_CONNECTIONS)
		.incoming_buffer_size_total(INCOMING_BUFFER_SIZE_TOTAL);

	Ok(server_config)
}

/// Configure the QUIC client (for outgoing connections).
pub fn configure_client(
	identity: &CertificateIdentity,
	verifier: Arc<AllowlistVerifier>,
) -> anyhow::Result<ClientConfig> {
	let mut client_crypto = rustls::ClientConfig::builder()
		.dangerous()
		.with_custom_certificate_verifier(verifier)
		.with_client_auth_cert(vec![identity.cert_der.clone()], identity.key_der.clone_key())
		.context("Failed to configure client TLS")?;

	// Identifies Chainflip p2p connections (QUIC itself mandates TLS 1.3).
	client_crypto.alpn_protocols = vec![b"cf-p2p".to_vec()];
	// Every connection authenticates in full, as on the server side.
	client_crypto.resumption = rustls::client::Resumption::disabled();

	let mut client_config = ClientConfig::new(Arc::new(
		quinn::crypto::rustls::QuicClientConfig::try_from(client_crypto)?,
	));

	// We only ever send on connections we dial, so the peer gets the one stream it accepts us on
	// and nothing else, and little room to send on it.
	let mut transport_config = quinn::TransportConfig::default();
	transport_config
		.max_idle_timeout(Some(IDLE_TIMEOUT.try_into()?))
		.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
		.max_concurrent_bidi_streams(0u32.into())
		.max_concurrent_uni_streams(1u32.into())
		.stream_receive_window(DIALLED_RECEIVE_WINDOW.into())
		.receive_window(DIALLED_RECEIVE_WINDOW.into())
		.datagram_receive_buffer_size(None);
	client_config.transport_config(Arc::new(transport_config));

	Ok(client_config)
}

/// Create a QUIC endpoint that can both accept and initiate connections. It has no default
/// client configuration: each connection is dialled with the current [`LocalIdentity`].
pub fn create_endpoint(port: Port, server_config: ServerConfig) -> anyhow::Result<Endpoint> {
	let runtime = quinn::default_runtime().context("No async runtime for QUIC")?;
	let endpoint = Endpoint::new(
		quinn::EndpointConfig::default(),
		Some(server_config),
		bind_socket(port)?,
		runtime,
	)?;

	info!("QUIC endpoint listening on {}", endpoint.local_addr()?);

	Ok(endpoint)
}

/// Bind a dual-stack socket, so peers can reach us over IPv4 and IPv6 whatever the host's
/// default for IPv6 sockets. Falls back to IPv4 only on a host without IPv6.
pub(super) fn bind_socket(port: Port) -> anyhow::Result<UdpSocket> {
	use socket2::{Domain, Protocol, Socket, Type};

	let dual_stack = || -> std::io::Result<UdpSocket> {
		let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
		socket.set_only_v6(false)?;
		socket.bind(&SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port).into())?;
		Ok(socket.into())
	};
	dual_stack().or_else(|e| {
		// The port being taken isn't a sign of a host without IPv6, and falling back could leave
		// us reachable over IPv4 only, with nothing but a warning to show for it.
		if e.kind() == std::io::ErrorKind::AddrInUse {
			return Err(e).with_context(|| format!("UDP port {port} is already in use"));
		}
		warn!("Could not bind a dual-stack socket on port {port} ({e}), using IPv4 only");
		UdpSocket::bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port))
			.with_context(|| format!("Failed to bind UDP port {port}"))
	})
}

/// Connect to a peer. Returns the connection and when the delegation the peer authenticated
/// with expires, in seconds since the Unix epoch.
pub async fn connect_to_peer(
	endpoint: &Endpoint,
	client_config: ClientConfig,
	peer: &PeerInfo,
) -> Result<(Connection, u64), DialError> {
	// Peer addresses are IPv6, with IPv4 peers as IPv4-mapped addresses, which an IPv4-only
	// socket can't send to directly.
	let ip = if endpoint
		.local_addr()
		.map_err(|e| DialError::new(DialFailure::Connect, e))?
		.is_ipv4()
	{
		IpAddr::V4(peer.ip.to_ipv4_mapped().ok_or_else(|| {
			DialError::new(
				DialFailure::Connect,
				anyhow::anyhow!("Can't reach IPv6 address {} from an IPv4-only socket", peer.ip),
			)
		})?)
	} else {
		IpAddr::V6(peer.ip)
	};
	let addr = SocketAddr::new(ip, peer.port);

	debug!("Connecting to peer {} at {}", peer.account_id, addr);

	let connection = endpoint
		.connect_with(client_config, addr, &server_name_for(&peer.ed_pubkey.to_bytes()).to_str())
		.map_err(|e| DialError::new(DialFailure::Connect, e))?
		.await
		.map_err(|e| {
			let failure = match e {
				// Also how an unreachable host shows, as QUIC has no handshake of its own to
				// refuse.
				quinn::ConnectionError::TimedOut => DialFailure::Timeout,
				quinn::ConnectionError::ConnectionClosed(ref close)
					if close.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED =>
					DialFailure::Refused,
				_ => DialFailure::Handshake,
			};
			DialError::new(failure, e)
		})?;

	// The verifier has checked the certificate against the node key in the server name, so this
	// account's private messages can never reach another, admitted, node. Identified again here
	// for when the peer's delegation expires.
	let identity = {
		let peer_identity = connection.peer_identity();
		let certs = peer_identity
			.as_ref()
			.and_then(|id| id.downcast_ref::<Vec<rustls::pki_types::CertificateDer<'static>>>())
			.ok_or_else(|| anyhow::anyhow!("peer presented no certificate"))
			.and_then(|certs| {
				certs.first().ok_or_else(|| anyhow::anyhow!("empty peer certificate chain"))
			});
		certs.and_then(|certs| {
			identify_peer(certs, unix_now(), |node_key| {
				(*node_key == peer.ed_pubkey.to_bytes()).then_some(())
			})
			.map_err(|rejected| {
				anyhow::anyhow!(
					"Connected to unexpected peer at {addr}: expected node key {}, but {rejected}",
					hex::encode(peer.ed_pubkey.as_bytes()),
				)
			})
		})
	};
	let identity = match identity {
		Ok((identity, ())) => identity,
		Err(e) => {
			connection.close(0u32.into(), b"unexpected peer identity");
			return Err(DialError::new(DialFailure::Identity, e));
		},
	};

	let accepted = tokio::time::timeout(ACCEPTANCE_TIMEOUT, async {
		let mut stream = connection.accept_uni().await?;
		// That is the one stream the peer may open: nothing else comes back on a connection we
		// dialled. Done before the stream is finished with, which would grant another.
		connection.set_max_concurrent_uni_streams(0u32.into());
		let mut accepted = [0u8; 1];
		stream.read_exact(&mut accepted).await?;
		anyhow::ensure!(accepted == [ACCEPTED], "unexpected acceptance {accepted:?}");
		anyhow::ensure!(stream.read(&mut [0u8; 1]).await?.is_none(), "data after the acceptance");
		Ok(())
	})
	.await
	.unwrap_or_else(|_| Err(anyhow::anyhow!("timed out after {ACCEPTANCE_TIMEOUT:?}")));
	if let Err(e) = accepted {
		connection.close(0u32.into(), b"not accepted");
		return Err(DialError::new(
			DialFailure::NotAccepted,
			anyhow::anyhow!("Peer {} did not accept the connection: {e}", peer.account_id),
		));
	}

	info!("Connected to peer {}", peer.account_id);

	Ok((connection, identity.not_after))
}

/// Tell a dialler we have identified it and will read its messages, on the one stream it lets us
/// open. In TLS 1.3 the dialler finishes its handshake before we have checked its certificate, so
/// without this a dialler we reject would take its first messages as sent.
pub async fn send_acceptance(connection: &Connection) -> anyhow::Result<()> {
	let mut stream = connection.open_uni().await?;
	stream.write_all(&[ACCEPTED]).await?;
	stream.finish()?;
	Ok(())
}

/// Send a message to a peer over QUIC.
///
/// Opens a unidirectional stream for each message (simple, no head-of-line blocking). Returns
/// the stream, whose `stopped()` tells when the peer has acknowledged the whole message. Sending
/// only hands the message to the connection, and closing the connection discards what the peer
/// hasn't yet received.
pub async fn send_message(
	connection: &Connection,
	payload: &[u8],
) -> anyhow::Result<quinn::SendStream> {
	if payload.len() > MAX_MESSAGE_SIZE {
		anyhow::bail!("Message too large: {} bytes (max {})", payload.len(), MAX_MESSAGE_SIZE);
	}

	let mut send_stream = connection.open_uni().await?;

	// Write length prefix (4 bytes big-endian)
	let len = (payload.len() as u32).to_be_bytes();
	send_stream.write_all(&len).await?;

	// Write payload
	send_stream.write_all(payload).await?;

	// Finish the stream
	send_stream.finish()?;

	trace!("Sent {} bytes", payload.len());

	Ok(send_stream)
}

/// Receive a message from a QUIC stream, giving up if the peer stalls part-way through.
pub async fn receive_message(recv_stream: &mut quinn::RecvStream) -> anyhow::Result<Vec<u8>> {
	tokio::time::timeout(STREAM_READ_TIMEOUT, read_message(recv_stream))
		.await
		.map_err(|_| anyhow::anyhow!("Timed out after {STREAM_READ_TIMEOUT:?}"))?
}

async fn read_message(recv_stream: &mut quinn::RecvStream) -> anyhow::Result<Vec<u8>> {
	// Read length prefix
	let mut len_buf = [0u8; 4];
	recv_stream.read_exact(&mut len_buf).await?;
	let len = u32::from_be_bytes(len_buf) as usize;

	if len > MAX_MESSAGE_SIZE {
		anyhow::bail!("Message too large: {} bytes (max {})", len, MAX_MESSAGE_SIZE);
	}

	// Grow the buffer as the payload arrives rather than allocating `len` up front: the length
	// is peer-supplied, so a peer announcing a large message and then stalling would otherwise
	// pin that much memory on every stream it opens.
	let mut payload = Vec::new();
	while payload.len() < len {
		let read_from = payload.len();
		payload.resize(std::cmp::min(read_from + READ_CHUNK_SIZE, len), 0);
		recv_stream.read_exact(&mut payload[read_from..]).await?;
	}

	// The stream ends with the message. Reading its end, rather than leaving it unread, also
	// spares the peer being asked to stop sending.
	anyhow::ensure!(recv_stream.read(&mut [0u8; 1]).await?.is_none(), "Data after the message");

	trace!("Received {} bytes", len);

	Ok(payload)
}
