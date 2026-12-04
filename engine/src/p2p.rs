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

pub mod multisig_adapter;
mod peer_info_submitter;
#[cfg(test)]
mod tests;

use std::{
	net::{IpAddr, Ipv4Addr},
	sync::Arc,
	time::Duration,
};

use crate::settings::P2P as P2PSettings;

use engine_sc_client::{
	chain_api::ChainApi,
	extrinsic_api::signed::SignedExtrinsicApi,
	storage_api::StorageApi,
	stream_api::{StreamApi, FINALIZED},
};

pub use engine_p2p::{PeerInfo, PeerUpdate};

pub use multisig_adapter::{MultisigChannels, MultisigMessageReceiver, MultisigMessageSender};

use anyhow::Context;
use futures::{Future, FutureExt, StreamExt};
use sp_core::H256;
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use tracing::{error, info, info_span, warn, Instrument};
use zeroize::Zeroizing;

use cf_utilities::{read_clean_and_decode_hex_str_file, task_scope::task_scope};
use engine_p2p::fair_channel::fair_channel;

pub async fn start<StateChainClient, BlockStream: StreamApi<FINALIZED>>(
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	settings: P2PSettings,
	initial_block_hash: H256,
) -> anyhow::Result<(
	MultisigChannels,
	oneshot::Receiver<()>,
	impl Future<Output = anyhow::Result<()>>,
)>
where
	StateChainClient: StorageApi + SignedExtrinsicApi + ChainApi + 'static + Send + Sync,
{
	if settings.ip_address == IpAddr::V4(Ipv4Addr::UNSPECIFIED) {
		anyhow::bail!("Should provide a valid IP address");
	}

	if !settings.allow_local_ip && !IpAddr::is_global(&settings.ip_address) {
		anyhow::bail!("Provided IP address is not globally routable");
	}

	let node_key = {
		let mut ed_secret_key = Zeroizing::new(ed25519_dalek::SecretKey::default());
		read_clean_and_decode_hex_str_file(&settings.node_key_file, "Node Key", |str| {
			hex::decode_to_slice(str, &mut ed_secret_key[..]).map_err(anyhow::Error::msg)
		})?;

		engine_p2p::P2PKey::new(&ed_secret_key)
	};

	let current_peers =
		peer_info_submitter::get_current_peer_infos(&state_chain_client, initial_block_hash)
			.await
			.context("Failed to get initial peer info")?;
	let our_account_id = state_chain_client.account_id();

	let own_peer_info = current_peers.iter().find(|pi| pi.account_id == our_account_id).cloned();

	let (incoming_message_sender, incoming_message_receiver) =
		fair_channel(engine_p2p::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (peer_update_sender, peer_update_receiver) = tokio::sync::mpsc::unbounded_channel();

	// Carries the newly-selected transport from the monitor to the supervisor when governance
	// changes the network-wide transport, so it can be restarted in-process.
	let (transport_restart_sender, transport_restart_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (p2p_ready_sender, p2p_ready_receiver) = oneshot::channel();

	// Create multisig channels with topic muxer
	let (multisig_channels, muxer_future) =
		MultisigChannels::new(incoming_message_receiver, outgoing_message_sender);

	// Read the network-wide P2P transport selection from the State Chain. If it later
	// changes, the monitor task below has the supervisor switch to the new transport
	// in-process, keeping the whole validator set on a single (wire-incompatible) transport.
	let initial_transport = state_chain_client
		.storage_value::<pallet_cf_environment::P2pTransportValue<state_chain_runtime::Runtime>>(
			initial_block_hash,
		)
		.await
		.context("Failed to read the P2P transport setting from the State Chain")?;
	info!("P2P transport selected by the State Chain: {initial_transport}");

	let fut = task_scope(move |scope| {
		async move {
			scope.spawn({
				let state_chain_client = state_chain_client.clone();
				async move {
					peer_info_submitter::ensure_peer_info_registered(
						&node_key,
						&state_chain_client,
						settings.ip_address,
						settings.port,
						own_peer_info,
					)
					.instrument(info_span!("P2PClient"))
					.await?;

					p2p_ready_sender.send(()).unwrap();

					// The supervisor owns the muxer-facing channels and (re)starts the
					// transport in-process whenever the monitor signals a change, so a
					// transport switch does not disturb the muxer or the multisig ceremonies
					// above it.
					engine_p2p::supervisor::run_transport_supervisor(
						to_engine_transport(initial_transport),
						node_key,
						settings.port,
						our_account_id,
						current_peers,
						incoming_message_sender,
						outgoing_message_receiver,
						peer_update_receiver,
						transport_restart_receiver,
					)
					.await?;

					Ok(())
				}
			});

			scope.spawn(async move {
				muxer_future.await;
				Ok(())
			});

			scope.spawn(async move {
				monitor_p2p_registration_events(
					state_chain_client,
					sc_block_stream,
					peer_update_sender,
					transport_restart_sender,
					initial_transport,
				)
				.await
			});

			Ok(())
		}
		.boxed()
	});

	Ok((multisig_channels, p2p_ready_receiver, fut))
}

/// Maps the on-chain transport selection to the engine's transport enum.
fn to_engine_transport(transport: cf_primitives::P2pTransport) -> engine_p2p::Transport {
	match transport {
		cf_primitives::P2pTransport::Zmq => engine_p2p::Transport::Zmq,
		cf_primitives::P2pTransport::Quic => engine_p2p::Transport::Quic,
	}
}

/// How many times to try reading a block's peer events. Skipping the block would lose its
/// registrations and deregistrations for good, so past this the monitor fails, and the engine
/// restarts with the peer set read afresh from the State Chain.
const PEER_EVENT_READ_ATTEMPTS: u32 = 6;

/// How long to wait before the second attempt; each further wait is twice as long.
const PEER_EVENT_READ_RETRY_DELAY: Duration = Duration::from_secs(1);

async fn read_peer_events<StateChainClient: StorageApi>(
	state_chain_client: &StateChainClient,
	block: &engine_sc_client::BlockInfo,
) -> anyhow::Result<Vec<pallet_cf_cfe_interface::CfeEvent<state_chain_runtime::Runtime>>> {
	let mut delay = PEER_EVENT_READ_RETRY_DELAY;
	let mut attempt = 1;
	loop {
		match state_chain_client
			.storage_value::<pallet_cf_cfe_interface::CfeEvents<state_chain_runtime::Runtime>>(
				block.hash,
			)
			.await
		{
			Ok(events) => return Ok(events),
			Err(e) if attempt < PEER_EVENT_READ_ATTEMPTS => {
				warn!(
					"Failed to read peer events at block {} ({e}), retrying in {delay:?}",
					block.number
				);
				tokio::time::sleep(delay).await;
				delay *= 2;
				attempt += 1;
			},
			Err(e) =>
				return Err(e).with_context(|| {
					format!("Failed to read peer events at block {}", block.number)
				}),
		}
	}
}

/// Monitors the State Chain for peer registration events and sends them to the P2P client.
/// This is done separate to the SC Observer because we do not want to process events in the initial
/// block.
async fn monitor_p2p_registration_events<StateChainClient, BlockStream: StreamApi<FINALIZED>>(
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	peer_update_sender: UnboundedSender<PeerUpdate>,
	transport_restart_sender: UnboundedSender<engine_p2p::Transport>,
	initial_transport: cf_primitives::P2pTransport,
) -> anyhow::Result<()>
where
	StateChainClient: StorageApi + 'static + Send + Sync,
{
	use state_chain_runtime::Runtime;
	type CfeEvent = pallet_cf_cfe_interface::CfeEvent<Runtime>;

	let mut current_transport = initial_transport;
	let mut sc_block_stream = Box::pin(sc_block_stream);
	loop {
		match sc_block_stream.next().await {
			Some(current_block) => {
				for event in read_peer_events(&*state_chain_client, &current_block).await? {
					match event {
						CfeEvent::PeerIdRegistered { account_id, pubkey, port, ip } => {
							peer_update_sender
								.send(PeerUpdate::Registered(PeerInfo::new(
									account_id,
									pubkey,
									ip.into(),
									port,
								)))
								.unwrap();
						},
						CfeEvent::PeerIdDeregistered { account_id, pubkey } => {
							peer_update_sender
								.send(PeerUpdate::Deregistered(account_id, pubkey))
								.unwrap();
						},
						_ => {
							// We only care about peer registration events
						},
					}
				}

				// If governance has changed the network-wide transport, ask the supervisor to
				// restart the transport in-process on the new selection. We only act on a
				// confirmed change; a transient read error leaves the current transport running.
				if let Ok(on_chain_transport) = state_chain_client
					.storage_value::<pallet_cf_environment::P2pTransportValue<Runtime>>(
						current_block.hash,
					)
					.await
				{
					if on_chain_transport != current_transport {
						info!(
							"P2P transport changed from {current_transport} to {on_chain_transport}; \
							 restarting the transport in-process"
						);
						// If the supervisor has gone away the engine is already shutting down,
						// so a send error here is benign.
						let _ =
							transport_restart_sender.send(to_engine_transport(on_chain_transport));
						current_transport = on_chain_transport;
					}
				}
			},
			None => {
				error!("Exiting as State Chain block stream ended");
				break
			},
		}
	}
	Ok(())
}

#[cfg(test)]
mod unit_tests {
	use super::*;
	use cf_primitives::P2pTransport;
	use cf_utilities::cached_stream::MakeCachedStream;
	use engine_sc_client::{mocks::MockStateChainClient, stream_api::StateChainStream, BlockInfo};
	use jsonrpsee::core::ClientError;
	use mockall::predicate::eq;
	use pallet_cf_cfe_interface::{CfeEvent, CfeEvents};
	use pallet_cf_environment::P2pTransportValue;
	use sp_core::ed25519;
	use state_chain_runtime::{AccountId, Runtime};

	fn block(number: u32) -> BlockInfo {
		BlockInfo {
			number,
			parent_hash: H256::from_low_u64_le(number.saturating_sub(1).into()),
			hash: H256::from_low_u64_le(number.into()),
		}
	}

	fn unavailable() -> ClientError {
		ClientError::Custom("unavailable".into())
	}

	/// What the State Chain reports at one block; `None` is a failed read.
	struct BlockState {
		/// The result of each attempt to read the block's peer events. The monitor only reads
		/// the transport once it has the events.
		event_reads: Vec<Option<Vec<CfeEvent<Runtime>>>>,
		transport: Option<P2pTransport>,
	}

	impl BlockState {
		fn new(events: Vec<CfeEvent<Runtime>>, transport: Option<P2pTransport>) -> Self {
			BlockState { event_reads: vec![Some(events)], transport }
		}
	}

	struct MonitorOutcome {
		result: anyhow::Result<()>,
		peer_updates: Vec<PeerUpdate>,
		restarts: Vec<engine_p2p::Transport>,
	}

	/// Run the monitor over consecutive blocks, returning how it ended and the peer updates and
	/// transport switches it sent.
	async fn monitor(initial_transport: P2pTransport, blocks: Vec<BlockState>) -> MonitorOutcome {
		let mut state_chain_client = MockStateChainClient::new();
		let block_infos: Vec<_> = (1..=blocks.len() as u32).map(block).collect();
		for (info, BlockState { event_reads, transport }) in block_infos.iter().zip(blocks) {
			let events_read = event_reads.last().is_some_and(Option::is_some);
			for events in event_reads {
				state_chain_client
					.expect_storage_value::<CfeEvents<Runtime>>()
					.with(eq(info.hash))
					.once()
					.return_once(move |_| events.ok_or_else(unavailable));
			}
			if events_read {
				state_chain_client
					.expect_storage_value::<P2pTransportValue<Runtime>>()
					.with(eq(info.hash))
					.once()
					.return_once(move |_| transport.ok_or_else(unavailable));
			}
		}

		let (peer_update_sender, mut peer_update_receiver) = tokio::sync::mpsc::unbounded_channel();
		let (restart_sender, mut restart_receiver) = tokio::sync::mpsc::unbounded_channel();
		let result = monitor_p2p_registration_events(
			Arc::new(state_chain_client),
			StateChainStream::new(tokio_stream::iter(block_infos).make_cached(block(0))),
			peer_update_sender,
			restart_sender,
			initial_transport,
		)
		.await;

		let mut peer_updates = Vec::new();
		while let Ok(update) = peer_update_receiver.try_recv() {
			peer_updates.push(update);
		}
		let mut restarts = Vec::new();
		while let Ok(transport) = restart_receiver.try_recv() {
			restarts.push(transport);
		}
		MonitorOutcome { result, peer_updates, restarts }
	}

	fn registration(account: &AccountId) -> CfeEvent<Runtime> {
		CfeEvent::<Runtime>::PeerIdRegistered {
			account_id: account.clone(),
			pubkey: ed25519::Public::from([2; 32]),
			port: 8078,
			ip: std::net::Ipv4Addr::new(1, 2, 3, 4).to_ipv6_mapped().into(),
		}
	}

	fn registered(account: &AccountId) -> PeerUpdate {
		PeerUpdate::Registered(PeerInfo::new(
			account.clone(),
			ed25519::Public::from([2; 32]),
			std::net::Ipv4Addr::new(1, 2, 3, 4).to_ipv6_mapped(),
			8078,
		))
	}

	#[tokio::test]
	async fn forwards_peer_registration_events() {
		let account = AccountId::new([1; 32]);
		let pubkey = ed25519::Public::from([2; 32]);

		let outcome = monitor(
			P2pTransport::Zmq,
			vec![
				BlockState::new(vec![registration(&account)], Some(P2pTransport::Zmq)),
				BlockState::new(
					vec![CfeEvent::<Runtime>::PeerIdDeregistered {
						account_id: account.clone(),
						pubkey,
					}],
					Some(P2pTransport::Zmq),
				),
			],
		)
		.await;

		outcome.result.unwrap();
		assert_eq!(
			outcome.peer_updates,
			vec![registered(&account), PeerUpdate::Deregistered(account, pubkey)]
		);
		assert_eq!(outcome.restarts, vec![]);
	}

	#[tokio::test(start_paused = true)]
	async fn a_failed_peer_event_read_is_retried() {
		let account = AccountId::new([1; 32]);

		let outcome = monitor(
			P2pTransport::Zmq,
			vec![BlockState {
				event_reads: vec![None, None, Some(vec![registration(&account)])],
				transport: Some(P2pTransport::Zmq),
			}],
		)
		.await;

		outcome.result.unwrap();
		assert_eq!(outcome.peer_updates, vec![registered(&account)]);
	}

	/// Rather than skip a block whose events it can't read, the monitor fails, so the engine
	/// restarts with the peer set read afresh.
	#[tokio::test(start_paused = true)]
	async fn the_monitor_fails_rather_than_skip_a_block() {
		let outcome = monitor(
			P2pTransport::Zmq,
			vec![
				BlockState {
					event_reads: (0..PEER_EVENT_READ_ATTEMPTS).map(|_| None).collect(),
					transport: Some(P2pTransport::Zmq),
				},
				BlockState { event_reads: vec![], transport: None },
			],
		)
		.await;

		assert!(outcome.result.is_err());
		assert_eq!(outcome.peer_updates, vec![]);
	}

	#[tokio::test]
	async fn signals_each_transport_change_once() {
		let outcome = monitor(
			P2pTransport::Zmq,
			vec![
				BlockState::new(vec![], Some(P2pTransport::Quic)),
				// Unchanged.
				BlockState::new(vec![], Some(P2pTransport::Quic)),
				// A failed read is not a change.
				BlockState::new(vec![], None),
				BlockState::new(vec![], Some(P2pTransport::Zmq)),
			],
		)
		.await;

		outcome.result.unwrap();
		assert_eq!(outcome.restarts, vec![engine_p2p::Transport::Quic, engine_p2p::Transport::Zmq]);
	}

	async fn start_error(ip_address: IpAddr, allow_local_ip: bool) -> String {
		let settings = P2PSettings {
			node_key_file: "/does/not/exist".into(),
			ip_address,
			port: 8078,
			allow_local_ip,
		};
		match start(
			Arc::new(MockStateChainClient::new()),
			StateChainStream::new(tokio_stream::iter([]).make_cached(block(0))),
			settings,
			block(0).hash,
		)
		.await
		{
			Ok(_) => panic!("start should have failed"),
			Err(e) => e.to_string(),
		}
	}

	#[tokio::test]
	async fn start_rejects_an_unusable_ip_address() {
		assert!(start_error(IpAddr::V4(Ipv4Addr::UNSPECIFIED), true).await.contains("valid IP"));
		assert!(start_error(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), false)
			.await
			.contains("not globally routable"));
		// A local address is accepted when allowed, so start gets as far as the node key.
		assert!(start_error(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), true)
			.await
			.contains("Node Key"));
	}
}
