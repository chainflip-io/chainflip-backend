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

//! Transport supervisor.
//!
//! The supervisor owns the stable channels that connect the engine's muxer (and therefore the
//! multisig clients above it) to whichever transport is currently running. Each transport delivers
//! incoming messages straight into the muxer's fair channel, so the per-peer limit applies as soon
//! as a message is received. The transport itself (ZMQ, QUIC or TCP) is restartable: when the
//! network-wide transport selection changes, the supervisor gracefully shuts the current transport
//! down — releasing its port — and starts the newly-selected one, without disturbing the muxer or
//! the multisig ceremonies layered on top.
//!
//! The supervisor also owns the [`PeerSet`]: it turns peer updates from the State Chain into the
//! admissions and evictions a transport acts on, and hands each new transport the peers admitted
//! so far.

use std::future::Future;

use cf_utilities::Port;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

use crate::{
	admission::{PeerAdmission, PeerSet},
	fair_channel::FairSender,
	message::{AccountId, OutgoingMessage},
	peer::{PeerInfo, PeerUpdate},
	P2PKey, Transport,
};

/// The per-incarnation channel ends handed to a single transport run. A fresh set is
/// created for every (re)start so the previous transport's channels can be torn down
/// cleanly.
pub struct TransportChannels {
	/// The transport sends messages it receives from peers here.
	pub incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	/// The transport reads messages destined for peers from here.
	pub outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	/// The transport reads which peers to admit and evict from here.
	pub peer_admission_receiver: UnboundedReceiver<PeerAdmission>,
	/// Fires when the supervisor wants the transport to shut down (and release its port).
	pub shutdown: oneshot::Receiver<()>,
}

/// Supervise a restartable transport, parameterised over how a transport is started so the
/// restart logic can be tested without real sockets.
pub(crate) async fn run_transport_supervisor_with<R, Fut>(
	initial_transport: Transport,
	mut peers: PeerSet,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_update_receiver: UnboundedReceiver<PeerUpdate>,
	restart_receiver: UnboundedReceiver<Transport>,
	run_transport: R,
) -> anyhow::Result<()>
where
	R: Fn(Transport, Vec<PeerInfo>, TransportChannels) -> Fut,
	Fut: Future<Output = anyhow::Result<()>>,
{
	let mut current_transport = initial_transport;

	let mut outgoing_message_receiver = outgoing_message_receiver;
	let mut peer_update_receiver = peer_update_receiver;
	let mut restart_receiver = restart_receiver;

	loop {
		// Fresh channels for this transport incarnation; the previous incarnation's channels
		// are dropped at the end of the loop body.
		let (transport_outgoing_sender, transport_outgoing_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		let (transport_peer_admission_sender, transport_peer_admission_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		let (shutdown_sender, shutdown_receiver) = oneshot::channel();

		let transport_fut = run_transport(
			current_transport,
			peers.admitted().cloned().collect(),
			TransportChannels {
				incoming_message_sender: incoming_message_sender.clone(),
				outgoing_message_receiver: transport_outgoing_receiver,
				peer_admission_receiver: transport_peer_admission_receiver,
				shutdown: shutdown_receiver,
			},
		);
		tokio::pin!(transport_fut);

		enum Outcome {
			/// Governance changed the transport; restart with this one.
			Restart(Transport),
			/// The transport returned on its own (an error, or unexpected completion).
			Exited(anyhow::Result<()>),
		}

		let outcome = loop {
			tokio::select! {
				biased;
				// The transport stopped on its own (it normally runs forever, so this means
				// it failed). Propagate the result.
				result = &mut transport_fut => break Outcome::Exited(result),
				// Governance changed the network-wide transport. Only the latest of the changes
				// queued counts, and none if it is back to the current one. A closed channel
				// disables this branch, leaving the current transport running.
				Some(new_transport) = restart_receiver.recv() => {
					let new_transport = std::iter::from_fn(|| restart_receiver.try_recv().ok())
						.last()
						.unwrap_or(new_transport);
					if new_transport != current_transport {
						break Outcome::Restart(new_transport);
					}
				},
				Some(update) = peer_update_receiver.recv() => {
					for admission in peers.update(update) {
						let _ = transport_peer_admission_sender.send(admission);
					}
				},
				// Forward outgoing messages from the muxer to the transport.
				Some(message) = outgoing_message_receiver.recv() => {
					let _ = transport_outgoing_sender.send(message);
				},
			}
		};

		match outcome {
			Outcome::Exited(result) => return result,
			Outcome::Restart(new_transport) => {
				// Ask the transport to shut down and wait for it to finish, so its port is
				// released before the next transport tries to bind it.
				let _ = shutdown_sender.send(());
				let _ = transport_fut.await;
				// Apply the peer updates queued meanwhile, so the next transport starts from the
				// freshest peer set.
				while let Ok(update) = peer_update_receiver.try_recv() {
					peers.update(update);
				}
				current_transport = new_transport;
			},
		}
	}
}

/// Run the transport supervisor, (re)starting the real transports as the network-wide
/// selection changes. The supervisor owns the muxer-facing channels for the whole process;
/// each transport incarnation is handed a clone of the node identity and the current peer
/// snapshot.
pub async fn run_transport_supervisor(
	initial_transport: Transport,
	p2p_key: P2PKey,
	port: Port,
	peers: PeerSet,
	incoming_message_sender: FairSender<AccountId, Vec<u8>>,
	outgoing_message_receiver: UnboundedReceiver<OutgoingMessage>,
	peer_update_receiver: UnboundedReceiver<PeerUpdate>,
	restart_receiver: UnboundedReceiver<Transport>,
) -> anyhow::Result<()> {
	run_transport_supervisor_with(
		initial_transport,
		peers,
		incoming_message_sender,
		outgoing_message_receiver,
		peer_update_receiver,
		restart_receiver,
		move |transport, peers, channels: TransportChannels| {
			let p2p_key = p2p_key.clone();
			async move {
				crate::start_transport(
					transport,
					p2p_key,
					port,
					peers,
					channels.incoming_message_sender,
					channels.outgoing_message_receiver,
					channels.peer_admission_receiver,
					channels.shutdown,
				)
				.await
			}
		},
	)
	.await
}

#[cfg(test)]
mod tests {
	use std::net::Ipv6Addr;

	use tokio::sync::mpsc;

	use super::*;
	use crate::{fair_channel::fair_channel, INCOMING_MESSAGE_PER_PEER_LIMIT};

	const US: AccountId = AccountId::new([0; 32]);

	/// Peers registered from the start. We and every test peer are allowed.
	fn peer_set(registered: &[PeerInfo]) -> PeerSet {
		PeerSet::new(
			US,
			registered.iter().map(|peer| (peer.account_id.clone(), peer.clone())).collect(),
			(0..10).map(|seed| AccountId::new([seed; 32])).collect(),
		)
	}

	/// Switches queued together count as one, and one back to the running transport as none.
	#[tokio::test]
	async fn only_the_latest_queued_switch_counts() {
		let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (_peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (restart_sender, restart_receiver) = mpsc::unbounded_channel();
		let (started_sender, mut started_receiver) = mpsc::unbounded_channel();
		let run_transport = move |transport, _peers: Vec<PeerInfo>, channels: TransportChannels| {
			let started_sender = started_sender.clone();
			async move {
				started_sender.send(transport).unwrap();
				let _ = channels.shutdown.await;
				Ok(())
			}
		};

		// Queued before the supervisor starts, so they arrive together.
		restart_sender.send(Transport::Quic).unwrap();
		restart_sender.send(Transport::Zmq).unwrap();
		let supervisor = tokio::spawn(run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(&[]),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		));
		assert_eq!(started_receiver.recv().await, Some(Transport::Zmq));

		restart_sender.send(Transport::Zmq).unwrap();
		restart_sender.send(Transport::Quic).unwrap();
		assert_eq!(started_receiver.recv().await, Some(Transport::Quic));

		tokio::time::sleep(std::time::Duration::from_millis(100)).await;
		assert!(started_receiver.try_recv().is_err(), "no other transport was started");
		supervisor.abort();
	}

	fn test_peer(seed: u8) -> PeerInfo {
		PeerInfo {
			account_id: AccountId::new([seed; 32]),
			ed_pubkey: ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key(),
			ip: Ipv6Addr::LOCALHOST,
			port: 1000 + seed as u16,
		}
	}

	#[tokio::test]
	async fn restart_starts_new_transport_with_current_peer_snapshot() {
		let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (restart_sender, restart_receiver) = mpsc::unbounded_channel();

		// The fake transport reports the transport type and peer set it was started with,
		// then runs until it is asked to shut down.
		let (started_sender, mut started_receiver) = mpsc::unbounded_channel();
		let run_transport = move |transport, peers: Vec<PeerInfo>, channels: TransportChannels| {
			let started_sender = started_sender.clone();
			async move {
				let account_ids: Vec<AccountId> =
					peers.iter().map(|p| p.account_id.clone()).collect();
				started_sender.send((transport, account_ids)).unwrap();
				// Keep the channels alive and run until told to shut down.
				let _ = channels.shutdown.await;
				Ok(())
			}
		};

		let peer_a = test_peer(1);
		let peer_b = test_peer(2);

		let supervisor = tokio::spawn(run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(std::slice::from_ref(&peer_a)),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		));

		// First incarnation: ZMQ, with the initial peer set.
		let (transport0, peers0) = started_receiver.recv().await.unwrap();
		assert_eq!(transport0, Transport::Zmq);
		assert_eq!(peers0, vec![peer_a.account_id.clone()]);

		// A new peer registers, then governance switches the transport to QUIC.
		peer_update_sender.send(PeerUpdate::Registered(peer_b.clone())).unwrap();
		restart_sender.send(Transport::Quic).unwrap();

		// Second incarnation: QUIC, with the updated peer set.
		let (transport1, mut peers1) = started_receiver.recv().await.unwrap();
		peers1.sort();
		let mut expected = vec![peer_a.account_id.clone(), peer_b.account_id.clone()];
		expected.sort();
		assert_eq!(transport1, Transport::Quic);
		assert_eq!(peers1, expected);

		supervisor.abort();
	}

	#[tokio::test]
	async fn deregistered_peer_is_dropped_from_the_snapshot() {
		let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (restart_sender, restart_receiver) = mpsc::unbounded_channel();

		let (started_sender, mut started_receiver) = mpsc::unbounded_channel();
		let run_transport = move |_transport, peers: Vec<PeerInfo>, channels: TransportChannels| {
			let started_sender = started_sender.clone();
			async move {
				let account_ids: Vec<AccountId> =
					peers.iter().map(|p| p.account_id.clone()).collect();
				started_sender.send(account_ids).unwrap();
				let _ = channels.shutdown.await;
				Ok(())
			}
		};

		let peer_a = test_peer(1);
		let peer_b = test_peer(2);

		let supervisor = tokio::spawn(run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(&[peer_a.clone(), peer_b.clone()]),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		));

		// First incarnation sees both peers.
		let mut peers0 = started_receiver.recv().await.unwrap();
		peers0.sort();
		let mut expected = vec![peer_a.account_id.clone(), peer_b.account_id.clone()];
		expected.sort();
		assert_eq!(peers0, expected);

		// A deregisters, then restart.
		peer_update_sender
			.send(PeerUpdate::Deregistered(peer_a.account_id.clone()))
			.unwrap();
		restart_sender.send(Transport::Quic).unwrap();

		// Second incarnation sees only B.
		let peers1 = started_receiver.recv().await.unwrap();
		assert_eq!(peers1, vec![peer_b.account_id.clone()]);

		supervisor.abort();
	}

	#[tokio::test]
	async fn a_transport_error_shuts_the_supervisor_down() {
		let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (_peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (_restart_sender, restart_receiver) = mpsc::unbounded_channel();

		let run_transport =
			move |_transport, _peers: Vec<PeerInfo>, _channels: TransportChannels| async move {
				anyhow::bail!("transport blew up")
			};

		let result = run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(&[]),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		)
		.await;

		assert!(result.unwrap_err().to_string().contains("transport blew up"));
	}

	#[tokio::test]
	async fn messages_are_forwarded_in_both_directions() {
		let (incoming_sender, mut muxer_incoming_receiver) =
			fair_channel::<AccountId, Vec<u8>>(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (muxer_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (_peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (_restart_sender, restart_receiver) = mpsc::unbounded_channel();

		// Hand the transport-side incoming sender back to the test, and surface every
		// outgoing message the transport receives.
		let (incoming_handle_sender, mut incoming_handle_receiver) = mpsc::unbounded_channel();
		let (observed_outgoing_sender, mut observed_outgoing_receiver) = mpsc::unbounded_channel();

		let run_transport =
			move |_transport, _peers: Vec<PeerInfo>, channels: TransportChannels| {
				let incoming_handle_sender = incoming_handle_sender.clone();
				let observed_outgoing_sender = observed_outgoing_sender.clone();
				async move {
					incoming_handle_sender.send(channels.incoming_message_sender.clone()).unwrap();
					let mut outgoing_message_receiver = channels.outgoing_message_receiver;
					let mut shutdown = channels.shutdown;
					loop {
						tokio::select! {
							Some(message) = outgoing_message_receiver.recv() => {
								observed_outgoing_sender.send(message).unwrap();
							},
							_ = &mut shutdown => break,
						}
					}
					Ok(())
				}
			};

		let supervisor = tokio::spawn(run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(&[]),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		));

		let transport_incoming_sender = incoming_handle_receiver.recv().await.unwrap();

		// Outgoing: muxer -> supervisor -> transport.
		let message = OutgoingMessage::Broadcast {
			recipients: vec![AccountId::new([9; 32])],
			payload: vec![1, 2, 3],
		};
		muxer_outgoing_sender.send(message.clone()).unwrap();
		assert_eq!(observed_outgoing_receiver.recv().await.unwrap(), message);

		// Incoming: transport -> muxer.
		transport_incoming_sender
			.try_send(AccountId::new([7; 32]), vec![4, 5, 6])
			.unwrap();
		assert_eq!(
			muxer_incoming_receiver.recv().await.unwrap(),
			(AccountId::new([7; 32]), vec![4, 5, 6])
		);

		supervisor.abort();
	}

	/// The transport is told only what changes among the admitted peers.
	#[tokio::test]
	async fn the_transport_is_told_which_peers_to_admit_and_evict() {
		let (incoming_sender, _incoming_receiver) = fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_outgoing_sender, outgoing_receiver) = mpsc::unbounded_channel();
		let (peer_update_sender, peer_update_receiver) = mpsc::unbounded_channel();
		let (_restart_sender, restart_receiver) = mpsc::unbounded_channel();

		let (changes_sender, mut changes_receiver) = mpsc::unbounded_channel();
		let run_transport =
			move |_transport, _peers: Vec<PeerInfo>, channels: TransportChannels| {
				let changes_sender = changes_sender.clone();
				async move {
					let mut peer_admission_receiver = channels.peer_admission_receiver;
					while let Some(change) = peer_admission_receiver.recv().await {
						changes_sender.send(change).unwrap();
					}
					Ok(())
				}
			};

		let peer_a = test_peer(1);
		let peer_b = test_peer(2);
		let supervisor = tokio::spawn(run_transport_supervisor_with(
			Transport::Zmq,
			peer_set(std::slice::from_ref(&peer_a)),
			incoming_sender,
			outgoing_receiver,
			peer_update_receiver,
			restart_receiver,
			run_transport,
		));

		// An unchanged registration is not passed on.
		peer_update_sender.send(PeerUpdate::Registered(peer_a.clone())).unwrap();
		peer_update_sender.send(PeerUpdate::Registered(peer_b.clone())).unwrap();
		assert_eq!(changes_receiver.recv().await.unwrap(), PeerAdmission::Admit(peer_b.clone()));

		// Leaving the allowed set evicts a peer.
		peer_update_sender
			.send(PeerUpdate::AllowedAccounts([US, peer_b.account_id.clone()].into()))
			.unwrap();
		assert_eq!(
			changes_receiver.recv().await.unwrap(),
			PeerAdmission::Evict(peer_a.account_id.clone())
		);

		supervisor.abort();
	}
}
