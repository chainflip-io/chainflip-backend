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

use super::{monitor::MonitorEvent, ConnectionState, P2PContext, PeerInfo, PeerUpdate};
use crate::{
	core::{ACTIVITY_CHECK_INTERVAL, MAX_INACTIVITY_THRESHOLD},
	fair_channel::{fair_channel, FairReceiver},
	OutgoingMultisigStageMessages, P2PKey,
};
use cf_primitives::AccountId;
use cf_utilities::Port;
use sp_core::ed25519::Public;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tracing::{info_span, Instrument};

fn create_node_info(id: AccountId, node_key: &ed25519_dalek::SigningKey, port: Port) -> PeerInfo {
	use std::net::Ipv4Addr;
	let ip = "0.0.0.0".parse::<Ipv4Addr>().unwrap().to_ipv6_mapped();
	let pubkey = Public::from(node_key.verifying_key().to_bytes());
	PeerInfo::new(id, pubkey, ip, port)
}

use std::{collections::BTreeSet, time::Duration};

/// This has to be large enough to account for the possibility of
/// the initial handshake failing and the node having to reconnect
/// after `RECONNECT_INTERVAL`
const MAX_CONNECTION_DELAY: Duration = Duration::from_millis(1000);

struct Node {
	account_id: AccountId,
	msg_sender: UnboundedSender<OutgoingMultisigStageMessages>,
	peer_update_sender: UnboundedSender<PeerUpdate>,
	msg_receiver: FairReceiver<AccountId, Vec<u8>>,
}

/// Receive the next message from a node's incoming channel, or `None` on timeout.
async fn recv_from_node(
	receiver: &mut FairReceiver<AccountId, Vec<u8>>,
	timeout: Duration,
) -> Option<(AccountId, Vec<u8>)> {
	tokio::time::timeout(timeout, receiver.recv()).await.ok().flatten()
}

fn spawn_node(
	key: &ed25519_dalek::SigningKey,
	idx: usize,
	our_peer_info: PeerInfo,
	peer_infos: &[PeerInfo],
) -> Node {
	let account_id = AccountId::new([idx as u8 + 1; 32]);

	let (incoming_message_sender, incoming_message_receiver) =
		fair_channel(super::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (peer_update_sender, peer_update_receiver) = tokio::sync::mpsc::unbounded_channel();

	tokio::spawn({
		super::start(
			P2PKey::new(key.as_bytes()),
			our_peer_info.port,
			peer_infos
				.iter()
				.map(|peer_info| (peer_info.account_id.clone(), peer_info.clone()))
				.collect(),
			// Every node in these tests is allowed, so admission depends only on registration.
			BTreeSet::from([AccountId::new([1; 32]), AccountId::new([2; 32])]),
			account_id.clone(),
			incoming_message_sender,
			outgoing_message_receiver,
			peer_update_receiver,
		)
		.instrument(info_span!("node", idx = idx))
	});

	Node {
		account_id,
		msg_sender: outgoing_message_sender,
		peer_update_sender,
		msg_receiver: incoming_message_receiver,
	}
}

// Create an x25519 keypair along with the corresponding ed25519 public key
fn create_keypair() -> ed25519_dalek::SigningKey {
	ed25519_dalek::SigningKey::generate(&mut rand::thread_rng())
}

/// Ensure that a node can (eventually) receive messages from a peer
/// even if the latter initially fails the authentication check
// TODO: consider breaking this into more granular tests
#[tokio::test]
async fn connect_two_nodes() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	// TODO: automatically select ports to avoid any potential conflicts
	// with other tests
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 8087);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 8088);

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
		.send(OutgoingMultisigStageMessages::Private(vec![(
			pi2.account_id.clone(),
			b"rejected".to_vec(),
		)]))
		.unwrap();

	let peer_sender = node2.peer_update_sender.clone();

	// After some delay, node 2 receives info about node 1 and will
	// then allow connection from that node.
	// TODO: make this test more robust by not relying on `sleep`
	tokio::time::sleep(std::time::Duration::from_secs(1)).await;
	peer_sender.send(PeerUpdate::Registered(pi1.clone())).unwrap();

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
		.send(OutgoingMultisigStageMessages::Private(vec![(
			pi2.account_id.clone(),
			b"test".to_vec(),
		)]))
		.unwrap();

	recv_from_node(&mut node2.msg_receiver, MAX_CONNECTION_DELAY)
		.await
		.expect("timed out waiting for message");
}

async fn send_and_receive_message(from: &Node, to: &mut Node) -> Option<(AccountId, Vec<u8>)> {
	from.msg_sender
		.send(OutgoingMultisigStageMessages::Private(vec![(
			to.account_id.clone(),
			b"test".to_vec(),
		)]))
		.unwrap();

	recv_from_node(&mut to.msg_receiver, MAX_CONNECTION_DELAY).await
}

#[tokio::test]
async fn can_connect_after_pubkey_change() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	// TODO: automatically select ports to avoid any potential conflicts
	// with other tests
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 8091);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 8092);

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
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2b, 8093);
	let mut node2b = spawn_node(&node_key2b, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Node 1 learn about Node 2's new key:
	node1.peer_update_sender.send(PeerUpdate::Registered(pi2.clone())).unwrap();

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

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 8094);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 8095);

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

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 8098);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 8099);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	tokio::time::sleep(Duration::from_millis(500)).await;
	send_and_receive_message(&node2, &mut node1).await.unwrap();
	send_and_receive_message(&node1, &mut node2).await.unwrap();

	node1
		.peer_update_sender
		.send(PeerUpdate::Deregistered(pi2.account_id.clone()))
		.unwrap();
	tokio::time::sleep(Duration::from_millis(100)).await;

	assert!(send_and_receive_message(&node2, &mut node1).await.is_none());
	assert!(send_and_receive_message(&node1, &mut node2).await.is_none());
}

/// Build a context without running the control loop, so that the control-loop
/// event handlers can be driven deterministically. The receivers are returned
/// only so that the caller can keep them alive for the duration of the test.
fn create_context(
	our_account_id: AccountId,
) -> (P2PContext, UnboundedReceiver<MonitorEvent>, UnboundedReceiver<AccountId>) {
	let (incoming_message_sender, _incoming_message_receiver) =
		fair_channel(super::INCOMING_MESSAGE_PER_PEER_LIMIT);

	P2PContext::spawn(
		P2PKey::new(create_keypair().as_bytes()).encryption_key,
		our_account_id,
		incoming_message_sender,
	)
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
	let (mut context, _monitor_events, _reconnects) = create_context(AccountId::new([1; 32]));
	let peer = create_node_info(AccountId::new([2; 32]), &create_keypair(), 8100);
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
	let (mut context, _monitor_events, _reconnects) = create_context(AccountId::new([1; 32]));
	let peer = create_node_info(AccountId::new([2; 32]), &create_keypair(), 8096);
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
	let (mut context, _monitor_events, _reconnects) = create_context(AccountId::new([1; 32]));
	let peer = create_node_info(AccountId::new([2; 32]), &create_keypair(), 8097);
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

mod allow_list {
	use super::*;

	const US: u8 = 0;

	fn account(id: u8) -> AccountId {
		AccountId::new([id; 32])
	}

	fn accounts(ids: &[u8]) -> BTreeSet<AccountId> {
		ids.iter().copied().map(account).collect()
	}

	/// Deterministic, so that a peer's info is the same each time it is created.
	fn peer_info(id: u8) -> PeerInfo {
		create_node_info(account(id), &ed25519_dalek::SigningKey::from_bytes(&[id; 32]), 8100)
	}

	fn register(context: &mut P2PContext, ids: &[u8]) {
		for &id in ids {
			context.on_peer_update(PeerUpdate::Registered(peer_info(id)));
		}
	}

	fn allow(context: &mut P2PContext, ids: &[u8]) {
		context.on_peer_update(PeerUpdate::AllowedAccounts(accounts(ids)));
	}

	/// The peers we can exchange messages with: these are dialled on the next message and accepted
	/// by the authenticator.
	fn admitted(context: &P2PContext) -> BTreeSet<AccountId> {
		let admitted: BTreeSet<_> = context.active_connections.map.keys().cloned().collect();
		assert_eq!(
			admitted,
			context.x25519_to_account_id.values().cloned().collect(),
			"authenticator mapping must match the admitted peers"
		);
		admitted
	}

	#[tokio::test]
	async fn admits_only_peers_that_are_registered_and_allowed() {
		let (mut context, _monitor_events, _reconnects) = create_context(account(US));

		// 3 is allowed but has no peer id, 4 has a peer id but isn't allowed, and we never admit
		// ourselves.
		register(&mut context, &[US, 1, 2, 4]);
		allow(&mut context, &[US, 1, 2, 3]);
		assert_eq!(admitted(&context), accounts(&[1, 2]));

		// An allowed account is admitted once it registers. One that isn't allowed is kept for
		// later.
		register(&mut context, &[3, 5]);
		assert_eq!(admitted(&context), accounts(&[1, 2, 3]));

		// Deregistering removes the peer, whether or not it was admitted.
		context.on_peer_update(PeerUpdate::Deregistered(account(1)));
		context.on_peer_update(PeerUpdate::Deregistered(account(4)));
		assert_eq!(admitted(&context), accounts(&[2, 3]));
		allow(&mut context, &[US, 1, 2, 3, 4]);
		assert_eq!(admitted(&context), accounts(&[2, 3]));
	}

	#[tokio::test]
	async fn follows_changes_to_the_allowed_set() {
		let (mut context, _monitor_events, _reconnects) = create_context(account(US));
		register(&mut context, &[1, 2, 3]);
		allow(&mut context, &[US, 1, 2]);

		// 2 stays admitted and keeps its connection, as re-adding it would drop the connection.
		context.send_message(account(2), b"test".to_vec());
		assert!(matches!(
			connection_state(&context, &account(2)),
			Some(ConnectionState::Connected(_))
		));

		// A rotation candidate that registered earlier is admitted with the info we already have.
		allow(&mut context, &[US, 2, 3]);
		assert_eq!(admitted(&context), accounts(&[2, 3]));
		assert!(matches!(
			connection_state(&context, &account(2)),
			Some(ConnectionState::Connected(_))
		));
	}

	#[tokio::test]
	async fn registered_peers_replace_the_ones_we_have() {
		let (mut context, _monitor_events, _reconnects) = create_context(account(US));
		register(&mut context, &[US, 1, 2, 3]);
		allow(&mut context, &[US, 1, 2, 4]);
		context.send_message(account(2), b"test".to_vec());

		// 1 deregistered and 4 registered while we missed the events. 2 is unchanged, so it keeps
		// its connection.
		context.on_peer_update(PeerUpdate::RegisteredPeers(
			[US, 2, 3, 4].into_iter().map(|id| (account(id), peer_info(id))).collect(),
		));
		assert_eq!(admitted(&context), accounts(&[2, 4]));
		assert!(matches!(
			connection_state(&context, &account(2)),
			Some(ConnectionState::Connected(_))
		));
		assert_eq!(
			context.registered_peers.keys().cloned().collect::<BTreeSet<_>>(),
			accounts(&[US, 2, 3, 4])
		);
	}

	#[tokio::test]
	async fn admits_nobody_unless_we_are_allowed() {
		let (mut context, _monitor_events, _reconnects) = create_context(account(US));
		register(&mut context, &[US, 1, 2]);

		allow(&mut context, &[1, 2]);
		assert!(admitted(&context).is_empty());
		register(&mut context, &[1]);
		assert!(admitted(&context).is_empty());

		// Once we are allowed, the same peers are admitted.
		allow(&mut context, &[US, 1, 2]);
		assert_eq!(admitted(&context), accounts(&[1, 2]));

		// Leaving the set drops everyone, and rejoining admits them again.
		allow(&mut context, &[1, 2]);
		assert!(admitted(&context).is_empty());
		allow(&mut context, &[US, 1, 2]);
		assert_eq!(admitted(&context), accounts(&[1, 2]));
	}
}

#[test]
fn bundled_libzmq_is_at_least_4_3_4() {
	assert!(zmq::version() >= (4, 3, 4), "unexpected libzmq version: {:?}", zmq::version());
}
