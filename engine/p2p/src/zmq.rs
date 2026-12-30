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

mod auth;
mod monitor;
mod socket;
#[cfg(test)]
mod tests;

use std::{
	cell::Cell,
	collections::{BTreeMap, HashMap},
	net::Ipv6Addr,
	sync::Arc,
	time::Duration,
};

use core::sync::atomic::AtomicBool;

use core::sync::atomic::Ordering;

use auth::Authenticator;
use cf_utilities::{
	make_periodic_tick,
	metrics::{
		P2P_ACTIVE_CONNECTIONS, P2P_BAD_MSG, P2P_MSG_RECEIVED, P2P_MSG_SENT, P2P_RECONNECT_PEERS,
	},
	Port,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{
	mpsc::{UnboundedReceiver, UnboundedSender},
	oneshot,
};
use tracing::{debug, error, info, info_span, trace, warn, Instrument};

use crate::{
	fair_channel::{fair_channel, FairReceiver, FairSender},
	message::{AccountId, OutgoingMessage},
	P2PKey, INCOMING_MESSAGE_PER_PEER_LIMIT,
};

// Peer-identity types are shared across transports; ZMQ additionally derives the
// x25519 (CURVE) key into its internal `ZmqPeerInfo`.
pub use crate::{admission::PeerAdmission, peer::PeerInfo};
use monitor::MonitorEvent;

use socket::{
	ConnectedOutgoingSocket, OutgoingSocket, CONNECTION_HEARTBEAT_INTERVAL,
	INCOMING_CONNECTION_HEARTBEAT_TIMEOUT, INCOMING_MESSAGES_BUFFER_SIZE, MAX_MESSAGE_SIZE,
	RECONNECT_INTERVAL, RECONNECT_INTERVAL_MAX,
};

/// Spawn a named OS thread.
pub(crate) fn spawn_named<F>(name: &str, f: F) -> std::thread::JoinHandle<()>
where
	F: FnOnce() + Send + 'static,
{
	std::thread::Builder::new()
		.name(name.to_owned())
		.spawn(f)
		.expect("failed to spawn p2p thread")
}

/// How long to keep the TCP connection open for while waiting
/// for the client to authenticate themselves. We want to keep
/// this somewhat short to mitigate some attacks where clients
/// can use system resources without authenticating.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to wait until some activity on a socket (defined by a need to
/// send a message) before deeming the connection "stale" (the state in which
/// we drop the socket and are not actively trying to reconnect)
pub const MAX_INACTIVITY_THRESHOLD: Duration = Duration::from_secs(60 * 60);
/// How often to check for "stale" connections
pub const ACTIVITY_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// How often the native ZMQ threads wake up to check whether the transport has stopped.
const STOP_CHECK_INTERVAL_MS: i64 = 100;

pub type XPublicKey = x25519_dalek::PublicKey;

pub fn pk_to_string(pk: &XPublicKey) -> String {
	hex::encode(pk.as_bytes())
}

/// X25519 key pair for ZMQ CURVE encryption.
#[derive(Clone)]
pub struct X25519KeyPair {
	pub public_key: XPublicKey,
	pub secret_key: x25519_dalek::StaticSecret,
}

impl X25519KeyPair {
	/// Derives our CURVE key pair from our Ed25519 key.
	pub fn new(signing_key: &ed25519_dalek::SigningKey) -> Self {
		let secret_key = ed25519_secret_key_to_x25519_secret_key(&signing_key.to_bytes());
		X25519KeyPair { public_key: (&secret_key).into(), secret_key }
	}
}

/// Convert an Ed25519 secret key to an X25519 secret key.
fn ed25519_secret_key_to_x25519_secret_key(
	ed25519_sk: &ed25519_dalek::SecretKey,
) -> x25519_dalek::StaticSecret {
	use sha2::{Digest, Sha512};
	let mut h: Sha512 = Sha512::new();
	let mut hash: [u8; 64] = [0u8; 64];
	let mut digest: [u8; 32] = [0u8; 32];

	h.update(ed25519_sk);
	hash.copy_from_slice(h.finalize().as_slice());

	digest.copy_from_slice(&hash[..32]);
	x25519_dalek::StaticSecret::from(digest)
}

/// Convert an Ed25519 public key to an X25519 public key.
///
/// Not one-to-one: a key and its negation (P and −P) give the same X25519 key. The State Chain
/// only rejects duplicate Ed25519 keys, so one operator could register P and −P for two accounts.
/// The ZMQ transport assumes no two admitted peers share an X25519 key; if two did, only those
/// two accounts would lose connectivity.
fn ed25519_public_key_to_x25519_public_key(
	ed25519_pk: &ed25519_dalek::VerifyingKey,
) -> x25519_dalek::PublicKey {
	x25519_dalek::PublicKey::from(ed25519_pk.to_montgomery().to_bytes())
}

/// ZMQ's internal peer representation. In addition to the shared [`PeerInfo`] fields it
/// carries the x25519 (CURVE) public key derived from the peer's Ed25519 key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZmqPeerInfo {
	pub account_id: AccountId,
	pub pubkey: XPublicKey,
	pub ip: Ipv6Addr,
	pub port: Port,
}

impl ZmqPeerInfo {
	pub fn zmq_endpoint(&self) -> String {
		format!("tcp://[{}]:{}", self.ip, self.port)
	}
}

impl From<PeerInfo> for ZmqPeerInfo {
	/// Derives the x25519 CURVE key from the peer's Ed25519 key.
	fn from(peer: PeerInfo) -> Self {
		ZmqPeerInfo {
			account_id: peer.account_id,
			pubkey: ed25519_public_key_to_x25519_public_key(&peer.ed_pubkey),
			ip: peer.ip,
			port: peer.port,
		}
	}
}

impl std::fmt::Display for ZmqPeerInfo {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		write!(
			f,
			"ZmqPeerInfo {{ account_id: {}, pubkey: {}, ip: {}, port: {} }}",
			self.account_id,
			pk_to_string(&self.pubkey),
			self.ip,
			self.port,
		)
	}
}

struct ReconnectContext {
	reconnect_delays: BTreeMap<AccountId, std::time::Duration>,
	reconnect_sender: UnboundedSender<AccountId>,
}

impl ReconnectContext {
	fn new(reconnect_sender: UnboundedSender<AccountId>) -> Self {
		// The gauge is shared with the other transports, which may have run before this one.
		P2P_RECONNECT_PEERS.set(0);
		ReconnectContext { reconnect_delays: BTreeMap::new(), reconnect_sender }
	}

	fn get_delay_for(&mut self, account_id: &AccountId) -> std::time::Duration {
		use std::collections::btree_map::Entry;

		match self.reconnect_delays.entry(account_id.clone()) {
			Entry::Occupied(mut entry) => {
				let new_delay = std::cmp::min(*entry.get() * 2, RECONNECT_INTERVAL_MAX);
				*entry.get_mut() = new_delay;
				new_delay
			},
			Entry::Vacant(entry) => {
				let delay = RECONNECT_INTERVAL;
				entry.insert(delay);
				delay
			},
		}
	}

	fn schedule_reconnect(&mut self, account_id: AccountId) {
		let delay = self.get_delay_for(&account_id);

		tracing::debug!("Will reconnect to {} in {:?}", account_id, delay);
		P2P_RECONNECT_PEERS.set(self.reconnect_delays.len());
		tokio::spawn({
			let sender = self.reconnect_sender.clone();
			async move {
				tokio::time::sleep(delay).await;
				// Fails only once the transport has stopped.
				let _ = sender.send(account_id);
			}
		});
	}

	// NOTE: we might already have a reconnection scheduled for
	// this (e.g. if we reset/cancel reconnection due to receiving
	// new peer info), but instead of trying to cancel it now, we
	// rely on the fact that we ignore any reconnection attempts
	// for peers not in `ReconnectionScheduled` state.
	fn reset(&mut self, account_id: &AccountId) {
		if self.reconnect_delays.remove(account_id).is_some() {
			tracing::debug!("Reconnection delay for {} is reset", account_id);
		}
		P2P_RECONNECT_PEERS.set(self.reconnect_delays.len());
	}
}

enum ConnectionState {
	// There is a ZMQ socket for this peer (which might or might
	// not be connected, but reconnection is handled by ZMQ).
	Connected(ConnectedOutgoingSocket),
	// There is no ZMQ socket for this peer (because we don't
	// want ZMQ's default behavior yet), but we have arranged
	// for a ZMQ socket to be created again in the future.
	ReconnectionScheduled,
	// There hasn't been recent (or any) interaction with the node,
	// so we don't maintain an active connection with it. We will
	// connect to it lazily if needed.
	Stale,
}

struct ConnectionStateInfo {
	state: ConnectionState,
	// Last time we received an instruction to send a message
	// to this node
	last_activity: Cell<tokio::time::Instant>,
	info: ZmqPeerInfo,
}

struct ActiveConnectionWrapper {
	metric: &'static P2P_ACTIVE_CONNECTIONS,
	map: BTreeMap<AccountId, ConnectionStateInfo>,
}

impl ActiveConnectionWrapper {
	fn new() -> ActiveConnectionWrapper {
		// The gauge is shared with the other transports, which may have run before this one.
		P2P_ACTIVE_CONNECTIONS.set(0);
		ActiveConnectionWrapper { metric: &P2P_ACTIVE_CONNECTIONS, map: Default::default() }
	}
	fn get(&self, account_id: &AccountId) -> Option<&ConnectionStateInfo> {
		self.map.get(account_id)
	}
	fn get_mut(&mut self, account_id: &AccountId) -> Option<&mut ConnectionStateInfo> {
		self.map.get_mut(account_id)
	}
	fn insert(
		&mut self,
		key: AccountId,
		value: ConnectionStateInfo,
	) -> Option<ConnectionStateInfo> {
		let result = self.map.insert(key, value);
		self.metric.set(self.map.len());
		result
	}
	fn remove(&mut self, key: &AccountId) -> Option<ConnectionStateInfo> {
		let result = self.map.remove(key);
		self.metric.set(self.map.len());
		result
	}
}

/// The state a nodes needs for p2p
struct P2PContext {
	/// Our own key, used for initiating and accepting secure connections
	key: X25519KeyPair,
	/// A handle to the authenticator thread that can be used to make changes to the
	/// list of allowed peers
	authenticator: Arc<Authenticator>,
	/// Contains an entry for every admitted peer, which is either
	/// connected, scheduled for reconnection, or stale (dialled on the next message).
	active_connections: ActiveConnectionWrapper,
	/// NOTE: this is used for incoming messages when we want to map them to account_id
	/// NOTE: we don't use BTreeMap here because XPublicKey doesn't implement Ord.
	x25519_to_account_id: HashMap<XPublicKey, AccountId>,
	/// Channel through which we send incoming messages to the multisig
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	reconnect_context: ReconnectContext,
	/// This is how we communicate with the "monitor" thread
	monitor_handle: monitor::MonitorHandle,
	/// NOTE: zmq context is intentionally declared at the bottom of the struct
	/// to ensure its destructor is called after that of any zmq sockets
	zmq_context: zmq::Context,

	/// This is used to stop the native threads.
	stop_thread: Arc<AtomicBool>,
	/// The native threads, joined when the transport stops.
	threads: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for P2PContext {
	fn drop(&mut self) {
		// We want to stop the native threads that were spawned, as these won't be unwound by the
		// task scope. We need the port to be released when this dylib exits so it can be used by
		// the other dylib.
		self.stop_thread.store(true, Ordering::Relaxed);
	}
}

pub async fn start(
	p2p_key: P2PKey,
	port: Port,
	admitted_peers: Vec<PeerInfo>,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
	shutdown: oneshot::Receiver<()>,
) -> anyhow::Result<()> {
	let key = X25519KeyPair::new(&p2p_key.signing_key);
	debug!("Our derived x25519 pubkey: {}", pk_to_string(&key.public_key));

	let (mut context, monitor_event_receiver, reconnect_receiver) =
		P2PContext::spawn(key, incoming_message_sender);

	debug!("Admitting {} peers", admitted_peers.len());
	for peer_info in admitted_peers {
		context.on_peer_admission(PeerAdmission::Admit(peer_info));
	}

	let incoming_message_receiver_ed25519 = context.start_listening_thread(port).await?;

	context
		.control_loop(
			outgoing_message_receiver,
			incoming_message_receiver_ed25519,
			peer_admission_receiver,
			monitor_event_receiver,
			reconnect_receiver,
			shutdown,
		)
		.instrument(info_span!("p2p"))
		.await;

	// Another transport may take over the port as soon as this returns, so every thread is
	// stopped and every socket closed first. Joining the threads blocks.
	tokio::task::spawn_blocking(move || context.stop_threads())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to stop the ZMQ transport: {e}"))?;
	Ok(())
}

fn disconnect_socket(_socket: ConnectedOutgoingSocket) {
	// Simply dropping the socket is enough
}

impl P2PContext {
	/// Returns the context together with the receivers for monitor events and
	/// reconnection requests, which are fed by the threads spawned here.
	fn spawn(
		key: X25519KeyPair,
		incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	) -> (Self, UnboundedReceiver<MonitorEvent>, UnboundedReceiver<AccountId>) {
		let zmq_context = zmq::Context::new();

		zmq_context.set_max_sockets(65536).expect("should update socket limit");

		let stop_thread = Arc::new(AtomicBool::new(false));

		let (authenticator, auth_thread) =
			auth::start_authentication_thread(zmq_context.clone(), stop_thread.clone());

		let (reconnect_sender, reconnect_receiver) = tokio::sync::mpsc::unbounded_channel();

		let (monitor_handle, monitor_event_receiver, monitor_thread) =
			monitor::start_monitoring_thread(zmq_context.clone(), stop_thread.clone());

		let context = P2PContext {
			zmq_context,
			key,
			monitor_handle,
			authenticator,
			active_connections: ActiveConnectionWrapper::new(),
			x25519_to_account_id: Default::default(),
			reconnect_context: ReconnectContext::new(reconnect_sender),
			incoming_message_sender,
			stop_thread,
			threads: vec![auth_thread, monitor_thread],
		};

		(context, monitor_event_receiver, reconnect_receiver)
	}

	/// Stop the native threads and wait for them to end. The sockets they own close with them,
	/// and the rest with `self`.
	fn stop_threads(mut self) {
		self.stop_thread.store(true, Ordering::Relaxed);
		for thread in std::mem::take(&mut self.threads) {
			let _ = thread.join();
		}
	}

	async fn control_loop(
		&mut self,
		mut outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
		mut incoming_message_receiver: FairReceiver<XPublicKey, Vec<u8>>,
		mut peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
		mut monitor_event_receiver: UnboundedReceiver<MonitorEvent>,
		mut reconnect_receiver: UnboundedReceiver<AccountId>,
		mut shutdown: oneshot::Receiver<()>,
	) {
		let mut check_activity_interval = make_periodic_tick(ACTIVITY_CHECK_INTERVAL, false);

		loop {
			tokio::select! {
				_ = &mut shutdown => {
					info!("Shutting down ZMQ transport");
					break
				}
				Some(messages) = outgoing_message_receiver.recv() => {
					self.send_messages(messages);
				}
				Some(peer_admission) = peer_admission_receiver.recv() => {
					self.on_peer_admission(peer_admission);
				}
				Some((pubkey, payload)) = incoming_message_receiver.recv() => {
					// before we forward the messages to other modules we map
					// the x25519 pubkey to their account id here
					self.forward_incoming_message(pubkey, payload);
				}
				Some(event) = monitor_event_receiver.recv() => {
					self.handle_monitor_event(event);
				}
				Some(account_id) = reconnect_receiver.recv() => {
					self.reconnect_to_peer(&account_id);
				}
				_ = check_activity_interval.tick() => {
					self.check_activity();
				}
			}
		}
	}

	fn send_messages(&mut self, messages: OutgoingMessage) {
		match messages {
			OutgoingMessage::Broadcast { recipients, payload } => {
				trace!("Broadcasting a message to all {} peers", recipients.len());
				for acc_id in recipients {
					self.send_message(acc_id, payload.clone());
				}
			},
			OutgoingMessage::Private { messages } => {
				trace!("Sending private messages to all {} peers", messages.len());
				for (acc_id, payload) in messages {
					self.send_message(acc_id, payload);
				}
			},
		}
	}

	fn send_message(&mut self, account_id: AccountId, payload: Vec<u8>) {
		if let Some(peer) = self.active_connections.get(&account_id) {
			peer.last_activity.set(tokio::time::Instant::now());

			match &peer.state {
				ConnectionState::Connected(socket) => {
					socket.send(payload);
					P2P_MSG_SENT.inc();
				},
				ConnectionState::ReconnectionScheduled => {
					// TODO: buffer the messages and send them later?
					warn!(
						"Failed to send message. Peer is scheduled for reconnection: {account_id}"
					);
				},
				ConnectionState::Stale => {
					// Connect and try again (there is no infinite loop here
					// since the state will be `Connected` after this)

					// This is guaranteed by construction of `active_connections`:
					assert_eq!(peer.info.account_id, account_id);

					self.connect_to_peer(peer.info.clone(), peer.last_activity.get());
					self.send_message(account_id, payload);
				},
			}
		} else {
			warn!("Failed to send message. Peer not registered: {account_id}")
		}
	}

	fn on_peer_admission(&mut self, admission: PeerAdmission) {
		match admission {
			PeerAdmission::Admit(peer_info) => self.admit_peer(peer_info.into()),
			PeerAdmission::Evict(account_id) => self.evict_peer(account_id),
		}
	}

	fn forward_incoming_message(&mut self, pubkey: XPublicKey, payload: Vec<u8>) {
		if let Some(acc_id) = self.x25519_to_account_id.get(&pubkey) {
			trace!("Received a message from {acc_id}");
			// Drop rather than block the control loop. A peer over its in-flight
			// limit can only crowd out its own messages.
			self.incoming_message_sender.try_send_or_drop(acc_id.clone(), payload, || {
				P2P_BAD_MSG.inc(&["incoming_per_peer_limit"]);
				warn!("Dropping incoming p2p message from {acc_id}: over its in-flight limit");
			});
		} else {
			P2P_BAD_MSG.inc(&["unknown_x25519_key"]);
			warn!("Received a message for an unknown x25519 key: {}", pk_to_string(&pubkey));
		}
	}

	fn clean_up_for_peer_pubkey(&mut self, pubkey: &XPublicKey) {
		self.authenticator.remove_peer(pubkey);
		if self.x25519_to_account_id.remove(pubkey).is_none() {
			error!("Invariant violation: pubkey must be present");
			debug_assert!(false, "Invariant violation: pubkey must be present");
		}
	}

	/// Stops admitting a peer, because it deregistered or left the allowed set: (1) removes it from
	/// the authenticator, (2) disconnects our "client" socket with that node, (3) removes any
	/// references to it in local state (mappings)
	fn evict_peer(&mut self, account_id: AccountId) {
		// NOTE: There is no (trivial) way to disconnect peers that are
		// already connected to our listening ZMQ socket, we can only
		// prevent future connections from being established and rely
		// on peer from disconnecting from "client side".

		if let Some(peer) = self.active_connections.remove(&account_id) {
			match peer.state {
				ConnectionState::Connected(existing_socket) => {
					disconnect_socket(existing_socket);
				},
				ConnectionState::ReconnectionScheduled => {
					self.reconnect_context.reset(&account_id);
				},
				ConnectionState::Stale => {
					// Nothing to do
				},
			}

			self.clean_up_for_peer_pubkey(&peer.info.pubkey);
		} else {
			error!("Failed to evict unknown peer: {account_id}");
		}

		// There may or may not be a reconnection delay for
		// this node, but we reset it just in case:
		self.reconnect_context.reset(&account_id);
	}

	/// Reconnect to peer assuming that its peer info hasn't changed
	fn handle_monitor_event(&mut self, event: MonitorEvent) {
		match event {
			MonitorEvent::ConnectionFailure(account_id) => {
				self.reconnect_context.schedule_reconnect(account_id.clone());
				if let Some(peer) = self.active_connections.get_mut(&account_id) {
					peer.state = ConnectionState::ReconnectionScheduled;
				} else {
					error!("Unexpected attempt to reconnect to an unknown peer: {account_id}");
				}
			},
			MonitorEvent::ConnectionSuccess(account_id) => {
				self.reconnect_context.reset(&account_id);
			},
		};
	}

	fn reconnect_to_peer(&mut self, account_id: &AccountId) {
		// By the time the reconnect timer fires, the peer might have moved to another state.
		// The peer's entry in `active_connections` must only be replaced if the peer is still in
		// the `ReconnectionScheduled` state (PRO-3119).
		match self.active_connections.get(account_id).map(|peer| &peer.state) {
			Some(ConnectionState::ReconnectionScheduled) => {
				info!("Reconnecting to peer: {account_id}");
				if let Some(peer) = self.active_connections.remove(account_id) {
					self.connect_to_peer(peer.info, peer.last_activity.get());
				}
			},
			Some(ConnectionState::Connected(_)) => {
				// It is possible that while we were waiting to reconnect,
				// we received a peer info update and created a new "connection".
				// It is safe to drop the reconnection attempt even if this
				// ZMQ connection is not "healthy" since reconnecting
				// is now in ZMQ's hands, and it shouldn't be possible that we
				// have missed any new `ConnectionFailure` event since we wouldn't
				// be in `Connected` state now.
				debug!(
					"Reconnection attempt to {} cancelled: ZMQ socket already exists.",
					account_id
				);
			},
			Some(ConnectionState::Stale) => {
				debug!("Reconnection attempt to {} cancelled: connection is stale.", account_id);
			},
			None => {
				debug!("Will not reconnect to now deregistered peer: {}", account_id);
			},
		}
	}

	fn connect_to_peer(&mut self, peer: ZmqPeerInfo, previous_activity: tokio::time::Instant) {
		let account_id = peer.account_id.clone();

		let socket = OutgoingSocket::new(&self.zmq_context, &self.key, &peer.pubkey);

		self.monitor_handle.start_monitoring_for(&socket, &peer);

		let connected_socket = socket.connect(peer.clone());

		if let Some(connection) = self.active_connections.insert(
			account_id.clone(),
			ConnectionStateInfo {
				state: ConnectionState::Connected(connected_socket),
				info: peer,
				last_activity: Cell::new(previous_activity),
			},
		) {
			if !matches!(connection.state, ConnectionState::Stale) {
				// This should not happen for non-stale sockets because we always remove
				// existing connection/socket prior to connecting, but even if it does,
				// it should be OK to replace the connection (this doesn't break any
				// invariants and the new peer info is likely to be more up-to-date).
				error!("Unexpected existing connection while connecting to {account_id}");
			}
		}
	}

	/// Admits a peer that is registered and allowed, or updates the info of an admitted peer.
	fn admit_peer(&mut self, peer: ZmqPeerInfo) {
		let mut previous_activity = tokio::time::Instant::now();
		let mut was_connected = false;

		if let Some(existing_peer_state) = self.active_connections.remove(&peer.account_id) {
			debug!(
				peer_info = peer.to_string(),
				"Updating info for admitted peer with account id {}", &peer.account_id
			);

			previous_activity = existing_peer_state.last_activity.get();

			match existing_peer_state.state {
				ConnectionState::Connected(socket) => {
					disconnect_socket(socket);
					was_connected = true;
				},
				ConnectionState::ReconnectionScheduled => {
					self.reconnect_context.reset(&peer.account_id);
				},
				ConnectionState::Stale => {
					// nothing to do
				},
			}
			// Remove any state from previous peer info in case of update:
			self.clean_up_for_peer_pubkey(&existing_peer_state.info.pubkey);
		} else {
			debug!(
				peer_info = peer.to_string(),
				"Admitting peer with account id {}, adding to allowed peers and id mapping",
				&peer.account_id
			);
		}

		self.authenticator.add_peer(&peer);

		self.x25519_to_account_id.insert(peer.pubkey, peer.account_id.clone());

		// A peer we were connected to has already admitted us, so reconnect with its new info
		// straight away rather than risk a failed connect on the next message.
		if was_connected {
			self.connect_to_peer(peer, previous_activity);
			return
		}

		// Connect on the first message rather than now: a newly allowed peer may not have allowed
		// us yet, and a connection it rejects is retried with a backoff of up to
		// `RECONNECT_INTERVAL_MAX`, dropping messages in the meantime.
		self.active_connections.insert(
			peer.account_id.clone(),
			ConnectionStateInfo {
				state: ConnectionState::Stale,
				info: peer,
				last_activity: Cell::new(previous_activity),
			},
		);
	}

	/// Start listening for incoming p2p messages on a separate thread
	async fn start_listening_thread(
		&mut self,
		port: Port,
	) -> anyhow::Result<FairReceiver<XPublicKey, Vec<u8>>> {
		let socket = self.zmq_context.socket(zmq::SocketType::ROUTER).unwrap();

		socket.set_router_mandatory(true).unwrap();

		// Reap dead inbound connections. The ROUTER only ever receives, so without its own
		// heartbeat it has no timer watching for the absence of inbound traffic: a peer that
		// vanishes without a clean TCP close (a lost RST on a degraded path, a silent
		// restart) leaves a half-open pipe that lingers for the lifetime of the process.
		// With a heartbeat, ZMQ PINGs each inbound connection and tears down any that stops
		// responding within the timeout, removing its routing-id entry.
		socket
			.set_heartbeat_ivl(CONNECTION_HEARTBEAT_INTERVAL.as_millis() as i32)
			.unwrap();
		socket
			.set_heartbeat_timeout(INCOMING_CONNECTION_HEARTBEAT_TIMEOUT.as_millis() as i32)
			.unwrap();

		// When a peer reconnects it presents the same (stable, key-derived) routing id as
		// its previous connection, whose pipe here may not yet have been reaped. Handover
		// lets the new connection take over that id and terminates the stale pipe, rather
		// than the reconnection being refused. This is safe because our DEALERs present
		// unguessable keyed ids (see OutgoingSocket::new): handover can only ever be
		// triggered by the genuine owner of an id, not by a peer guessing another's.
		socket.set_router_handover(true).unwrap();
		socket.set_curve_server(true).unwrap();
		socket.set_curve_secretkey(&self.key.secret_key.to_bytes()).unwrap();
		socket.set_handshake_ivl(HANDSHAKE_TIMEOUT.as_millis() as i32).unwrap();

		// Disconnect any peer that sends a message larger than this. This mirrors the
		// cap applied to outgoing DEALER sockets and bounds a single inbound allocation.
		socket.set_maxmsgsize(MAX_MESSAGE_SIZE).unwrap();
		// Bound how many messages ZMQ buffers per peer before dropping further input.
		socket.set_rcvhwm(INCOMING_MESSAGES_BUFFER_SIZE).unwrap();

		// Closing returns before the connections are gone.
		socket.set_linger(socket::DO_NOT_LINGER).unwrap();

		// Listen on all interfaces
		let endpoint = format!("tcp://0.0.0.0:{port}");
		// In the case of an upgrade, it's possible the system still needs time to release the port.
		let mut attempts = 0;
		while let Err(e) = socket.bind(&endpoint) {
			attempts += 1;
			anyhow::ensure!(attempts <= 10, "Failed to bind to endpoint {endpoint}: {e}");
			error!("Failed to bind to endpoint: {endpoint}, error: {e}. Retrying in 2 seconds");
			tokio::time::sleep(Duration::from_secs(2)).await;
		}

		info!("Started listening for incoming p2p connections on: {endpoint}");

		let (incoming_message_sender, incoming_message_receiver) =
			fair_channel::<XPublicKey, Vec<u8>>(INCOMING_MESSAGE_PER_PEER_LIMIT);

		let stop_thread = self.stop_thread.clone();

		// This OS thread is for incoming messages
		// TODO: combine this with the authentication thread?
		let thread = spawn_named("p2p-incoming", move || loop {
			if stop_thread.load(Ordering::Relaxed) {
				break
			}

			let mut parts = match receive_multipart(&socket) {
				Ok(parts) => parts,
				Err(zmq::Error::EAGAIN) => {
					std::thread::sleep(Duration::from_millis(100));
					continue
				},
				Err(e) => panic!("Failed to receive multipart: {e}"),
			};

			P2P_MSG_RECEIVED.inc();
			// We require that all messages exchanged between
			// peers only consist of one part. ZMQ dealer
			// sockets automatically prepend a sender id
			// (which we ignore) to every message, giving
			// us a 2 part message.
			if parts.len() == 2 {
				let msg = &mut parts[1];

				// This value is ZMQ convention for the public
				// key of message's origin
				const PUBLIC_KEY_TAG: &str = "User-Id";
				let pubkey = msg.gets(PUBLIC_KEY_TAG).expect("pubkey is always present");

				let pubkey: [u8; 32] = hex::decode(pubkey).unwrap().try_into().unwrap();
				let pubkey = XPublicKey::from(pubkey);

				// Drop the message rather than block the listening thread. A peer
				// over its in-flight limit can only crowd out its own messages; a
				// `Closed` error just means we are shutting down.
				incoming_message_sender.try_send_or_drop(pubkey, msg.to_vec(), || {
					P2P_BAD_MSG.inc(&["incoming_per_peer_limit"]);
					warn!(
						"Dropping incoming p2p message: sender {} is over its in-flight limit",
						pk_to_string(&pubkey),
					);
				});
			} else {
				P2P_BAD_MSG.inc(&["bad_number_of_parts"]);
				warn!(
					"Ignoring a multipart message with unexpected number of parts ({})",
					parts.len()
				)
			}
		});
		self.threads.push(thread);

		Ok(incoming_message_receiver)
	}

	fn check_activity(&mut self) {
		for (account_id, state) in &mut self.active_connections.map {
			if !matches!(state.state, ConnectionState::Stale) &&
				state.last_activity.get().elapsed() > MAX_INACTIVITY_THRESHOLD
			{
				debug!("Peer connection is deemed stale due to inactivity: {}", account_id);
				self.reconnect_context.reset(account_id);
				// ZMQ socket is dropped here
				state.state = ConnectionState::Stale;
			}
		}
	}
}

/// Unlike recv_multipart available on zmq::Socket, this collects
/// original message structs rather than payload bytes only
fn receive_multipart(socket: &zmq::Socket) -> zmq::Result<Vec<zmq::Message>> {
	const ZMQ_DO_WAIT: i32 = 0;

	let mut parts = vec![];

	let recv_part = |flag, parts: &mut Vec<zmq::Message>| -> Result<(), zmq::Error> {
		let mut part = zmq::Message::new();
		socket.recv(&mut part, flag)?;
		parts.push(part);
		Ok(())
	};

	recv_part(zmq::DONTWAIT, &mut parts)?;
	while socket.get_rcvmore()? {
		recv_part(ZMQ_DO_WAIT, &mut parts)?;
	}

	Ok(parts)
}
