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

mod zmtp_ping;

use super::{
	monitor::MonitorEvent, ConnectionState, P2PContext, PeerAdmission, PeerInfo, X25519KeyPair,
	XPublicKey, ZmqPeerInfo, ACTIVITY_CHECK_INTERVAL, MAX_INACTIVITY_THRESHOLD,
};
use crate::{
	fair_channel::{
		fair_channel,
		testing::{expect_recv_with_timeout, recv_with_custom_timeout},
		FairReceiver,
	},
	message::AccountId,
	OutgoingMessage, P2PKey, INCOMING_MESSAGE_PER_PEER_LIMIT,
};
use cf_utilities::Port;
use sp_core::ed25519::Public;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tracing::{info_span, Instrument};

fn create_node_info(id: AccountId, node_key: &ed25519_dalek::SigningKey, port: Port) -> PeerInfo {
	use std::net::Ipv4Addr;
	let ip = "0.0.0.0".parse::<Ipv4Addr>().unwrap().to_ipv6_mapped();
	let pubkey = Public::from(node_key.verifying_key().to_bytes());
	PeerInfo::new(id, pubkey, ip, port).unwrap()
}

use std::time::Duration;

/// This has to be large enough to account for the possibility of
/// the initial handshake failing and the node having to reconnect
/// after `RECONNECT_INTERVAL`
const MAX_CONNECTION_DELAY: Duration = Duration::from_millis(1000);

struct Node {
	account_id: AccountId,
	msg_sender: UnboundedSender<OutgoingMessage>,
	peer_admission_sender: UnboundedSender<PeerAdmission>,
	msg_receiver: FairReceiver<AccountId, Vec<u8>>,
	// Keeps the transport running for the lifetime of the node; dropping it shuts the
	// transport down.
	_shutdown_sender: tokio::sync::oneshot::Sender<()>,
}

fn spawn_node(
	key: &ed25519_dalek::SigningKey,
	idx: usize,
	our_peer_info: PeerInfo,
	peer_infos: &[PeerInfo],
) -> Node {
	let account_id = AccountId::new([idx as u8 + 1; 32]);

	let (incoming_message_sender, incoming_message_receiver) =
		fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();

	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();

	tokio::spawn({
		super::start(
			P2PKey::new(key.as_bytes()),
			our_peer_info.port,
			peer_infos
				.iter()
				.filter(|peer_info| peer_info.account_id != our_peer_info.account_id)
				.cloned()
				.collect(),
			incoming_message_sender,
			outgoing_message_receiver,
			peer_admission_receiver,
			shutdown_receiver,
		)
		.instrument(info_span!("node", idx = idx))
	});

	Node {
		account_id,
		msg_sender: outgoing_message_sender,
		peer_admission_sender,
		msg_receiver: incoming_message_receiver,
		_shutdown_sender: shutdown_sender,
	}
}

// Create an x25519 keypair along with the corresponding ed25519 public key
fn create_keypair() -> ed25519_dalek::SigningKey {
	ed25519_dalek::SigningKey::generate(&mut rand::thread_rng())
}

/// A port nothing is listening on, for a node to bind. Another process could take it before the
/// node does, which is unlikely enough for a test.
fn free_port() -> Port {
	std::net::TcpListener::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port()
}

/// Ensure that a node can (eventually) receive messages from a peer
/// even if the latter initially fails the authentication check
// TODO: consider breaking this into more granular tests
#[tokio::test]
async fn connect_two_nodes() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	// Node 1 knows about node 2 from the startup
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);

	// Node 2 only knows about itself from the startup
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), std::slice::from_ref(&pi2));

	// ----------------------------------------------------------------
	// Node 1 connects to node 2 when it first has a message for it. Node
	// 2 rejects the connection due to node 1 not being on its allow list.
	// ZMQ won't automatically reconnect node 1 in this case, but we have
	// custom logic to handle this case as this test demonstrates.
	// ----------------------------------------------------------------
	tokio::time::sleep(std::time::Duration::from_millis(500)).await;
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"rejected".to_vec())],
		})
		.unwrap();

	let peer_sender = node2.peer_admission_sender.clone();

	// After some delay, node 2 receives info about node 1 and will
	// then allow connection from that node.
	// TODO: make this test more robust by not relying on `sleep`
	tokio::time::sleep(std::time::Duration::from_secs(1)).await;
	peer_sender.send(PeerAdmission::Admit(pi1.clone())).unwrap();

	// Normally ZMQ allows sending messages before the connection
	// is established, but this isn't the case if we handle reconnection
	// manually (only in cases of authentication failures, which should
	// be rare). We add a small delay before sending a message to ensure
	// the connection is established first.
	// TODO: consider adding our own buffers to store messages before we
	// received authentication success.
	tokio::time::sleep(std::time::Duration::from_secs(2)).await;
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"test".to_vec())],
		})
		.unwrap();

	let _ = expect_recv_with_timeout(&mut node2.msg_receiver).await;
}

async fn send_and_receive_message(from: &Node, to: &mut Node) -> Option<(AccountId, Vec<u8>)> {
	from.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(to.account_id.clone(), b"test".to_vec())],
		})
		.unwrap();

	recv_with_custom_timeout(&mut to.msg_receiver, MAX_CONNECTION_DELAY).await
}

#[tokio::test]
async fn can_connect_after_pubkey_change() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Since we no longer buffer messages until nodes connect, we
	// need to explicitly wait for them to connect (this might take a
	// while since one of them is likely to fail on the first try)
	tokio::time::sleep(std::time::Duration::from_millis(500)).await;

	// Check that node 2 can communicate with node 1:
	send_and_receive_message(&node2, &mut node1).await.unwrap();
	send_and_receive_message(&node1, &mut node2).await.unwrap();

	// Node 2 disconnects:
	drop(node2);

	// Node 2 connects with a different key:
	let node_key2b = create_keypair();
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2b, free_port());
	let mut node2b = spawn_node(&node_key2b, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Node 1 learn about Node 2's new key:
	node1.peer_admission_sender.send(PeerAdmission::Admit(pi2.clone())).unwrap();

	// Wait for Node 1 to connect (this shouldn't take long since
	// Node 2 is already up and we should succeed on first try)
	tokio::time::sleep(std::time::Duration::from_millis(100)).await;

	// Node 2 should be able to send messages again:
	send_and_receive_message(&node2b, &mut node1).await.unwrap();
	send_and_receive_message(&node1, &mut node2b).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn stale_connections() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Sleep long enough for nodes to deem connections "stale" (due to inactivity)
	tokio::time::sleep(
		ACTIVITY_CHECK_INTERVAL + MAX_INACTIVITY_THRESHOLD + std::time::Duration::from_secs(1),
	)
	.await;

	// Resuming is necessary for timeouts to work correctly
	tokio::time::resume();

	// Ensure that we can re-activate stale connections when needed
	send_and_receive_message(&node1, &mut node2).await.unwrap();
	send_and_receive_message(&node2, &mut node1).await.unwrap();
}

/// A deregistered peer is cut off straight away: libzmq keeps its inbound pipe open, but its
/// messages are dropped.
#[tokio::test]
async fn deregistered_peer_is_cut_off() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	tokio::time::sleep(Duration::from_millis(500)).await;
	send_and_receive_message(&node2, &mut node1).await.unwrap();
	send_and_receive_message(&node1, &mut node2).await.unwrap();

	node1
		.peer_admission_sender
		.send(PeerAdmission::Evict(pi2.account_id.clone()))
		.unwrap();
	tokio::time::sleep(Duration::from_millis(100)).await;

	assert!(send_and_receive_message(&node2, &mut node1).await.is_none());
	assert!(send_and_receive_message(&node1, &mut node2).await.is_none());
}

/// Build a context without running the control loop, so that the control-loop
/// event handlers can be driven deterministically. The receivers are returned
/// only so that the caller can keep them alive for the duration of the test.
fn create_context() -> (P2PContext, UnboundedReceiver<MonitorEvent>, UnboundedReceiver<AccountId>) {
	let (incoming_message_sender, _incoming_message_receiver) =
		fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

	P2PContext::spawn(X25519KeyPair::new(&create_keypair()), incoming_message_sender)
}

fn connection_state<'a>(
	context: &'a P2PContext,
	account_id: &AccountId,
) -> Option<&'a ConnectionState> {
	context.active_connections.get(account_id).map(|peer| &peer.state)
}

/// Admitted peers are only dialled once we have a message for them, and updating a peer's info
/// drops the existing connection until the next message.
#[tokio::test]
async fn peers_are_dialled_on_first_message() {
	let (mut context, _monitor_events, _reconnects) = create_context();
	let peer =
		ZmqPeerInfo::from(create_node_info(AccountId::new([2; 32]), &create_keypair(), 8100));
	let peer_id = peer.account_id.clone();

	context.admit_peer(peer.clone());
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Stale)));

	context.send_message(peer_id.clone(), b"test".to_vec());
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Connected(_))));

	// A connected peer whose info is updated has already admitted us, so it is redialled
	// straight away:
	context.admit_peer(peer);
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Connected(_))));
}

/// A reconnect timer that fires after the peer's info has been updated (and thus
/// possibly connected again) must not remove the peer from `active_connections`.
#[tokio::test]
async fn reconnect_timer_keeps_reconnected_peer() {
	let (mut context, _monitor_events, _reconnects) = create_context();
	let peer =
		ZmqPeerInfo::from(create_node_info(AccountId::new([2; 32]), &create_keypair(), 8096));
	let peer_id = peer.account_id.clone();

	context.admit_peer(peer.clone());
	context.handle_monitor_event(MonitorEvent::ConnectionFailure(peer_id.clone()));
	assert!(matches!(
		connection_state(&context, &peer_id),
		Some(ConnectionState::ReconnectionScheduled)
	));

	// Peer info update arrives while the reconnect timer is pending, and a message for the peer
	// connects to it again:
	context.admit_peer(peer);
	context.send_message(peer_id.clone(), b"test".to_vec());
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Connected(_))));

	// The (now redundant) timer fires:
	context.reconnect_to_peer(&peer_id);
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Connected(_))));
}

/// A reconnect timer that fires after the peer has been deemed stale must not
/// remove the peer from `active_connections`.
#[tokio::test(start_paused = true)]
async fn reconnect_timer_keeps_stale_peer() {
	let (mut context, _monitor_events, _reconnects) = create_context();
	let peer =
		ZmqPeerInfo::from(create_node_info(AccountId::new([2; 32]), &create_keypair(), 8097));
	let peer_id = peer.account_id.clone();

	context.admit_peer(peer);
	context.handle_monitor_event(MonitorEvent::ConnectionFailure(peer_id.clone()));

	// Connection becomes stale while the reconnect timer is pending:
	tokio::time::advance(MAX_INACTIVITY_THRESHOLD + Duration::from_secs(1)).await;
	context.check_activity();
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Stale)));

	// The (now redundant) timer fires:
	context.reconnect_to_peer(&peer_id);
	assert!(matches!(connection_state(&context, &peer_id), Some(ConnectionState::Stale)));
}

/// The transport can be stopped and started again on the same port repeatedly, as the
/// supervisor does when it switches transports, and keeps working each time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restarts_on_the_same_port() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);

	for _ in 0..3 {
		let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
		tokio::time::sleep(Duration::from_millis(500)).await;

		assert!(send_and_receive_message(&node2, &mut node1).await.is_some());
		assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

		drop(node2);
		tokio::time::sleep(Duration::from_millis(500)).await;
	}
}

/// Another transport takes over the port as soon as this one has stopped, so stopping must not
/// return while the port is still held.
#[tokio::test]
async fn shutdown_releases_the_port_before_returning() {
	let (node_key1, node_key2) = (create_keypair(), create_keypair());
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, free_port());
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, free_port());

	let (incoming_message_sender, _incoming) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();
	let (_peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let transport = tokio::spawn(super::start(
		P2PKey::new(node_key1.as_bytes()),
		pi1.port,
		vec![pi2.clone()],
		incoming_message_sender,
		outgoing_message_receiver,
		peer_admission_receiver,
		shutdown_receiver,
	));
	tokio::time::sleep(Duration::from_millis(500)).await;
	// Leaves an outgoing socket, and a reconnection scheduled to an unreachable peer.
	outgoing_message_sender
		.send(OutgoingMessage::Private { messages: vec![(pi2.account_id.clone(), vec![1])] })
		.unwrap();
	tokio::time::sleep(Duration::from_millis(200)).await;

	shutdown_sender.send(()).unwrap();
	transport.await.unwrap().unwrap();
	std::net::TcpListener::bind(("0.0.0.0", pi1.port)).expect("the port is free");
}

/// Whatever the order of admissions, evictions and connection events, each admitted peer's three
/// records stay in step: its connection entry, the key → account mapping that attributes incoming
/// messages, and the authenticator's allowed keys. A key that is no longer current must not be
/// accepted. The sequences this is meant to reach include:
/// - a key change while the peer is stale, connected, or awaiting reconnection;
/// - eviction from each of those states;
/// - a key change or eviction of one peer, which must leave the others untouched;
/// - re-admission after eviction, and re-admission with unchanged info;
/// - a reconnect timer firing after a key change or eviction;
/// - a connection going stale from inactivity before a key change or eviction.
mod peer_records {
	use std::collections::{BTreeMap, HashMap};

	use proptest::prelude::*;

	use super::*;

	const PEERS: u8 = 3;
	const KEYS_PER_PEER: u8 = 2;

	#[derive(Debug, Clone)]
	enum Step {
		Admit {
			peer: u8,
			key: u8,
		},
		Evict {
			peer: u8,
		},
		Send {
			peer: u8,
		},
		ConnectionFailure {
			peer: u8,
		},
		ReconnectTimer {
			peer: u8,
		},
		/// Every connection idles past `MAX_INACTIVITY_THRESHOLD`, then the activity check runs.
		GoIdle,
	}

	fn step() -> impl Strategy<Value = Step> {
		prop_oneof![
			(0..PEERS, 0..KEYS_PER_PEER).prop_map(|(peer, key)| Step::Admit { peer, key }),
			(0..PEERS).prop_map(|peer| Step::Evict { peer }),
			(0..PEERS).prop_map(|peer| Step::Send { peer }),
			(0..PEERS).prop_map(|peer| Step::ConnectionFailure { peer }),
			(0..PEERS).prop_map(|peer| Step::ReconnectTimer { peer }),
			Just(Step::GoIdle),
		]
	}

	fn account(peer: u8) -> AccountId {
		AccountId::new([peer; 32])
	}

	/// Distinct for every (peer, key), as the State Chain never registers one key for two accounts.
	fn peer_info(peer: u8, key: u8) -> PeerInfo {
		let mut seed = [0; 32];
		seed[..2].copy_from_slice(&[peer, key]);
		create_node_info(account(peer), &ed25519_dalek::SigningKey::from_bytes(&seed), 8100)
	}

	fn check_records(
		context: &P2PContext,
		admitted: &BTreeMap<AccountId, XPublicKey>,
	) -> Result<(), TestCaseError> {
		let connections: BTreeMap<_, _> = context
			.active_connections
			.map
			.iter()
			.map(|(account_id, connection)| (account_id.clone(), connection.info.pubkey))
			.collect();
		prop_assert_eq!(&connections, admitted);

		let accounts_by_key: HashMap<_, _> =
			admitted.iter().map(|(account_id, key)| (*key, account_id.clone())).collect();
		prop_assert_eq!(&context.x25519_to_account_id, &accounts_by_key);
		prop_assert_eq!(&context.authenticator.allowed_pubkeys(), &accounts_by_key);
		Ok(())
	}

	proptest! {
		// Each case starts its own ZMQ threads.
		#![proptest_config(ProptestConfig::with_cases(64))]

		#[test]
		fn stay_in_step(steps in proptest::collection::vec(step(), 0..30)) {
			// Paused, so that `GoIdle` can move the clock.
			let runtime = tokio::runtime::Builder::new_current_thread()
				.enable_time()
				.start_paused(true)
				.build()
				.unwrap();
			runtime.block_on(async {
				let (mut context, _monitor_events, _reconnects) = create_context();
				let mut admitted = BTreeMap::new();

				for step in steps {
					match step {
						Step::Admit { peer, key } => {
							let peer_info = peer_info(peer, key);
							admitted.insert(
								peer_info.account_id.clone(),
								ZmqPeerInfo::from(peer_info.clone()).pubkey,
							);
							context.on_peer_admission(PeerAdmission::Admit(peer_info));
						},
						// Only admitted peers are evicted, as `PeerSet` guarantees.
						Step::Evict { peer } =>
							if admitted.remove(&account(peer)).is_some() {
								context.on_peer_admission(PeerAdmission::Evict(account(peer)));
							},
						Step::Send { peer } => context.send_message(account(peer), b"test".to_vec()),
						Step::ConnectionFailure { peer } => context
							.handle_monitor_event(MonitorEvent::ConnectionFailure(account(peer))),
						Step::ReconnectTimer { peer } => context.reconnect_to_peer(&account(peer)),
						Step::GoIdle => {
							tokio::time::advance(MAX_INACTIVITY_THRESHOLD + Duration::from_secs(1))
								.await;
							context.check_activity();
						},
					}
					check_records(&context, &admitted)?;
				}
				Ok::<_, TestCaseError>(())
			})?;
		}
	}
}

#[test]
fn bundled_libzmq_is_at_least_4_3_4() {
	assert!(zmq::version() >= (4, 3, 4), "unexpected libzmq version: {:?}", zmq::version());
}
