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

use std::{net::SocketAddr, sync::Arc, time::Duration};

use cf_utilities::Port;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use sp_core::ed25519::Public;
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	sync::mpsc::UnboundedSender,
};
use tracing::{info_span, Instrument};

use super::{
	connection::{
		connect_to_peer, try_bind_listener, write_message, OutgoingStream, TlsConfigs,
		FRAME_READ_TIMEOUT,
	},
	outbound::{PeerLimits, MAX_PENDING_MESSAGES, PEER_LIMITS},
	start_with_limits, PeerAdmission, PeerInfo,
};
use crate::{
	fair_channel::{fair_channel, testing::recv_with_custom_timeout, FairReceiver},
	handshake_limits::{ListenerLimits, LISTENER_LIMITS},
	message::{AccountId, MAX_MESSAGE_SIZE},
	tls::{
		auth::AllowlistVerifier,
		cert::{unix_now, CertificateIdentity, DelegationPolicy, DELEGATION_POLICY},
	},
	OutgoingMessage, P2PKey, INCOMING_MESSAGE_PER_PEER_LIMIT,
};

const RECEIVE_TIMEOUT: Duration = Duration::from_secs(2);

fn create_keypair() -> SigningKey {
	SigningKey::generate(&mut OsRng)
}

fn create_node_info(id: u8, node_key: &SigningKey, port: Port) -> PeerInfo {
	let ip = std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped();
	let pubkey = Public::from(node_key.verifying_key().to_bytes());
	PeerInfo::new(AccountId::new([id; 32]), pubkey, ip, port).unwrap()
}

fn socket_addr(peer: &PeerInfo) -> SocketAddr {
	SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), peer.port)
}

struct Node {
	msg_sender: UnboundedSender<OutgoingMessage>,
	peer_admission_sender: UnboundedSender<PeerAdmission>,
	msg_receiver: FairReceiver<AccountId, Vec<u8>>,
	// Dropping the node shuts the transport down and releases its port.
	_shutdown_sender: tokio::sync::oneshot::Sender<()>,
}

impl Node {
	fn send(&self, to: &PeerInfo, payload: Vec<u8>) {
		self.msg_sender
			.send(OutgoingMessage::Private { messages: vec![(to.account_id.clone(), payload)] })
			.unwrap();
	}

	async fn recv(&mut self) -> Option<(AccountId, Vec<u8>)> {
		recv_with_custom_timeout(&mut self.msg_receiver, RECEIVE_TIMEOUT).await
	}

	/// Everything received within `timeout` of the previous message.
	async fn receive_all(&mut self, timeout: Duration) -> Vec<(AccountId, Vec<u8>)> {
		let mut received = Vec::new();
		while let Some(message) = recv_with_custom_timeout(&mut self.msg_receiver, timeout).await {
			received.push(message);
		}
		received
	}
}

struct Config {
	peer_limits: PeerLimits,
	listener_limits: ListenerLimits,
	delegation_policy: DelegationPolicy,
}

const DEFAULTS: Config = Config {
	peer_limits: PEER_LIMITS,
	listener_limits: LISTENER_LIMITS,
	delegation_policy: DELEGATION_POLICY,
};

fn spawn_node(key: &SigningKey, us: &PeerInfo, peers: &[PeerInfo]) -> Node {
	spawn_node_with(key, us, peers, DEFAULTS)
}

fn spawn_node_with(key: &SigningKey, us: &PeerInfo, peers: &[PeerInfo], config: Config) -> Node {
	let (incoming_message_sender, msg_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	let (msg_sender, outgoing_message_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let admitted = peers.iter().filter(|peer| peer.account_id != us.account_id).cloned().collect();
	tokio::spawn(
		start_with_limits(
			P2PKey::new(key.as_bytes()),
			us.port,
			admitted,
			incoming_message_sender,
			outgoing_message_receiver,
			peer_admission_receiver,
			shutdown_receiver,
			config.peer_limits,
			config.listener_limits,
			config.delegation_policy,
		)
		.instrument(info_span!("node", port = us.port)),
	);
	Node { msg_sender, peer_admission_sender, msg_receiver, _shutdown_sender: shutdown_sender }
}

/// Give the nodes' listeners time to start.
async fn settle() {
	tokio::time::sleep(Duration::from_millis(200)).await;
}

fn issue_identity(node_key: &SigningKey) -> CertificateIdentity {
	CertificateIdentity::issue(node_key, DELEGATION_POLICY.lifetime).unwrap()
}

/// The configurations a client presenting `identity` dials `server` with.
fn client_configs(identity: &CertificateIdentity, server: &PeerInfo) -> TlsConfigs {
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(server.account_id.clone(), server.ed_pubkey.to_bytes());
	TlsConfigs::new(identity, allowlist).unwrap()
}

/// Dial `server` as a node presenting `identity` would.
async fn dial_presenting(
	identity: &CertificateIdentity,
	server: &PeerInfo,
) -> anyhow::Result<OutgoingStream> {
	connect_to_peer(client_configs(identity, server).client, server)
		.await
		.map(|(stream, _)| stream)
		.map_err(anyhow::Error::from)
}

/// Whether `server` gets a message from a client presenting `identity`.
async fn delivers_presenting(
	identity: &CertificateIdentity,
	server_info: &PeerInfo,
	server: &mut Node,
) -> bool {
	// Kept until the server has had time to read the message.
	let _stream = match dial_presenting(identity, server_info).await {
		Ok(mut stream) => {
			let _ = write_message(&mut stream, b"hello").await;
			Some(stream)
		},
		Err(_) => None,
	};
	server.recv().await.is_some()
}

/// Whether the other side closes `stream` within `timeout`.
async fn closed_within(stream: &mut (impl AsyncReadExt + Unpin), timeout: Duration) -> bool {
	let mut buf = [0u8; 64];
	tokio::time::timeout(timeout, async {
		loop {
			match stream.read(&mut buf).await {
				Ok(0) | Err(_) => return,
				Ok(_) => {},
			}
		}
	})
	.await
	.is_ok()
}

#[tokio::test]
async fn messages_are_delivered_both_ways() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10101), create_node_info(2, &key2, 10102));
	let peers = [pi1.clone(), pi2.clone()];
	let mut node1 = spawn_node(&key1, &pi1, &peers);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	node1.send(&pi2, b"one to two".to_vec());
	node2.send(&pi1, b"two to one".to_vec());
	assert_eq!(node2.recv().await, Some((pi1.account_id.clone(), b"one to two".to_vec())));
	assert_eq!(node1.recv().await, Some((pi2.account_id.clone(), b"two to one".to_vec())));
}

#[tokio::test]
async fn broadcast_reaches_every_recipient() {
	let keys: Vec<_> = (0..3).map(|_| create_keypair()).collect();
	let infos: Vec<_> = keys
		.iter()
		.enumerate()
		.map(|(i, key)| create_node_info(i as u8 + 1, key, 10103 + i as u16))
		.collect();
	let mut nodes: Vec<_> =
		keys.iter().zip(&infos).map(|(key, us)| spawn_node(key, us, &infos)).collect();
	settle().await;

	nodes[0]
		.msg_sender
		.send(OutgoingMessage::Broadcast {
			recipients: vec![infos[1].account_id.clone(), infos[2].account_id.clone()],
			payload: b"to all".to_vec(),
		})
		.unwrap();
	for node in &mut nodes[1..] {
		assert_eq!(node.recv().await, Some((infos[0].account_id.clone(), b"to all".to_vec())));
	}
}

/// A connection carries one sender's messages in order, whatever their sizes.
#[tokio::test]
async fn messages_from_one_sender_arrive_in_order() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10106), create_node_info(2, &key2, 10107));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	// Connect first: until then, only the most recent messages are held.
	node1.send(&pi2, b"connect".to_vec());
	assert!(node2.recv().await.is_some());

	let size = |i: usize| if i.is_multiple_of(10) { 512 * 1024 } else { 16 + i };
	for i in 0..100 {
		node1.send(&pi2, vec![i as u8; size(i)]);
	}
	for i in 0..100 {
		let (_, payload) = node2.recv().await.unwrap_or_else(|| panic!("message {i} missing"));
		assert_eq!((payload[0], payload.len()), (i as u8, size(i)), "message {i}");
	}
}

#[tokio::test]
async fn a_message_of_the_maximum_size_is_delivered_and_a_larger_one_is_not() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10108), create_node_info(2, &key2, 10109));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	node1.send(&pi2, vec![1; MAX_MESSAGE_SIZE + 1]);
	node1.send(&pi2, vec![2; MAX_MESSAGE_SIZE]);
	let received = node2.receive_all(RECEIVE_TIMEOUT).await;
	assert_eq!(received.len(), 1);
	assert_eq!(received[0].1, vec![2; MAX_MESSAGE_SIZE]);
}

/// A frame announcing more than the maximum is refused before its payload is read.
#[tokio::test]
async fn a_peer_announcing_an_oversized_message_is_cut_off() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10110), create_node_info(2, &key2, 10111));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let mut stream = dial_presenting(&issue_identity(&key2), &pi1).await.unwrap();
	stream.write_all(&(MAX_MESSAGE_SIZE as u32 + 1).to_be_bytes()).await.unwrap();
	stream.flush().await.unwrap();
	assert!(closed_within(&mut stream, RECEIVE_TIMEOUT).await);
	assert_eq!(node1.recv().await, None);
}

#[tokio::test]
async fn a_message_to_a_peer_that_starts_later_is_delivered() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10112), create_node_info(2, &key2, 10113));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	settle().await;

	node1.send(&pi2, b"early".to_vec());
	tokio::time::sleep(Duration::from_millis(600)).await;
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"early".to_vec()))
	);
}

/// In TLS 1.3 the dialler finishes its handshake before the listener has checked its
/// certificate. A message must not be taken as sent to a peer that hasn't admitted us yet.
#[tokio::test]
async fn messages_wait_until_the_peer_admits_us() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10114), create_node_info(2, &key2, 10115));
	let node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	// Node 2 hasn't admitted node 1 yet.
	let mut node2 = spawn_node(&key2, &pi2, std::slice::from_ref(&pi2));
	settle().await;

	node1.send(&pi2, b"before admission".to_vec());
	assert_eq!(node2.recv().await, None);

	node2.peer_admission_sender.send(PeerAdmission::Admit(pi1.clone())).unwrap();
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"before admission".to_vec()))
	);
}

#[tokio::test]
async fn the_first_message_after_a_peer_restarts_is_delivered() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10116), create_node_info(2, &key2, 10117));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	node1.send(&pi2, b"first".to_vec());
	assert!(node2.recv().await.is_some());

	drop(node2);
	settle().await;
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	node1.send(&pi2, b"after restart".to_vec());
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"after restart".to_vec()))
	);
}

#[tokio::test]
async fn an_evicted_or_rotated_peer_is_cut_off_and_must_authenticate_again() {
	let (key1, key2, key2_rotated) = (create_keypair(), create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10118), create_node_info(2, &key2, 10119));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let mut stream = dial_presenting(&issue_identity(&key2), &pi1).await.unwrap();
	write_message(&mut stream, b"admitted").await.unwrap();
	assert!(node1.recv().await.is_some());

	// A rotated key closes the connection made with the old one.
	let pi2_rotated = create_node_info(2, &key2_rotated, pi2.port);
	node1
		.peer_admission_sender
		.send(PeerAdmission::Admit(pi2_rotated.clone()))
		.unwrap();
	assert!(closed_within(&mut stream, RECEIVE_TIMEOUT).await);
	assert!(dial_presenting(&issue_identity(&key2), &pi1).await.is_err());

	let mut stream = dial_presenting(&issue_identity(&key2_rotated), &pi1).await.unwrap();
	write_message(&mut stream, b"rotated").await.unwrap();
	assert!(node1.recv().await.is_some());

	node1
		.peer_admission_sender
		.send(PeerAdmission::Evict(pi2.account_id.clone()))
		.unwrap();
	assert!(closed_within(&mut stream, RECEIVE_TIMEOUT).await);
	assert!(dial_presenting(&issue_identity(&key2_rotated), &pi1).await.is_err());
}

#[tokio::test]
async fn a_different_admitted_peer_at_the_address_is_not_sent_to() {
	let (key1, key2, key3) = (create_keypair(), create_keypair(), create_keypair());
	let pi1 = create_node_info(1, &key1, 10120);
	let pi2 = create_node_info(2, &key2, 10121);
	// Node 3 is registered at node 2's address.
	let pi3 = create_node_info(3, &key3, pi2.port);
	let peers = [pi1.clone(), pi2.clone(), pi3.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	node1.send(&pi3, b"for node 3".to_vec());
	assert_eq!(node2.recv().await, None);
}

#[tokio::test]
async fn idle_connections_are_closed_and_redialled_on_demand() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10122), create_node_info(2, &key2, 10123));
	let peers = [pi1.clone(), pi2.clone()];
	let config = Config {
		peer_limits: PeerLimits { max_inactivity: Duration::from_millis(500), ..PEER_LIMITS },
		..DEFAULTS
	};
	let node1 = spawn_node_with(&key1, &pi1, &peers, config);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	for i in 0..3u8 {
		node1.send(&pi2, vec![i]);
		assert_eq!(node2.recv().await, Some((pi1.account_id.clone(), vec![i])));
		tokio::time::sleep(Duration::from_secs(1)).await;
	}
}

/// A peer whose address accepts TCP connections but never completes a handshake holds up only
/// the messages to it.
#[tokio::test]
async fn an_unresponsive_peer_does_not_hold_up_messages_to_others() {
	let (key1, key2, key3) = (create_keypair(), create_keypair(), create_keypair());
	let pi1 = create_node_info(1, &key1, 10124);
	let pi2 = create_node_info(2, &key2, 10125);
	let pi3 = create_node_info(3, &key3, 10126);
	let peers = [pi1.clone(), pi2.clone(), pi3.clone()];
	let _unresponsive = TcpListener::bind(socket_addr(&pi2)).await.unwrap();
	let node1 = spawn_node(&key1, &pi1, &peers);
	let mut node3 = spawn_node(&key3, &pi3, &peers);
	settle().await;

	node1.send(&pi2, b"stuck".to_vec());
	node1.send(&pi3, b"through".to_vec());
	assert_eq!(node3.recv().await, Some((pi1.account_id.clone(), b"through".to_vec())));
}

/// A peer that stalls part-way through a message holds up only its own connection.
#[tokio::test]
async fn a_peer_stalling_mid_message_does_not_hold_up_others() {
	let (key1, key2, key3) = (create_keypair(), create_keypair(), create_keypair());
	let pi1 = create_node_info(1, &key1, 10127);
	let pi2 = create_node_info(2, &key2, 10128);
	let pi3 = create_node_info(3, &key3, 10129);
	let peers = [pi1.clone(), pi2.clone(), pi3.clone()];
	let mut node1 = spawn_node(&key1, &pi1, &peers);
	let node3 = spawn_node(&key3, &pi3, &peers);
	settle().await;

	let mut stalled = dial_presenting(&issue_identity(&key2), &pi1).await.unwrap();
	stalled.write_all(&[0, 0, 1]).await.unwrap();
	stalled.flush().await.unwrap();

	node3.send(&pi1, b"through".to_vec());
	assert_eq!(node1.recv().await, Some((pi3.account_id.clone(), b"through".to_vec())));
	assert!(FRAME_READ_TIMEOUT > RECEIVE_TIMEOUT, "the stalled message is still being waited for");
}

#[tokio::test]
async fn messages_to_an_unreachable_peer_past_the_pending_limit_drop_the_oldest() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10130), create_node_info(2, &key2, 10131));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	settle().await;

	let total = MAX_PENDING_MESSAGES + 10;
	for i in 0..total {
		node1.send(&pi2, vec![i as u8]);
	}
	settle().await;
	let mut node2 = spawn_node(&key2, &pi2, &peers);

	let received: Vec<_> = node2
		.receive_all(Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0] as usize)
		.collect();
	assert_eq!(received, (total - MAX_PENDING_MESSAGES..total).collect::<Vec<_>>());
}

/// While a peer is unreachable, what is held for it is capped in bytes as well as in number.
#[tokio::test]
async fn messages_to_an_unreachable_peer_are_capped_in_bytes() {
	use super::outbound::SEND_QUEUE_BYTES;

	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10158), create_node_info(2, &key2, 10159));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);
	settle().await;

	let capacity = SEND_QUEUE_BYTES / MAX_MESSAGE_SIZE;
	assert!(capacity + 4 < MAX_PENDING_MESSAGES, "the byte cap is the one that applies");
	for i in 0..capacity + 4 {
		node1.send(&pi2, vec![i as u8; MAX_MESSAGE_SIZE]);
	}
	settle().await;
	let mut node2 = spawn_node(&key2, &pi2, &peers);

	let received: Vec<_> = node2
		.receive_all(Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0] as usize)
		.collect();
	assert_eq!(received, (4..capacity + 4).collect::<Vec<_>>());
}

/// Inbound connections are closed by the time the transport has stopped, so a peer redials the
/// transport that replaces it straight away.
#[tokio::test]
async fn shutdown_closes_inbound_connections_before_returning() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10160), create_node_info(2, &key2, 10161));
	let (incoming_message_sender, _msg_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
	let (_msg_sender, outgoing_message_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (_peer_admission_sender, peer_admission_receiver) = tokio::sync::mpsc::unbounded_channel();
	let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
	let transport = tokio::spawn(start_with_limits(
		P2PKey::new(key1.as_bytes()),
		pi1.port,
		vec![pi2.clone()],
		incoming_message_sender,
		outgoing_message_receiver,
		peer_admission_receiver,
		shutdown_receiver,
		PEER_LIMITS,
		LISTENER_LIMITS,
		DELEGATION_POLICY,
	));
	settle().await;

	let mut stream = dial_presenting(&issue_identity(&key2), &pi1).await.unwrap();
	shutdown_sender.send(()).unwrap();
	transport.await.unwrap().unwrap();
	assert!(closed_within(&mut stream, Duration::from_millis(100)).await);
}

#[tokio::test]
async fn shutdown_releases_the_port() {
	let key = create_keypair();
	let pi = create_node_info(1, &key, 10132);
	let node = spawn_node(&key, &pi, std::slice::from_ref(&pi));
	settle().await;
	assert!(try_bind_listener(pi.port).is_err(), "the transport holds the port");

	drop(node);
	settle().await;
	drop(try_bind_listener(pi.port).expect("the port is free again"));
}

/// ZMQ uses the same TCP port, so a switch in either direction must find it free.
#[tokio::test]
async fn the_port_can_switch_between_zmq_and_tcp() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10133), create_node_info(2, &key2, 10134));
	let peers = [pi1.clone(), pi2.clone()];

	let spawn_zmq = |key: &SigningKey, us: &PeerInfo| {
		let (incoming_message_sender, msg_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (msg_sender, outgoing_message_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (peer_admission_sender, peer_admission_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
		tokio::spawn(crate::zmq::start(
			P2PKey::new(key.as_bytes()),
			us.port,
			peers.iter().filter(|peer| peer.account_id != us.account_id).cloned().collect(),
			incoming_message_sender,
			outgoing_message_receiver,
			peer_admission_receiver,
			shutdown_receiver,
		));
		Node { msg_sender, peer_admission_sender, msg_receiver, _shutdown_sender: shutdown_sender }
	};

	for round in 0..2u8 {
		let (node1, mut node2) = (spawn_zmq(&key1, &pi1), spawn_zmq(&key2, &pi2));
		settle().await;
		node1.send(&pi2, vec![round, 0]);
		assert_eq!(
			recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
			Some((pi1.account_id.clone(), vec![round, 0])),
			"ZMQ, round {round}"
		);
		drop((node1, node2));
		settle().await;

		let (node1, mut node2) = (spawn_node(&key1, &pi1, &peers), spawn_node(&key2, &pi2, &peers));
		settle().await;
		node1.send(&pi2, vec![round, 1]);
		assert_eq!(
			recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
			Some((pi1.account_id.clone(), vec![round, 1])),
			"TCP, round {round}"
		);
		drop((node1, node2));
		settle().await;
	}
}

/// What a ZMQ peer sends first: a ZMTP greeting.
const ZMTP_GREETING: [u8; 10] = [0xff, 0, 0, 0, 0, 0, 0, 0, 1, 0x7f];

/// During a switch, peers still on ZMQ dial the TLS listener. They fail fast, and however often
/// they retry, the source isn't blocked: honest peers mid-switch at the same address must still
/// get through once they have switched.
#[tokio::test]
async fn zmq_peers_dialling_mid_switch_fail_fast_without_blocking_their_source() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10135), create_node_info(2, &key2, 10136));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let started = tokio::time::Instant::now();
	for _ in 0..200 {
		let mut zmq_peer = TcpStream::connect(socket_addr(&pi1)).await.unwrap();
		zmq_peer.write_all(&ZMTP_GREETING).await.unwrap();
		assert!(closed_within(&mut zmq_peer, Duration::from_secs(1)).await);
	}
	assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());

	assert!(delivers_presenting(&issue_identity(&key2), &pi1, &mut node1).await);
}

/// The reverse: a node that has switched dialling a peer still on ZMQ fails, and gets through
/// once the peer has switched too.
#[tokio::test]
async fn dialling_a_peer_still_on_zmq_fails_until_it_switches() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10137), create_node_info(2, &key2, 10138));
	let peers = [pi1.clone(), pi2.clone()];
	let node1 = spawn_node(&key1, &pi1, &peers);

	// Stands in for ZMQ: answers a connection with its greeting and waits for one.
	let zmq_listener = TcpListener::bind(socket_addr(&pi2)).await.unwrap();
	let zmq_peer = tokio::spawn(async move {
		let mut connections = Vec::new();
		while let Ok((mut stream, _)) = zmq_listener.accept().await {
			let _ = stream.write_all(&ZMTP_GREETING).await;
			connections.push(stream);
		}
	});
	settle().await;

	node1.send(&pi2, b"after the switch".to_vec());
	tokio::time::sleep(Duration::from_millis(500)).await;
	zmq_peer.abort();
	let _ = zmq_peer.await;

	let mut node2 = spawn_node(&key2, &pi2, &peers);
	assert_eq!(
		recv_with_custom_timeout(&mut node2.msg_receiver, Duration::from_secs(5)).await,
		Some((pi1.account_id.clone(), b"after the switch".to_vec()))
	);
}

#[tokio::test]
async fn a_tls_1_2_client_is_refused() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10139), create_node_info(2, &key2, 10140));
	let _node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let identity = issue_identity(&key2);
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi1.account_id.clone(), pi1.ed_pubkey.to_bytes());
	let tls12 = rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS12])
		.dangerous()
		.with_custom_certificate_verifier(allowlist)
		.with_client_auth_cert(vec![identity.cert_der.clone()], identity.key_der.clone_key())
		.unwrap();
	let tcp = TcpStream::connect(socket_addr(&pi1)).await.unwrap();
	let error = tokio_rustls::TlsConnector::from(Arc::new(tls12))
		.connect(crate::tls::auth::server_name_for(&pi1.ed_pubkey.to_bytes()), tcp)
		.await
		.unwrap_err();
	// Refused when the version is negotiated, before the verifier, which also refuses TLS 1.2
	// signatures, comes into it.
	assert_eq!(
		error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()),
		Some(&rustls::Error::AlertReceived(rustls::AlertDescription::ProtocolVersion)),
		"{error}"
	);
}

#[tokio::test]
async fn a_stalled_handshake_is_dropped() {
	let key1 = create_keypair();
	let pi1 = create_node_info(1, &key1, 10141);
	let config = Config {
		listener_limits: ListenerLimits {
			handshake_timeout: Duration::from_millis(300),
			..LISTENER_LIMITS
		},
		..DEFAULTS
	};
	let _node1 = spawn_node_with(&key1, &pi1, std::slice::from_ref(&pi1), config);
	settle().await;

	let mut silent = TcpStream::connect(socket_addr(&pi1)).await.unwrap();
	assert!(closed_within(&mut silent, Duration::from_secs(1)).await);
}

#[tokio::test]
async fn connections_past_the_limit_are_refused() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10142), create_node_info(2, &key2, 10143));
	let config = Config {
		listener_limits: ListenerLimits { max_connections: 2, ..LISTENER_LIMITS },
		..DEFAULTS
	};
	let mut node1 = spawn_node_with(&key1, &pi1, &[pi1.clone(), pi2.clone()], config);
	settle().await;

	let _held: Vec<_> = idle_connections(&pi1, 2).await;
	assert!(!delivers_presenting(&issue_identity(&key2), &pi1, &mut node1).await);
}

/// `count` connections to `server` that never start a handshake.
async fn idle_connections(server: &PeerInfo, count: usize) -> Vec<TcpStream> {
	let mut held = Vec::new();
	for _ in 0..count {
		held.push(TcpStream::connect(socket_addr(server)).await.unwrap());
	}
	settle().await;
	held
}

#[tokio::test]
async fn a_copied_delegation_or_a_bare_node_key_cannot_authenticate() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10144), create_node_info(2, &key2, 10145));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	use crate::tls::cert::tests::{identity_keyed_by_node_key, identity_with_copied_delegation};
	assert!(!delivers_presenting(&identity_with_copied_delegation(&key2), &pi1, &mut node1).await);
	assert!(!delivers_presenting(&identity_keyed_by_node_key(&key2), &pi1, &mut node1).await);
	assert!(delivers_presenting(&issue_identity(&key2), &pi1, &mut node1).await);
}

#[tokio::test]
async fn expired_delegations_are_refused_by_both_sides() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10146), create_node_info(2, &key2, 10147));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let expired = CertificateIdentity::issue_until(&key2, unix_now()).unwrap();
	assert!(!delivers_presenting(&expired, &pi1, &mut node1).await);

	// A listener presenting an expired delegation.
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(pi1.account_id.clone(), pi1.ed_pubkey.to_bytes());
	let server = TlsConfigs::new(&expired, allowlist).unwrap().server;
	let listener = TcpListener::bind(socket_addr(&pi2)).await.unwrap();
	tokio::spawn(async move {
		while let Ok((stream, _)) = listener.accept().await {
			let acceptor = tokio_rustls::TlsAcceptor::from(server.clone());
			tokio::spawn(async move {
				if let Ok(mut stream) = acceptor.accept(stream).await {
					let _ = stream.write_all(&[super::connection::ACCEPTED]).await;
					let _ = stream.flush().await;
					tokio::time::sleep(Duration::from_secs(5)).await;
				}
			});
		}
	});
	assert!(dial_presenting(&issue_identity(&key1), &pi2).await.is_err());
}

/// A connection is kept open by keepalives, so without a check it would outlive the delegation it
/// was authenticated with, whether or not anything is sent on it.
#[tokio::test]
async fn an_open_connection_is_closed_once_its_delegation_expires() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10148), create_node_info(2, &key2, 10149));
	let mut node1 = spawn_node(&key1, &pi1, &[pi1.clone(), pi2.clone()]);
	settle().await;

	let not_after = unix_now() + 2;
	let short_lived = CertificateIdentity::issue_until(&key2, not_after).unwrap();
	let mut stream = dial_presenting(&short_lived, &pi1).await.unwrap();
	write_message(&mut stream, b"in time").await.unwrap();
	assert_eq!(node1.recv().await, Some((pi2.account_id.clone(), b"in time".to_vec())));

	// Idle until it expires.
	assert!(closed_within(&mut stream, Duration::from_secs(5)).await);
	assert!(unix_now() >= not_after, "closed only once the delegation has expired");
	let _ = write_message(&mut stream, b"too late").await;
	assert_eq!(node1.recv().await, None);
}

/// Nodes replace their certificates before the delegations expire, and stop using connections
/// made with the old ones in time, so that messages keep arriving across many lifetimes.
#[tokio::test]
async fn messages_keep_arriving_across_certificate_renewals() {
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10150), create_node_info(2, &key2, 10151));
	let peers = [pi1.clone(), pi2.clone()];
	let config = || Config {
		peer_limits: PeerLimits { retire_margin: Duration::from_secs(2), ..PEER_LIMITS },
		delegation_policy: DelegationPolicy {
			lifetime: Duration::from_secs(6),
			renewal_interval: Duration::from_secs(2),
		},
		..DEFAULTS
	};
	let mut node1 = spawn_node_with(&key1, &pi1, &peers, config());
	let mut node2 = spawn_node_with(&key2, &pi2, &peers, config());
	settle().await;

	// Three lifetimes, in both directions.
	for i in 0..18u8 {
		node1.send(&pi2, vec![i]);
		node2.send(&pi1, vec![i]);
		assert_eq!(node2.recv().await, Some((pi1.account_id.clone(), vec![i])), "message {i}");
		assert_eq!(node1.recv().await, Some((pi2.account_id.clone(), vec![i])), "message {i}");
		tokio::time::sleep(Duration::from_secs(1)).await;
	}
}

/// Retiring a connection closes it only once the listener has read everything on it. Here every
/// message after the first finds its connection due for retirement, right after a large message
/// was written to it, and none may be lost.
#[tokio::test]
async fn retiring_a_connection_loses_none_of_the_messages_sent_on_it() {
	const MESSAGES: usize = 20;
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10152), create_node_info(2, &key2, 10153));
	let peers = [pi1.clone(), pi2.clone()];
	let config = Config {
		// A margin longer than the lifetime: every connection is due for retirement at once.
		peer_limits: PeerLimits { retire_margin: DELEGATION_POLICY.lifetime * 2, ..PEER_LIMITS },
		..DEFAULTS
	};
	let node1 = spawn_node_with(&key1, &pi1, &peers, config);
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	settle().await;

	let started = tokio::time::Instant::now();
	for i in 0..MESSAGES {
		node1.send(&pi2, vec![i as u8; 1024 * 1024]);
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

/// A registered peer that accepts connections but never reads from them. Returns when it accepted
/// each one, and the task to abort to stop it.
async fn non_reading_peer(
	key: &SigningKey,
	us: &PeerInfo,
	allowed: &PeerInfo,
) -> (tokio::sync::mpsc::UnboundedReceiver<tokio::time::Instant>, tokio::task::JoinHandle<()>) {
	let allowlist = Arc::new(AllowlistVerifier::new());
	allowlist.set_key(allowed.account_id.clone(), allowed.ed_pubkey.to_bytes());
	let acceptor = tokio_rustls::TlsAcceptor::from(
		TlsConfigs::new(&issue_identity(key), allowlist).unwrap().server,
	);
	// A small receive buffer, which accepted connections inherit, so that the sender stalls
	// soon whatever the host's buffer sizes.
	let socket = tokio::net::TcpSocket::new_v4().unwrap();
	socket.set_reuseaddr(true).unwrap();
	socket.set_recv_buffer_size(64 * 1024).unwrap();
	socket.bind(socket_addr(us)).unwrap();
	let listener = socket.listen(16).unwrap();
	let (accepted_sender, accepted) = tokio::sync::mpsc::unbounded_channel();
	let task = tokio::spawn(async move {
		let mut held = Vec::new();
		while let Ok((stream, _)) = listener.accept().await {
			if let Ok(mut stream) = acceptor.accept(stream).await {
				let _ = stream.write_all(&[super::connection::ACCEPTED]).await;
				let _ = stream.flush().await;
				held.push(stream);
				let _ = accepted_sender.send(tokio::time::Instant::now());
			}
		}
	});
	(accepted, task)
}

/// Once a peer that has stopped reading has filled the socket buffers, a send stalls, times out,
/// and the message is retried on a fresh connection.
#[tokio::test]
async fn a_peer_that_stops_reading_is_given_up_after_the_send_timeout() {
	const SEND_TIMEOUT: Duration = Duration::from_secs(1);
	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10154), create_node_info(2, &key2, 10155));
	let (mut accepted, _peer) = non_reading_peer(&key2, &pi2, &pi1).await;
	let config = Config {
		peer_limits: PeerLimits { send_timeout: SEND_TIMEOUT, ..PEER_LIMITS },
		..DEFAULTS
	};
	let node1 = spawn_node_with(&key1, &pi1, &[pi1.clone(), pi2.clone()], config);
	settle().await;

	// More than the socket buffers hold.
	for i in 0..8u8 {
		node1.send(&pi2, vec![i; MAX_MESSAGE_SIZE]);
	}
	let first = tokio::time::timeout(Duration::from_secs(5), accepted.recv())
		.await
		.unwrap()
		.unwrap();
	let second = tokio::time::timeout(Duration::from_secs(10), accepted.recv())
		.await
		.unwrap()
		.unwrap();
	assert!(second - first >= SEND_TIMEOUT, "redialled after {:?}", second - first);
}

/// While a send is stuck, what queues behind it is capped in bytes, dropping the oldest.
#[tokio::test]
async fn messages_past_the_send_queue_limit_drop_the_oldest() {
	use super::outbound::SEND_QUEUE_BYTES;

	let (key1, key2) = (create_keypair(), create_keypair());
	let (pi1, pi2) = (create_node_info(1, &key1, 10156), create_node_info(2, &key2, 10157));
	let peers = [pi1.clone(), pi2.clone()];
	let (mut accepted, peer) = non_reading_peer(&key2, &pi2, &pi1).await;
	let config = Config {
		peer_limits: PeerLimits { send_timeout: Duration::from_secs(2), ..PEER_LIMITS },
		..DEFAULTS
	};
	let node1 = spawn_node_with(&key1, &pi1, &peers, config);
	settle().await;

	// The first message fills the socket buffers and is stuck, so the queue behind it only grows.
	node1.send(&pi2, vec![0; MAX_MESSAGE_SIZE]);
	tokio::time::timeout(Duration::from_secs(5), accepted.recv())
		.await
		.unwrap()
		.unwrap();
	// Until node 1 has finished dialling, the cap on messages for an unconnected peer applies.
	tokio::time::sleep(Duration::from_millis(500)).await;
	let queue_capacity = (SEND_QUEUE_BYTES / MAX_MESSAGE_SIZE) as u8;
	for i in 1..=queue_capacity + 1 {
		node1.send(&pi2, vec![i; MAX_MESSAGE_SIZE]);
	}

	// The stuck message is retried once the send times out, by then to the real peer.
	peer.abort();
	let _ = peer.await;
	let mut node2 = spawn_node(&key2, &pi2, &peers);
	let received: Vec<u8> = node2
		.receive_all(Duration::from_secs(5))
		.await
		.into_iter()
		.map(|(_, payload)| payload[0])
		.collect();
	// The stuck message goes back to the front of the queue to be retried, which puts the queue
	// over its limit again: being the oldest, it is dropped too.
	assert_eq!(
		received,
		(2..=queue_capacity + 1).collect::<Vec<_>>(),
		"the oldest queued messages are the ones dropped"
	);
}

/// Each failure is told apart, for the metrics comparing the transports.
#[tokio::test]
async fn a_failed_dial_says_where_it_failed() {
	use crate::dial::DialFailure;

	let (key1, key2, key3) = (create_keypair(), create_keypair(), create_keypair());
	let pi2 = create_node_info(2, &key2, 10162);
	let failure = |server: PeerInfo| {
		let client = client_configs(&issue_identity(&key1), &server).client;
		async move { connect_to_peer(client, &server).await.err().map(|e| e.failure) }
	};

	assert_eq!(failure(pi2.clone()).await, Some(DialFailure::Refused), "nothing listening");

	// Node 2 hasn't admitted node 1.
	let _node2 = spawn_node(&key2, &pi2, std::slice::from_ref(&pi2));
	settle().await;
	assert_eq!(failure(pi2.clone()).await, Some(DialFailure::NotAccepted));
	let pi3 = create_node_info(3, &key3, pi2.port);
	assert_eq!(failure(pi3).await, Some(DialFailure::Handshake), "another node at the address");
}
