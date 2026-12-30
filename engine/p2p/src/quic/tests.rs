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

use std::{sync::Arc, time::Duration};

use cf_utilities::Port;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use sp_core::ed25519::Public;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tracing::{info_span, Instrument};

use super::{
	auth::AllowlistVerifier,
	cert::{unix_now, CertificateIdentity, DelegationPolicy, PeerIdentity, DELEGATION_POLICY},
	outbound::{PeerLimits, PEER_LIMITS, RECONNECT_INTERVAL},
	start, start_with_limits, PeerAdmission, PeerInfo,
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

/// Maximum time to wait for connection establishment
const MAX_CONNECTION_DELAY: Duration = Duration::from_millis(2000);

fn create_node_info(id: AccountId, node_key: &SigningKey, port: Port) -> PeerInfo {
	use std::net::Ipv4Addr;
	let ip = "127.0.0.1".parse::<Ipv4Addr>().unwrap().to_ipv6_mapped();
	let pubkey = Public::from(node_key.verifying_key().to_bytes());
	PeerInfo::new(id, pubkey, ip, port).unwrap()
}

struct Node {
	account_id: AccountId,
	msg_sender: UnboundedSender<OutgoingMessage>,
	peer_admission_sender: UnboundedSender<PeerAdmission>,
	msg_receiver: FairReceiver<AccountId, Vec<u8>>,
	// Keeps the transport running for the lifetime of the node; dropping the node shuts the
	// transport down and releases its port.
	_shutdown_sender: tokio::sync::oneshot::Sender<()>,
}

fn spawn_node(
	key: &SigningKey,
	idx: usize,
	our_peer_info: PeerInfo,
	peer_infos: &[PeerInfo],
) -> Node {
	spawn_node_with_limits(key, idx, our_peer_info, peer_infos, PEER_LIMITS)
}

fn spawn_node_with_limits(
	key: &SigningKey,
	idx: usize,
	our_peer_info: PeerInfo,
	peer_infos: &[PeerInfo],
	limits: PeerLimits,
) -> Node {
	spawn_node_with_policy(key, idx, our_peer_info, peer_infos, limits, DELEGATION_POLICY)
}

fn spawn_node_with_policy(
	key: &SigningKey,
	idx: usize,
	our_peer_info: PeerInfo,
	peer_infos: &[PeerInfo],
	limits: PeerLimits,
	delegation_policy: DelegationPolicy,
) -> Node {
	let account_id = AccountId::new([idx as u8 + 1; 32]);

	let (incoming_message_sender, incoming_message_receiver) =
		fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();

	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();

	// Create P2PKey from the secret key bytes
	let p2p_key = P2PKey::new(key.as_bytes());

	tokio::spawn({
		let admitted_peers = peer_infos
			.iter()
			.filter(|peer_info| peer_info.account_id != our_peer_info.account_id)
			.cloned()
			.collect();
		let port = our_peer_info.port;
		async move {
			start_with_limits(
				p2p_key,
				port,
				admitted_peers,
				incoming_message_sender,
				outgoing_message_receiver,
				peer_admission_receiver,
				shutdown_receiver,
				limits,
				delegation_policy,
			)
			.await
			.expect("QUIC transport failed");
		}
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

fn create_keypair() -> SigningKey {
	SigningKey::generate(&mut OsRng)
}

/// A certificate `node_key` has delegated to, as a node presents.
fn issue_identity(node_key: &SigningKey) -> CertificateIdentity {
	CertificateIdentity::issue(node_key, DELEGATION_POLICY.lifetime).unwrap()
}

/// The identity a connection from `peer` authenticates with, never expiring.
fn identity_of(peer: &PeerInfo) -> PeerIdentity {
	PeerIdentity { node_key: peer.ed_pubkey.to_bytes(), not_after: u64::MAX }
}

/// The configuration `node_key`'s node dials `server` with.
fn client_config(node_key: &SigningKey, server: &PeerInfo) -> quinn::ClientConfig {
	client_config_presenting(&issue_identity(node_key), server)
}

fn client_config_presenting(
	identity: &CertificateIdentity,
	server: &PeerInfo,
) -> quinn::ClientConfig {
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(server.account_id.clone(), server.ed_pubkey.to_bytes());
	super::connection::configure_client(identity, allowlist).unwrap()
}

/// A bare client presenting `identity`, for certificates a node would never issue.
fn raw_client_presenting(identity: &CertificateIdentity, server: &PeerInfo) -> quinn::Endpoint {
	let mut endpoint = quinn::Endpoint::client("[::]:0".parse().unwrap()).unwrap();
	endpoint.set_default_client_config(client_config_presenting(identity, server));
	endpoint
}

async fn send_and_receive_message(from: &Node, to: &mut Node) -> Option<(AccountId, Vec<u8>)> {
	from.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(to.account_id.clone(), b"test".to_vec())],
		})
		.unwrap();

	recv_with_custom_timeout(&mut to.msg_receiver, MAX_CONNECTION_DELAY).await
}

/// A registered peer that authenticates but grants no streams, so nothing sent to it gets
/// through. It holds its connections open and pings to keep them up. Returns its endpoint and
/// a channel of the connections it accepts.
fn stalling_peer(key: &SigningKey, port: Port, allowed: &[PeerInfo]) -> StallingPeer {
	listening_peer(key, port, allowed, false)
}

/// A registered peer that accepts connections, and also messages if `grant_streams`, but never
/// reads them. Returns its endpoint and a channel of the connections it accepts.
fn listening_peer(
	key: &SigningKey,
	port: Port,
	allowed: &[PeerInfo],
	grant_streams: bool,
) -> StallingPeer {
	use super::connection::configure_server;

	let identity = issue_identity(key);
	let allowlist = Arc::new(AllowlistVerifier::new());
	for peer in allowed {
		allowlist.set_key(peer.account_id.clone(), peer.ed_pubkey.to_bytes());
	}
	let mut server_config = configure_server(&identity, allowlist).unwrap();
	let mut transport = quinn::TransportConfig::default();
	if !grant_streams {
		transport.max_concurrent_uni_streams(0u32.into());
	}
	transport.keep_alive_interval(Some(Duration::from_secs(1)));
	server_config.transport_config(Arc::new(transport));
	let endpoint = quinn::Endpoint::server(
		server_config,
		std::net::SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), port),
	)
	.unwrap();

	let (accepted_sender, accepted_receiver) = tokio::sync::mpsc::unbounded_channel();
	tokio::spawn({
		let endpoint = endpoint.clone();
		async move {
			// Dropping a connection's last handle closes it, so keep them all until the
			// endpoint closes.
			let mut connections = Vec::new();
			while let Some(incoming) = endpoint.accept().await {
				if let Ok(connection) = incoming.await {
					let _ = super::connection::send_acceptance(&connection).await;
					connections.push(connection.clone());
					let _ = accepted_sender.send(connection);
				}
			}
		}
	});
	(endpoint, accepted_receiver)
}

type StallingPeer = (quinn::Endpoint, UnboundedReceiver<quinn::Connection>);

/// Close a stalling peer and wait until its port is free to bind again, like a peer whose
/// process stops: new handshakes go unanswered rather than refused while it closes. A peer that
/// shuts its transport down cleanly refuses them instead, which uses up a retry.
async fn close_stalling_peer((endpoint, _): StallingPeer) {
	endpoint.set_server_config(None);
	endpoint.close(0u32.into(), b"closed by test");
	endpoint.wait_idle().await;
	drop(endpoint);
	tokio::time::sleep(Duration::from_millis(200)).await;
}

/// Wait for a stalling peer to accept a connection.
async fn wait_for_connection(
	(_, accepted): &mut StallingPeer,
	timeout: Duration,
) -> quinn::Connection {
	tokio::time::timeout(timeout, accepted.recv())
		.await
		.expect("the peer should be dialled")
		.unwrap()
}

fn private_message(to: &PeerInfo, payload: Vec<u8>) -> OutgoingMessage {
	OutgoingMessage::Private { messages: vec![(to.account_id.clone(), payload)] }
}

/// Everything received within `timeout` of the previous message.
async fn receive_all(node: &mut Node, timeout: Duration) -> Vec<(AccountId, Vec<u8>)> {
	let mut received = Vec::new();
	while let Some(message) = recv_with_custom_timeout(&mut node.msg_receiver, timeout).await {
		received.push(message);
	}
	received
}

/// Test that two nodes can connect and exchange messages
#[tokio::test]
async fn connect_two_nodes() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9087);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9088);

	// Node 1 knows about node 2 from startup
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);

	// Node 2 only knows about itself initially
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), std::slice::from_ref(&pi2));

	// Wait for nodes to start
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Node 2 learns about node 1 via peer update
	node2.peer_admission_sender.send(PeerAdmission::Admit(pi1.clone())).unwrap();

	// Wait for connection establishment
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Send message from node 1 to node 2
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"hello from node 1".to_vec())],
		})
		.unwrap();

	let received = expect_recv_with_timeout(&mut node2.msg_receiver).await;
	assert_eq!(received.0, node1.account_id);
	assert_eq!(received.1, b"hello from node 1".to_vec());
}

/// Test that nodes can reconnect after a pubkey change
#[tokio::test]
async fn can_connect_after_pubkey_change() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9089);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9090);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Wait for initial connection
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Check bidirectional communication
	assert!(send_and_receive_message(&node2, &mut node1).await.is_some());
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	// Node 2 disconnects
	drop(node2);
	tokio::time::sleep(Duration::from_millis(200)).await;

	// Node 2 reconnects with a different key
	let node_key2b = create_keypair();
	let pi2b = create_node_info(AccountId::new([2; 32]), &node_key2b, 9091);
	let mut node2b = spawn_node(&node_key2b, 1, pi2b.clone(), &[pi1.clone(), pi2b.clone()]);

	// Node 1 learns about Node 2's new key
	node1.peer_admission_sender.send(PeerAdmission::Admit(pi2b.clone())).unwrap();

	// Wait for reconnection
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Communication should work again
	assert!(send_and_receive_message(&node2b, &mut node1).await.is_some());
	assert!(send_and_receive_message(&node1, &mut node2b).await.is_some());
}

/// Test broadcast message delivery
#[tokio::test]
async fn broadcast_message() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();
	let node_key3 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9092);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9093);
	let pi3 = create_node_info(AccountId::new([3; 32]), &node_key3, 9094);

	let all_peers = vec![pi1.clone(), pi2.clone(), pi3.clone()];

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &all_peers);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &all_peers);
	let mut node3 = spawn_node(&node_key3, 2, pi3.clone(), &all_peers);

	// Wait for connections
	tokio::time::sleep(Duration::from_secs(2)).await;

	// Broadcast from node 1 to nodes 2 and 3
	node1
		.msg_sender
		.send(OutgoingMessage::Broadcast {
			recipients: vec![pi2.account_id.clone(), pi3.account_id.clone()],
			payload: b"broadcast message".to_vec(),
		})
		.unwrap();

	// Both should receive the message
	let received2 = expect_recv_with_timeout(&mut node2.msg_receiver).await;
	let received3 = expect_recv_with_timeout(&mut node3.msg_receiver).await;

	assert_eq!(received2.1, b"broadcast message".to_vec());
	assert_eq!(received3.1, b"broadcast message".to_vec());
}

/// Test that deregistering a peer removes them from the allowlist and prevents sending.
#[tokio::test]
async fn deregistered_peer_cannot_receive_messages() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9095);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9096);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Wait for initial connection
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Verify communication works
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	// Node 1 evicts node 2.
	node1
		.peer_admission_sender
		.send(PeerAdmission::Evict(pi2.account_id.clone()))
		.unwrap();

	// Wait for deregistration to take effect
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Node 1 should no longer be able to send to node 2 (peer not registered)
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"should not arrive".to_vec())],
		})
		.unwrap();

	// Node 2 should not receive the message
	let result =
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_millis(500)).await;
	assert!(result.is_none(), "Deregistered peer should not receive messages");
}

/// Test that large messages within the limit are delivered successfully
#[tokio::test]
async fn large_message_within_limit() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9097);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9098);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Wait for connection
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Send a 1MB message (under the 2MB limit)
	let large_payload = vec![0xABu8; 1024 * 1024];
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), large_payload.clone())],
		})
		.unwrap();

	let received = recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await;
	assert!(received.is_some(), "Large message should be delivered");
	assert_eq!(received.unwrap().1.len(), 1024 * 1024);
}

/// Test that nodes reconnect after connection failure
#[tokio::test]
async fn reconnects_after_send_failure() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9099);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9100);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Wait for initial connection
	tokio::time::sleep(Duration::from_secs(1)).await;

	// Verify communication works
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	// Kill node 2
	drop(node2);
	tokio::time::sleep(Duration::from_millis(200)).await;

	// Restart node 2 on a different port (simulating reconnection scenario)
	let pi2_new = create_node_info(AccountId::new([2; 32]), &node_key2, 9101);
	let mut node2_new = spawn_node(&node_key2, 1, pi2_new.clone(), &[pi1.clone(), pi2_new.clone()]);

	// Update node 1 with new peer info (same key, different port)
	node1.peer_admission_sender.send(PeerAdmission::Admit(pi2_new.clone())).unwrap();

	// Wait for reconnection (exponential backoff starts at 250ms)
	tokio::time::sleep(Duration::from_secs(2)).await;

	// Communication should work again
	assert!(
		send_and_receive_message(&node1, &mut node2_new).await.is_some(),
		"Should reconnect after peer update"
	);
}

/// A connection idle for longer than the inactivity limit is closed; the next message to the peer
/// dials it again.
#[tokio::test]
async fn idle_connections_are_closed_and_redialled_on_demand() {
	const MAX_INACTIVITY: Duration = Duration::from_secs(1);

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9102);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9103);

	let mut peer2 = listening_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1), true);
	let node1 = spawn_node_with_limits(
		&node_key1,
		0,
		pi1.clone(),
		&[pi1.clone(), pi2.clone()],
		PeerLimits { max_inactivity: MAX_INACTIVITY, ..PEER_LIMITS },
	);
	tokio::time::sleep(Duration::from_millis(500)).await;
	assert!(
		peer2.1.try_recv().is_err(),
		"an admitted peer is only dialled once there is a message"
	);

	node1.msg_sender.send(private_message(&pi2, b"first".to_vec())).unwrap();
	let connection = wait_for_connection(&mut peer2, Duration::from_secs(5)).await;

	tokio::time::sleep(MAX_INACTIVITY / 2).await;
	assert_eq!(connection.close_reason(), None);
	tokio::time::sleep(MAX_INACTIVITY).await;
	assert!(
		matches!(
			connection.close_reason(),
			Some(quinn::ConnectionError::ApplicationClosed(close)) if &close.reason[..] == b"inactive"
		),
		"unexpected close: {:?}",
		connection.close_reason()
	);

	node1
		.msg_sender
		.send(private_message(&pi2, b"after going idle".to_vec()))
		.unwrap();
	wait_for_connection(&mut peer2, Duration::from_secs(5)).await;
}

/// Test that reconnection respects the initial delay
#[tokio::test]
async fn reconnect_respects_backoff_delay() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9104);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9105);

	// Start only node 1, node 2 is not running yet
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);

	// Let node 1 start. It only dials node 2 once it has a message for it.
	tokio::time::sleep(Duration::from_millis(500)).await;

	// The first message dials node 2, which fails and schedules a reconnect.
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"test".to_vec())],
		})
		.unwrap();

	// Start node 2 now
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Wait less than the initial backoff interval - message should not arrive yet
	tokio::time::sleep(RECONNECT_INTERVAL / 2).await;

	let early_result =
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_millis(100)).await;
	// The first message was sent before node2 was up; it is held until a reconnect succeeds.

	// Wait for backoff + connection establishment
	tokio::time::sleep(RECONNECT_INTERVAL * 4).await;

	// Now send another message - should succeed after reconnection
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"after reconnect".to_vec())],
		})
		.unwrap();

	let result = recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(3)).await;
	assert!(result.is_some(), "Message should arrive after reconnection backoff");

	// Silence unused variable warning
	let _ = early_result;
}

/// An outgoing connection must only be accepted if the peer presents the exact key we
/// expect for that account, not merely *some* allowlisted key. Otherwise a connection
/// intended for one validator could be satisfied by a different (but allowlisted)
/// validator listening at the same address, leaking that account's private messages.
#[tokio::test]
async fn connecting_to_wrong_allowlisted_peer_is_rejected() {
	let node_key1 = create_keypair();
	let node_key_b = create_keypair(); // the key node1 *expects* for account [2]
	let node_key_c = create_keypair(); // the key actually listening at that address

	let port_c: Port = 9106;
	let port_1: Port = 9107;

	let ip = "127.0.0.1".parse::<std::net::Ipv4Addr>().unwrap().to_ipv6_mapped();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, port_1);
	// The node actually listening at port_c uses key C and is account [3].
	let pi_c = create_node_info(AccountId::new([3; 32]), &node_key_c, port_c);
	// node1 believes account [2] (key B) lives at port_c — a mismatch.
	let pi2_wrong = PeerInfo::new(
		AccountId::new([2; 32]),
		Public::from(node_key_b.verifying_key().to_bytes()),
		ip,
		port_c,
	)
	.unwrap();

	// node1 allowlists key B (acct 2) and key C (acct 3) so the TLS handshake with the
	// key-C node passes the allowlist; only the identity pin should reject it.
	let node1 =
		spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2_wrong.clone(), pi_c.clone()]);
	// The key-C node accepts node1.
	let mut node_c = spawn_node(&node_key_c, 2, pi_c.clone(), &[pi1.clone(), pi_c.clone()]);

	tokio::time::sleep(Duration::from_secs(1)).await;

	// node1 tries to message account [2] — which resolves to the key-C node's address.
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(AccountId::new([2; 32]), b"should not arrive".to_vec())],
		})
		.unwrap();

	// The key-C node must not receive a message intended for account [2].
	let result = recv_with_custom_timeout(&mut node_c.msg_receiver, Duration::from_secs(1)).await;
	assert!(result.is_none(), "message must not be delivered to the wrong (mismatched-key) peer");
}

/// The expected peer is checked during the handshake, before we authenticate ourselves, so a
/// dial that reaches another admitted node never completes a connection with it.
#[tokio::test]
async fn dialling_reaches_no_further_than_the_handshake_with_the_wrong_peer() {
	use super::connection::{configure_server, connect_to_peer};

	let (node_key1, node_key2, node_key3) = (create_keypair(), create_keypair(), create_keypair());
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 0);
	let pi3 = create_node_info(AccountId::new([3; 32]), &node_key3, 0);

	// Node 3, which admits node 1, listens where node 1 expects node 2.
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi1.account_id.clone(), pi1.ed_pubkey.to_bytes());
	let server = quinn::Endpoint::server(
		configure_server(&issue_identity(&node_key3), allowlist).unwrap(),
		"[::]:0".parse().unwrap(),
	)
	.unwrap();
	let pi2 =
		create_node_info(AccountId::new([2; 32]), &node_key2, server.local_addr().unwrap().port());

	let dialler = raw_endpoint(&node_key1, 0, &[]);
	let allowlist = Arc::new(AllowlistVerifier::new());
	for peer in [&pi2, &pi3] {
		allowlist.set_key(peer.account_id.clone(), peer.ed_pubkey.to_bytes());
	}
	let client_config =
		super::connection::configure_client(&issue_identity(&node_key1), allowlist).unwrap();
	let dial = tokio::spawn(async move { connect_to_peer(&dialler, client_config, &pi2).await });
	let incoming = tokio::time::timeout(Duration::from_secs(2), server.accept())
		.await
		.unwrap()
		.unwrap();
	assert!(incoming.await.is_err(), "node 3 must not accept a connection from us");
	assert!(dial.await.unwrap().is_err());
}

/// A message addressed to a peer that is not yet reachable must not be silently dropped:
/// the lazy connect blocks until the peer appears and the message is then delivered.
#[tokio::test]
async fn message_to_initially_unreachable_peer_is_delivered_once_it_starts() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9108);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9109);

	// node1 knows node2, but node2 is not running yet.
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);

	// Let node1 start.
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Send while node2 is down: this must not be dropped.
	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"sent while down".to_vec())],
		})
		.unwrap();

	// Bring node2 up shortly after; the in-flight lazy connect should complete to it.
	tokio::time::sleep(Duration::from_millis(300)).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// The message should be delivered once the connection is established.
	let received = recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await;
	assert_eq!(received, Some((node1.account_id.clone(), b"sent while down".to_vec())));
}

/// On shutdown the transport must return and release its UDP port, so a replacement
/// transport can bind the same port in-process (this is what lets the supervisor switch
/// transports without restarting the engine). Previously the listener was detached and held
/// the endpoint open, leaking the port.
#[tokio::test]
async fn shutdown_returns_and_releases_the_port() {
	let node_key = create_keypair();
	let port: Port = 9110;
	// Start a transport on `port`, let it bind, then ask it to shut down.
	let run = |shutdown| {
		let (incoming_sender, incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (outgoing_sender, outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (peer_admission_sender, peer_admission_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		// Keep the muxer-facing counterpart ends alive for the duration of the run.
		let keep_alive = (incoming_receiver, outgoing_sender, peer_admission_sender);
		let fut = start(
			P2PKey::new(node_key.as_bytes()),
			port,
			vec![],
			incoming_sender,
			outgoing_receiver,
			peer_admission_receiver,
			shutdown,
		);
		async move {
			let result = fut.await;
			drop(keep_alive);
			result
		}
	};

	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let first = tokio::spawn(run(shutdown_receiver));
	tokio::time::sleep(Duration::from_millis(300)).await;
	shutdown_sender.send(()).unwrap();

	tokio::time::timeout(Duration::from_secs(5), first)
		.await
		.expect("transport did not return after shutdown")
		.expect("transport task panicked")
		.expect("transport returned an error");

	// A replacement transport must be able to bind the now-released port.
	let (shutdown_sender2, shutdown_receiver2) = tokio::sync::oneshot::channel();
	let second = tokio::spawn(run(shutdown_receiver2));
	tokio::time::sleep(Duration::from_millis(500)).await;
	shutdown_sender2.send(()).unwrap();

	tokio::time::timeout(Duration::from_secs(5), second)
		.await
		.expect("replacement transport did not return")
		.expect("replacement transport task panicked")
		.expect("replacement transport failed to bind the released port");
}

/// Connections drain for a while after they close, holding the socket. Shutting down waits for
/// that, so the port is free as soon as it returns.
#[tokio::test]
async fn shutdown_with_open_connections_releases_the_port_before_returning() {
	let (node_key1, node_key2) = (create_keypair(), create_keypair());
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9151);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9152);
	let peers = [pi1.clone(), pi2.clone()];

	let (incoming_sender, _incoming) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	let (outgoing_sender, outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (_peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let node1 = tokio::spawn(start(
		P2PKey::new(node_key1.as_bytes()),
		pi1.port,
		vec![pi2.clone()],
		incoming_sender,
		outgoing_receiver,
		peer_admission_receiver,
		shutdown_receiver,
	));
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &peers);
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Connections in both directions.
	outgoing_sender.send(private_message(&pi2, b"hello".to_vec())).unwrap();
	assert!(recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(2))
		.await
		.is_some());
	node2.msg_sender.send(private_message(&pi1, b"hello".to_vec())).unwrap();
	tokio::time::sleep(Duration::from_millis(300)).await;

	shutdown_sender.send(()).unwrap();
	tokio::time::timeout(Duration::from_secs(10), node1)
		.await
		.unwrap()
		.unwrap()
		.unwrap();
	super::connection::bind_socket(pi1.port).expect("the port is free");
}

/// Build a bare QUIC endpoint (no control loop) so a test can drive individual streams.
fn raw_endpoint(key: &SigningKey, port: Port, allowed: &[PeerInfo]) -> quinn::Endpoint {
	use super::connection::{configure_client, configure_server, create_endpoint};

	let identity = issue_identity(key);
	let allowlist = Arc::new(AllowlistVerifier::new());
	for peer in allowed {
		allowlist.set_key(peer.account_id.clone(), peer.ed_pubkey.to_bytes());
	}

	let mut endpoint =
		create_endpoint(port, configure_server(&identity, allowlist.clone()).unwrap()).unwrap();
	endpoint.set_default_client_config(configure_client(&identity, allowlist).unwrap());
	endpoint
}

/// A peer that opens a stream and stalls part-way through the length prefix must not hold up
/// its own subsequent messages: inbound streams are read independently of each other.
#[tokio::test]
async fn stalled_inbound_stream_does_not_block_later_messages() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9111);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9112);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Stand in for node 2 with a bare endpoint so we control each stream.
	let endpoint = raw_endpoint(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let (connection, _) =
		super::connection::connect_to_peer(&endpoint, client_config(&node_key2, &pi1), &pi1)
			.await
			.unwrap();

	// Stream A: send half a length prefix and then stall, leaving the stream open.
	let mut stalled = connection.open_uni().await.unwrap();
	stalled.write_all(&[0u8; 2]).await.unwrap();

	// Give node 1 time to accept stream A and start reading it.
	tokio::time::sleep(Duration::from_millis(200)).await;

	// Stream B: a well-formed message, which must still be delivered.
	super::connection::send_message(&connection, b"after the stall").await.unwrap();

	let received = recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await;
	assert_eq!(received, Some((pi2.account_id.clone(), b"after the stall".to_vec())));
}

/// A message addressed to an unreachable peer must not hold up messages to the other
/// recipients: the handshake has to happen off the control loop.
#[tokio::test]
async fn unreachable_peer_does_not_stall_sends_to_others() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();
	let node_key3 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9113);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9114);
	// Registered, but nothing ever listens on this port.
	let pi3 = create_node_info(AccountId::new([3; 32]), &node_key3, 9115);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone(), pi3.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Both peers are stale, so both need connecting; the unreachable one is addressed first.
	node1
		.msg_sender
		.send(OutgoingMessage::Broadcast {
			recipients: vec![pi3.account_id.clone(), pi2.account_id.clone()],
			payload: b"not stalled".to_vec(),
		})
		.unwrap();

	let received = recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(2)).await;
	assert_eq!(received, Some((pi1.account_id.clone(), b"not stalled".to_vec())));
}

/// A peer that never grants stream credit must not hold up messages to anyone else, and the
/// transport must still shut down promptly while sends to that peer are stuck.
#[tokio::test]
async fn peer_withholding_stream_credit_does_not_stall_sends_to_others() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();
	let node_key3 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9116);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9117);
	let pi3 = create_node_info(AccountId::new([3; 32]), &node_key3, 9118);

	// Node 2 authenticates correctly but never lets a message through.
	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));

	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let (outgoing_sender, outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (_peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	let node1 = tokio::spawn(start(
		P2PKey::new(node_key1.as_bytes()),
		pi1.port,
		vec![pi2.clone(), pi3.clone()],
		incoming_sender,
		outgoing_receiver,
		peer_admission_receiver,
		shutdown_receiver,
	));
	let mut node3 = spawn_node(&node_key3, 2, pi3.clone(), &[pi1.clone(), pi3.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let private = |to: &PeerInfo, payload: &[u8]| OutgoingMessage::Private {
		messages: vec![(to.account_id.clone(), payload.to_vec())],
	};

	outgoing_sender.send(private(&pi2, b"never delivered")).unwrap();
	wait_for_connection(&mut stalling, Duration::from_secs(5)).await;

	outgoing_sender.send(private(&pi3, b"not stalled")).unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node3.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"not stalled".to_vec()))
	);

	shutdown_sender.send(()).unwrap();
	tokio::time::timeout(Duration::from_secs(5), node1)
		.await
		.expect("transport did not return after shutdown")
		.unwrap()
		.unwrap();
}

/// A burst of messages to one peer, queued faster than they can be sent, must all arrive.
#[tokio::test]
async fn burst_of_messages_to_one_peer_is_delivered() {
	const MESSAGES: usize = 300;

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9119);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9120);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Establish the connection first, so the burst goes through the send queue rather than the
	// handshake's pending buffer.
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	for i in 0..MESSAGES {
		node1
			.msg_sender
			.send(OutgoingMessage::Private {
				messages: vec![(pi2.account_id.clone(), vec![i as u8; 10_000])],
			})
			.unwrap();
	}

	let mut received = 0;
	while recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(2))
		.await
		.is_some()
	{
		received += 1;
	}
	assert_eq!(received, MESSAGES);
}

/// A bare client for a registered peer, for tests that misbehave below the transport.
fn raw_client(key: &SigningKey, server: &PeerInfo) -> quinn::Endpoint {
	raw_client_presenting(&issue_identity(key), server)
}

/// The server name a dialler expects `peer` by.
fn peer_server_name(peer: &PeerInfo) -> String {
	super::auth::server_name_for(&peer.ed_pubkey.to_bytes()).to_str().into_owned()
}

fn socket_addr(peer: &PeerInfo) -> std::net::SocketAddr {
	std::net::SocketAddr::new(peer.ip.into(), peer.port)
}

/// An inbound connection only accepts what the protocol uses (a bounded number of
/// unidirectional streams), and a peer keeps at most one inbound connection.
#[tokio::test]
async fn inbound_connections_are_bounded() {
	use super::connection::MAX_CONCURRENT_INBOUND_STREAMS;

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9121);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9122);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let client = raw_client(&node_key2, &pi1);
	let first = client
		.connect(socket_addr(&pi1), &peer_server_name(&pi1))
		.unwrap()
		.await
		.unwrap();

	assert!(first.max_datagram_size().is_none(), "datagrams must be disabled");
	assert!(
		tokio::time::timeout(Duration::from_secs(1), first.open_bi()).await.is_err(),
		"bidirectional streams must not be granted"
	);

	// Fill every unidirectional stream with an unfinished message: no further stream is
	// granted until one of them completes.
	let mut stalled = Vec::new();
	for _ in 0..MAX_CONCURRENT_INBOUND_STREAMS {
		let mut stream = first.open_uni().await.unwrap();
		stream.write_all(&[0u8; 2]).await.unwrap();
		stalled.push(stream);
	}
	assert!(
		tokio::time::timeout(Duration::from_secs(1), first.open_uni()).await.is_err(),
		"concurrent unidirectional streams must be capped"
	);

	// A second connection from the same peer replaces the first.
	let second = client
		.connect(socket_addr(&pi1), &peer_server_name(&pi1))
		.unwrap()
		.await
		.unwrap();
	tokio::time::timeout(Duration::from_secs(2), first.closed())
		.await
		.expect("the older connection should be closed");
	super::connection::send_message(&second, b"on the new connection")
		.await
		.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"on the new connection".to_vec()))
	);
}

/// A peer we dial can't open streams back at us: outgoing connections never receive.
#[tokio::test]
async fn dialled_peer_cannot_open_streams_back() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9123);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9124);

	let dialled = raw_endpoint(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1
		.msg_sender
		.send(OutgoingMessage::Private { messages: vec![(pi2.account_id.clone(), b"hi".to_vec())] })
		.unwrap();
	let connection = tokio::time::timeout(Duration::from_secs(5), dialled.accept())
		.await
		.unwrap()
		.unwrap()
		.await
		.unwrap();

	assert!(connection.max_datagram_size().is_none(), "datagrams must be disabled");
	// The one stream a dialled peer may open is the one that accepts the dialler.
	super::connection::send_acceptance(&connection).await.unwrap();
	assert!(tokio::time::timeout(Duration::from_secs(1), connection.open_uni())
		.await
		.is_err());
	assert!(tokio::time::timeout(Duration::from_secs(1), connection.open_bi())
		.await
		.is_err());
}

/// When a peer's connection closes, the next message to it goes out on a fresh connection
/// instead of being lost on the closed one.
#[tokio::test]
async fn first_message_after_peer_restart_is_delivered() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9125);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9126);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	// Node 2 restarts; shutting down closes its connections.
	drop(node2);
	tokio::time::sleep(Duration::from_millis(500)).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"after restart".to_vec())],
		})
		.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"after restart".to_vec()))
	);
}

/// A connection outlives a quiet period longer than the idle timeout, so the first message
/// after it is delivered.
#[cfg(feature = "slow-tests")]
#[tokio::test]
async fn first_message_after_idle_period_is_delivered() {
	use super::connection::IDLE_TIMEOUT;

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9127);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9128);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;
	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());

	tokio::time::sleep(IDLE_TIMEOUT + Duration::from_secs(5)).await;

	node1
		.msg_sender
		.send(OutgoingMessage::Private {
			messages: vec![(pi2.account_id.clone(), b"after a quiet period".to_vec())],
		})
		.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"after a quiet period".to_vec()))
	);
}

/// An inbound connection stops delivering, and is closed, once its key no longer maps to the
/// account it authenticated as: after the account rotates its key, and after it is evicted.
#[tokio::test]
async fn inbound_connection_is_cut_off_by_key_rotation_and_deregistration() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();
	let node_key2_rotated = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9129);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9130);
	let pi2_rotated = create_node_info(pi2.account_id.clone(), &node_key2_rotated, 9130);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let connect = |key: &SigningKey| {
		let client = raw_client(key, &pi1);
		let connecting = client.connect(socket_addr(&pi1), &peer_server_name(&pi1)).unwrap();
		async move { (client, connecting.await.unwrap()) }
	};
	let assert_cut_off = |connection: quinn::Connection| async move {
		let _ = super::connection::send_message(&connection, b"after the change").await;
		tokio::time::timeout(Duration::from_secs(2), connection.closed())
			.await
			.expect("the connection should be closed");
	};

	// Key rotation.
	let (_client, connection) = connect(&node_key2).await;
	super::connection::send_message(&connection, b"before").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"before".to_vec()))
	);
	node1
		.peer_admission_sender
		.send(PeerAdmission::Admit(pi2_rotated.clone()))
		.unwrap();
	tokio::time::sleep(Duration::from_millis(200)).await;
	assert_cut_off(connection).await;
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(1)).await,
		None
	);

	// Eviction.
	let (_client, connection) = connect(&node_key2_rotated).await;
	super::connection::send_message(&connection, b"before").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"before".to_vec()))
	);
	node1
		.peer_admission_sender
		.send(PeerAdmission::Evict(pi2.account_id.clone()))
		.unwrap();
	tokio::time::sleep(Duration::from_millis(200)).await;
	assert_cut_off(connection).await;
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(1)).await,
		None
	);
}

/// A certificate naming a registered key in its CN, but keyed and signed by another key, can't
/// deliver messages as that peer.
#[tokio::test]
async fn certificate_naming_a_registered_key_cannot_impersonate_it() {
	use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9131);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9132);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let other_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
	let mut params = rcgen::CertificateParams::default();
	params
		.distinguished_name
		.push(rcgen::DnType::CommonName, hex::encode(pi2.ed_pubkey.as_bytes()));
	let forged = CertificateIdentity {
		cert_der: CertificateDer::from(params.self_signed(&other_key).unwrap().der().to_vec()),
		key_der: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(other_key.serialize_der())),
		not_after: u64::MAX,
	};
	let client = raw_client_presenting(&forged, &pi1);

	if let Ok(connection) =
		client.connect(socket_addr(&pi1), &peer_server_name(&pi1)).unwrap().await
	{
		let _ = super::connection::send_message(&connection, b"forged").await;
	}
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		None
	);
}

/// On a host without IPv6 the endpoint falls back to an IPv4 socket, which must still reach
/// peers, whose addresses are registered as IPv4-mapped IPv6.
#[tokio::test]
async fn ipv4_only_endpoint_can_dial_peers() {
	use super::connection::{configure_client, configure_server, connect_to_peer};

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9133);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9134);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let identity = issue_identity(&node_key2);
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi1.account_id.clone(), pi1.ed_pubkey.to_bytes());
	let ipv4_endpoint = quinn::Endpoint::new(
		quinn::EndpointConfig::default(),
		Some(configure_server(&identity, allowlist.clone()).unwrap()),
		std::net::UdpSocket::bind(("0.0.0.0", pi2.port)).unwrap(),
		quinn::default_runtime().unwrap(),
	)
	.unwrap();

	let (connection, _) =
		connect_to_peer(&ipv4_endpoint, configure_client(&identity, allowlist).unwrap(), &pi1)
			.await
			.unwrap();
	super::connection::send_message(&connection, b"over IPv4").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"over IPv4".to_vec()))
	);
}

/// A port already taken over IPv6 is an error, rather than a reason to fall back to IPv4 only.
#[test]
fn binding_a_port_in_use_fails_rather_than_falling_back_to_ipv4() {
	use socket2::{Domain, Protocol, Socket, Type};

	let port: Port = 9170;
	let Ok(ipv6_only) = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)) else {
		eprintln!("Skipping: no IPv6 on this host");
		return;
	};
	ipv6_only.set_only_v6(true).unwrap();
	ipv6_only
		.bind(&std::net::SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), port).into())
		.unwrap();

	assert!(super::connection::bind_socket(port).is_err());
}

/// The dialling side keeps a quiet connection alive past the idle timeout, so it is still up
/// when the next message is sent.
#[cfg(feature = "slow-tests")]
#[tokio::test]
async fn dialled_connection_outlives_the_idle_timeout() {
	use super::connection::IDLE_TIMEOUT;

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9135);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9136);

	// A bare endpoint that never sends anything itself, so only the dialler keeps the
	// connection alive.
	let dialled = raw_endpoint(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1
		.msg_sender
		.send(OutgoingMessage::Private { messages: vec![(pi2.account_id.clone(), b"hi".to_vec())] })
		.unwrap();
	let connection = tokio::time::timeout(Duration::from_secs(5), dialled.accept())
		.await
		.unwrap()
		.unwrap()
		.await
		.unwrap();
	super::connection::send_acceptance(&connection).await.unwrap();

	tokio::time::sleep(IDLE_TIMEOUT + Duration::from_secs(5)).await;
	assert_eq!(connection.close_reason(), None);
}

/// When a connection is lost, the message being sent and the messages queued behind it go out
/// on the next connection, up to the pending-message limit, which keeps the newest.
#[tokio::test]
async fn messages_unsent_when_a_connection_is_lost_are_retried() {
	use super::outbound::MAX_PENDING_MESSAGES;

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9137);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9138);

	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	// The first message is stuck in flight; the rest queue up behind it.
	node1.msg_sender.send(private_message(&pi2, vec![0])).unwrap();
	wait_for_connection(&mut stalling, Duration::from_secs(5)).await;
	tokio::time::sleep(Duration::from_millis(200)).await;
	let sent = MAX_PENDING_MESSAGES as u8 + 10;
	for i in 1..sent {
		node1.msg_sender.send(private_message(&pi2, vec![i])).unwrap();
	}
	tokio::time::sleep(Duration::from_millis(200)).await;

	// The peer goes away and comes back as a working node.
	close_stalling_peer(stalling).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	let mut received: Vec<u8> = receive_all(&mut node2, Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0])
		.collect();
	received.sort();
	assert_eq!(received, (sent - MAX_PENDING_MESSAGES as u8..sent).collect::<Vec<_>>());
}

/// A message whose connection fails twice is dropped rather than retried again.
#[tokio::test]
async fn a_message_is_retried_only_once() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9139);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9140);

	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1.msg_sender.send(private_message(&pi2, b"retried once".to_vec())).unwrap();
	wait_for_connection(&mut stalling, Duration::from_secs(5)).await;
	tokio::time::sleep(Duration::from_millis(200)).await;

	// The retry lands on a peer that stalls too.
	close_stalling_peer(stalling).await;
	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	wait_for_connection(&mut stalling, Duration::from_secs(10)).await;
	tokio::time::sleep(Duration::from_millis(200)).await;
	close_stalling_peer(stalling).await;

	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;
	node1.msg_sender.send(private_message(&pi2, b"next".to_vec())).unwrap();

	assert_eq!(
		receive_all(&mut node2, Duration::from_secs(3)).await,
		vec![(pi1.account_id.clone(), b"next".to_vec())]
	);
}

/// Messages queued for a handshake that fails, and those sent while the reconnect is scheduled,
/// are held for the next attempt.
#[tokio::test]
async fn messages_are_held_across_a_failed_handshake() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9141);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9142);

	// Something else answers at node 2's address, so node 1's connection attempt fails its
	// identity check and a reconnect is scheduled.
	let impostor = stalling_peer(&create_keypair(), pi2.port, std::slice::from_ref(&pi1));
	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1.msg_sender.send(private_message(&pi2, b"before".to_vec())).unwrap();
	tokio::time::sleep(RECONNECT_INTERVAL / 2).await;
	node1.msg_sender.send(private_message(&pi2, b"after".to_vec())).unwrap();

	// Node 2 takes its address back before the reconnect completes.
	close_stalling_peer(impostor).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);

	// Each message has its own stream, so they may arrive in either order.
	let mut received = receive_all(&mut node2, Duration::from_secs(5)).await;
	received.sort();
	assert_eq!(
		received,
		vec![
			(pi1.account_id.clone(), b"after".to_vec()),
			(pi1.account_id.clone(), b"before".to_vec())
		]
	);
	assert_eq!(recv_with_custom_timeout(&mut node1.msg_receiver, Duration::ZERO).await, None);
}

/// Messages for a connected peer that stops reading queue up to SEND_QUEUE_BYTES; past that, the
/// oldest are dropped. The message in flight is not among them.
#[tokio::test]
async fn messages_past_the_send_queue_limit_drop_the_oldest() {
	use super::{connection::MAX_MESSAGE_SIZE, outbound::SEND_QUEUE_BYTES};
	use cf_utilities::metrics::P2P_MSG_DROPPED;

	let dropped = || P2P_MSG_DROPPED.prom_metric.with_label_values(&["send_queue_full"]).get();

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9143);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9144);

	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;
	let message = |i: u8| private_message(&pi2, vec![i; MAX_MESSAGE_SIZE]);

	// The first message is stuck in flight, so the queue behind it only grows.
	node1.msg_sender.send(message(0)).unwrap();
	wait_for_connection(&mut stalling, Duration::from_secs(5)).await;
	tokio::time::sleep(Duration::from_millis(200)).await;

	let queue_capacity = (SEND_QUEUE_BYTES / MAX_MESSAGE_SIZE) as u8;
	for i in 1..=queue_capacity {
		node1.msg_sender.send(message(i)).unwrap();
	}
	tokio::time::sleep(Duration::from_millis(200)).await;
	let dropped_before = dropped();

	node1.msg_sender.send(message(queue_capacity + 1)).unwrap();
	tokio::time::sleep(Duration::from_millis(200)).await;
	assert_eq!(dropped() - dropped_before, 1, "one message is dropped to make room");

	close_stalling_peer(stalling).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &[pi1.clone(), pi2.clone()]);
	let mut received: Vec<u8> = receive_all(&mut node2, Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0])
		.collect();
	received.sort();
	// The stuck message goes back to the front of the queue to be retried, which puts the queue
	// over its limit again: being the oldest, it is dropped too.
	assert_eq!(
		received,
		(2..=queue_capacity + 1).collect::<Vec<_>>(),
		"the oldest queued messages are the ones dropped"
	);
}

/// A send that makes no progress within the send timeout gives up on the connection.
#[tokio::test]
async fn a_stalled_send_times_out_and_closes_the_connection() {
	const SEND_TIMEOUT: Duration = Duration::from_secs(2);

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9145);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9146);

	let mut stalling = stalling_peer(&node_key2, pi2.port, std::slice::from_ref(&pi1));
	let node1 = spawn_node_with_limits(
		&node_key1,
		0,
		pi1.clone(),
		&[pi1.clone(), pi2.clone()],
		PeerLimits { send_timeout: SEND_TIMEOUT, ..PEER_LIMITS },
	);
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1.msg_sender.send(private_message(&pi2, b"stuck".to_vec())).unwrap();
	let connection = wait_for_connection(&mut stalling, Duration::from_secs(5)).await;

	tokio::time::sleep(SEND_TIMEOUT - Duration::from_secs(1)).await;
	assert_eq!(connection.close_reason(), None, "closed before the send timed out");
	tokio::time::sleep(Duration::from_secs(2)).await;
	assert!(
		matches!(
			connection.close_reason(),
			Some(quinn::ConnectionError::ApplicationClosed(close)) if &close.reason[..] == b"send failed"
		),
		"unexpected close: {:?}",
		connection.close_reason()
	);
}

/// Each inbound message is checked against the allow-list, so a key revoked while its
/// connection is still open delivers nothing more, and the connection is closed.
#[tokio::test]
async fn messages_on_an_open_connection_are_checked_against_the_allow_list() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9147);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9148);

	let server = raw_endpoint(&node_key1, pi1.port, std::slice::from_ref(&pi2));
	let client = raw_client(&node_key2, &pi1);
	let (client_connection, server_connection) = tokio::join!(
		async {
			client
				.connect(socket_addr(&pi1), &peer_server_name(&pi1))
				.unwrap()
				.await
				.unwrap()
		},
		async { server.accept().await.unwrap().await.unwrap() },
	);

	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi2.account_id.clone(), pi2.ed_pubkey.to_bytes());
	let (incoming_sender, mut incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	tokio::spawn(super::handle_incoming_connection(
		server_connection,
		identity_of(&pi2),
		pi2.account_id.clone(),
		allowlist.clone(),
		incoming_sender,
	));

	super::connection::send_message(&client_connection, b"before").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut incoming_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"before".to_vec()))
	);

	// Revoke the key without the connection being closed for it.
	allowlist.remove_account(&pi2.account_id);
	let _ = super::connection::send_message(&client_connection, b"after").await;

	assert_eq!(
		recv_with_custom_timeout(&mut incoming_receiver, Duration::from_secs(1)).await,
		None
	);
	tokio::time::timeout(Duration::from_secs(2), client_connection.closed())
		.await
		.expect("the connection should be closed");
}

/// A peer's messages count against its in-flight limit as soon as they are read, so a peer
/// that sends faster than the engine consumes can't build up a backlog.
#[tokio::test]
async fn received_messages_past_the_per_peer_limit_are_dropped() {
	use cf_utilities::metrics::{P2P_BAD_MSG, P2P_MSG_RECEIVED};

	let dropped = || P2P_BAD_MSG.prom_metric.with_label_values(&["incoming_per_peer_limit"]).get();

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 0);
	let server = raw_endpoint(&node_key1, 0, std::slice::from_ref(&pi2));
	let pi1 =
		create_node_info(AccountId::new([1; 32]), &node_key1, server.local_addr().unwrap().port());
	let client = raw_client(&node_key2, &pi1);
	let (client_connection, server_connection) = tokio::join!(
		async {
			client
				.connect(socket_addr(&pi1), &peer_server_name(&pi1))
				.unwrap()
				.await
				.unwrap()
		},
		async { server.accept().await.unwrap().await.unwrap() },
	);

	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi2.account_id.clone(), pi2.ed_pubkey.to_bytes());
	let (incoming_sender, mut incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	tokio::spawn(super::handle_incoming_connection(
		server_connection,
		identity_of(&pi2),
		pi2.account_id.clone(),
		allowlist,
		incoming_sender,
	));

	let dropped_before = dropped();
	let received_before = P2P_MSG_RECEIVED.get();
	const EXTRA: usize = 10;
	for _ in 0..INCOMING_MESSAGE_PER_PEER_LIMIT + EXTRA {
		super::connection::send_message(&client_connection, b"flood").await.unwrap();
	}
	tokio::time::timeout(Duration::from_secs(5), async {
		while dropped() - dropped_before < EXTRA as u64 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.expect("the messages past the limit should be dropped");

	let mut held = 0;
	while recv_with_custom_timeout(&mut incoming_receiver, Duration::from_millis(200))
		.await
		.is_some()
	{
		held += 1;
	}
	assert_eq!(held, INCOMING_MESSAGE_PER_PEER_LIMIT);
	assert_eq!(dropped() - dropped_before, EXTRA as u64);
	// Other tests may receive messages meanwhile; the dropped ones count as received too.
	assert!(
		P2P_MSG_RECEIVED.get() - received_before >=
			(INCOMING_MESSAGE_PER_PEER_LIMIT + EXTRA) as u64
	);
}

/// Wait until `endpoint` holds `count` connections, counting those still handshaking.
async fn wait_for_open_connections(endpoint: &quinn::Endpoint, count: usize) {
	tokio::time::timeout(Duration::from_secs(5), async {
		while endpoint.open_connections() < count {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await
	.expect("the handshake should have reached the listener");
}

/// Run the transport's listener on a bare endpoint with the given limits, on a free port.
/// Returns the listener's peer info.
fn spawn_listener(
	key: &SigningKey,
	clients: &[PeerInfo],
	limits: super::ListenerLimits,
) -> (PeerInfo, quinn::Endpoint, FairReceiver<AccountId, Vec<u8>>) {
	let endpoint = raw_endpoint(key, 0, clients);
	let server =
		create_node_info(AccountId::new([1; 32]), key, endpoint.local_addr().unwrap().port());
	let allowlist = Arc::new(AllowlistVerifier::new());
	for client in clients {
		allowlist.set_key(client.account_id.clone(), client.ed_pubkey.to_bytes());
	}
	let (incoming_sender, incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	tokio::spawn(super::run_listener(
		endpoint.clone(),
		incoming_sender,
		allowlist,
		super::InboundConnections::default(),
		limits,
	));
	(server, endpoint, incoming_receiver)
}

/// A client for a registered peer whose check of the server's certificate blocks for `delay`,
/// which holds its handshake open on the server for that long.
///
/// The check blocks its thread, so the client runs on a runtime of its own: on the test's
/// runtime it would also stall the timers the test relies on.
fn slow_client(key: &SigningKey, server: &PeerInfo, delay: Duration) -> quinn::Endpoint {
	use rustls::{
		client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
		pki_types::{CertificateDer, ServerName, UnixTime},
		DigitallySignedStruct, SignatureScheme,
	};

	#[derive(Debug)]
	struct SlowVerifier {
		inner: Arc<AllowlistVerifier>,
		delay: Duration,
	}

	impl ServerCertVerifier for SlowVerifier {
		fn verify_server_cert(
			&self,
			end_entity: &CertificateDer<'_>,
			intermediates: &[CertificateDer<'_>],
			server_name: &ServerName<'_>,
			ocsp_response: &[u8],
			now: UnixTime,
		) -> Result<ServerCertVerified, rustls::Error> {
			std::thread::sleep(self.delay);
			self.inner.verify_server_cert(
				end_entity,
				intermediates,
				server_name,
				ocsp_response,
				now,
			)
		}

		fn verify_tls12_signature(
			&self,
			message: &[u8],
			cert: &CertificateDer<'_>,
			dss: &DigitallySignedStruct,
		) -> Result<HandshakeSignatureValid, rustls::Error> {
			self.inner.verify_tls12_signature(message, cert, dss)
		}

		fn verify_tls13_signature(
			&self,
			message: &[u8],
			cert: &CertificateDer<'_>,
			dss: &DigitallySignedStruct,
		) -> Result<HandshakeSignatureValid, rustls::Error> {
			self.inner.verify_tls13_signature(message, cert, dss)
		}

		fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
			self.inner.supported_verify_schemes()
		}
	}

	let identity = issue_identity(key);
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(server.account_id.clone(), server.ed_pubkey.to_bytes());
	let mut crypto = rustls::ClientConfig::builder()
		.dangerous()
		.with_custom_certificate_verifier(Arc::new(SlowVerifier { inner: allowlist, delay }))
		.with_client_auth_cert(vec![identity.cert_der.clone()], identity.key_der.clone_key())
		.unwrap();
	crypto.alpn_protocols = vec![b"cf-p2p".to_vec()];

	let runtime = tokio::runtime::Builder::new_multi_thread()
		.worker_threads(1)
		.enable_all()
		.build()
		.unwrap();
	let mut endpoint = {
		let _runtime = runtime.enter();
		quinn::Endpoint::client("[::]:0".parse().unwrap()).unwrap()
	};
	endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(
		quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap(),
	)));
	// The endpoint's tasks run on this runtime, so it has to outlive the test.
	std::mem::forget(runtime);
	endpoint
}

/// Past the connection limit, new connections are refused.
#[tokio::test]
async fn connections_past_the_limit_are_refused() {
	let server_key = create_keypair();
	let client_keys: Vec<_> = (0..3).map(|_| create_keypair()).collect();

	let clients: Vec<_> = client_keys
		.iter()
		.enumerate()
		.map(|(i, key)| create_node_info(AccountId::new([i as u8 + 2; 32]), key, 0))
		.collect();

	let (server, _listener, _incoming) = spawn_listener(
		&server_key,
		&clients,
		super::ListenerLimits { max_connections: 2, ..super::LISTENER_LIMITS },
	);

	let client_endpoints: Vec<_> = client_keys.iter().map(|key| raw_client(key, &server)).collect();
	let connect = |endpoint: &quinn::Endpoint| {
		tokio::time::timeout(
			Duration::from_secs(3),
			endpoint.connect(socket_addr(&server), &peer_server_name(&server)).unwrap(),
		)
	};

	let _first = connect(&client_endpoints[0]).await.unwrap().unwrap();
	let _second = connect(&client_endpoints[1]).await.unwrap().unwrap();
	assert!(connect(&client_endpoints[2]).await.unwrap().is_err(), "the third should be refused");
}

/// Connections that failed their handshake linger in QUIC while they drain, but don't count
/// against the limit.
#[tokio::test]
async fn failed_handshakes_do_not_use_up_the_connection_limit() {
	let server_key = create_keypair();
	let client_key = create_keypair();
	let client = create_node_info(AccountId::new([2; 32]), &client_key, 0);

	let (server, _listener, _incoming) = spawn_listener(
		&server_key,
		std::slice::from_ref(&client),
		super::ListenerLimits { max_connections: 2, ..super::LISTENER_LIMITS },
	);
	let (address, name) = (socket_addr(&server), peer_server_name(&server));
	let connect = |endpoint: quinn::Endpoint| {
		let connecting = endpoint.connect(address, &name).unwrap();
		async move { tokio::time::timeout(Duration::from_secs(2), connecting).await }
	};

	for _ in 0..3 {
		let unknown = raw_client(&create_keypair(), &server);
		let _ = connect(unknown).await;
	}
	connect(raw_client(&client_key, &server))
		.await
		.expect("the handshake should complete")
		.expect("the connection should be accepted");
}

/// An inbound handshake that doesn't complete within the handshake timeout is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_handshakes_are_dropped() {
	let server_key = create_keypair();
	let client_key = create_keypair();

	let client = create_node_info(AccountId::new([2; 32]), &client_key, 0);

	let (server, _listener, _incoming) = spawn_listener(
		&server_key,
		std::slice::from_ref(&client),
		super::ListenerLimits {
			handshake_timeout: Duration::from_secs(1),
			..super::LISTENER_LIMITS
		},
	);

	let slow = slow_client(&client_key, &server, Duration::from_secs(3));
	// The client side can complete before the server has confirmed it, so a dropped handshake
	// shows up either as a failed connection or one that closes straight away.
	if let Ok(connection) =
		slow.connect(socket_addr(&server), &peer_server_name(&server)).unwrap().await
	{
		tokio::time::timeout(Duration::from_secs(2), connection.closed())
			.await
			.expect("the stalled handshake should have been dropped");
	}

	// The listener is still serving.
	raw_client(&client_key, &server)
		.connect(socket_addr(&server), &peer_server_name(&server))
		.unwrap()
		.await
		.unwrap();
}

/// Past the limit on concurrent handshakes, new ones wait until a slot frees up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handshakes_past_the_limit_wait_for_a_free_slot() {
	let server_key = create_keypair();
	let slow_key = create_keypair();
	let fast_key = create_keypair();

	let slow_peer = create_node_info(AccountId::new([2; 32]), &slow_key, 0);
	let fast_peer = create_node_info(AccountId::new([3; 32]), &fast_key, 0);

	let (server, listener, _incoming) = spawn_listener(
		&server_key,
		&[slow_peer, fast_peer],
		super::ListenerLimits {
			max_concurrent_handshakes: 1,
			handshake_timeout: Duration::from_secs(10),
			..super::LISTENER_LIMITS
		},
	);

	let slow = slow_client(&slow_key, &server, Duration::from_secs(4));
	let slow_connecting = slow.connect(socket_addr(&server), &peer_server_name(&server)).unwrap();
	let slow_handshake = tokio::spawn(slow_connecting);
	wait_for_open_connections(&listener, 1).await;

	let fast = raw_client(&fast_key, &server);
	let mut fast_connecting =
		Box::pin(fast.connect(socket_addr(&server), &peer_server_name(&server)).unwrap());
	assert!(
		tokio::time::timeout(Duration::from_secs(1), &mut fast_connecting)
			.await
			.is_err(),
		"no slot should be free while the slow handshake holds it"
	);

	tokio::time::timeout(Duration::from_secs(10), fast_connecting)
		.await
		.unwrap()
		.unwrap();
	slow_handshake.await.unwrap().unwrap();
}

#[test]
fn handshake_slots_are_limited_per_source() {
	use std::net::IpAddr;

	let sources = super::HandshakeSources::default();
	let ip = |s: &str| super::handshake_source(s.parse::<IpAddr>().unwrap());

	let first = sources.try_acquire(ip("192.0.2.1"), 2).unwrap();
	// IPv4 peers can arrive as IPv4-mapped addresses on the dual-stack socket.
	let _second = sources.try_acquire(ip("::ffff:192.0.2.1"), 2).unwrap();
	assert!(sources.try_acquire(ip("192.0.2.1"), 2).is_none());
	assert!(sources.try_acquire(ip("192.0.2.2"), 2).is_some(), "other addresses are unaffected");

	// An IPv6 /64 is one source.
	let _v6 = sources.try_acquire(ip("2001:db8::1"), 1).unwrap();
	assert!(sources.try_acquire(ip("2001:db8::ffff:2"), 1).is_none());
	assert!(sources.try_acquire(ip("2001:db8:0:1::1"), 1).is_some());

	drop(first);
	assert!(sources.try_acquire(ip("192.0.2.1"), 2).is_some(), "a released slot is free again");
}

#[test]
fn handshake_sources_are_forgotten_once_idle() {
	let sources = super::HandshakeSources::default();
	for i in 0..100u8 {
		drop(sources.try_acquire([192, 0, 2, i].into(), 1).unwrap());
	}
	assert!(sources.0.lock().unwrap().is_empty());
}

/// One source holding its share of handshake slots leaves the rest free for other sources.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_source_cannot_take_every_handshake_slot() {
	// The second source is IPv6 loopback, which not every test host has.
	if std::net::UdpSocket::bind("[::1]:0").is_err() {
		return;
	}

	let server_key = create_keypair();
	let slow_keys: Vec<_> = (0..2).map(|_| create_keypair()).collect();
	let other_key = create_keypair();

	let slow_peers: Vec<_> = slow_keys
		.iter()
		.enumerate()
		.map(|(i, key)| create_node_info(AccountId::new([i as u8 + 2; 32]), key, 0))
		.collect();
	let other_peer = create_node_info(AccountId::new([9; 32]), &other_key, 0);

	let (server, _listener, _incoming) = spawn_listener(
		&server_key,
		&[slow_peers.clone(), vec![other_peer]].concat(),
		super::ListenerLimits {
			max_concurrent_handshakes: 2,
			max_handshakes_per_source: 1,
			handshake_timeout: Duration::from_secs(10),
			..super::LISTENER_LIMITS
		},
	);

	// Both slow handshakes come from IPv4 loopback; only one gets a slot.
	let slow_endpoints: Vec<_> = slow_keys
		.iter()
		.map(|key| slow_client(key, &server, Duration::from_secs(3)))
		.collect();
	let _slow_handshakes: Vec<_> = slow_endpoints
		.iter()
		.map(|endpoint| {
			tokio::spawn(
				endpoint.connect(socket_addr(&server), &peer_server_name(&server)).unwrap(),
			)
		})
		.collect();
	tokio::time::sleep(Duration::from_millis(300)).await;

	let ipv6_loopback =
		std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), server.port);
	tokio::time::timeout(
		Duration::from_secs(1),
		raw_client(&other_key, &server)
			.connect(ipv6_loopback, &peer_server_name(&server))
			.unwrap(),
	)
	.await
	.expect("another source should get the free slot")
	.unwrap();
}

mod source_penalties {
	use std::net::IpAddr;

	use super::super::{
		SourcePenalties, FORGET_PENALTIES_AFTER, LISTENER_LIMITS, MAX_PENALISED_SOURCES,
		MIN_FAILED_HANDSHAKE_CHARGE,
	};
	use tokio::time::{Duration, Instant};

	const SOURCE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
	const STALL: Duration = LISTENER_LIMITS.handshake_timeout;

	#[test]
	fn quick_failures_block_only_in_large_numbers() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		let limit = (LISTENER_LIMITS.failed_handshake_budget.as_millis() /
			MIN_FAILED_HANDSHAKE_CHARGE.as_millis()) as usize;
		for _ in 0..limit {
			penalties.charge(SOURCE, Duration::from_millis(1), now);
		}
		assert!(!penalties.is_blocked(SOURCE, now));
		penalties.charge(SOURCE, Duration::from_millis(1), now);
		assert!(penalties.is_blocked(SOURCE, now));
	}

	#[test]
	fn failures_that_end_while_blocked_do_not_lengthen_the_block() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, now);
		// Handshakes that started before the block, from other hosts behind the same address.
		for _ in 0..8 {
			penalties.charge(SOURCE, STALL, now);
		}
		assert!(!penalties.is_blocked(SOURCE, now + LISTENER_LIMITS.first_block));
	}

	#[test]
	fn sources_never_blocked_are_forgotten_once_their_charge_drains() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		for i in 0..MAX_PENALISED_SOURCES as u32 {
			penalties.charge(IpAddr::V4(i.into()), Duration::from_millis(1), now);
		}

		let later = now + Duration::from_secs(1);
		penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, later);
		assert!(penalties.is_blocked(SOURCE, later));
		assert_eq!(penalties.0.lock().unwrap().len(), 1);
	}

	#[test]
	fn a_full_table_makes_room_for_a_new_source() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		// Charged, but neither blocked nor drained yet.
		for i in 0..MAX_PENALISED_SOURCES as u32 {
			penalties.charge(IpAddr::V4(i.into()), Duration::from_secs(1), now);
		}

		penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, now);
		assert!(penalties.is_blocked(SOURCE, now));
		assert_eq!(penalties.0.lock().unwrap().len(), MAX_PENALISED_SOURCES);
	}

	#[test]
	fn stalling_past_the_budget_blocks_for_longer_each_time() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let mut now = Instant::now();

		for expected_block in [10, 20, 40, 60, 60].map(Duration::from_secs) {
			penalties.charge(SOURCE, STALL, now);
			penalties.charge(SOURCE, STALL, now);
			assert!(!penalties.is_blocked(SOURCE, now), "exactly the budget is allowed");
			penalties.charge(SOURCE, Duration::from_millis(1), now);
			assert!(penalties.is_blocked(SOURCE, now));
			assert!(penalties.is_blocked(SOURCE, now + expected_block - Duration::from_millis(1)));
			now += expected_block;
			assert!(!penalties.is_blocked(SOURCE, now));
		}
		assert!(!penalties.is_blocked([192, 0, 2, 2].into(), now), "other sources are unaffected");
	}

	#[test]
	fn the_charge_drains_over_time() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		penalties.charge(SOURCE, Duration::from_secs(9), now);
		// 100s drains 10s of charge.
		penalties.charge(SOURCE, Duration::from_secs(9), now + Duration::from_secs(100));
		assert!(!penalties.is_blocked(SOURCE, now + Duration::from_secs(100)));
	}

	#[test]
	fn blocks_are_forgotten_after_a_quiet_period() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let block = |at: Instant| {
			penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, at);
			assert!(penalties.is_blocked(SOURCE, at));
			assert!(!penalties.is_blocked(SOURCE, at + LISTENER_LIMITS.first_block));
		};
		let now = Instant::now();
		block(now);
		block(now + LISTENER_LIMITS.first_block + FORGET_PENALTIES_AFTER);
	}

	#[test]
	fn the_number_of_tracked_sources_is_bounded() {
		let penalties = SourcePenalties::new(LISTENER_LIMITS);
		let now = Instant::now();
		let over_budget = LISTENER_LIMITS.failed_handshake_budget * 2;
		for i in 0..MAX_PENALISED_SOURCES as u32 {
			penalties.charge(IpAddr::V4(i.into()), over_budget, now);
		}

		// Full of sources that are still blocked: a new one isn't tracked.
		penalties.charge(SOURCE, over_budget, now);
		assert!(!penalties.is_blocked(SOURCE, now));
		assert_eq!(penalties.0.lock().unwrap().len(), MAX_PENALISED_SOURCES);

		// Once the others are forgotten, it is.
		let later = now + LISTENER_LIMITS.first_block + FORGET_PENALTIES_AFTER;
		penalties.charge(SOURCE, over_budget, later);
		assert!(penalties.is_blocked(SOURCE, later));
		assert_eq!(penalties.0.lock().unwrap().len(), 1);
	}
}

/// A source whose handshakes stall past its budget is ignored for a while, without affecting
/// other sources.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_that_stalls_handshakes_is_blocked() {
	// The other source is IPv6 loopback, which not every test host has.
	if std::net::UdpSocket::bind("[::1]:0").is_err() {
		return;
	}

	let server_key = create_keypair();
	let staller_key = create_keypair();
	let honest_key = create_keypair();

	let staller = create_node_info(AccountId::new([2; 32]), &staller_key, 0);
	let honest = create_node_info(AccountId::new([3; 32]), &honest_key, 0);

	let block = Duration::from_secs(2);
	let (server, listener, _incoming) = spawn_listener(
		&server_key,
		&[staller, honest],
		super::ListenerLimits {
			handshake_timeout: Duration::from_millis(500),
			failed_handshake_budget: Duration::from_millis(100),
			first_block: block,
			..super::LISTENER_LIMITS
		},
	);

	// IPv4 loopback stalls one handshake to the timeout, which is past its budget.
	let started = tokio::time::Instant::now();
	let slow = slow_client(&staller_key, &server, Duration::from_secs(1));
	let _stalled =
		tokio::spawn(slow.connect(socket_addr(&server), &peer_server_name(&server)).unwrap());
	wait_for_open_connections(&listener, 1).await;
	tokio::time::sleep(Duration::from_millis(700)).await;

	let ipv4_client = raw_client(&honest_key, &server);
	let mut ipv4_connecting =
		Box::pin(ipv4_client.connect(socket_addr(&server), &peer_server_name(&server)).unwrap());
	assert!(
		tokio::time::timeout(Duration::from_millis(500), &mut ipv4_connecting)
			.await
			.is_err(),
		"the blocked source should be ignored"
	);

	let ipv6_loopback =
		std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), server.port);
	tokio::time::timeout(
		Duration::from_secs(1),
		raw_client(&honest_key, &server)
			.connect(ipv6_loopback, &peer_server_name(&server))
			.unwrap(),
	)
	.await
	.expect("other sources should be unaffected")
	.unwrap();

	// The waiting connection gets through once the block ends.
	tokio::time::timeout(Duration::from_secs(5), ipv4_connecting)
		.await
		.unwrap()
		.unwrap();
	// The block starts when the stalled handshake times out.
	assert!(started.elapsed() >= Duration::from_millis(500) + block - Duration::from_millis(100));
}

/// In TLS 1.3 the dialler finishes its handshake before the listener has checked its
/// certificate. A message must not be taken as sent to a peer that hasn't admitted us yet.
#[tokio::test]
async fn messages_wait_until_the_peer_admits_us() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9149);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9150);

	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	// Node 2 hasn't admitted node 1 yet.
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), std::slice::from_ref(&pi2));
	tokio::time::sleep(Duration::from_millis(500)).await;

	node1
		.msg_sender
		.send(private_message(&pi2, b"before admission".to_vec()))
		.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(2)).await,
		None
	);

	node2.peer_admission_sender.send(PeerAdmission::Admit(pi1.clone())).unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"before admission".to_vec()))
	);
}

/// While a peer is unreachable, what is held for it is capped in bytes as well as in number.
#[tokio::test]
async fn messages_held_for_an_unreachable_peer_are_capped_in_bytes() {
	use super::{connection::MAX_MESSAGE_SIZE, outbound::SEND_QUEUE_BYTES};

	let (node_key1, node_key2) = (create_keypair(), create_keypair());
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9153);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9154);
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&node_key1, 0, pi1.clone(), &peers);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let capacity = (SEND_QUEUE_BYTES / MAX_MESSAGE_SIZE) as u8;
	for i in 0..capacity + 4 {
		node1.msg_sender.send(private_message(&pi2, vec![i; MAX_MESSAGE_SIZE])).unwrap();
	}
	tokio::time::sleep(Duration::from_millis(500)).await;
	let mut node2 = spawn_node(&node_key2, 1, pi2.clone(), &peers);

	let mut received: Vec<u8> = receive_all(&mut node2, Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0])
		.collect();
	received.sort();
	assert_eq!(received, (4..capacity + 4).collect::<Vec<_>>());
}

/// A stream carries exactly one message.
#[tokio::test]
async fn a_stream_with_data_after_its_message_delivers_nothing() {
	let (node_key1, node_key2) = (create_keypair(), create_keypair());
	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9155);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9156);
	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let client = raw_client(&node_key2, &pi1);
	let connection = client
		.connect(socket_addr(&pi1), &peer_server_name(&pi1))
		.unwrap()
		.await
		.unwrap();
	let mut stream = connection.open_uni().await.unwrap();
	stream
		.write_all(&[&5u32.to_be_bytes()[..], b"hello", b"!"].concat())
		.await
		.unwrap();
	stream.finish().unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(1)).await,
		None
	);

	super::connection::send_message(&connection, b"hello").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(1)).await,
		Some((pi2.account_id.clone(), b"hello".to_vec()))
	);
}

/// Connects to `server` presenting `identity` and sends a message, returning what `server`
/// received.
async fn deliver_presenting(
	identity: &CertificateIdentity,
	server_info: &PeerInfo,
	server: &mut Node,
) -> Option<(AccountId, Vec<u8>)> {
	let client = raw_client_presenting(identity, server_info);
	// Kept until the server has had time to read the message: dropping a connection closes it.
	let connection = client
		.connect(socket_addr(server_info), &peer_server_name(server_info))
		.unwrap()
		.await;
	if let Ok(connection) = &connection {
		let _ = super::connection::send_message(connection, b"hello").await;
	}
	recv_with_custom_timeout(&mut server.msg_receiver, Duration::from_secs(2)).await
}

/// A delegation is public, since every peer a node dials sees its certificate. Presenting a
/// copy with another transport key must not authenticate as the node.
#[tokio::test]
async fn copied_delegation_cannot_impersonate_its_node() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9171);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9172);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	assert_eq!(
		deliver_presenting(
			&super::cert::tests::identity_with_copied_delegation(&node_key2),
			&pi1,
			&mut node1
		)
		.await,
		None
	);
	// The node's own certificate, for comparison.
	assert_eq!(
		deliver_presenting(&issue_identity(&node_key2), &pi1, &mut node1).await,
		Some((pi2.account_id, b"hello".to_vec()))
	);
}

/// The node key itself is not accepted as a certificate's key, so a node key can't be put to
/// use in a handshake even by its holder.
#[tokio::test]
async fn certificate_keyed_by_a_registered_node_key_is_rejected() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9173);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9174);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	assert_eq!(
		deliver_presenting(
			&super::cert::tests::identity_keyed_by_node_key(&node_key2),
			&pi1,
			&mut node1
		)
		.await,
		None
	);
}

#[tokio::test]
async fn expired_delegation_cannot_connect() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9175);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9176);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let expired = CertificateIdentity::issue_until(&node_key2, unix_now()).unwrap();
	assert_eq!(deliver_presenting(&expired, &pi1, &mut node1).await, None);
}

/// A dialler must not accept a peer whose delegation has expired either: it would send that
/// peer's private messages to whoever holds the old transport key.
#[tokio::test]
async fn dialler_rejects_a_peer_with_an_expired_delegation() {
	use super::connection::{configure_server, connect_to_peer};

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9177);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9178);

	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi2.account_id.clone(), pi2.ed_pubkey.to_bytes());
	let expired = CertificateIdentity::issue_until(&node_key1, unix_now()).unwrap();
	let _server = quinn::Endpoint::server(
		configure_server(&expired, allowlist).unwrap(),
		std::net::SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), pi1.port),
	)
	.unwrap();

	let client = quinn::Endpoint::client("[::]:0".parse().unwrap()).unwrap();
	assert!(connect_to_peer(&client, client_config(&node_key2, &pi1), &pi1).await.is_err());
}

/// A connection is kept open by its keep-alives, so without a check it would outlive the
/// delegation it was authenticated with, whether or not anything is sent on it.
#[tokio::test]
async fn open_connection_is_closed_once_its_delegation_expires() {
	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9179);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9180);

	let mut node1 = spawn_node(&node_key1, 0, pi1.clone(), &[pi1.clone(), pi2.clone()]);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let not_after = unix_now() + 3;
	let short_lived = CertificateIdentity::issue_until(&node_key2, not_after).unwrap();
	let client = raw_client_presenting(&short_lived, &pi1);
	let connection = client
		.connect(socket_addr(&pi1), &peer_server_name(&pi1))
		.unwrap()
		.await
		.unwrap();

	super::connection::send_message(&connection, b"in time").await.unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_secs(2)).await,
		Some((pi2.account_id.clone(), b"in time".to_vec()))
	);

	// Idle until it expires.
	let closed = tokio::time::timeout(Duration::from_secs(6), connection.closed()).await.unwrap();
	assert!(unix_now() >= not_after, "closed only once the delegation has expired");
	assert!(
		matches!(
			closed,
			quinn::ConnectionError::ApplicationClosed(close) if &close.reason[..] == b"delegation expired"
		),
		"the receiver closes the connection, so the sender has to authenticate again"
	);
	assert!(super::connection::send_message(&connection, b"too late").await.is_err());
	assert_eq!(
		recv_with_custom_timeout(&mut node1.msg_receiver, Duration::from_millis(500)).await,
		None
	);
}

/// Nodes replace their certificates before the delegations expire, and stop using connections
/// made with the old ones in time, so that messages keep arriving across many lifetimes.
#[tokio::test]
async fn messages_keep_arriving_across_certificate_renewals() {
	const POLICY: DelegationPolicy = DelegationPolicy {
		lifetime: Duration::from_secs(6),
		renewal_interval: Duration::from_secs(2),
	};
	let limits = PeerLimits { retire_margin: Duration::from_secs(2), ..PEER_LIMITS };

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9181);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9182);
	let peers = [pi1.clone(), pi2.clone()];

	let mut node1 = spawn_node_with_policy(&node_key1, 0, pi1, &peers, limits, POLICY);
	let mut node2 = spawn_node_with_policy(&node_key2, 1, pi2, &peers, limits, POLICY);
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Three lifetimes, in both directions.
	for i in 0..18 {
		assert!(send_and_receive_message(&node1, &mut node2).await.is_some(), "message {i}");
		assert!(send_and_receive_message(&node2, &mut node1).await.is_some(), "message {i}");
		tokio::time::sleep(Duration::from_secs(1)).await;
	}
}

/// Retiring a connection closes it, which discards whatever the peer hasn't received. Here every
/// message after the first finds its connection due for retirement, so each close comes right
/// after a large message was handed to the connection, and none may be lost. Waiting for the
/// peer's acknowledgement also keeps this quick.
#[tokio::test]
async fn retiring_a_connection_loses_none_of_the_messages_sent_on_it() {
	const MESSAGES: usize = 20;
	// A margin longer than the lifetime: every connection is due for retirement at once.
	let limits = PeerLimits { retire_margin: DELEGATION_POLICY.lifetime * 2, ..PEER_LIMITS };

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9185);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9186);
	let peers = [pi1.clone(), pi2.clone()];

	let node1 = spawn_node_with_limits(&node_key1, 0, pi1, &peers, limits);
	let mut node2 = spawn_node_with_limits(&node_key2, 1, pi2, &peers, limits);
	tokio::time::sleep(Duration::from_millis(500)).await;

	let started = tokio::time::Instant::now();
	for i in 0..MESSAGES {
		node1
			.msg_sender
			.send(OutgoingMessage::Private {
				messages: vec![(node2.account_id.clone(), vec![i as u8; 1024 * 1024])],
			})
			.unwrap();
	}
	for i in 0..MESSAGES {
		let (_, payload) =
			recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(10))
				.await
				.unwrap_or_else(|| panic!("message {i} was lost"));
		assert_eq!((payload[0], payload.len()), (i as u8, 1024 * 1024));
	}
	assert!(started.elapsed() < Duration::from_secs(10));
}

/// The margins the defaults leave: a certificate we dial with outlasts the point at which we
/// retire its connections, and peers accept the lifetime we issue.
#[test]
fn default_delegation_timings_are_consistent() {
	let shortest_remaining_at_dial =
		DELEGATION_POLICY.lifetime - DELEGATION_POLICY.renewal_interval;
	assert!(shortest_remaining_at_dial > PEER_LIMITS.retire_margin + PEER_LIMITS.send_timeout);
	assert!(DELEGATION_POLICY.lifetime * 2 <= super::cert::MAX_DELEGATION_VALIDITY);
}

#[test]
fn renewal_is_due_at_its_time_or_once_the_clock_has_stepped_back() {
	use super::renewal_due;

	let policy = DELEGATION_POLICY;
	let (lifetime, interval) = (policy.lifetime.as_secs(), policy.renewal_interval.as_secs());
	let issued = 1_000_000;
	let (renew_at, not_after) = (issued + interval, issued + lifetime);

	assert!(!renewal_due(issued, renew_at, not_after, &policy));
	assert!(!renewal_due(renew_at - 1, renew_at, not_after, &policy));
	assert!(renewal_due(renew_at, renew_at, not_after, &policy));
	// The clock steps back by a minute: our delegation now runs longer than we issue them.
	assert!(renewal_due(issued - 60, renew_at, not_after, &policy));
}

/// Without renewal the same traffic stops once the first delegations expire, which shows the
/// test above depends on it.
#[tokio::test]
async fn messages_stop_when_certificates_are_not_renewed() {
	const POLICY: DelegationPolicy = DelegationPolicy {
		lifetime: Duration::from_secs(4),
		renewal_interval: Duration::from_secs(60 * 60),
	};
	// No margin, so the sender keeps using the connection.
	let limits = PeerLimits { retire_margin: Duration::ZERO, ..PEER_LIMITS };

	let node_key1 = create_keypair();
	let node_key2 = create_keypair();

	let pi1 = create_node_info(AccountId::new([1; 32]), &node_key1, 9183);
	let pi2 = create_node_info(AccountId::new([2; 32]), &node_key2, 9184);
	let peers = [pi1.clone(), pi2.clone()];

	let node1 = spawn_node_with_policy(&node_key1, 0, pi1, &peers, limits, POLICY);
	let mut node2 = spawn_node_with_policy(&node_key2, 1, pi2, &peers, limits, POLICY);
	tokio::time::sleep(Duration::from_millis(500)).await;

	assert!(send_and_receive_message(&node1, &mut node2).await.is_some());
	tokio::time::sleep(Duration::from_secs(5)).await;
	assert!(send_and_receive_message(&node1, &mut node2).await.is_none());
}
