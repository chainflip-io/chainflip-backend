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

//! QUIC transport for P2P networking: QUIC with TLS 1.3, authenticated by the Ed25519 node keys
//! registered on the State Chain.
//!
//! # Identity
//!
//! A node key never signs a handshake. We present a certificate for a transport key that exists
//! only in this process, carrying the node key's signed statement that the transport key speaks
//! for it until a given time (see [`cert`]). The certificate is replaced with a new transport key
//! and statement well before that time. A peer is who the statement says it is, provided the
//! statement verifies and hasn't expired; connections stop being used once it has.
//!
//! The node key is still held by this process, to sign those statements. What this buys today
//! is that the node key signs nothing a peer has a say in; it also lets the node key move out of
//! this process later, at which point the expiry limits what a stolen transport key is worth.
//!
//! # Connections
//!
//! We only send on connections we dial, and only receive on connections peers dial to us. Each
//! admitted peer has a [`PeerTask`] that owns our connection to it: it dials when there is
//! something to send, backs off after a failed attempt, and closes the connection once the peer
//! has gone quiet. The control loop only routes messages to these tasks, and starts and stops
//! them as peers are admitted and evicted. The listener accepts the connections peers dial to us,
//! one per peer.
//!
//! # Exposure
//!
//! The listener is a UDP socket that anyone can send to. Until its handshake completes, the other
//! side of a connection is unauthenticated: we know its address, nothing more. Authentication is
//! mutual: each side presents its certificate and proves in the handshake that it holds the
//! transport key, and only certificates delegated to by the node keys of admitted peers are
//! accepted. A certificate is parsed, and its node key looked up, before any signature is
//! verified. Until then, the listener bounds what a source can cost us:
//! - It must first show that it receives at its address (a QUIC retry), so a spoofed address can't
//!   make us hold state or send to a third party.
//! - Handshakes are limited in number, per source (an IPv4 address or an IPv6 /64) and in duration.
//!   A source whose failed handshakes hold slots for too long is blocked for a while, for longer
//!   each time.
//! - The listener holds a bounded number of inbound connections.
//!
//! An authenticated peer can have a bounded number of messages in flight on its connection, each of
//! bounded size and with a deadline to arrive in full, and its messages count against its share of
//! the incoming channel as soon as they are read. Each message is checked against the peer's
//! current key and its delegation's expiry, so a key revoked or a delegation expired while its
//! connection is open delivers nothing more.
//!
//! Sources are not checked against the addresses peers registered, since a peer may connect from
//! another address than the one it can be reached at, behind NAT for example.

mod auth;
mod cert;
mod connection;
mod outbound;
#[cfg(test)]
mod tests;

use std::{
	collections::{BTreeMap, HashMap},
	net::{IpAddr, Ipv6Addr},
	sync::{Arc, Mutex},
};

use anyhow::Context;
use cert::{unix_now, DelegationPolicy, PeerIdentity, DELEGATION_POLICY};
use cf_utilities::{
	metrics::{
		P2P_ACTIVE_CONNECTIONS, P2P_BAD_MSG, P2P_DECLINED_CONNECTIONS, P2P_MSG_RECEIVED,
		P2P_RECONNECT_PEERS,
	},
	Port,
};
use connection::{
	configure_client, configure_server, create_endpoint, receive_message, send_acceptance,
	LocalIdentity, MAX_CONNECTIONS,
};
use outbound::{PeerCommand, PeerLimits, PeerTask, PEER_LIMITS};
use quinn::Endpoint;
use tokio::{
	sync::{
		mpsc::{UnboundedReceiver, UnboundedSender},
		oneshot,
	},
	task::JoinSet,
};
use tracing::{debug, error, info, info_span, trace, warn, Instrument};

pub use auth::AllowlistVerifier;
pub use cert::CertificateIdentity;

use crate::{
	fair_channel::FairSender,
	message::{AccountId, OutgoingMessage},
	P2PKey,
};

/// Bounds on what the listener takes on from peers that are not yet authenticated.
#[derive(Clone, Copy)]
struct ListenerLimits {
	/// How many inbound connections, counting handshakes in progress, the listener holds before
	/// refusing new ones.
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
	// Two stalled handshakes, or hundreds of quick honest failures (e.g. a peer whose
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

/// The least a failed handshake is charged, however quickly it failed, so that the number of
/// failures from one source is bounded too.
const MIN_FAILED_HANDSHAKE_CHARGE: std::time::Duration = std::time::Duration::from_millis(20);

/// How many sources [`SourcePenalties`] tracks at most.
const MAX_PENALISED_SOURCES: usize = 4096;

// Peer-identity types are shared across transports.
pub use crate::{admission::PeerAdmission, peer::PeerInfo};

/// How long shutting down waits for closed connections to finish draining.
const SHUTDOWN_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The transport's state, owned by the control loop.
struct QuicContext {
	endpoint: Endpoint,
	local_identity: LocalIdentity,
	allowlist: Arc<AllowlistVerifier>,
	/// The admitted peers, each with the task that sends to it.
	peers: BTreeMap<AccountId, PeerHandle>,
	/// The peers' tasks. Dropping this stops them.
	peer_tasks: JoinSet<()>,
	peer_limits: PeerLimits,
	inbound_connections: InboundConnections,
}

struct PeerHandle {
	commands: UnboundedSender<PeerCommand>,
}

impl PeerHandle {
	/// Stop the peer's task, counting what it still holds as dropped for `reason`.
	fn stop(self, reason: &'static str) {
		let _ = self.commands.send(PeerCommand::Stop(reason));
	}
}

/// The inbound connection each peer currently holds. A peer keeps at most one: a newer
/// connection replaces the older.
#[derive(Clone, Default)]
struct InboundConnections(Arc<Mutex<HashMap<AccountId, quinn::Connection>>>);

impl InboundConnections {
	/// Register a peer's new connection, closing any it held before, provided `still_admitted`.
	/// Checked under the lock that closing a peer's connections takes, and the control loop
	/// changes a peer's key before closing its connections, so a connection accepted with a key
	/// that is meanwhile revoked is either refused here or closed by the control loop.
	fn insert_if(
		&self,
		account_id: AccountId,
		connection: quinn::Connection,
		still_admitted: impl FnOnce() -> bool,
	) -> bool {
		let mut connections = self.0.lock().unwrap();
		if !still_admitted() {
			return false;
		}
		if let Some(previous) = connections.insert(account_id, connection) {
			previous.close(0u32.into(), b"replaced by a newer connection");
		}
		true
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

	/// Whether nothing would be lost by no longer tracking the source: its charge has drained, and
	/// it was never blocked or not for a while.
	fn is_forgotten(&self, now: tokio::time::Instant) -> bool {
		self.charge_at(now).is_zero() &&
			(self.last_block.is_zero() ||
				now.saturating_duration_since(self.blocked_until) >= FORGET_PENALTIES_AFTER)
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
		// A failure that ends while the source is blocked started before it was: it is already
		// accounted for.
		if penalties.get(&source).is_some_and(|penalty| now < penalty.blocked_until) {
			return;
		}
		if penalties.len() >= MAX_PENALISED_SOURCES && !penalties.contains_key(&source) {
			penalties.retain(|_, penalty| !penalty.is_forgotten(now));
			if penalties.len() >= MAX_PENALISED_SOURCES {
				// Make room by forgetting the unblocked source with the least charge.
				let Some(least) = penalties
					.iter()
					.filter(|(_, penalty)| now >= penalty.blocked_until)
					.min_by_key(|(_, penalty)| penalty.charge_at(now))
					.map(|(source, _)| *source)
				else {
					// Every tracked source is blocked. The new one still faces the per-source
					// limit.
					return;
				};
				penalties.remove(&least);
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
		penalty.charge = penalty.charge_at(now) + held.max(MIN_FAILED_HANDSHAKE_CHARGE);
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

impl QuicContext {
	fn send_messages(&mut self, messages: OutgoingMessage) {
		match messages {
			OutgoingMessage::Broadcast { recipients, payload } => {
				trace!("Broadcasting a message to {} peers", recipients.len());
				for account_id in recipients {
					self.send_message_to(account_id, payload.clone());
				}
			},
			OutgoingMessage::Private { messages } => {
				trace!("Sending private messages to {} peers", messages.len());
				for (account_id, payload) in messages {
					self.send_message_to(account_id, payload);
				}
			},
		}
	}

	fn send_message_to(&mut self, account_id: AccountId, payload: Vec<u8>) {
		match self.peers.get(&account_id) {
			Some(peer) => {
				let _ = peer.commands.send(PeerCommand::Send(payload));
			},
			None => warn!("Cannot send to {account_id}: peer not admitted"),
		}
	}

	fn on_peer_admission(&mut self, change: PeerAdmission) {
		match change {
			PeerAdmission::Admit(peer_info) => {
				let account_id = peer_info.account_id.clone();
				self.allowlist.set_key(account_id.clone(), peer_info.ed_pubkey.to_bytes());
				if let Some(previous) = self.peers.remove(&account_id) {
					debug!("Updating info for admitted peer {account_id}");
					previous.stop("peer_updated");
					// It has to authenticate again, with its current key.
					self.inbound_connections.close(&account_id, b"peer info updated");
				}
				let (commands, command_receiver) = tokio::sync::mpsc::unbounded_channel();
				self.peer_tasks.spawn(
					PeerTask::run(
						self.endpoint.clone(),
						self.local_identity.clone(),
						peer_info,
						command_receiver,
						self.peer_limits,
					)
					.instrument(info_span!("quic_peer", %account_id)),
				);
				self.peers.insert(account_id, PeerHandle { commands });
			},
			PeerAdmission::Evict(account_id) => {
				self.allowlist.remove_account(&account_id);
				self.inbound_connections.close(&account_id, b"peer evicted");
				if let Some(peer) = self.peers.remove(&account_id) {
					peer.stop("peer_evicted");
				}
			},
		}
		P2P_ACTIVE_CONNECTIONS.set(self.peers.len());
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
	admitted_peers: Vec<PeerInfo>,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
	shutdown: oneshot::Receiver<()>,
) -> anyhow::Result<()> {
	start_with_limits(
		p2p_key,
		port,
		admitted_peers,
		incoming_message_sender,
		outgoing_message_receiver,
		peer_admission_receiver,
		shutdown,
		PEER_LIMITS,
		DELEGATION_POLICY,
	)
	.await
}

/// A certificate for a new transport key, delegated to by `node_key` for `lifetime`, as the
/// configurations to accept and dial connections with, and when the delegation expires.
fn issue_identity(
	node_key: &ed25519_dalek::SigningKey,
	allowlist: &Arc<AllowlistVerifier>,
	lifetime: std::time::Duration,
) -> anyhow::Result<(quinn::ServerConfig, quinn::ClientConfig, u64)> {
	let identity = CertificateIdentity::issue(node_key, lifetime)
		.context("Failed to generate TLS certificate")?;
	Ok((
		configure_server(&identity, allowlist.clone())?,
		configure_client(&identity, allowlist.clone())?,
		identity.not_after,
	))
}

/// How often to check whether our certificate is due for renewal.
const RENEWAL_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a delegation expiring at `not_after` is due for renewal at `now`.
fn renewal_due(now: u64, renew_at: u64, not_after: u64, policy: &DelegationPolicy) -> bool {
	// After the clock steps back, the delegation runs for longer than we issue them, which peers
	// may refuse, and `renew_at` is as far off.
	now >= renew_at || not_after.saturating_sub(now) > policy.lifetime.as_secs()
}

/// Replace our certificate every `policy.renewal_interval`. Connections made from then on use
/// the new one; the peer tasks redial those made with the old one before it expires.
async fn renew_identity(
	endpoint: Endpoint,
	mut server_config: quinn::ServerConfig,
	node_key: ed25519_dalek::SigningKey,
	allowlist: Arc<AllowlistVerifier>,
	local_identity: LocalIdentity,
	mut not_after: u64,
	policy: DelegationPolicy,
) {
	let mut renew_at = unix_now().saturating_add(policy.renewal_interval.as_secs());
	loop {
		// Delegations expire by the wall clock, which a sleep doesn't follow across a suspended
		// host or a clock change, so the wall clock is checked often instead.
		tokio::time::sleep(policy.renewal_interval.min(RENEWAL_CHECK_INTERVAL)).await;
		if !renewal_due(unix_now(), renew_at, not_after, &policy) {
			continue;
		}
		match issue_identity(&node_key, &allowlist, policy.lifetime) {
			Ok((renewed, client_config, renewed_not_after)) => {
				// Only the certificate changes: a new server config would also bring a new retry
				// token key, failing the connection attempts given a token just before.
				server_config.crypto = renewed.crypto;
				endpoint.set_server_config(Some(server_config.clone()));
				local_identity.set(client_config, renewed_not_after);
				not_after = renewed_not_after;
				renew_at = unix_now().saturating_add(policy.renewal_interval.as_secs());
				debug!("Renewed our certificate");
			},
			// The current certificate stays in use, and we try again at the next check.
			Err(e) => error!("Failed to renew our certificate: {e:#}"),
		}
	}
}

async fn start_with_limits(
	p2p_key: P2PKey,
	port: Port,
	admitted_peers: Vec<PeerInfo>,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
	shutdown: oneshot::Receiver<()>,
	peer_limits: PeerLimits,
	delegation_policy: DelegationPolicy,
) -> anyhow::Result<()> {
	debug!("Our node key: {}", hex::encode(p2p_key.signing_key.verifying_key().to_bytes()));

	let allowlist = Arc::new(AllowlistVerifier::new());

	let (server_config, client_config, not_after) =
		issue_identity(&p2p_key.signing_key, &allowlist, delegation_policy.lifetime)?;
	let endpoint = create_endpoint(port, server_config.clone())?;
	let local_identity = LocalIdentity::new(client_config, not_after);

	// The gauges are shared with the other transport, which may have run before this one.
	P2P_RECONNECT_PEERS.set(0);
	P2P_ACTIVE_CONNECTIONS.set(0);

	let inbound_connections = InboundConnections::default();

	let mut context = QuicContext {
		endpoint: endpoint.clone(),
		local_identity: local_identity.clone(),
		allowlist: allowlist.clone(),
		peers: Default::default(),
		peer_tasks: JoinSet::new(),
		peer_limits,
		inbound_connections: inbound_connections.clone(),
	};

	debug!("Admitting {} peers", admitted_peers.len());
	for peer_info in admitted_peers {
		context.on_peer_admission(PeerAdmission::Admit(peer_info));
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
			allowlist.clone(),
			inbound_connections,
			LISTENER_LIMITS,
		)
			.instrument(info_span!("quic_listener")) => {},
		_ = renew_identity(
			endpoint.clone(),
			server_config,
			p2p_key.signing_key.clone(),
			allowlist,
			local_identity,
			not_after,
			delegation_policy,
		)
			.instrument(info_span!("quic")) => {},
		_ = control_loop(&mut context, outgoing_message_receiver, peer_admission_receiver)
			.instrument(info_span!("quic")) => {},
	}

	// Stop the peer tasks before returning, so none outlives the transport, then close the
	// endpoint so peers see the connections go away promptly. Closed connections drain for a few
	// round trips, holding the UDP socket, and another transport may take over the port as soon
	// as this returns, so wait for them.
	context.peer_tasks.shutdown().await;
	endpoint.close(0u32.into(), b"transport shutdown");
	if tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, endpoint.wait_idle())
		.await
		.is_err()
	{
		warn!("Connections still draining after {SHUTDOWN_DRAIN_TIMEOUT:?}; the port may be held");
	}
	drop(context);
	drop(endpoint);

	Ok(())
}

/// Main control loop for the QUIC transport.
async fn control_loop(
	context: &mut QuicContext,
	mut outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	mut peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
) {
	loop {
		tokio::select! {
			Some(messages) = outgoing_message_receiver.recv() => {
				context.send_messages(messages);
			}
			Some(change) = peer_admission_receiver.recv() => {
				context.on_peer_admission(change);
			}
			Some(result) = context.peer_tasks.join_next() => {
				// A task only ends early by panicking, which is a bug: let it take the
				// transport down.
				if let Err(error) = result {
					if error.is_panic() {
						std::panic::resume_unwind(error.into_panic());
					}
				}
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
	// Counted by us: the endpoint's own count includes connections still draining after they
	// have closed.
	let connection_permits = Arc::new(tokio::sync::Semaphore::new(limits.max_connections));

	while let Some(incoming) = endpoint.accept().await {
		// Make the sender prove it receives at its source address before doing any handshake
		// work, so a spoofed address can't make us hold state or send to a third party.
		if !incoming.remote_address_validated() {
			let _ = incoming.retry();
			continue;
		}
		let Ok(connection_permit) = connection_permits.clone().try_acquire_owned() else {
			P2P_DECLINED_CONNECTIONS.inc();
			incoming.refuse();
			continue;
		};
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
			// The handshake and the acceptance share one deadline.
			let deadline = started + limits.handshake_timeout;
			let handshake = tokio::time::timeout_at(deadline, incoming).await;
			let accepted = match handshake {
				Err(_) => {
					debug!("Incoming handshake timed out after {:?}", limits.handshake_timeout);
					None
				},
				Ok(Err(e)) => {
					debug!("Incoming connection failed: {e}");
					None
				},
				Ok(Ok(connection)) => {
					// Bound first: `peer_identity()` isn't `Send`, so it can't be held across the
					// await below.
					let identity = extract_peer_identity(&connection.peer_identity(), &allowlist);
					match identity {
						Ok(identity) =>
							match tokio::time::timeout_at(deadline, send_acceptance(&connection))
								.await
							{
								Ok(Ok(())) => Some((connection, identity)),
								outcome => {
									debug!("Failed to accept the connection: {outcome:?}");
									None
								},
							},
						Err(e) => {
							debug!("Failed to verify peer identity: {e}");
							None
						},
					}
				},
			};
			if accepted.is_none() {
				source_penalties.charge(source, started.elapsed(), tokio::time::Instant::now());
			}
			drop((handshake_permit, source_permit));

			let Some((connection, (identity, account_id))) = accepted else { return };

			if !inbound_connections.insert_if(account_id.clone(), connection.clone(), || {
				allowlist.is_key_of(&account_id, &identity.node_key)
			}) {
				debug!("Dropping connection from {account_id}: key no longer registered");
				connection.close(0u32.into(), b"peer no longer registered");
				return;
			}
			debug!("Accepted connection from {}", account_id);
			handle_incoming_connection(
				connection.clone(),
				identity,
				account_id.clone(),
				allowlist,
				sender,
			)
			.await;
			inbound_connections.remove(&account_id, &connection);
			drop(connection_permit);
		});
	}
}

/// Identify the peer from its TLS certificate, returning its node key, when its delegation
/// expires, and the account the key is registered to.
fn extract_peer_identity(
	peer_identity: &Option<Box<dyn std::any::Any>>,
	allowlist: &AllowlistVerifier,
) -> anyhow::Result<(PeerIdentity, AccountId)> {
	let certs = peer_identity
		.as_ref()
		.and_then(|id| id.downcast_ref::<Vec<rustls_pki_types::CertificateDer<'static>>>())
		.ok_or_else(|| anyhow::anyhow!("No peer certificates"))?;

	let cert = certs.first().ok_or_else(|| anyhow::anyhow!("Empty certificate chain"))?;

	// The handshake has proven the certificate the peer's.
	Ok(allowlist.identify(cert, unix_now(), true)?)
}

/// Handle incoming streams from a connected peer.
async fn handle_incoming_connection(
	connection: quinn::Connection,
	identity: PeerIdentity,
	account_id: AccountId,
	allowlist: Arc<AllowlistVerifier>,
	incoming_sender: FairSender<AccountId, Vec<u8>>,
) {
	// Otherwise a connection kept open by its keep-alives would outlive the delegation it was
	// authenticated with. Its messages are checked too, as this follows the monotonic clock
	// rather than the wall clock delegations expire by.
	let expiry = tokio::time::sleep(std::time::Duration::from_secs(
		identity.not_after.saturating_sub(unix_now()),
	));
	tokio::pin!(expiry);
	loop {
		let accepted = tokio::select! {
			accepted = connection.accept_uni() => accepted,
			() = &mut expiry => {
				debug!("Closing the connection from {account_id}: its delegation has expired");
				connection.close(0u32.into(), b"delegation expired");
				return;
			},
		};
		match accepted {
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
						Ok(_) if !allowlist.is_key_of(&account_id, &identity.node_key) => {
							debug!("Dropping message from {account_id}: key no longer registered");
							connection.close(0u32.into(), b"peer no longer registered");
						},
						// Otherwise a connection kept open would outlive the delegation it was
						// authenticated with.
						Ok(_) if unix_now() >= identity.not_after => {
							// A sender redials well before this, so it is as much a sign of a
							// wrong clock as an expired delegation in a handshake.
							allowlist.warn_of_refused_delegation(
								&account_id,
								"the delegation it connected with has expired",
							);
							connection.close(0u32.into(), b"delegation expired");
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
