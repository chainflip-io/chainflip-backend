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

use super::*;

use std::{collections::BTreeSet, net::Ipv6Addr};

use cf_primitives::{Ed25519PublicKey, P2pTransport};
use cf_utilities::cached_stream::MakeCachedStream;
use engine_sc_client::{
	mocks::MockStateChainClient, storage_api::StorageValueAssociatedTypes,
	stream_api::StateChainStream, BlockInfo,
};
use mockall::predicate::eq;
use pallet_cf_environment::P2pTransportValue;
use pallet_cf_validator::RotationState;
use tokio::sync::mpsc;

type CfeEvent = pallet_cf_cfe_interface::CfeEvent<Runtime>;

const US: u8 = 0;
const PORT: u16 = 8078;

fn account(id: u8) -> AccountId {
	AccountId::new([id; 32])
}

fn accounts(ids: &[u8]) -> BTreeSet<AccountId> {
	ids.iter().copied().map(account).collect()
}

fn pubkey(id: u8) -> Ed25519PublicKey {
	Ed25519PublicKey::from_raw(
		ed25519_dalek::SigningKey::from_bytes(&[id; 32]).verifying_key().to_bytes(),
	)
}

/// A comparable summary of a [`PeerUpdate`], which isn't `PartialEq`.
#[derive(Debug, PartialEq, Eq)]
enum Update {
	Registered(AccountId),
	Deregistered(AccountId),
	RegisteredPeers(BTreeSet<AccountId>),
	AllowedAccounts(BTreeSet<AccountId>),
}

fn summarise(updates: impl IntoIterator<Item = PeerUpdate>) -> Vec<Update> {
	updates
		.into_iter()
		.map(|update| match update {
			PeerUpdate::Registered(peer_info) => Update::Registered(peer_info.account_id),
			PeerUpdate::Deregistered(account_id) => Update::Deregistered(account_id),
			PeerUpdate::RegisteredPeers(peer_infos) =>
				Update::RegisteredPeers(peer_infos.into_keys().collect()),
			PeerUpdate::AllowedAccounts(allowed_accounts) =>
				Update::AllowedAccounts(allowed_accounts),
		})
		.collect()
}

fn keygens_in_progress(candidates: &[u8], banned: &[u8]) -> RotationPhase<Runtime> {
	RotationPhase::KeygensInProgress(RotationState {
		primary_candidates: candidates.iter().copied().map(account).collect(),
		banned: accounts(banned),
		bond: 0,
		new_epoch_index: 6,
	})
}

fn registered(id: u8) -> CfeEvent {
	CfeEvent::PeerIdRegistered {
		account_id: account(id),
		pubkey: pubkey(id),
		port: PORT,
		ip: Ipv6Addr::LOCALHOST.into(),
	}
}

fn deregistered(id: u8) -> CfeEvent {
	CfeEvent::PeerIdDeregistered { account_id: account(id), pubkey: pubkey(id) }
}

fn block(number: u32) -> BlockInfo {
	BlockInfo {
		parent_hash: H256::from_low_u64_le(number.saturating_sub(1).into()),
		hash: H256::from_low_u64_le(number.into()),
		number,
	}
}

fn unavailable() -> jsonrpsee::core::ClientError {
	jsonrpsee::core::ClientError::Custom("unavailable".into())
}

fn expect_events(client: &mut MockStateChainClient, block_hash: H256, events: Vec<CfeEvent>) {
	client
		.expect_storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>()
		.with(eq(block_hash))
		.once()
		.return_once(move |_| Ok(events));
}

fn expect_events_unavailable(client: &mut MockStateChainClient, block_hash: H256) {
	client
		.expect_storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>()
		.with(eq(block_hash))
		.once()
		.return_once(|_| Err(unavailable()));
}

fn expect_registered_peers(
	client: &mut MockStateChainClient,
	block_hash: H256,
	registered: Option<&[u8]>,
) {
	let registered = registered.map(|ids| {
		ids.iter()
			.map(|&id| (account(id), (pubkey(id), PORT, Ipv6Addr::LOCALHOST.into())))
			.collect::<Vec<_>>()
	});
	client
		.expect_storage_map::<AccountPeerMapping<Runtime>, Vec<_>>()
		.with(eq(block_hash))
		.once()
		.return_once(move |_| registered.ok_or_else(unavailable));
}

/// Expects the reads of the allowed set, with `authorities` in the only unexpired epoch.
fn expect_allowed_set(
	client: &mut MockStateChainClient,
	block_hash: H256,
	authorities: &[u8],
	candidates: &[u8],
) {
	let authorities: Vec<_> = authorities.iter().copied().map(account).collect();
	let rotation_phase = if candidates.is_empty() {
		RotationPhase::Idle
	} else {
		keygens_in_progress(candidates, &[])
	};
	client
		.expect_storage_map::<HistoricalAuthorities<Runtime>, Vec<_>>()
		.with(eq(block_hash))
		.once()
		.return_once(move |_| Ok(vec![(1, authorities)]));
	client
		.expect_storage_value::<CurrentRotationPhase<Runtime>>()
		.with(eq(block_hash))
		.once()
		.return_once(move |_| Ok(rotation_phase));
}

/// Registrations whose key isn't a valid Ed25519 point are left out.
#[tokio::test]
async fn reads_the_registered_peers_with_valid_keys() {
	let block_hash = H256::from_low_u64_le(1);
	let invalid_key = (0..=u8::MAX)
		.map(|byte| Ed25519PublicKey::from_raw([byte; 32]))
		.find(|key| ed25519_dalek::VerifyingKey::from_bytes(&key.0).is_err())
		.unwrap();

	let mut client = MockStateChainClient::new();
	client
		.expect_storage_map::<AccountPeerMapping<Runtime>, Vec<_>>()
		.with(eq(block_hash))
		.once()
		.return_once(move |_| {
			Ok(vec![
				(account(1), (pubkey(1), PORT, Ipv6Addr::LOCALHOST.into())),
				(account(2), (invalid_key, PORT, Ipv6Addr::LOCALHOST.into())),
			])
		});

	assert_eq!(
		get_peer_infos(&client, block_hash).await.unwrap(),
		BTreeMap::from([(
			account(1),
			PeerInfo::new(account(1), pubkey(1), Ipv6Addr::LOCALHOST, PORT).unwrap()
		)])
	);
}

/// Expects the read of the network-wide transport selection; `None` is a failed read.
fn expect_transport(
	client: &mut MockStateChainClient,
	block_hash: H256,
	transport: Option<P2pTransport>,
) {
	use codec::Encode;
	expect_stored_transport(
		client,
		block_hash,
		transport.map(|transport| Some(transport.encode()[0])),
	);
}

/// Expects the read of the network-wide transport selection, as the byte stored, if any; `None`
/// is a failed read.
fn expect_stored_transport(
	client: &mut MockStateChainClient,
	block_hash: H256,
	stored: Option<Option<u8>>,
) {
	use frame_support::{storage::types::OptionQuery, traits::GetDefault};
	client
		.expect_storage_item::<u8, GetDefault, OptionQuery>()
		.withf(move |key, hash| {
			*key == P2pTransportValue::<Runtime>::_hashed_key() && *hash == block_hash
		})
		.once()
		.return_once(move |_, _| stored.ok_or_else(unavailable));
}

/// Runs the monitor over `blocks`, returning the peer updates and transport switches it sent.
async fn run_monitor(
	client: MockStateChainClient,
	initial_transport: P2pTransport,
	blocks: Vec<BlockInfo>,
) -> (Vec<Update>, Vec<engine_p2p::Transport>) {
	let (peer_update_sender, mut peer_update_receiver) = mpsc::unbounded_channel();
	let (restart_sender, mut restart_receiver) = mpsc::unbounded_channel();
	// The initial block is cached rather than streamed, as `monitor_peers` skips it.
	let sc_block_stream =
		StateChainStream::<FINALIZED, _>::new(tokio_stream::iter(blocks).make_cached(block(0)));

	monitor_peers(
		Arc::new(client),
		sc_block_stream,
		peer_update_sender,
		restart_sender,
		initial_transport,
	)
	.await;

	(
		summarise(std::iter::from_fn(|| peer_update_receiver.try_recv().ok())),
		std::iter::from_fn(|| restart_receiver.try_recv().ok()).collect(),
	)
}

#[tokio::test]
async fn monitor_peers_forwards_registrations_and_the_allowed_set() {
	let mut client = MockStateChainClient::new();

	// Block 1: every registration is forwarded, allowed or not, as the core decides who to admit.
	// A rotation makes 2 a candidate.
	let block_1 = block(1);
	expect_transport(&mut client, block_1.hash, Some(P2pTransport::Zmq));
	expect_events(&mut client, block_1.hash, vec![registered(1), registered(3)]);
	expect_allowed_set(&mut client, block_1.hash, &[US, 1], &[US, 1, 2]);

	// Block 2: reading the allowed set fails, so no set is sent, and 1's deregistration still goes
	// through.
	let block_2 = block(2);
	expect_transport(&mut client, block_2.hash, Some(P2pTransport::Zmq));
	expect_events(&mut client, block_2.hash, vec![deregistered(1)]);
	client
		.expect_storage_map::<HistoricalAuthorities<Runtime>, Vec<_>>()
		.with(eq(block_2.hash))
		.once()
		.return_once(|_| Err(unavailable()));
	client
		.expect_storage_value::<CurrentRotationPhase<Runtime>>()
		.with(eq(block_2.hash))
		.times(0..=1)
		.returning(|_| Ok(RotationPhase::Idle));

	// Block 3: reading the events fails, then the fallback fails.
	let block_3 = block(3);
	expect_transport(&mut client, block_3.hash, Some(P2pTransport::Zmq));
	expect_events_unavailable(&mut client, block_3.hash);
	expect_registered_peers(&mut client, block_3.hash, None);
	expect_allowed_set(&mut client, block_3.hash, &[US, 1], &[]);

	// Block 4: the read all fallback is re-tried
	let block_4 = block(4);
	expect_transport(&mut client, block_4.hash, Some(P2pTransport::Zmq));
	expect_registered_peers(&mut client, block_4.hash, Some(&[US, 2, 3]));
	expect_allowed_set(&mut client, block_4.hash, &[US, 1], &[]);

	// Block 5: back to reading the events.
	let block_5 = block(5);
	expect_transport(&mut client, block_5.hash, Some(P2pTransport::Zmq));
	expect_events(&mut client, block_5.hash, vec![registered(4)]);
	expect_allowed_set(&mut client, block_5.hash, &[US, 1], &[]);

	let (updates, restarts) =
		run_monitor(client, P2pTransport::Zmq, vec![block_1, block_2, block_3, block_4, block_5])
			.await;

	assert_eq!(restarts, vec![]);
	assert_eq!(
		updates,
		vec![
			Update::Registered(account(1)),
			Update::Registered(account(3)),
			Update::AllowedAccounts(accounts(&[US, 1, 2])),
			Update::Deregistered(account(1)),
			Update::AllowedAccounts(accounts(&[US, 1])),
			Update::RegisteredPeers(accounts(&[US, 2, 3])),
			Update::AllowedAccounts(accounts(&[US, 1])),
			Update::Registered(account(4)),
			Update::AllowedAccounts(accounts(&[US, 1])),
		]
	);
}

#[test]
fn rotation_candidates_follow_the_rotation_phase() {
	assert!(rotation_candidates(RotationPhase::Idle).is_empty());
	assert_eq!(rotation_candidates(keygens_in_progress(&[1, 2], &[])), accounts(&[1, 2]));
	assert_eq!(rotation_candidates(keygens_in_progress(&[1, 2, 3], &[2])), accounts(&[1, 3]));
	assert_eq!(
		rotation_candidates(RotationPhase::SessionRotating(vec![account(3)], 0)),
		accounts(&[3])
	);
}

#[tokio::test]
async fn allowed_accounts_cover_unexpired_epochs_and_rotation_candidates() {
	let block_hash = H256::repeat_byte(1);
	let mut state_chain_client = MockStateChainClient::new();

	// The current epoch 5 and the unexpired epoch 4.
	state_chain_client
		.expect_storage_map::<HistoricalAuthorities<Runtime>, Vec<_>>()
		.with(eq(block_hash))
		.once()
		.return_once(|_| {
			Ok(vec![(4, vec![account(2), account(3)]), (5, vec![account(1), account(2)])])
		});
	state_chain_client
		.expect_storage_value::<CurrentRotationPhase<Runtime>>()
		.with(eq(block_hash))
		.once()
		.return_once(|_| Ok(keygens_in_progress(&[1, 4], &[])));

	assert_eq!(
		get_allowed_accounts(&state_chain_client, block_hash).await.unwrap(),
		accounts(&[1, 2, 3, 4])
	);
}

#[tokio::test]
async fn monitor_peers_signals_each_transport_change_once() {
	let mut client = MockStateChainClient::new();
	let blocks: Vec<_> = (1..=4).map(block).collect();
	for (block, transport) in blocks.iter().zip([
		Some(P2pTransport::Quic),
		// Unchanged.
		Some(P2pTransport::Quic),
		// A failed read is not a change.
		None,
		Some(P2pTransport::Zmq),
	]) {
		expect_events(&mut client, block.hash, vec![]);
		expect_allowed_set(&mut client, block.hash, &[US], &[]);
		expect_transport(&mut client, block.hash, transport);
	}

	let (_updates, restarts) = run_monitor(client, P2pTransport::Zmq, blocks).await;

	assert_eq!(restarts, vec![engine_p2p::Transport::Quic, engine_p2p::Transport::Zmq]);
}

/// A transport added after this engine was built leaves the current one running, and doesn't
/// stop the engine following later changes. Nothing stored means the default.
#[tokio::test]
async fn monitor_peers_stays_on_its_transport_when_governance_selects_an_unknown_one() {
	let mut client = MockStateChainClient::new();
	let blocks: Vec<_> = (1..=4).map(block).collect();
	for (block, stored) in blocks.iter().zip([Some(200), Some(200), Some(1), None]) {
		expect_events(&mut client, block.hash, vec![]);
		expect_allowed_set(&mut client, block.hash, &[US], &[]);
		expect_stored_transport(&mut client, block.hash, Some(stored));
	}

	let (_updates, restarts) = run_monitor(client, P2pTransport::Zmq, blocks).await;

	assert_eq!(restarts, vec![engine_p2p::Transport::Quic, engine_p2p::Transport::Zmq]);
}

async fn start_error(ip_address: IpAddr, allow_local_ip: bool) -> String {
	let settings = P2PSettings {
		node_key_file: "/does/not/exist".into(),
		ip_address,
		port: PORT,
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
