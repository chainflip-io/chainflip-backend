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

//! Routes multisig ceremony messages between each chain's ceremony manager and the transport,
//! which carries opaque bytes. Every message on the wire starts with multisig's protocol version
//! and the chain's tag.

use std::marker::PhantomData;

use anyhow::{anyhow, Result};
use cf_chains::{
	btc::BitcoinCrypto, dot::PolkadotCrypto, evm::EvmCrypto, sol::SolanaCrypto, ChainCrypto,
};
use cf_primitives::AccountId;
use engine_p2p::{
	fair_channel::{fair_channel, ByteLen, FairReceiver, FairSender},
	OutgoingMessage,
};
use futures::Future;
use tokio::sync::mpsc::{Receiver, Sender, UnboundedReceiver, UnboundedSender};
use tracing::{info_span, trace, Instrument};

use cf_utilities::metrics::P2P_BAD_MSG;
use multisig::{
	p2p::{
		OutgoingMultisigStageMessages, ProtocolVersion, VersionedCeremonyMessage,
		CURRENT_PROTOCOL_VERSION,
	},
	ChainTag,
};

pub struct MultisigMessageSender<C: ChainCrypto>(
	pub UnboundedSender<OutgoingMultisigStageMessages>,
	PhantomData<C>,
);

impl<C: ChainCrypto> MultisigMessageSender<C> {
	pub fn new(sender: UnboundedSender<OutgoingMultisigStageMessages>) -> Self {
		MultisigMessageSender(sender, PhantomData)
	}
}

pub struct MultisigMessageReceiver<C: ChainCrypto>(
	pub Receiver<(AccountId, VersionedCeremonyMessage)>,
	PhantomData<C>,
);

impl<C: ChainCrypto> MultisigMessageReceiver<C> {
	pub fn new(receiver: Receiver<(AccountId, VersionedCeremonyMessage)>) -> Self {
		MultisigMessageReceiver(receiver, PhantomData)
	}
}

/// Per-peer in-flight limit for ceremony messages awaiting processing by a
/// ceremony manager. This is the receive-path stage with the slowest consumer,
/// so it is where a real backlog forms; the per-peer limit ensures a flooding
/// peer only ever delays its own ceremony messages.
const CEREMONY_MESSAGE_PER_PEER_LIMIT: usize = 250;

/// Capacity of the small bounded channel between each forwarder and its
/// ceremony manager.
///
/// This is the only buffer on the receive path that is not per-peer accounted,
/// so it is deliberately kept tiny: it cannot drop messages (the forwarder
/// blocks rather than dropping), but every slot is unaccounted shared buffer,
/// so a larger value would only add head-of-line delay for honest messages and
/// unaccounted memory. Its sole purpose is to let the forwarder run a couple of
/// messages ahead so the ceremony manager is not stalled on a forwarder wakeup
/// after every message. That benefit saturates almost immediately, so this is a
/// fixed small constant and does not scale with peer count or load. The real
/// per-peer buffering happens upstream in the fair channel.
const FORWARDER_BUFFER_SIZE: usize = 4;

pub struct P2PMuxer {
	all_incoming_receiver: FairReceiver<AccountId, Vec<u8>>,
	all_outgoing_sender: UnboundedSender<OutgoingMessage>,
	eth_incoming_sender: FairSender<AccountId, QueuedMessage>,
	eth_outgoing_receiver: UnboundedReceiver<OutgoingMultisigStageMessages>,
	dot_incoming_sender: FairSender<AccountId, QueuedMessage>,
	dot_outgoing_receiver: UnboundedReceiver<OutgoingMultisigStageMessages>,
	btc_incoming_sender: FairSender<AccountId, QueuedMessage>,
	btc_outgoing_receiver: UnboundedReceiver<OutgoingMultisigStageMessages>,
	sol_incoming_sender: FairSender<AccountId, QueuedMessage>,
	sol_outgoing_receiver: UnboundedReceiver<OutgoingMultisigStageMessages>,
}

/// Top-level protocol message, encapsulates all others
struct VersionedMessage<'a> {
	version: ProtocolVersion,
	payload: &'a [u8],
}

fn split_header<const HEADER_LEN: usize>(buffer: &[u8]) -> Result<(&[u8; HEADER_LEN], &[u8])> {
	if buffer.len() >= HEADER_LEN {
		let (header, payload) = buffer.split_at(HEADER_LEN);
		let header: &[u8; HEADER_LEN] = header.try_into().expect("unexpected size");
		Ok((header, payload))
	} else {
		Err(anyhow!("unexpected buffer len: {}", buffer.len()))
	}
}

impl<'a> VersionedMessage<'a> {
	fn serialize(&self) -> Vec<u8> {
		[&self.version.to_be_bytes()[..], self.payload].concat()
	}

	fn deserialize(bytes: &'a [u8]) -> Result<Self> {
		const VERSION_LEN: usize = std::mem::size_of::<ProtocolVersion>();

		let (version, payload) = split_header::<VERSION_LEN>(bytes)?;

		Ok(VersionedMessage { version: ProtocolVersion::from_be_bytes(*version), payload })
	}
}

/// Messages in protocol version 1 have this payload
struct TagPlusMessage<'a> {
	tag: ChainTag,
	payload: &'a [u8],
}

impl<'a> TagPlusMessage<'a> {
	fn serialize(&self) -> Vec<u8> {
		[&self.tag.to_bytes()[..], self.payload].concat()
	}

	fn deserialize(bytes: &'a [u8]) -> Result<Self> {
		const TAG_LEN: usize = std::mem::size_of::<ChainTag>();

		let (tag, payload) = split_header::<TAG_LEN>(bytes)?;

		let tag_num = u16::from_be_bytes(*tag);

		let tag: ChainTag = num_traits::FromPrimitive::from_u16(tag_num)
			.ok_or_else(|| anyhow!("unknown tag: {:?}", &tag_num))?;

		Ok(TagPlusMessage { tag, payload })
	}
}

fn add_tag_and_current_version(data: &[u8], tag: ChainTag) -> Vec<u8> {
	let with_tag = TagPlusMessage { tag, payload: data }.serialize();

	VersionedMessage { version: CURRENT_PROTOCOL_VERSION, payload: &with_tag }.serialize()
}

/// A ceremony message waiting in a per-peer fair channel, which counts its payload against the
/// sender's byte allowance.
struct QueuedMessage(VersionedCeremonyMessage);

impl ByteLen for QueuedMessage {
	fn byte_len(&self) -> usize {
		self.0.payload.len()
	}
}

/// Drain a per-peer fair channel into the bounded channel that feeds a
/// ceremony manager. Awaiting the bounded `send` applies backpressure: while
/// the ceremony manager is busy, messages accumulate in the fair channel,
/// where they are bounded per sender. Returns when either channel is closed.
async fn forward(
	mut fair_receiver: FairReceiver<AccountId, QueuedMessage>,
	out_sender: Sender<(AccountId, VersionedCeremonyMessage)>,
) {
	while let Some((sender, QueuedMessage(message))) = fair_receiver.recv().await {
		if out_sender.send((sender, message)).await.is_err() {
			// The ceremony manager has gone away.
			break;
		}
	}
}

impl P2PMuxer {
	#[expect(clippy::type_complexity)]
	pub fn start(
		all_incoming_receiver: FairReceiver<AccountId, Vec<u8>>,
		all_outgoing_sender: UnboundedSender<OutgoingMessage>,
	) -> (
		MultisigMessageSender<EvmCrypto>,
		MultisigMessageReceiver<EvmCrypto>,
		MultisigMessageSender<PolkadotCrypto>,
		MultisigMessageReceiver<PolkadotCrypto>,
		MultisigMessageSender<BitcoinCrypto>,
		MultisigMessageReceiver<BitcoinCrypto>,
		MultisigMessageSender<SolanaCrypto>,
		MultisigMessageReceiver<SolanaCrypto>,
		impl Future<Output = ()>,
	) {
		let (eth_outgoing_sender, eth_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (dot_outgoing_sender, dot_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (btc_outgoing_sender, btc_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (sol_outgoing_sender, sol_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();

		// Each incoming ceremony channel is split into a per-peer fair channel
		// (where a backlog buffers, accounted per sender) and a small bounded
		// channel feeding the ceremony manager. A forwarder task moves messages
		// between them, blocking on the bounded channel so that a slow ceremony
		// manager applies backpressure to the fair channel rather than letting
		// it grow without limit.
		let (eth_incoming_sender, eth_incoming_fair_receiver) =
			fair_channel(CEREMONY_MESSAGE_PER_PEER_LIMIT);
		let (eth_forwarder_sender, eth_incoming_receiver) =
			tokio::sync::mpsc::channel(FORWARDER_BUFFER_SIZE);

		let (dot_incoming_sender, dot_incoming_fair_receiver) =
			fair_channel(CEREMONY_MESSAGE_PER_PEER_LIMIT);
		let (dot_forwarder_sender, dot_incoming_receiver) =
			tokio::sync::mpsc::channel(FORWARDER_BUFFER_SIZE);

		let (btc_incoming_sender, btc_incoming_fair_receiver) =
			fair_channel(CEREMONY_MESSAGE_PER_PEER_LIMIT);
		let (btc_forwarder_sender, btc_incoming_receiver) =
			tokio::sync::mpsc::channel(FORWARDER_BUFFER_SIZE);

		let (sol_incoming_sender, sol_incoming_fair_receiver) =
			fair_channel(CEREMONY_MESSAGE_PER_PEER_LIMIT);
		let (sol_forwarder_sender, sol_incoming_receiver) =
			tokio::sync::mpsc::channel(FORWARDER_BUFFER_SIZE);

		let muxer = P2PMuxer {
			all_incoming_receiver,
			all_outgoing_sender,
			eth_outgoing_receiver,
			eth_incoming_sender,
			dot_outgoing_receiver,
			dot_incoming_sender,
			btc_outgoing_receiver,
			btc_incoming_sender,
			sol_outgoing_receiver,
			sol_incoming_sender,
		};

		let muxer_fut = async move {
			futures::join!(
				muxer.run(),
				forward(eth_incoming_fair_receiver, eth_forwarder_sender),
				forward(dot_incoming_fair_receiver, dot_forwarder_sender),
				forward(btc_incoming_fair_receiver, btc_forwarder_sender),
				forward(sol_incoming_fair_receiver, sol_forwarder_sender),
			);
		}
		.instrument(info_span!("P2PMuxer"));

		(
			MultisigMessageSender::<EvmCrypto>::new(eth_outgoing_sender),
			MultisigMessageReceiver::<EvmCrypto>::new(eth_incoming_receiver),
			MultisigMessageSender::<PolkadotCrypto>::new(dot_outgoing_sender),
			MultisigMessageReceiver::<PolkadotCrypto>::new(dot_incoming_receiver),
			MultisigMessageSender::<BitcoinCrypto>::new(btc_outgoing_sender),
			MultisigMessageReceiver::<BitcoinCrypto>::new(btc_incoming_receiver),
			MultisigMessageSender::<SolanaCrypto>::new(sol_outgoing_sender),
			MultisigMessageReceiver::<SolanaCrypto>::new(sol_incoming_receiver),
			muxer_fut,
		)
	}

	fn process_incoming(&mut self, account_id: AccountId, data: Vec<u8>) {
		if let Ok(VersionedMessage { version, payload }) = VersionedMessage::deserialize(&data) {
			// only version 1 is expected/supported
			if version == CURRENT_PROTOCOL_VERSION {
				match TagPlusMessage::deserialize(payload) {
					Ok(TagPlusMessage { tag, payload }) => {
						let message = QueuedMessage(VersionedCeremonyMessage {
							version,
							payload: payload.to_vec(),
						});
						let sender = match tag {
							ChainTag::Ethereum => &self.eth_incoming_sender,
							ChainTag::Polkadot => &self.dot_incoming_sender,
							ChainTag::Bitcoin => &self.btc_incoming_sender,
							ChainTag::Solana => &self.sol_incoming_sender,
						};
						sender.try_send_or_drop(account_id.clone(), message, || {
							P2P_BAD_MSG.inc(&["ceremony_per_peer_limit"]);
							trace!(
								"Dropping ceremony message from {account_id}: \
								 over its in-flight limit",
							);
						});
					},
					Err(e) => {
						P2P_BAD_MSG.inc(&["deserialization_tagged_msg"]);
						trace!("Could not deserialize tagged p2p message: {e:?}",);
					},
				}
			} else {
				P2P_BAD_MSG.inc(&["unexpected_version"]);
				trace!("ignoring p2p message with unexpected version: {version}",);
			}
		} else {
			P2P_BAD_MSG.inc(&["deserialization_versioned_msg"]);
		}
	}

	fn process_outgoing(&self, tag: ChainTag, messages: OutgoingMultisigStageMessages) {
		let message = match messages {
			OutgoingMultisigStageMessages::Broadcast(recipients, data) =>
				OutgoingMessage::Broadcast {
					recipients,
					payload: add_tag_and_current_version(&data, tag),
				},
			OutgoingMultisigStageMessages::Private(messages) => OutgoingMessage::Private {
				messages: messages
					.into_iter()
					.map(|(recipient, data)| (recipient, add_tag_and_current_version(&data, tag)))
					.collect(),
			},
		};

		if self.all_outgoing_sender.send(message).is_err() {
			trace!("The transport has stopped; discarding an outgoing message");
		}
	}

	pub async fn run(mut self) {
		loop {
			tokio::select! {
				Some((account_id, data)) = self.all_incoming_receiver.recv() => {
					self.process_incoming(account_id, data);
				}
				Some(data) = self.eth_outgoing_receiver.recv() => {
					self.process_outgoing(ChainTag::Ethereum, data);
				}
				Some(data) = self.dot_outgoing_receiver.recv() => {
					self.process_outgoing(ChainTag::Polkadot, data);
				}
				Some(data) = self.btc_outgoing_receiver.recv() => {
					self.process_outgoing(ChainTag::Bitcoin, data);
				}
				Some(data) = self.sol_outgoing_receiver.recv() => {
					self.process_outgoing(ChainTag::Solana, data);
				}
				// Every channel has closed: the engine is shutting down.
				else => break,
			}
		}
	}
}

#[cfg(test)]
mod tests {

	use cf_utilities::testing::expect_recv_with_timeout;

	use super::*;

	use engine_p2p::INCOMING_MESSAGE_PER_PEER_LIMIT;

	const ACC_1: AccountId = AccountId::new([b'A'; 32]);
	const ACC_2: AccountId = AccountId::new([b'B'; 32]);

	const DATA_1: &[u8] = &[0, 1, 2];
	const DATA_2: &[u8] = &[3, 4, 5];

	const ETH_TAG_PREFIX: &[u8] = &ChainTag::Ethereum.to_bytes();
	const VERSION_PREFIX: &[u8] = &CURRENT_PROTOCOL_VERSION.to_be_bytes();

	#[tokio::test]
	async fn correctly_prepends_chain_tag_broadcast() {
		let (p2p_outgoing_sender, mut p2p_outgoing_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		let (_p2p_incoming_sender, p2p_incoming_receiver) =
			fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

		let (eth_outgoing_sender, .., muxer_future) =
			P2PMuxer::start(p2p_incoming_receiver, p2p_outgoing_sender);

		let _jh = tokio::task::spawn(muxer_future);

		let message = OutgoingMultisigStageMessages::Broadcast(vec![ACC_1, ACC_2], DATA_1.to_vec());

		eth_outgoing_sender.0.send(message).unwrap();

		let received = expect_recv_with_timeout(&mut p2p_outgoing_receiver).await;

		let expected = OutgoingMessage::Broadcast {
			recipients: vec![ACC_1, ACC_2],
			payload: [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_1].concat(),
		};

		assert_eq!(expected, received);
	}

	#[tokio::test]
	async fn correctly_prepends_chain_tag_private() {
		let (p2p_outgoing_sender, mut p2p_outgoing_receiver) =
			tokio::sync::mpsc::unbounded_channel();
		let (_p2p_incoming_sender, p2p_incoming_receiver) =
			fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

		let (eth_outgoing_sender, .., muxer_future) =
			P2PMuxer::start(p2p_incoming_receiver, p2p_outgoing_sender);

		let _jh = tokio::task::spawn(muxer_future);

		let message = OutgoingMultisigStageMessages::Private(vec![
			(ACC_1.clone(), DATA_1.to_vec()),
			(ACC_2.clone(), DATA_2.to_vec()),
		]);

		let expected = OutgoingMessage::Private {
			messages: vec![
				(ACC_1, [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_1].concat()),
				(ACC_2, [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_2].concat()),
			],
		};

		eth_outgoing_sender.0.send(message).unwrap();

		let received = expect_recv_with_timeout(&mut p2p_outgoing_receiver).await;

		assert_eq!(expected, received);
	}

	/// Ensure that tag and version serialization produces the exact
	/// bytes that we expect
	#[tokio::test]
	async fn check_tag_and_version_serialization() {
		let res = add_tag_and_current_version(DATA_1, ChainTag::Ethereum);

		let version_bytes: [u8; 2] = CURRENT_PROTOCOL_VERSION.to_be_bytes();
		let tag_bytes = [0x00, 0x00];

		assert_eq!(res, [&version_bytes, &tag_bytes, DATA_1].concat());
	}

	#[tokio::test]
	async fn should_parse_and_remove_headers() {
		let (p2p_outgoing_sender, _p2p_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (p2p_incoming_sender, p2p_incoming_receiver) =
			fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

		let (_eth_outgoing_sender, mut eth_incoming_receiver, .., muxer_future) =
			P2PMuxer::start(p2p_incoming_receiver, p2p_outgoing_sender);

		tokio::spawn(muxer_future);

		let bytes = [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_1].concat();

		p2p_incoming_sender.try_send(ACC_1, bytes).unwrap();

		let received =
			tokio::time::timeout(std::time::Duration::from_secs(1), eth_incoming_receiver.0.recv())
				.await
				.expect("timed out waiting for message")
				.expect("channel closed");

		assert_eq!(received.0, ACC_1);
		assert_eq!(received.1.payload, DATA_1.to_vec());
	}

	/// The muxer keeps routing incoming messages after the transport stops taking outgoing ones.
	#[tokio::test]
	async fn keeps_routing_after_the_transport_stops() {
		let (p2p_outgoing_sender, p2p_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (p2p_incoming_sender, p2p_incoming_receiver) =
			fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);

		let (eth_outgoing_sender, mut eth_incoming_receiver, .., muxer_future) =
			P2PMuxer::start(p2p_incoming_receiver, p2p_outgoing_sender);
		let muxer = tokio::spawn(muxer_future);

		drop(p2p_outgoing_receiver);
		eth_outgoing_sender
			.0
			.send(OutgoingMultisigStageMessages::Broadcast(vec![ACC_1], DATA_1.to_vec()))
			.unwrap();

		p2p_incoming_sender
			.try_send(ACC_1, [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_1].concat())
			.unwrap();
		let (sender, message) =
			tokio::time::timeout(std::time::Duration::from_secs(1), eth_incoming_receiver.0.recv())
				.await
				.expect("timed out waiting for message")
				.expect("channel closed");
		assert_eq!(sender, ACC_1);
		assert_eq!(message.payload, DATA_1.to_vec());
		assert!(!muxer.is_finished());
	}

	/// Messages that can't be routed are dropped and counted, without disturbing the muxer.
	#[tokio::test]
	async fn drops_and_counts_messages_it_cannot_route() {
		let (p2p_outgoing_sender, _p2p_outgoing_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (p2p_incoming_sender, p2p_incoming_receiver) =
			fair_channel(INCOMING_MESSAGE_PER_PEER_LIMIT);
		let (_eth_outgoing_sender, mut eth_incoming_receiver, .., muxer_future) =
			P2PMuxer::start(p2p_incoming_receiver, p2p_outgoing_sender);
		tokio::spawn(muxer_future);

		let bad_msg_count =
			|reason: &str| P2P_BAD_MSG.prom_metric.with_label_values(&[reason]).get();
		let unknown_tag = [0xff, 0xff];
		let next_version = (CURRENT_PROTOCOL_VERSION + 1).to_be_bytes();
		for (reason, bytes) in [
			("deserialization_versioned_msg", vec![0]),
			("unexpected_version", [&next_version[..], ETH_TAG_PREFIX, DATA_1].concat()),
			("deserialization_tagged_msg", [VERSION_PREFIX, &unknown_tag[..], DATA_1].concat()),
		] {
			let before = bad_msg_count(reason);
			p2p_incoming_sender.try_send(ACC_1, bytes).unwrap();
			tokio::time::timeout(std::time::Duration::from_secs(1), async {
				while bad_msg_count(reason) == before {
					tokio::time::sleep(std::time::Duration::from_millis(5)).await;
				}
			})
			.await
			.unwrap_or_else(|_| panic!("{reason} was not counted"));
		}

		// A well-formed message still gets through, and none of the others did.
		p2p_incoming_sender
			.try_send(ACC_1, [VERSION_PREFIX, ETH_TAG_PREFIX, DATA_2].concat())
			.unwrap();
		let (_, message) =
			tokio::time::timeout(std::time::Duration::from_secs(1), eth_incoming_receiver.0.recv())
				.await
				.expect("timed out waiting for message")
				.expect("channel closed");
		assert_eq!(message.payload, DATA_2.to_vec());
	}
}
