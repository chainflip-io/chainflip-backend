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

//! QUIC transport implementation for P2P networking.
//!
//! This module provides an alternative to the ZMQ transport using QUIC with
//! TLS 1.3 and Ed25519 certificates for peer authentication.

mod auth;
mod cert;
mod connection;
#[cfg(test)]
mod tests;

use std::{
	cell::Cell,
	collections::HashMap,
	net::{IpAddr, Ipv6Addr},
	sync::{Arc, Mutex},
};

use anyhow::Context;
use cf_utilities::{
	make_periodic_tick,
	metrics::{P2P_BAD_MSG, P2P_DECLINED_CONNECTIONS, P2P_MSG_DROPPED, P2P_MSG_RECEIVED},
	Port,
};
use connection::{
	configure_client, configure_server, connect_to_peer, create_endpoint, receive_message,
	ActiveConnectionWrapper, ConnectionLost, ConnectionState, ConnectionStateInfo, Outbound,
	PeerConnection, ReconnectContext, MAX_CONNECTIONS, MAX_INACTIVITY_THRESHOLD,
	MAX_PENDING_MESSAGES,
};
use quinn::Endpoint;
use tokio::sync::{
	mpsc::{UnboundedReceiver, UnboundedSender},
	oneshot,
};
use tracing::{debug, info, info_span, trace, warn, Instrument};

pub use auth::AllowlistVerifier;
pub use cert::CertificateIdentity;

use crate::{
	fair_channel::FairSender,
	message::{AccountId, OutgoingMessage},
	P2PKey,
};

/// How often to check for stale connections
const ACTIVITY_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Bounds on what the listener takes on from peers that are not yet authenticated.
#[derive(Clone, Copy)]
struct ListenerLimits {
	/// How many connections the endpoint holds before refusing new ones.
	max_connections: usize,
	/// How many inbound handshakes may be in progress at once. Attempts past this are ignored.
	max_concurrent_handshakes: usize,
	/// How many of those may come from one source (see [`HandshakeSources`]), so that a single
	/// source can't take every slot. Attempts past this are ignored.
	max_handshakes_per_source: usize,
	/// How long an inbound handshake may take, including proving the peer's identity.
	handshake_timeout: std::time::Duration,
	/// How much slot time a source's unsuccessful handshakes may use before the source is
	/// blocked (see [`SourcePenalties`]).
	failed_handshake_budget: std::time::Duration,
	/// How long a source is first blocked for. Each further block, until the source has gone
	/// [`FORGET_PENALTIES_AFTER`] without one, is twice as long, up to `max_block`.
	first_block: std::time::Duration,
	max_block: std::time::Duration,
}

const LISTENER_LIMITS: ListenerLimits = ListenerLimits {
	max_connections: MAX_CONNECTIONS,
	max_concurrent_handshakes: 64,
	// Leaves room for several validators sharing an address, e.g. behind NAT.
	max_handshakes_per_source: 8,
	handshake_timeout: std::time::Duration::from_secs(5),
	// Two stalled handshakes, or thousands of quick honest failures (e.g. a peer whose
	// registration we haven't seen yet).
	failed_handshake_budget: std::time::Duration::from_secs(10),
	first_block: std::time::Duration::from_secs(10),
	max_block: std::time::Duration::from_secs(60),
};

/// How fast a source's charge for failed handshakes drains away: one second of slot time
/// every `FAILED_HANDSHAKE_DRAIN` seconds.
const FAILED_HANDSHAKE_DRAIN: u32 = 10;

/// How long after its last block a source is treated as never having been blocked.
const FORGET_PENALTIES_AFTER: std::time::Duration = std::time::Duration::from_secs(600);

/// How many sources [`SourcePenalties`] tracks at most.
const MAX_PENALISED_SOURCES: usize = 4096;

// Peer-identity types are shared across transports.
pub use crate::peer::{PeerInfo, PeerUpdate};

/// QUIC transport context holding all state.
struct QuicContext {
	endpoint: Endpoint,
	allowlist: Arc<AllowlistVerifier>,
	active_connections: ActiveConnectionWrapper,
	reconnect_context: ReconnectContext,
	our_account_id: AccountId,
	connect_result_sender: UnboundedSender<ConnectResult>,
	connection_lost_sender: UnboundedSender<ConnectionLost>,
	inbound_connections: InboundConnections,
}

/// The inbound connection each peer currently holds. A peer keeps at most one: a newer
/// connection replaces the older.
#[derive(Clone, Default)]
struct InboundConnections(Arc<Mutex<HashMap<AccountId, quinn::Connection>>>);

impl InboundConnections {
	fn insert(&self, account_id: AccountId, connection: quinn::Connection) {
		if let Some(previous) = self.0.lock().unwrap().insert(account_id, connection) {
			previous.close(0u32.into(), b"replaced by a newer connection");
		}
	}

	/// Close a peer's inbound connection, so it has to authenticate again with its current key.
	fn close(&self, account_id: &AccountId, reason: &'static [u8]) {
		if let Some(connection) = self.0.lock().unwrap().remove(account_id) {
			connection.close(0u32.into(), reason);
		}
	}

	fn remove(&self, account_id: &AccountId, connection: &quinn::Connection) {
		let mut connections = self.0.lock().unwrap();
		if connections
			.get(account_id)
			.is_some_and(|c| c.stable_id() == connection.stable_id())
		{
			connections.remove(account_id);
		}
	}
}

/// The source a handshake is attributed to: an IPv4 address or an IPv6 /64, the smallest block
/// a host is usually assigned.
fn handshake_source(address: IpAddr) -> IpAddr {
	// The socket is dual-stack, so IPv4 peers show up as IPv4-mapped IPv6 addresses.
	match address.to_canonical() {
		IpAddr::V6(address) => {
			let [a, b, c, d, ..] = address.segments();
			IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
		},
		address => address,
	}
}

/// The inbound handshakes in progress from each source (see [`handshake_source`]).
#[derive(Clone, Default)]
struct HandshakeSources(Arc<Mutex<HashMap<IpAddr, usize>>>);

impl HandshakeSources {
	/// Take one of `source`'s `limit` slots, if one is free.
	fn try_acquire(&self, source: IpAddr, limit: usize) -> Option<HandshakeSourcePermit> {
		let mut counts = self.0.lock().unwrap();
		let count = counts.get(&source).copied().unwrap_or(0);
		if count >= limit {
			return None;
		}
		counts.insert(source, count + 1);
		Some(HandshakeSourcePermit { sources: self.clone(), source })
	}
}

/// A handshake slot held by one source, released on drop.
struct HandshakeSourcePermit {
	sources: HandshakeSources,
	source: IpAddr,
}

impl Drop for HandshakeSourcePermit {
	fn drop(&mut self) {
		let mut counts = self.sources.0.lock().unwrap();
		if let Some(count) = counts.get_mut(&self.source) {
			*count = count.saturating_sub(1);
			if *count == 0 {
				counts.remove(&self.source);
			}
		}
	}
}

/// Blocks sources whose unsuccessful handshakes hold handshake slots for too long.
///
/// A source is charged the time each unsuccessful handshake held its slot, and the charge drains
/// slowly. Once the charge passes the budget, the source is blocked. Charging time rather than
/// counting failures catches a source that stalls its handshakes, or fails them just before the
/// timeout, while leaving room for honest failures, which are quick.
#[derive(Clone)]
struct SourcePenalties(Arc<Mutex<HashMap<IpAddr, Penalty>>>, ListenerLimits);

struct Penalty {
	/// Slot time charged, as of `charged_at`.
	charge: std::time::Duration,
	charged_at: tokio::time::Instant,
	blocked_until: tokio::time::Instant,
	/// How long the last block lasted; zero if the source hasn't been blocked.
	last_block: std::time::Duration,
}

impl Penalty {
	fn charge_at(&self, now: tokio::time::Instant) -> std::time::Duration {
		self.charge
			.saturating_sub(now.saturating_duration_since(self.charged_at) / FAILED_HANDSHAKE_DRAIN)
	}

	fn is_forgotten(&self, now: tokio::time::Instant) -> bool {
		self.charge_at(now).is_zero() &&
			now.saturating_duration_since(self.blocked_until) >= FORGET_PENALTIES_AFTER
	}
}

impl SourcePenalties {
	fn new(limits: ListenerLimits) -> Self {
		SourcePenalties(Default::default(), limits)
	}

	fn is_blocked(&self, source: IpAddr, now: tokio::time::Instant) -> bool {
		self.0
			.lock()
			.unwrap()
			.get(&source)
			.is_some_and(|penalty| now < penalty.blocked_until)
	}

	/// Charge `source` for an unsuccessful handshake that held a slot for `held`.
	fn charge(&self, source: IpAddr, held: std::time::Duration, now: tokio::time::Instant) {
		let limits = &self.1;
		let mut penalties = self.0.lock().unwrap();
		if penalties.len() >= MAX_PENALISED_SOURCES && !penalties.contains_key(&source) {
			penalties.retain(|_, penalty| !penalty.is_forgotten(now));
			if penalties.len() >= MAX_PENALISED_SOURCES {
				// Only reachable with thousands of sources each failing handshakes. They still
				// face the per-source limit.
				return;
			}
		}
		let penalty = penalties.entry(source).or_insert(Penalty {
			charge: Default::default(),
			charged_at: now,
			blocked_until: now,
			last_block: Default::default(),
		});
		if penalty.is_forgotten(now) {
			penalty.last_block = Default::default();
		}
		penalty.charge = penalty.charge_at(now) + held;
		penalty.charged_at = now;
		if penalty.charge > limits.failed_handshake_budget {
			let block = if penalty.last_block.is_zero() {
				limits.first_block
			} else {
				(penalty.last_block * 2).min(limits.max_block)
			};
			penalty.charge = Default::default();
			penalty.blocked_until = now + block;
			penalty.last_block = block;
		}
	}
}

/// Keep at most `MAX_PENDING_MESSAGES` for a peer we aren't connected to, dropping the oldest:
/// the newest are the ones a ceremony still in progress needs.
fn drop_oldest_pending(pending: &mut Vec<Outbound>, account_id: &AccountId) {
	let excess = pending.len().saturating_sub(MAX_PENDING_MESSAGES);
	if excess > 0 {
		for _ in 0..excess {
			P2P_MSG_DROPPED.inc(&["pending_queue_full"]);
		}
		warn!("Dropping {excess} queued message(s) to {account_id}: connection still pending");
		pending.drain(..excess);
	}
}

/// The outcome of a handshake that was run off the control loop.
struct ConnectResult {
	peer_info: PeerInfo,
	previous_activity: tokio::time::Instant,
	connection: anyhow::Result<quinn::Connection>,
}

impl QuicContext {
	fn send_messages(&mut self, messages: OutgoingMessage) {
		match messages {
			OutgoingMessage::Broadcast { recipients, payload } => {
				trace!("Broadcasting a message to {} peers", recipients.len());
				for acc_id in recipients {
					self.send_message_to(acc_id, payload.clone());
				}
			},
			OutgoingMessage::Private { messages } => {
				trace!("Sending private messages to {} peers", messages.len());
				for (acc_id, payload) in messages {
					self.send_message_to(acc_id, payload);
				}
			},
		}
	}

	fn send_message_to(&mut self, account_id: AccountId, payload: Vec<u8>) {
		let Some(peer) = self.active_connections.get(&account_id) else {
			warn!("Cannot send to {}: peer not registered", account_id);
			return;
		};
		peer.last_activity.set(tokio::time::Instant::now());

		match &peer.state {
			ConnectionState::Connected(conn) => conn.send(&account_id, Outbound::new(payload)),
			ConnectionState::Connecting { .. } | ConnectionState::ReconnectionScheduled { .. } =>
				if let Some(
					ConnectionState::Connecting { pending } |
					ConnectionState::ReconnectionScheduled { pending },
				) = self.active_connections.get_mut(&account_id).map(|peer| &mut peer.state)
				{
					pending.push(Outbound::new(payload));
					drop_oldest_pending(pending, &account_id);
				},
			ConnectionState::Stale => {
				// Connect lazily, holding on to this message until the handshake completes.
				self.start_connecting(&account_id, vec![Outbound::new(payload)]);
			},
		}
	}

	fn on_peer_update(&mut self, update: PeerUpdate) {
		match update {
			PeerUpdate::Registered(peer_info) => {
				let account_id = peer_info.account_id.clone();
				if account_id == self.our_account_id {
					return;
				}

				// Add to allowlist (this also revokes any previously-registered key for
				// this account, e.g. after a node-key rotation).
				self.allowlist.add_peer(peer_info.ed_pubkey, account_id.clone());
				self.inbound_connections.close(&account_id, b"peer info updated");

				// Remove any existing connection
				let connections = &mut self.active_connections;
				let reconnect_context = &mut self.reconnect_context;

				if let Some(existing) = connections.remove(&account_id) {
					existing.state.count_pending_as_dropped("peer_updated");
					match existing.state {
						ConnectionState::Connected(conn) => {
							conn.connection.close(0u32.into(), b"peer info updated");
						},
						ConnectionState::ReconnectionScheduled { .. } => {
							reconnect_context.reset(&account_id);
						},
						// An in-flight handshake is discarded when it reports back, since it
						// no longer matches this peer's registered info.
						ConnectionState::Connecting { .. } | ConnectionState::Stale => {},
					}
				}

				// Add as stale - will connect on first message send
				connections.insert(
					account_id,
					ConnectionStateInfo {
						state: ConnectionState::Stale,
						last_activity: Cell::new(tokio::time::Instant::now()),
						info: peer_info,
					},
				);
			},
			PeerUpdate::Deregistered(account_id, _) => {
				if account_id == self.our_account_id {
					return;
				}

				self.allowlist.remove_account(&account_id);
				self.inbound_connections.close(&account_id, b"peer deregistered");
				self.reconnect_context.reset(&account_id);

				if let Some(peer) = self.active_connections.remove(&account_id) {
					peer.state.count_pending_as_dropped("peer_deregistered");
					if let ConnectionState::Connected(conn) = peer.state {
						conn.connection.close(0u32.into(), b"peer deregistered");
					}
				}
			},
		}
	}

	/// Start a handshake in the background, holding `pending` until it completes.
	///
	/// The handshake is not awaited here: it can take seconds against an unreachable peer, and
	/// the control loop must stay free to route messages to everyone else in the meantime.
	fn start_connecting(&mut self, account_id: &AccountId, mut pending: Vec<Outbound>) {
		let Some(peer) = self.active_connections.get_mut(account_id) else {
			return;
		};
		drop_oldest_pending(&mut pending, account_id);
		peer.state = ConnectionState::Connecting { pending };

		let peer_info = peer.info.clone();
		let previous_activity = peer.last_activity.get();
		let endpoint = self.endpoint.clone();
		let result_sender = self.connect_result_sender.clone();

		tokio::spawn(async move {
			let connection = connect_to_peer(&endpoint, &peer_info).await;
			let _ = result_sender.send(ConnectResult { peer_info, previous_activity, connection });
		});
	}

	fn on_connect_result(&mut self, result: ConnectResult) {
		let ConnectResult { peer_info, previous_activity, connection } = result;
		let account_id = peer_info.account_id.clone();

		// The peer may have been deregistered, or re-registered at a different address or key,
		// while the handshake was in flight; that connection is no longer the one we want.
		let pending = match self.active_connections.get_mut(&account_id) {
			Some(peer) if peer.info == peer_info => {
				match std::mem::replace(&mut peer.state, ConnectionState::Stale) {
					ConnectionState::Connecting { pending } => pending,
					superseded => {
						peer.state = superseded;
						debug!("Discarding superseded connection to {account_id}");
						if let Ok(connection) = connection {
							connection.close(0u32.into(), b"connection superseded");
						}
						return;
					},
				}
			},
			_ => {
				debug!("Discarding connection to peer that is no longer registered: {account_id}");
				if let Ok(connection) = connection {
					connection.close(0u32.into(), b"peer no longer registered");
				}
				return;
			},
		};

		match connection {
			Ok(connection) => {
				info!("Connected to peer {}", account_id);
				self.reconnect_context.reset(&account_id);

				let peer_conn = PeerConnection::new(
					connection,
					account_id.clone(),
					self.connection_lost_sender.clone(),
				);
				for outbound in pending {
					peer_conn.send(&account_id, outbound);
				}

				self.active_connections.insert(
					account_id,
					ConnectionStateInfo {
						state: ConnectionState::Connected(peer_conn),
						last_activity: Cell::new(previous_activity),
						info: peer_info,
					},
				);
			},
			Err(e) => {
				warn!("Failed to connect to {account_id}: {e}");
				// Hold on to what was queued for the next attempt: a peer that is briefly
				// unreachable should still get the messages of a ceremony that outlasts the gap.
				self.reconnect_context.schedule_reconnect(account_id.clone());

				self.active_connections.insert(
					account_id,
					ConnectionStateInfo {
						state: ConnectionState::ReconnectionScheduled { pending },
						last_activity: Cell::new(previous_activity),
						info: peer_info,
					},
				);
			},
		}
	}

	fn on_connection_lost(&mut self, lost: ConnectionLost) {
		let account_id = lost.account_id.clone();
		// Only act on the connection we currently hold: a report from one we have since
		// replaced or closed ourselves is stale.
		let Some(peer) = self.active_connections.get_mut(&account_id) else { return };
		if !matches!(&peer.state, ConnectionState::Connected(conn) if conn.connection.stable_id() == lost.connection_id)
		{
			return;
		}
		let unsent = lost.into_unsent();
		if unsent.is_empty() {
			// Nothing to send, so reconnect when there is.
			debug!("Connection to {account_id} lost; will reconnect on the next message");
			peer.state = ConnectionState::Stale;
		} else {
			self.start_connecting(&account_id, unsent);
		}
	}

	fn reconnect_to_peer(&mut self, account_id: &AccountId) {
		match self.active_connections.get_mut(account_id).map(|peer| &mut peer.state) {
			Some(ConnectionState::ReconnectionScheduled { pending }) => {
				info!("Reconnecting to peer: {account_id}");
				let pending = std::mem::take(pending);
				self.start_connecting(account_id, pending);
			},
			Some(ConnectionState::Connected(_)) => {
				debug!("Reconnection cancelled for {}: already connected", account_id);
			},
			Some(ConnectionState::Connecting { .. }) => {
				debug!("Reconnection cancelled for {}: already connecting", account_id);
			},
			Some(ConnectionState::Stale) => {
				debug!("Reconnection cancelled for {}: connection is stale", account_id);
			},
			None => {
				debug!("Will not reconnect to deregistered peer: {}", account_id);
			},
		}
	}

	fn check_activity(&mut self, now: tokio::time::Instant) {
		for (account_id, state) in &mut self.active_connections.map {
			if !matches!(state.state, ConnectionState::Stale | ConnectionState::Connecting { .. }) &&
				now.saturating_duration_since(state.last_activity.get()) >
					MAX_INACTIVITY_THRESHOLD
			{
				debug!("Peer connection is deemed stale due to inactivity: {}", account_id);
				self.reconnect_context.reset(account_id);

				// Close the connection if active
				match std::mem::replace(&mut state.state, ConnectionState::Stale) {
					ConnectionState::Connected(conn) =>
						conn.connection.close(0u32.into(), b"stale connection"),
					inactive => inactive.count_pending_as_dropped("inactive"),
				}
			}
		}
	}
}

/// Start the QUIC P2P transport.
///
/// This function has the same interface as [`crate::zmq::start`]. It runs until
/// `shutdown` fires, then closes the endpoint and returns, releasing the UDP socket so a
/// replacement transport can take over.
pub async fn start(
	p2p_key: P2PKey,
	port: Port,
	current_peers: Vec<PeerInfo>,
	our_account_id: AccountId,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_update_receiver: UnboundedReceiver<PeerUpdate>,
	shutdown: oneshot::Receiver<()>,
) -> anyhow::Result<()> {
	// Generate TLS certificate from Ed25519 signing key
	let identity = CertificateIdentity::from_ed25519(&p2p_key.signing_key)
		.context("Failed to generate TLS certificate")?;

	debug!("Our Ed25519 pubkey: {}", hex::encode(identity.ed25519_pubkey));

	// Create allowlist verifier
	let allowlist = Arc::new(AllowlistVerifier::new());

	// Configure QUIC endpoint
	let server_config = configure_server(&identity, allowlist.clone())?;
	let client_config = configure_client(&identity, allowlist.clone())?;
	let endpoint = create_endpoint(port, server_config, client_config)?;

	let (reconnect_sender, reconnect_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (connect_result_sender, connect_result_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (connection_lost_sender, connection_lost_receiver) = tokio::sync::mpsc::unbounded_channel();

	let inbound_connections = InboundConnections::default();

	let mut context = QuicContext {
		endpoint: endpoint.clone(),
		allowlist: allowlist.clone(),
		active_connections: ActiveConnectionWrapper::new(),
		reconnect_context: ReconnectContext::new(reconnect_sender),
		our_account_id: our_account_id.clone(),
		connect_result_sender,
		connection_lost_sender,
		inbound_connections: inbound_connections.clone(),
	};

	// Register initial peers
	debug!("Registering peer info for {} peers", current_peers.len());
	for peer_info in current_peers {
		context.on_peer_update(PeerUpdate::Registered(peer_info));
	}

	// Run the listener and control loop concurrently until we are asked to shut down. The
	// listener is kept inside this future (rather than a detached `tokio::spawn`) so that
	// dropping it on shutdown releases its `Endpoint` clone — otherwise the UDP socket would
	// stay bound after the transport stops.
	tokio::select! {
		biased;
		_ = shutdown => {
			info!("Shutting down QUIC transport");
		},
		_ = run_listener(
			endpoint.clone(),
			incoming_message_sender,
			allowlist,
			inbound_connections,
			LISTENER_LIMITS,
		)
			.instrument(info_span!("quic_listener")) => {},
		_ = control_loop(
			context,
			outgoing_message_receiver,
			peer_update_receiver,
			reconnect_receiver,
			connect_result_receiver,
			connection_lost_receiver,
		)
			.instrument(info_span!("quic")) => {},
	}

	// Close the endpoint so peers see the connection go away promptly and the UDP socket is
	// released once the (now-dropped) connection tasks finish.
	endpoint.close(0u32.into(), b"transport shutdown");

	Ok(())
}

/// Main control loop for the QUIC transport.
async fn control_loop(
	mut context: QuicContext,
	mut outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	mut peer_update_receiver: UnboundedReceiver<PeerUpdate>,
	mut reconnect_receiver: UnboundedReceiver<AccountId>,
	mut connect_result_receiver: UnboundedReceiver<ConnectResult>,
	mut connection_lost_receiver: UnboundedReceiver<ConnectionLost>,
) {
	let mut check_activity_interval = make_periodic_tick(ACTIVITY_CHECK_INTERVAL, false);

	loop {
		tokio::select! {
			Some(messages) = outgoing_message_receiver.recv() => {
				context.send_messages(messages);
			}
			Some(peer_update) = peer_update_receiver.recv() => {
				context.on_peer_update(peer_update);
			}
			Some(account_id) = reconnect_receiver.recv() => {
				context.reconnect_to_peer(&account_id);
			}
			Some(result) = connect_result_receiver.recv() => {
				context.on_connect_result(result);
			}
			Some(lost) = connection_lost_receiver.recv() => {
				context.on_connection_lost(lost);
			}
			_ = check_activity_interval.tick() => {
				context.check_activity(tokio::time::Instant::now());
			}
		}
	}
}

/// Listen for incoming QUIC connections and forward messages.
async fn run_listener(
	endpoint: Endpoint,
	incoming_sender: FairSender<AccountId, Vec<u8>>,
	allowlist: Arc<AllowlistVerifier>,
	inbound_connections: InboundConnections,
	limits: ListenerLimits,
) {
	info!("QUIC listener started");

	let handshake_permits = Arc::new(tokio::sync::Semaphore::new(limits.max_concurrent_handshakes));
	let handshake_sources = HandshakeSources::default();
	let source_penalties = SourcePenalties::new(limits);

	while let Some(incoming) = endpoint.accept().await {
		// Make the sender prove it receives at its source address before doing any handshake
		// work, so a spoofed address can't make us hold state or send to a third party.
		if !incoming.remote_address_validated() {
			let _ = incoming.retry();
			continue;
		}
		if endpoint.open_connections() >= limits.max_connections {
			P2P_DECLINED_CONNECTIONS.inc();
			incoming.refuse();
			continue;
		}
		let source = handshake_source(incoming.remote_address().ip());
		if source_penalties.is_blocked(source, tokio::time::Instant::now()) {
			P2P_DECLINED_CONNECTIONS.inc();
			incoming.ignore();
			continue;
		}
		let Some(source_permit) =
			handshake_sources.try_acquire(source, limits.max_handshakes_per_source)
		else {
			P2P_DECLINED_CONNECTIONS.inc();
			incoming.ignore();
			continue;
		};
		let Ok(handshake_permit) = handshake_permits.clone().try_acquire_owned() else {
			P2P_DECLINED_CONNECTIONS.inc();
			incoming.ignore();
			continue;
		};

		let sender = incoming_sender.clone();
		let allowlist = allowlist.clone();
		let inbound_connections = inbound_connections.clone();
		let source_penalties = source_penalties.clone();

		tokio::spawn(async move {
			let started = tokio::time::Instant::now();
			let handshake = tokio::time::timeout(limits.handshake_timeout, incoming).await;
			let accepted = match handshake {
				Err(_) => {
					debug!("Incoming handshake timed out after {:?}", limits.handshake_timeout);
					None
				},
				Ok(Err(e)) => {
					debug!("Incoming connection failed: {e}");
					None
				},
				Ok(Ok(connection)) =>
					match extract_peer_identity(&connection.peer_identity(), &allowlist) {
						Ok(identity) => Some((connection, identity)),
						Err(e) => {
							debug!("Failed to verify peer identity: {e}");
							None
						},
					},
			};
			if accepted.is_none() {
				source_penalties.charge(source, started.elapsed(), tokio::time::Instant::now());
			}
			drop((handshake_permit, source_permit));

			let Some((connection, (pubkey, account_id))) = accepted else { return };

			debug!("Accepted connection from {}", account_id);
			inbound_connections.insert(account_id.clone(), connection.clone());
			handle_incoming_connection(
				connection.clone(),
				pubkey,
				account_id.clone(),
				allowlist,
				sender,
			)
			.await;
			inbound_connections.remove(&account_id, &connection);
		});
	}
}

/// Extract and verify peer identity from TLS certificates, returning the peer's key and the
/// account it is registered to.
fn extract_peer_identity(
	peer_identity: &Option<Box<dyn std::any::Any>>,
	allowlist: &AllowlistVerifier,
) -> anyhow::Result<([u8; 32], AccountId)> {
	let certs = peer_identity
		.as_ref()
		.and_then(|id| id.downcast_ref::<Vec<rustls_pki_types::CertificateDer<'static>>>())
		.ok_or_else(|| anyhow::anyhow!("No peer certificates"))?;

	let cert = certs.first().ok_or_else(|| anyhow::anyhow!("Empty certificate chain"))?;

	let pubkey = CertificateIdentity::extract_pubkey_from_cert(cert)?;

	let account_id = allowlist
		.get_account_id(&pubkey)
		.ok_or_else(|| anyhow::anyhow!("Peer not on allowlist"))?;
	Ok((pubkey, account_id))
}

/// Handle incoming streams from a connected peer.
async fn handle_incoming_connection(
	connection: quinn::Connection,
	pubkey: [u8; 32],
	account_id: AccountId,
	allowlist: Arc<AllowlistVerifier>,
	incoming_sender: FairSender<AccountId, Vec<u8>>,
) {
	loop {
		match connection.accept_uni().await {
			Ok(mut recv_stream) => {
				if incoming_sender.is_closed() {
					debug!("Incoming message channel closed");
					return;
				}

				// Read each stream in its own task: one message per stream is only free of
				// head-of-line blocking if a peer stalling part-way through one message can't
				// hold up the messages queued behind it.
				let incoming_sender = incoming_sender.clone();
				let account_id = account_id.clone();
				let allowlist = allowlist.clone();
				let connection = connection.clone();
				tokio::spawn(async move {
					match receive_message(&mut recv_stream)
						.await
						.inspect(|_| P2P_MSG_RECEIVED.inc())
					{
						// The key must still belong to this account: a rotation or
						// deregistration since the handshake revokes it.
						Ok(_)
							if allowlist.get_account_id(&pubkey).as_ref() != Some(&account_id) =>
						{
							debug!("Dropping message from {account_id}: key no longer registered");
							connection.close(0u32.into(), b"peer no longer registered");
						},
						Ok(payload) => {
							incoming_sender.try_send_or_drop(account_id, payload, || {
								P2P_BAD_MSG.inc(&["incoming_per_peer_limit"]);
							});
						},
						Err(e) => {
							trace!("Error receiving message from {account_id}: {e}");
						},
					}
				});
			},
			Err(
				quinn::ConnectionError::ApplicationClosed(_) |
				quinn::ConnectionError::LocallyClosed,
			) => {
				debug!("Connection with peer {} closed", account_id);
				return;
			},
			Err(e) => {
				warn!("Error accepting stream from {}: {e}", account_id);
				return;
			},
		}
	}
}
