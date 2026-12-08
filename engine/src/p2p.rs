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

#[cfg(test)]
mod live_transport_tests;
mod muxer;
mod peer_info_submitter;
#[cfg(test)]
mod tests;

use std::{
	collections::{BTreeMap, BTreeSet},
	net::{IpAddr, Ipv4Addr},
	sync::Arc,
};

use crate::settings::P2P as P2PSettings;

use engine_sc_client::{
	chain_api::ChainApi,
	extrinsic_api::signed::SignedExtrinsicApi,
	storage_api::{StorageApi, StorageValueAssociatedTypes},
	stream_api::{StreamApi, FINALIZED},
};

use engine_p2p::{PeerInfo, PeerUpdate};

pub use muxer::{MultisigMessageReceiver, MultisigMessageSender};

use anyhow::Context;
use cf_chains::{btc::BitcoinCrypto, dot::PolkadotCrypto, evm::EvmCrypto, sol::SolanaCrypto};
use futures::{Future, FutureExt, StreamExt};
use pallet_cf_validator::{
	AccountPeerMapping, CurrentRotationPhase, HistoricalAuthorities, RotationPhase,
};
use sp_core::H256;
use state_chain_runtime::{AccountId, Runtime};
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use tracing::{error, info, info_span, warn, Instrument};
use zeroize::Zeroizing;

use cf_utilities::{read_clean_and_decode_hex_str_file, task_scope::task_scope};

pub async fn start<StateChainClient, BlockStream: StreamApi<FINALIZED>>(
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	settings: P2PSettings,
	initial_block_hash: H256,
) -> anyhow::Result<(
	MultisigMessageSender<EvmCrypto>,
	MultisigMessageReceiver<EvmCrypto>,
	MultisigMessageSender<PolkadotCrypto>,
	MultisigMessageReceiver<PolkadotCrypto>,
	MultisigMessageSender<BitcoinCrypto>,
	MultisigMessageReceiver<BitcoinCrypto>,
	MultisigMessageSender<SolanaCrypto>,
	MultisigMessageReceiver<SolanaCrypto>,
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

	let peer_infos = get_peer_infos(&*state_chain_client, initial_block_hash)
		.await
		.context("Failed to get initial peer info")?;
	let our_account_id = state_chain_client.account_id();

	let own_peer_info = peer_infos.get(&our_account_id).cloned();

	let allowed_accounts = get_allowed_accounts(&*state_chain_client, initial_block_hash)
		.await
		.context("Failed to get the initial set of allowed p2p peers")?;
	let peers = engine_p2p::PeerSet::new(our_account_id, peer_infos, allowed_accounts);

	let (incoming_message_sender, incoming_message_receiver) =
		engine_p2p::fair_channel::fair_channel(engine_p2p::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (peer_update_sender, peer_update_receiver) = tokio::sync::mpsc::unbounded_channel();

	// Carries the newly-selected transport from the monitor to the supervisor when governance
	// changes the network-wide transport, so it can be restarted in-process.
	let (transport_restart_sender, transport_restart_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (p2p_ready_sender, p2p_ready_receiver) = oneshot::channel();

	let (
		eth_outgoing_sender,
		eth_incoming_receiver,
		dot_outgoing_sender,
		dot_incoming_receiver,
		btc_outgoing_sender,
		btc_incoming_receiver,
		sol_outgoing_sender,
		sol_incoming_receiver,
		muxer_future,
	) = muxer::P2PMuxer::start(incoming_message_receiver, outgoing_message_sender);

	// Read the network-wide P2P transport selection from the State Chain. If it later
	// changes, the monitor task below has the supervisor switch to the new transport
	// in-process, keeping the whole validator set on a single (wire-incompatible) transport.
	let initial_transport = read_transport(&*state_chain_client, initial_block_hash)
		.await
		.context("Failed to read the P2P transport setting from the State Chain")?
		.context("The State Chain has selected a P2P transport this engine doesn't support")?;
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
						peers,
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
				monitor_peers(
					state_chain_client,
					sc_block_stream,
					peer_update_sender,
					transport_restart_sender,
					initial_transport,
				)
				.await;
				Ok(())
			});

			Ok(())
		}
		.boxed()
	});

	Ok((
		eth_outgoing_sender,
		eth_incoming_receiver,
		dot_outgoing_sender,
		dot_incoming_receiver,
		btc_outgoing_sender,
		btc_incoming_receiver,
		sol_outgoing_sender,
		sol_incoming_receiver,
		p2p_ready_receiver,
		fut,
	))
}

/// Maps the on-chain transport selection to the engine's transport enum.
fn to_engine_transport(transport: cf_primitives::P2pTransport) -> engine_p2p::Transport {
	match transport {
		cf_primitives::P2pTransport::Zmq => engine_p2p::Transport::Zmq,
		cf_primitives::P2pTransport::Quic => engine_p2p::Transport::Quic,
		cf_primitives::P2pTransport::Tcp => engine_p2p::Transport::Tcp,
	}
}

/// Monitors the State Chain for peer registrations and the set of allowed accounts, and sends them
/// to the P2P client. This is done separate to the SC Observer because we do not want to process
/// events in the initial block.
async fn monitor_peers<StateChainClient, BlockStream: StreamApi<FINALIZED>>(
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	peer_update_sender: UnboundedSender<PeerUpdate>,
	transport_restart_sender: UnboundedSender<engine_p2p::Transport>,
	initial_transport: cf_primitives::P2pTransport,
) where
	StateChainClient: StorageApi + 'static + Send + Sync,
{
	type CfeEvent = pallet_cf_cfe_interface::CfeEvent<Runtime>;

	let mut current_transport = initial_transport;
	let mut unsupported_transport_reported = false;
	let mut sc_block_stream = Box::pin(sc_block_stream);
	// The receiver is only dropped when the p2p core has exited, leaving nothing to update.
	let send = |update: PeerUpdate| {
		let sent = peer_update_sender.send(update).is_ok();
		if !sent {
			error!("Stopping peer monitoring as the p2p core has exited");
		}
		sent
	};
	// Set when a block's registration events couldn't be read, so some may have been missed. The
	// full set of registered peers is then read in place of the events until a read succeeds.
	let mut resync_registrations = false;
	loop {
		match sc_block_stream.next().await {
			Some(current_block) => {
				if !resync_registrations {
					match state_chain_client
						.storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>(
							current_block.hash,
						)
						.await
					{
						Ok(events) =>
							for event in events {
								match event {
									CfeEvent::PeerIdRegistered { account_id, pubkey, port, ip } => {
										let update = match PeerInfo::new(
											account_id.clone(),
											pubkey,
											ip.into(),
											port,
										) {
											Ok(peer_info) => PeerUpdate::Registered(peer_info),
											// The peer can't be authenticated with this key, so
											// it counts as unregistered.
											Err(e) => {
												warn!("Ignoring the peer id registered by {account_id}: {e}");
												PeerUpdate::Deregistered(account_id)
											},
										};
										if !send(update) {
											return
										}
									},
									CfeEvent::PeerIdDeregistered { account_id, .. } => {
										if !send(PeerUpdate::Deregistered(account_id)) {
											return
										}
									},
									// We only care about peer registration events
									_ => {},
								}
							},
						Err(error) => {
							warn!("Failed to read peer registration events: {error:#}");
							resync_registrations = true;
						},
					}
				}
				if resync_registrations {
					match get_peer_infos(&*state_chain_client, current_block.hash).await {
						Ok(peer_infos) => {
							if !send(PeerUpdate::RegisteredPeers(peer_infos)) {
								return
							}
							resync_registrations = false;
						},
						Err(error) => warn!("Failed to read registered peers: {error:#}"),
					}
				}

				// The allowed set changes without an event, e.g. when a rotation starts. On failure
				// the core keeps the previous set.
				match get_allowed_accounts(&*state_chain_client, current_block.hash).await {
					Ok(allowed_accounts) =>
						if !send(PeerUpdate::AllowedAccounts(allowed_accounts)) {
							return
						},
					Err(error) => warn!("Failed to read the set of allowed p2p peers: {error:#}"),
				}

				// If governance has changed the network-wide transport, have the supervisor switch
				// to it in-process. Otherwise the current transport keeps running.
				match read_transport(&*state_chain_client, current_block.hash).await {
					Ok(Some(on_chain_transport)) => {
						unsupported_transport_reported = false;
						if on_chain_transport != current_transport {
							info!(
								"P2P transport changed from {current_transport} to \
								 {on_chain_transport}; switching in-process"
							);
							// The supervisor only goes away when the engine is shutting down.
							let _ = transport_restart_sender
								.send(to_engine_transport(on_chain_transport));
							current_transport = on_chain_transport;
						}
					},
					Ok(None) =>
						if !std::mem::replace(&mut unsupported_transport_reported, true) {
							error!(
								"The State Chain has selected a P2P transport this engine doesn't \
								 support, so it stays on {current_transport}: upgrade the engine"
							);
						},
					Err(error) => warn!("Failed to read the P2P transport: {error:#}"),
				}
			},
			None => {
				error!("Exiting as State Chain block stream ended");
				break
			},
		}
	}
}

/// The transport governance has selected, or `None` if it was added after this engine was built.
///
/// Read as a raw byte rather than decoded as the runtime's type, so that a transport this engine
/// doesn't know can't fail the read.
async fn read_transport<StateChainClient: StorageApi>(
	state_chain_client: &StateChainClient,
	block_hash: H256,
) -> anyhow::Result<Option<cf_primitives::P2pTransport>> {
	use codec::Decode;
	use frame_support::{storage::types::OptionQuery, traits::GetDefault};

	Ok(state_chain_client
		.storage_item::<u8, GetDefault, OptionQuery>(
			pallet_cf_environment::P2pTransportValue::<Runtime>::_hashed_key(),
			block_hash,
		)
		.await?
		.map_or(Some(Default::default()), |index| {
			cf_primitives::P2pTransport::decode(&mut &[index][..]).ok()
		}))
}

async fn get_peer_infos<StateChainClient: StorageApi>(
	state_chain_client: &StateChainClient,
	block_hash: H256,
) -> anyhow::Result<BTreeMap<AccountId, PeerInfo>> {
	Ok(state_chain_client
		.storage_map::<AccountPeerMapping<Runtime>, Vec<_>>(block_hash)
		.await?
		.into_iter()
		.filter_map(|(account_id, (pubkey, port, ip))| {
			match PeerInfo::new(account_id.clone(), pubkey, ip.into(), port) {
				Ok(peer_info) => Some((account_id, peer_info)),
				Err(e) => {
					warn!("Ignoring the peer id registered by {account_id}: {e}");
					None
				},
			}
		})
		.collect())
}

/// The accounts the p2p core admits: the authorities of every epoch that has not expired, plus the
/// candidates of a rotation in progress. Registering a peer id only requires the validator role, so
/// admitting every registered peer would expose the p2p stack to accounts that never take part in a
/// ceremony. Previous epochs are included because a signing request keeps the epoch it was
/// requested in across retries, so its ceremonies can include authorities that have since left.
async fn get_allowed_accounts<StateChainClient: StorageApi>(
	state_chain_client: &StateChainClient,
	block_hash: H256,
) -> anyhow::Result<BTreeSet<AccountId>> {
	// The validator pallet removes an epoch's entry when the epoch expires, so this holds exactly
	// the unexpired epochs, including the current one.
	let (unexpired_authorities, rotation_phase) = futures::try_join!(
		state_chain_client.storage_map::<HistoricalAuthorities<Runtime>, Vec<_>>(block_hash),
		state_chain_client.storage_value::<CurrentRotationPhase<Runtime>>(block_hash),
	)?;

	Ok(unexpired_authorities
		.into_iter()
		.flat_map(|(_epoch, authorities)| authorities)
		.chain(rotation_candidates(rotation_phase))
		.collect())
}

/// Excludes banned candidates, which take no further part in the rotation.
fn rotation_candidates(rotation_phase: RotationPhase<Runtime>) -> BTreeSet<AccountId> {
	match rotation_phase {
		RotationPhase::Idle => BTreeSet::new(),
		RotationPhase::KeygensInProgress(rotation_state) |
		RotationPhase::KeyHandoversInProgress(rotation_state) |
		RotationPhase::ActivatingKeys(rotation_state) |
		RotationPhase::NewKeysActivated(rotation_state) => rotation_state.authority_candidates(),
		RotationPhase::SessionRotating(new_authorities, _bond) =>
			new_authorities.into_iter().collect(),
	}
}
