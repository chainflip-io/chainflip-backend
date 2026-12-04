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
	sync::Arc,
	time::Duration,
};

use anyhow::Context;
use cf_utilities::Port;
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig};
use rustls::pki_types::ServerName;
use tracing::{debug, info, trace, warn};

use super::{auth::AllowlistVerifier, cert::CertificateIdentity, PeerInfo};

/// Maximum message size (same as ZMQ: 2MB)
pub const MAX_MESSAGE_SIZE: usize = 2 * 1024 * 1024;

/// How many messages a peer may be sending us at once on one connection. Each holds up to
/// `MAX_MESSAGE_SIZE` while it is read, so this bounds what one peer can make us buffer.
pub const MAX_CONCURRENT_INBOUND_STREAMS: u32 = 16;

/// How much unread data a peer may have buffered on one connection.
const CONNECTION_RECEIVE_WINDOW: u32 = 4 * MAX_MESSAGE_SIZE as u32;

/// How many connections the endpoint holds at once, counting outgoing connections and
/// handshakes in progress. Comfortably above two connections per authority.
pub const MAX_CONNECTIONS: usize = 1024;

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

	// We only ever send on connections we dial, so the peer gets no streams or datagrams.
	let mut transport_config = quinn::TransportConfig::default();
	transport_config
		.max_idle_timeout(Some(IDLE_TIMEOUT.try_into()?))
		.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
		.max_concurrent_bidi_streams(0u32.into())
		.max_concurrent_uni_streams(0u32.into())
		.datagram_receive_buffer_size(None);
	client_config.transport_config(Arc::new(transport_config));

	Ok(client_config)
}

/// Create a QUIC endpoint that can both accept and initiate connections.
pub fn create_endpoint(
	port: Port,
	server_config: ServerConfig,
	client_config: ClientConfig,
) -> anyhow::Result<Endpoint> {
	let runtime = quinn::default_runtime().context("No async runtime for QUIC")?;
	let mut endpoint = Endpoint::new(
		quinn::EndpointConfig::default(),
		Some(server_config),
		bind_socket(port)?,
		runtime,
	)?;
	endpoint.set_default_client_config(client_config);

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

/// Connect to a peer and return the connection.
pub async fn connect_to_peer(endpoint: &Endpoint, peer: &PeerInfo) -> anyhow::Result<Connection> {
	// Peer addresses are IPv6, with IPv4 peers as IPv4-mapped addresses, which an IPv4-only
	// socket can't send to directly.
	let ip = if endpoint.local_addr()?.is_ipv4() {
		IpAddr::V4(peer.ip.to_ipv4_mapped().ok_or_else(|| {
			anyhow::anyhow!("Can't reach IPv6 address {} from an IPv4-only socket", peer.ip)
		})?)
	} else {
		IpAddr::V6(peer.ip)
	};
	let addr = SocketAddr::new(ip, peer.port);

	// Use a dummy server name - we verify via the certificate's embedded pubkey
	let server_name: ServerName<'_> = ServerName::try_from("chainflip-peer")
		.map_err(|_| anyhow::anyhow!("Invalid server name"))?;

	debug!("Connecting to peer {} at {}", peer.account_id, addr);

	let connection = endpoint.connect(addr, &server_name.to_str())?.await?;

	// Pin the peer identity. The allowlist verifier only proves the server is *some*
	// registered validator; ensure it is the exact peer we intended to reach, so this
	// account's private messages can never be sent to a different (but allowlisted) node.
	let presented_pubkey = {
		let peer_identity = connection.peer_identity();
		let certs = peer_identity
			.as_ref()
			.and_then(|id| id.downcast_ref::<Vec<rustls::pki_types::CertificateDer<'static>>>())
			.ok_or_else(|| anyhow::anyhow!("peer presented no certificate"))?;
		let cert = certs.first().ok_or_else(|| anyhow::anyhow!("empty peer certificate chain"))?;
		CertificateIdentity::extract_pubkey_from_cert(cert)?
	};
	if presented_pubkey != peer.ed_pubkey {
		connection.close(0u32.into(), b"unexpected peer identity");
		anyhow::bail!(
			"Connected to unexpected peer at {}: expected key {}, got {}",
			addr,
			hex::encode(peer.ed_pubkey),
			hex::encode(presented_pubkey),
		);
	}

	info!("Connected to peer {}", peer.account_id);

	Ok(connection)
}

/// Send a message to a peer over QUIC.
///
/// Opens a unidirectional stream for each message (simple, no head-of-line blocking).
pub async fn send_message(connection: &Connection, payload: &[u8]) -> anyhow::Result<()> {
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

	Ok(())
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

	trace!("Received {} bytes", len);

	Ok(payload)
}
