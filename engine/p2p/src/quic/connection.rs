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

//! QUIC connection management.
//!
//! Manages outgoing connections to peers, including connection lifecycle,
//! reconnection with exponential backoff, and stale connection handling.

use std::{
	cell::Cell,
	collections::BTreeMap,
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
	sync::{
		atomic::{AtomicUsize, Ordering},
		Arc,
	},
	time::Duration,
};

use anyhow::Context;
use cf_utilities::{
	metrics::{P2P_ACTIVE_CONNECTIONS, P2P_MSG_DROPPED, P2P_MSG_SENT, P2P_RECONNECT_PEERS},
	Port,
};
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig};
use rustls::pki_types::ServerName;
use tokio::{
	sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
	time::Instant,
};
use tracing::{debug, info, trace, warn};

use crate::message::AccountId;

use super::{auth::AllowlistVerifier, cert::CertificateIdentity, PeerInfo};

/// Reconnection interval constants (same as ZMQ)
pub const RECONNECT_INTERVAL: Duration = Duration::from_millis(250);
pub const RECONNECT_INTERVAL_MAX: Duration = Duration::from_secs(30);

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

/// How many messages to hold for a peer while we aren't connected to it. Past this, the oldest
/// are dropped rather than letting a peer we cannot reach grow the queue without bound.
pub const MAX_PENDING_MESSAGES: usize = 64;

/// How long before a connection is considered stale
pub const MAX_INACTIVITY_THRESHOLD: Duration = Duration::from_secs(60 * 60);

/// How many bytes of messages to queue for a connected peer before dropping new ones. Sends
/// never wait on a peer, since flow-control credit is granted by the remote side; this bounds
/// what a peer that stops reading can make us hold.
pub const SEND_QUEUE_BYTES: usize = 16 * MAX_MESSAGE_SIZE;

/// How long a single message may take to send before the connection is given up on.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(20);

/// A message waiting to go to a peer.
pub struct Outbound {
	pub payload: Vec<u8>,
	/// Whether a connection already failed while sending this message. Each message gets one
	/// retry on a fresh connection.
	pub retried: bool,
}

impl Outbound {
	pub fn new(payload: Vec<u8>) -> Self {
		Outbound { payload, retried: false }
	}
}

/// Active connection to a peer, with a task that sends its queued messages in order.
pub struct PeerConnection {
	pub connection: Connection,
	queue: UnboundedSender<Outbound>,
	queued_bytes: Arc<AtomicUsize>,
}

/// Reported by a peer's send task when its connection closes or a send fails, so the control
/// loop can reconnect and retry what was not sent.
pub struct ConnectionLost {
	pub account_id: AccountId,
	pub connection_id: usize,
	/// The message being sent when the connection failed, if any.
	failed: Option<Outbound>,
	/// The messages still queued behind it.
	queue: UnboundedReceiver<Outbound>,
}

impl ConnectionLost {
	/// The messages to send on a new connection: everything that was queued, and the failed
	/// message unless it had already been retried.
	pub fn into_unsent(mut self) -> Vec<Outbound> {
		self.queue.close();
		let failed = self.failed.and_then(|outbound| {
			if outbound.retried {
				P2P_MSG_DROPPED.inc(&["retry_failed"]);
				None
			} else {
				Some(Outbound { retried: true, ..outbound })
			}
		});
		failed
			.into_iter()
			.chain(std::iter::from_fn(|| self.queue.try_recv().ok()))
			.collect()
	}
}

impl PeerConnection {
	/// Take ownership of an established connection and start the task that sends to it.
	pub fn new(
		connection: Connection,
		account_id: AccountId,
		connection_lost_sender: UnboundedSender<ConnectionLost>,
	) -> Self {
		let (queue, queue_receiver) = mpsc::unbounded_channel();
		let queued_bytes = Arc::new(AtomicUsize::new(0));
		tokio::spawn(run_sender(
			connection.clone(),
			account_id,
			queue_receiver,
			queued_bytes.clone(),
			connection_lost_sender,
		));
		PeerConnection { connection, queue, queued_bytes }
	}

	/// Queue a message without waiting, dropping it if the peer is not keeping up.
	pub fn send(&self, account_id: &AccountId, outbound: Outbound) {
		let size = outbound.payload.len();
		let queued = self.queued_bytes.load(Ordering::Relaxed);
		// A message is always accepted into an empty queue, so no message is too large to send.
		if queued > 0 && queued.saturating_add(size) > SEND_QUEUE_BYTES {
			P2P_MSG_DROPPED.inc(&["send_queue_full"]);
			warn!("Dropping message to {account_id}: send queue full");
			return;
		}
		self.queued_bytes.fetch_add(size, Ordering::Relaxed);
		if self.queue.send(outbound).is_err() {
			// The send task has already given up on the connection and reported it lost.
			P2P_MSG_DROPPED.inc(&["connection_lost"]);
			debug!("Dropping message to {account_id}: connection lost");
		}
	}
}

/// Send queued messages until the queue is dropped (the control loop has replaced this
/// connection), or until the connection closes or a send fails or times out, in which case the
/// connection is reported lost along with whatever was not sent.
async fn run_sender(
	connection: Connection,
	account_id: AccountId,
	mut queue: UnboundedReceiver<Outbound>,
	queued_bytes: Arc<AtomicUsize>,
	connection_lost_sender: UnboundedSender<ConnectionLost>,
) {
	let failed = loop {
		// Queued messages come first, so every report of a lost connection that carries messages
		// also carries the one that failed: retries then run out instead of looping.
		let outbound = tokio::select! {
			biased;
			outbound = queue.recv() => match outbound {
				Some(outbound) => outbound,
				None => return,
			},
			reason = connection.closed() => {
				debug!("Connection to {account_id} closed: {reason}");
				break None
			},
		};
		queued_bytes.fetch_sub(outbound.payload.len(), Ordering::Relaxed);
		match tokio::time::timeout(SEND_TIMEOUT, send_message(&connection, &outbound.payload)).await
		{
			Ok(Ok(())) => P2P_MSG_SENT.inc(),
			Ok(Err(e)) => {
				warn!("Failed to send message to {account_id}: {e}");
				break Some(outbound)
			},
			Err(_) => {
				warn!("Timed out sending message to {account_id} after {SEND_TIMEOUT:?}");
				break Some(outbound)
			},
		}
	};
	connection.close(0u32.into(), b"send failed");
	let _ = connection_lost_sender.send(ConnectionLost {
		account_id,
		connection_id: connection.stable_id(),
		failed,
		queue,
	});
}

/// Connection state for a peer.
pub enum ConnectionState {
	/// Active QUIC connection
	Connected(PeerConnection),
	/// Handshake in flight; anything sent meanwhile is held until it completes.
	Connecting { pending: Vec<Outbound> },
	/// Waiting to reconnect (exponential backoff); anything sent meanwhile is held for the next
	/// attempt.
	ReconnectionScheduled { pending: Vec<Outbound> },
	/// No active connection due to inactivity (will reconnect on demand)
	Stale,
}

impl ConnectionState {
	/// Count the messages held in this state as dropped, when the state is being discarded.
	pub fn count_pending_as_dropped(&self, reason: &str) {
		if let ConnectionState::Connecting { pending } |
		ConnectionState::ReconnectionScheduled { pending } = self
		{
			for _ in pending {
				P2P_MSG_DROPPED.inc(&[reason]);
			}
		}
	}
}

/// Full connection state including metadata.
pub struct ConnectionStateInfo {
	pub state: ConnectionState,
	pub last_activity: Cell<Instant>,
	pub info: PeerInfo,
}

/// Wrapper for active connections with metrics.
pub struct ActiveConnectionWrapper {
	metric: &'static P2P_ACTIVE_CONNECTIONS,
	pub map: BTreeMap<AccountId, ConnectionStateInfo>,
}

impl ActiveConnectionWrapper {
	pub fn new() -> Self {
		ActiveConnectionWrapper { metric: &P2P_ACTIVE_CONNECTIONS, map: Default::default() }
	}

	pub fn get(&self, account_id: &AccountId) -> Option<&ConnectionStateInfo> {
		self.map.get(account_id)
	}

	pub fn get_mut(&mut self, account_id: &AccountId) -> Option<&mut ConnectionStateInfo> {
		self.map.get_mut(account_id)
	}

	pub fn insert(
		&mut self,
		key: AccountId,
		value: ConnectionStateInfo,
	) -> Option<ConnectionStateInfo> {
		let result = self.map.insert(key, value);
		self.metric.set(self.map.len());
		result
	}

	pub fn remove(&mut self, key: &AccountId) -> Option<ConnectionStateInfo> {
		let result = self.map.remove(key);
		self.metric.set(self.map.len());
		result
	}
}

impl Default for ActiveConnectionWrapper {
	fn default() -> Self {
		Self::new()
	}
}

/// Manages reconnection delays with exponential backoff.
pub struct ReconnectContext {
	reconnect_delays: BTreeMap<AccountId, Duration>,
	reconnect_sender: UnboundedSender<AccountId>,
}

impl ReconnectContext {
	pub fn new(reconnect_sender: UnboundedSender<AccountId>) -> Self {
		// The gauge is shared with the other transport, which may have run before this one.
		P2P_RECONNECT_PEERS.set(0);
		ReconnectContext { reconnect_delays: BTreeMap::new(), reconnect_sender }
	}

	/// Get the delay for the next reconnection attempt (with exponential backoff).
	pub fn get_delay_for(&mut self, account_id: &AccountId) -> Duration {
		use std::collections::btree_map::Entry;

		match self.reconnect_delays.entry(account_id.clone()) {
			Entry::Occupied(mut entry) => {
				let new_delay = std::cmp::min(*entry.get() * 2, RECONNECT_INTERVAL_MAX);
				*entry.get_mut() = new_delay;
				new_delay
			},
			Entry::Vacant(entry) => {
				entry.insert(RECONNECT_INTERVAL);
				RECONNECT_INTERVAL
			},
		}
	}

	/// Schedule a reconnection attempt after the appropriate delay.
	pub fn schedule_reconnect(&mut self, account_id: AccountId) {
		let delay = self.get_delay_for(&account_id);

		debug!("Will reconnect to {} in {:?}", account_id, delay);
		P2P_RECONNECT_PEERS.set(self.reconnect_delays.len());

		let sender = self.reconnect_sender.clone();
		tokio::spawn(async move {
			tokio::time::sleep(delay).await;
			let _ = sender.send(account_id);
		});
	}

	/// Reset the reconnection delay for a peer (called on successful connection).
	pub fn reset(&mut self, account_id: &AccountId) {
		if self.reconnect_delays.remove(account_id).is_some() {
			debug!("Reconnection delay for {} is reset", account_id);
		}
		P2P_RECONNECT_PEERS.set(self.reconnect_delays.len());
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

#[cfg(test)]
mod tests {
	use super::*;

	const ACCOUNT_1: AccountId = AccountId::new([1; 32]);
	const ACCOUNT_2: AccountId = AccountId::new([2; 32]);

	#[test]
	fn reconnect_context_starts_with_initial_interval() {
		let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		let delay = ctx.get_delay_for(&ACCOUNT_1);
		assert_eq!(delay, RECONNECT_INTERVAL);
	}

	#[test]
	fn reconnect_context_doubles_delay_on_each_call() {
		let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		let delay1 = ctx.get_delay_for(&ACCOUNT_1);
		let delay2 = ctx.get_delay_for(&ACCOUNT_1);
		let delay3 = ctx.get_delay_for(&ACCOUNT_1);

		assert_eq!(delay1, Duration::from_millis(250));
		assert_eq!(delay2, Duration::from_millis(500));
		assert_eq!(delay3, Duration::from_millis(1000));
	}

	#[test]
	fn reconnect_context_caps_at_max_interval() {
		let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		// Call enough times to exceed the max (250ms -> 500ms -> 1s -> 2s -> 4s -> 8s -> 16s ->
		// 32s)
		for _ in 0..10 {
			ctx.get_delay_for(&ACCOUNT_1);
		}

		let delay = ctx.get_delay_for(&ACCOUNT_1);
		assert_eq!(delay, RECONNECT_INTERVAL_MAX);
	}

	#[test]
	fn reconnect_context_reset_clears_delay() {
		let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		// Build up delay
		ctx.get_delay_for(&ACCOUNT_1);
		ctx.get_delay_for(&ACCOUNT_1);
		ctx.get_delay_for(&ACCOUNT_1);

		// Reset
		ctx.reset(&ACCOUNT_1);

		// Should start fresh
		let delay = ctx.get_delay_for(&ACCOUNT_1);
		assert_eq!(delay, RECONNECT_INTERVAL);
	}

	#[test]
	fn reconnect_context_tracks_peers_independently() {
		let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		// Build up delay for ACCOUNT_1
		ctx.get_delay_for(&ACCOUNT_1);
		ctx.get_delay_for(&ACCOUNT_1);
		ctx.get_delay_for(&ACCOUNT_1);

		// ACCOUNT_2 should still start fresh
		let delay2 = ctx.get_delay_for(&ACCOUNT_2);
		assert_eq!(delay2, RECONNECT_INTERVAL);

		// ACCOUNT_1 should continue from where it left off
		let delay1 = ctx.get_delay_for(&ACCOUNT_1);
		assert_eq!(delay1, Duration::from_millis(2000));
	}

	#[tokio::test]
	async fn schedule_reconnect_sends_account_id_after_delay() {
		let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
		let mut ctx = ReconnectContext::new(sender);

		let start = tokio::time::Instant::now();
		ctx.schedule_reconnect(ACCOUNT_1.clone());

		// Should receive the account ID after the initial delay
		let received = tokio::time::timeout(Duration::from_secs(1), receiver.recv())
			.await
			.expect("timeout waiting for reconnect")
			.expect("channel closed");

		assert_eq!(received, ACCOUNT_1);
		assert!(start.elapsed() >= RECONNECT_INTERVAL);
	}
}
