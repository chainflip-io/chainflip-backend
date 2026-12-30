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

//! TCP transport for P2P networking: TLS 1.3 over TCP, authenticated by the Ed25519 node keys
//! registered on the State Chain, with the same delegated certificates as the QUIC transport
//! (see [`crate::tls::cert`]).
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
//! Each connection carries one sender's messages in order. A connection is closed by its dialler
//! once the listener has read everything on it (see [`connection::close_once_read`]), so retiring
//! one before its delegation expires loses nothing.
//!
//! # Exposure
//!
//! The listener is a TCP socket that anyone can connect to; the kernel's handshake establishes
//! that a source receives at its address. Until the TLS handshake completes, the other side is
//! unauthenticated: we know its address, nothing more. Authentication is mutual, with the same
//! certificates and verifier as QUIC. Until then, the listener bounds what a source can cost us:
//! - Handshakes are limited in number, per source (an IPv4 address or an IPv6 /64) and in duration.
//!   A source whose failed handshakes hold slots for too long is blocked for a while, for longer
//!   each time.
//! - The listener holds a bounded number of connections.
//!
//! An authenticated peer can have one message in flight on its connection, of bounded size and
//! with a deadline to arrive in full once it has started, and its messages count against its share
//! of the incoming channel as soon as they are read. Each message is checked against the peer's
//! current key and its delegation's expiry, so a key revoked or a delegation expired while its
//! connection is open delivers nothing more.
//!
//! Sources are not checked against the addresses peers registered, since a peer may connect from
//! another address than the one it can be reached at, behind NAT for example.

mod connection;
mod outbound;
#[cfg(test)]
mod tests;

use std::{
	collections::{BTreeMap, HashMap},
	sync::{Arc, Mutex},
};

use anyhow::Context;
use cf_utilities::{
	metrics::{
		P2P_ACTIVE_CONNECTIONS, P2P_BAD_MSG, P2P_DECLINED_CONNECTIONS, P2P_MSG_RECEIVED,
		P2P_RECONNECT_PEERS,
	},
	Port,
};
use connection::{
	bind_listener, configure_socket, read_message, LocalIdentity, TlsConfigs, ACCEPTED,
};
use outbound::{PeerCommand, PeerLimits, PeerTask, PEER_LIMITS};
use tokio::{
	io::AsyncWriteExt,
	net::{TcpListener, TcpStream},
	sync::{
		mpsc::{UnboundedReceiver, UnboundedSender},
		oneshot,
	},
	task::JoinSet,
};
use tokio_rustls::{server, TlsAcceptor};
use tracing::{debug, error, info, info_span, trace, warn, Instrument};

pub use crate::{admission::PeerAdmission, peer::PeerInfo};
use crate::{
	fair_channel::FairSender,
	handshake_limits::{
		handshake_source, HandshakeSources, ListenerLimits, SourcePenalties, LISTENER_LIMITS,
	},
	message::{AccountId, OutgoingMessage},
	tls::{
		auth::AllowlistVerifier,
		cert::{unix_now, CertificateIdentity, DelegationPolicy, PeerIdentity, DELEGATION_POLICY},
	},
	P2PKey,
};

/// The transport's state, owned by the control loop.
struct TcpContext {
	local_identity: LocalIdentity,
	allowlist: Arc<AllowlistVerifier>,
	/// The admitted peers, each with the task that sends to it.
	peers: BTreeMap<AccountId, UnboundedSender<PeerCommand>>,
	/// The peers' tasks. Dropping this stops them.
	peer_tasks: JoinSet<()>,
	peer_limits: PeerLimits,
	inbound_connections: InboundConnections,
}

/// The inbound connection each peer currently holds, as the means to close it. A peer keeps at
/// most one: a newer connection replaces the older.
#[derive(Clone, Default)]
struct InboundConnections(Arc<Mutex<HashMap<AccountId, (u64, oneshot::Sender<()>)>>>);

impl InboundConnections {
	/// Register a peer's new connection, closing any it held before, provided `still_admitted`.
	/// Returns the connection's id, and what resolves once the connection is to be closed.
	///
	/// Checked under the lock that closing a peer's connections takes, and the control loop
	/// changes a peer's key before closing its connections, so a connection accepted with a key
	/// that is meanwhile revoked is either refused here or closed by the control loop.
	fn insert_if(
		&self,
		account_id: AccountId,
		still_admitted: impl FnOnce() -> bool,
	) -> Option<(u64, oneshot::Receiver<()>)> {
		static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
		let mut connections = self.0.lock().unwrap();
		if !still_admitted() {
			return None;
		}
		let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let (close, closed) = oneshot::channel();
		// Dropping the previous connection's sender closes it.
		connections.insert(account_id, (id, close));
		Some((id, closed))
	}

	/// Close a peer's inbound connection, so it has to authenticate again with its current key.
	fn close(&self, account_id: &AccountId) {
		self.0.lock().unwrap().remove(account_id);
	}

	fn remove(&self, account_id: &AccountId, id: u64) {
		let mut connections = self.0.lock().unwrap();
		if connections.get(account_id).is_some_and(|(current, _)| *current == id) {
			connections.remove(account_id);
		}
	}
}

impl TcpContext {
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
				let _ = peer.send(PeerCommand::Send(payload));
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
					let _ = previous.send(PeerCommand::Stop("peer_updated"));
					// It has to authenticate again, with its current key.
					self.inbound_connections.close(&account_id);
				}
				let (commands, command_receiver) = tokio::sync::mpsc::unbounded_channel();
				self.peer_tasks.spawn(
					PeerTask::run(
						self.local_identity.clone(),
						peer_info,
						command_receiver,
						self.peer_limits,
					)
					.instrument(info_span!("tcp_peer", %account_id)),
				);
				self.peers.insert(account_id, commands);
			},
			PeerAdmission::Evict(account_id) => {
				self.allowlist.remove_account(&account_id);
				self.inbound_connections.close(&account_id);
				if let Some(peer) = self.peers.remove(&account_id) {
					let _ = peer.send(PeerCommand::Stop("peer_evicted"));
				}
			},
		}
		P2P_ACTIVE_CONNECTIONS.set(self.peers.len());
	}
}

/// Start the TCP P2P transport.
///
/// This function has the same interface as [`crate::zmq::start`]. It runs until `shutdown`
/// fires, then closes its connections and returns, releasing the TCP port so a replacement
/// transport can take over.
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
		LISTENER_LIMITS,
		DELEGATION_POLICY,
	)
	.await
}

/// A certificate for a new transport key, delegated to by `node_key` for `lifetime`, as the
/// configurations to accept and dial connections with.
fn issue_identity(
	node_key: &ed25519_dalek::SigningKey,
	allowlist: &Arc<AllowlistVerifier>,
	lifetime: std::time::Duration,
) -> anyhow::Result<TlsConfigs> {
	TlsConfigs::new(
		&CertificateIdentity::issue(node_key, lifetime)
			.context("Failed to generate TLS certificate")?,
		allowlist.clone(),
	)
}

/// How often to check whether our certificate is due for renewal.
const RENEWAL_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Replace our certificate every `policy.renewal_interval`. Connections made from then on use
/// the new one; the peer tasks redial those made with the old one before it expires.
async fn renew_identity(
	node_key: ed25519_dalek::SigningKey,
	allowlist: Arc<AllowlistVerifier>,
	local_identity: LocalIdentity,
	policy: DelegationPolicy,
) {
	let mut renew_at = unix_now().saturating_add(policy.renewal_interval.as_secs());
	loop {
		// Delegations expire by the wall clock, which a sleep doesn't follow across a suspended
		// host or a clock change, so the wall clock is checked often instead.
		tokio::time::sleep(policy.renewal_interval.min(RENEWAL_CHECK_INTERVAL)).await;
		if !policy.renewal_due(unix_now(), renew_at, local_identity.current().not_after) {
			continue;
		}
		match issue_identity(&node_key, &allowlist, policy.lifetime) {
			Ok(configs) => {
				local_identity.set(configs);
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
	listener_limits: ListenerLimits,
	delegation_policy: DelegationPolicy,
) -> anyhow::Result<()> {
	debug!("Our node key: {}", hex::encode(p2p_key.signing_key.verifying_key().to_bytes()));

	let allowlist = Arc::new(AllowlistVerifier::new());
	let local_identity = LocalIdentity::new(issue_identity(
		&p2p_key.signing_key,
		&allowlist,
		delegation_policy.lifetime,
	)?);
	let listener = bind_listener(port).await?;

	// The gauges are shared with the other transports, which may have run before this one.
	P2P_RECONNECT_PEERS.set(0);
	P2P_ACTIVE_CONNECTIONS.set(0);

	let inbound_connections = InboundConnections::default();
	let mut connections = JoinSet::new();

	let mut context = TcpContext {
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

	// The listener closes with this future. The inbound connections are held by the tasks in
	// `connections`, and the outgoing ones by the peer tasks, which are stopped below, so that
	// every socket is closed by the time this returns.
	tokio::select! {
		biased;
		_ = shutdown => {
			info!("Shutting down TCP transport");
		},
		_ = run_listener(
			listener,
			local_identity.clone(),
			incoming_message_sender,
			allowlist.clone(),
			inbound_connections,
			&mut connections,
			listener_limits,
		)
			.instrument(info_span!("tcp_listener")) => {},
		_ = renew_identity(
			p2p_key.signing_key.clone(),
			allowlist,
			local_identity,
			delegation_policy,
		)
			.instrument(info_span!("tcp")) => {},
		_ = control_loop(&mut context, outgoing_message_receiver, peer_admission_receiver)
			.instrument(info_span!("tcp")) => {},
	}

	connections.shutdown().await;
	context.peer_tasks.shutdown().await;

	Ok(())
}

/// Main control loop for the TCP transport.
async fn control_loop(
	context: &mut TcpContext,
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

/// How long closing an inbound connection may take.
const CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Accept the connections peers dial to us, and forward their messages.
async fn run_listener(
	listener: TcpListener,
	local_identity: LocalIdentity,
	incoming_sender: FairSender<AccountId, Vec<u8>>,
	allowlist: Arc<AllowlistVerifier>,
	inbound_connections: InboundConnections,
	connections: &mut JoinSet<()>,
	limits: ListenerLimits,
) {
	info!("TCP listener started");

	let connection_permits = Arc::new(tokio::sync::Semaphore::new(limits.max_connections));
	let handshake_permits = Arc::new(tokio::sync::Semaphore::new(limits.max_concurrent_handshakes));
	let handshake_sources = HandshakeSources::default();
	let source_penalties = SourcePenalties::new(limits);

	loop {
		let (stream, address) = tokio::select! {
			accepted = listener.accept() => match accepted {
				Ok(accepted) => accepted,
				Err(e) => {
					// Most likely out of file descriptors: give some time for connections to
					// close rather than spin.
					warn!("Failed to accept a connection: {e}");
					tokio::time::sleep(std::time::Duration::from_millis(100)).await;
					continue;
				},
			},
			Some(_) = connections.join_next() => continue,
		};
		let source = handshake_source(address.ip());
		if source_penalties.is_blocked(source, tokio::time::Instant::now()) {
			P2P_DECLINED_CONNECTIONS.inc();
			continue;
		}
		let Ok(connection_permit) = connection_permits.clone().try_acquire_owned() else {
			P2P_DECLINED_CONNECTIONS.inc();
			continue;
		};
		let Some(source_permit) =
			handshake_sources.try_acquire(source, limits.max_handshakes_per_source)
		else {
			P2P_DECLINED_CONNECTIONS.inc();
			continue;
		};
		let Ok(handshake_permit) = handshake_permits.clone().try_acquire_owned() else {
			P2P_DECLINED_CONNECTIONS.inc();
			continue;
		};
		if let Err(e) = configure_socket(&stream) {
			debug!("Failed to configure an inbound connection from {address}: {e}");
			continue;
		}

		let acceptor = TlsAcceptor::from(local_identity.current().server);
		let sender = incoming_sender.clone();
		let allowlist = allowlist.clone();
		let inbound_connections = inbound_connections.clone();
		let source_penalties = source_penalties.clone();

		connections.spawn(async move {
			let started = tokio::time::Instant::now();
			// The handshake and the acceptance share one deadline.
			let accepted =
				accept(acceptor, stream, &allowlist, started + limits.handshake_timeout).await;
			if accepted.is_none() {
				source_penalties.charge(source, started.elapsed(), tokio::time::Instant::now());
			}
			drop((handshake_permit, source_permit));

			let Some((stream, identity, account_id)) = accepted else { return };

			let Some((id, closed)) = inbound_connections.insert_if(account_id.clone(), || {
				allowlist.is_key_of(&account_id, &identity.node_key)
			}) else {
				debug!("Dropping connection from {account_id}: key no longer registered");
				return;
			};
			debug!("Accepted connection from {account_id}");
			handle_incoming_connection(
				stream,
				identity,
				account_id.clone(),
				allowlist,
				sender,
				closed,
			)
			.await;
			inbound_connections.remove(&account_id, id);
			drop(connection_permit);
		});
	}
}

/// Complete an inbound TLS handshake, identify the peer from its certificate, and tell it it is
/// accepted.
async fn accept(
	acceptor: TlsAcceptor,
	stream: TcpStream,
	allowlist: &AllowlistVerifier,
	deadline: tokio::time::Instant,
) -> Option<(server::TlsStream<TcpStream>, PeerIdentity, AccountId)> {
	let stream = match tokio::time::timeout_at(deadline, acceptor.accept(stream)).await {
		Err(_) => {
			debug!("Incoming handshake timed out");
			return None;
		},
		Ok(Err(e)) => {
			debug!("Incoming connection failed: {e}");
			return None;
		},
		Ok(Ok(stream)) => stream,
	};
	let identity = stream
		.get_ref()
		.1
		.peer_certificates()
		.and_then(|certs| certs.first())
		.ok_or_else(|| anyhow::anyhow!("No peer certificate"))
		// The handshake has proven the certificate the peer's.
		.and_then(|cert| Ok(allowlist.identify(cert, unix_now(), true)?));
	let (identity, account_id) =
		identity.inspect_err(|e| debug!("Failed to verify peer identity: {e}")).ok()?;
	let mut stream = stream;
	tokio::time::timeout_at(deadline, async {
		stream.write_all(&[ACCEPTED]).await?;
		stream.flush().await
	})
	.await
	.ok()?
	.inspect_err(|e| debug!("Failed to accept the connection from {account_id}: {e}"))
	.ok()?;
	Some((stream, identity, account_id))
}

/// Read a peer's messages until it closes the connection, or it is to be closed.
async fn handle_incoming_connection(
	mut stream: server::TlsStream<TcpStream>,
	identity: PeerIdentity,
	account_id: AccountId,
	allowlist: Arc<AllowlistVerifier>,
	incoming_sender: FairSender<AccountId, Vec<u8>>,
	mut closed: oneshot::Receiver<()>,
) {
	// Otherwise a connection kept open by keepalives would outlive the delegation it was
	// authenticated with. Its messages are checked too, as this follows the monotonic clock rather
	// than the wall clock delegations expire by.
	let expiry = tokio::time::sleep(std::time::Duration::from_secs(
		identity.not_after.saturating_sub(unix_now()),
	));
	tokio::pin!(expiry);
	loop {
		let message = tokio::select! {
			_ = &mut closed => {
				debug!("Closing the connection from {account_id}");
				return;
			},
			() = &mut expiry => {
				debug!("Closing the connection from {account_id}: its delegation has expired");
				return;
			},
			message = read_message(&mut stream) => message,
		};
		match message.inspect(|message| {
			if message.is_some() {
				P2P_MSG_RECEIVED.inc()
			}
		}) {
			// The key must still belong to this account: a rotation or deregistration since the
			// handshake revokes it.
			Ok(Some(_)) if !allowlist.is_key_of(&account_id, &identity.node_key) => {
				debug!("Dropping message from {account_id}: key no longer registered");
				return;
			},
			// Otherwise a connection kept open would outlive the delegation it was
			// authenticated with.
			Ok(Some(_)) if unix_now() >= identity.not_after => {
				// A sender redials well before this, so it is as much a sign of a wrong clock as
				// an expired delegation in a handshake.
				allowlist.warn_of_refused_delegation(
					&account_id,
					"the delegation it connected with has expired",
				);
				return;
			},
			Ok(Some(payload)) => {
				if incoming_sender.is_closed() {
					debug!("Incoming message channel closed");
					return;
				}
				incoming_sender.try_send_or_drop(account_id.clone(), payload, || {
					P2P_BAD_MSG.inc(&["incoming_per_peer_limit"]);
				});
			},
			// The peer has finished: close our side too, which tells it we have read everything.
			// Bounded, as a peer that stops reading would otherwise hold the connection open.
			Ok(None) => {
				debug!("Connection from {account_id} closed");
				let _ = tokio::time::timeout(CLOSE_TIMEOUT, stream.shutdown()).await;
				return;
			},
			Err(e) => {
				trace!("Error receiving message from {account_id}: {e}");
				return;
			},
		}
	}
}
