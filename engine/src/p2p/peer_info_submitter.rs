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

use std::{
	net::{IpAddr, Ipv6Addr},
	sync::Arc,
};

use anyhow::Result;

use cf_utilities::Port;
use codec::Encode;
use sp_core::H256;
use tracing::info;

use crate::p2p::PeerInfo;

use engine_sc_client::{
	chain_api::ChainApi,
	extrinsic_api::signed::{SignedExtrinsicApi, UntilFinalized},
	storage_api::StorageApi,
};

use engine_p2p::P2PKey;

async fn update_registered_peer_id<StateChainClient>(
	p2p_key: &P2PKey,
	state_chain_client: &Arc<StateChainClient>,
	ip_address: Ipv6Addr,
	cfe_port: Port,
) -> Result<()>
where
	StateChainClient: SignedExtrinsicApi,
{
	let peer_id = sp_core::ed25519::Public::from(p2p_key.signing_key.verifying_key().to_bytes());

	let signature = {
		use ed25519_dalek::Signer;
		let payload = &state_chain_client.account_id().encode();
		p2p_key.signing_key.sign(payload)
	};

	state_chain_client
		.finalize_signed_extrinsic(pallet_cf_validator::Call::register_peer_id {
			peer_id,
			port: cfe_port,
			ip_address: ip_address.into(),
			// We sign over our account id
			signature: sp_core::ed25519::Signature::from(signature.to_bytes()),
		})
		.await
		.until_finalized()
		.await?;

	Ok(())
}

/// Check if the peer info needs to be updated.
///
/// Compares IP, port, and Ed25519 public key (both transports now store this).
fn peer_info_needs_update(
	p2p_key: &P2PKey,
	ip_address: Ipv6Addr,
	cfe_port: Port,
	previous: &Option<PeerInfo>,
) -> bool {
	match previous {
		None => true,
		Some(peer_info) =>
			peer_info.ip != ip_address ||
				peer_info.port != cfe_port ||
				peer_info.ed_pubkey != p2p_key.signing_key.verifying_key().to_bytes(),
	}
}

pub(super) async fn ensure_peer_info_registered<StateChainClient>(
	p2p_key: &P2PKey,
	state_chain_client: &Arc<StateChainClient>,
	ip_address: IpAddr,
	cfe_port: Port,
	previous_registered_peer_info: Option<PeerInfo>,
) -> Result<()>
where
	StateChainClient: StorageApi + SignedExtrinsicApi + ChainApi + Send + Sync,
{
	let ip_address = match ip_address {
		IpAddr::V4(ipv4) => ipv4.to_ipv6_mapped(),
		IpAddr::V6(ipv6) => ipv6,
	};

	if peer_info_needs_update(p2p_key, ip_address, cfe_port, &previous_registered_peer_info) {
		let extra_info = match previous_registered_peer_info.as_ref() {
			Some(peer_info) => {
				format!(
					"Node was previously registered with address [{}]:{}",
					peer_info.ip, peer_info.port
				)
			},
			None => String::from("Node previously did not have a registered address"),
		};

		let ed25519_pubkey = hex::encode(p2p_key.signing_key.verifying_key().to_bytes());
		info!(
			"Registering node's peer info. Address: [{ip_address}]:{cfe_port}, Ed25519 public key: {ed25519_pubkey}. {extra_info}."
		);

		update_registered_peer_id(p2p_key, state_chain_client, ip_address, cfe_port).await?;
		info!("Our peer info registration is now up to date!");
	} else {
		info!("Our peer info registration is already up to date!");
	}

	Ok(())
}

pub async fn get_current_peer_infos<StateChainClient>(
	state_chain_client: &Arc<StateChainClient>,
	block_hash: H256,
) -> anyhow::Result<Vec<PeerInfo>>
where
	StateChainClient: StorageApi + ChainApi,
{
	let peer_infos: Vec<_> = state_chain_client
		.storage_map::<pallet_cf_validator::AccountPeerMapping<state_chain_runtime::Runtime>, Vec<_>>(
			block_hash,
		)
		.await?
		.into_iter()
		.map(|(account_id, (public_key, port, ip_address))| {
			PeerInfo::new(account_id, public_key, ip_address.into(), port)
		})
		.collect();

	Ok(peer_infos)
}

#[cfg(test)]
mod tests {
	use std::net::Ipv4Addr;

	use super::*;
	use engine_sc_client::{
		extrinsic_api::signed::{MockUntilFinalized, MockUntilInBlock},
		mocks::MockStateChainClient,
	};
	use mockall::predicate::eq;
	use sp_core::ed25519;
	use state_chain_runtime::{AccountId, Runtime};

	const PORT: Port = 8078;

	fn ip() -> Ipv6Addr {
		Ipv4Addr::new(1, 2, 3, 4).to_ipv6_mapped()
	}

	fn pubkey(key: &P2PKey) -> ed25519::Public {
		ed25519::Public::from(key.signing_key.verifying_key().to_bytes())
	}

	fn registered(key: &P2PKey, ip: Ipv6Addr, port: Port) -> Option<PeerInfo> {
		Some(PeerInfo::new(AccountId::new([1; 32]), pubkey(key), ip, port))
	}

	#[test]
	fn needs_update_when_any_registered_detail_differs() {
		let key = P2PKey::new(&[7; 32]);
		let needs_update = |previous| peer_info_needs_update(&key, ip(), PORT, &previous);

		assert!(needs_update(None));
		assert!(!needs_update(registered(&key, ip(), PORT)));
		assert!(needs_update(registered(&key, Ipv4Addr::new(5, 6, 7, 8).to_ipv6_mapped(), PORT)));
		assert!(needs_update(registered(&key, ip(), PORT + 1)));
		assert!(needs_update(registered(&P2PKey::new(&[8; 32]), ip(), PORT)));
	}

	#[tokio::test]
	async fn registers_our_peer_info_signed_over_our_account() {
		use ed25519_dalek::Signer;

		let key = P2PKey::new(&[7; 32]);
		let account = AccountId::new([1; 32]);

		let mut state_chain_client = MockStateChainClient::new();
		state_chain_client.expect_account_id().return_const(account.clone());
		state_chain_client
			.expect_finalize_signed_extrinsic::<pallet_cf_validator::Call<Runtime>>()
			.with(eq(pallet_cf_validator::Call::<Runtime>::register_peer_id {
				peer_id: pubkey(&key),
				port: PORT,
				ip_address: ip().into(),
				signature: ed25519::Signature::from(
					key.signing_key.sign(&account.encode()).to_bytes(),
				),
			}))
			.once()
			.return_once(|_| {
				let mut until_finalized = MockUntilFinalized::new();
				until_finalized.expect_until_finalized().return_once(|| {
					Ok(cf_node_client::ExtrinsicData {
						tx_hash: Default::default(),
						events: vec![],
						header: <state_chain_runtime::Header as sp_runtime::traits::Header>::new(
							0,
							Default::default(),
							Default::default(),
							Default::default(),
							Default::default(),
						),
						dispatch_info: Default::default(),
						block_hash: Default::default(),
						tx_index: Default::default(),
					})
				});
				(MockUntilInBlock::new(), until_finalized)
			});

		// The IPv4 address is registered as IPv4-mapped IPv6.
		ensure_peer_info_registered(
			&key,
			&Arc::new(state_chain_client),
			IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)),
			PORT,
			registered(&key, ip(), PORT + 1),
		)
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn does_not_register_when_already_up_to_date() {
		let key = P2PKey::new(&[7; 32]);

		// Any call to the client would fail the test: the mock has no expectations.
		ensure_peer_info_registered(
			&key,
			&Arc::new(MockStateChainClient::new()),
			IpAddr::V6(ip()),
			PORT,
			registered(&key, ip(), PORT),
		)
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn reads_the_registered_peers() {
		let block_hash = H256::from_low_u64_le(1);
		let account = AccountId::new([1; 32]);
		let pubkey = ed25519::Public::from([2; 32]);

		let mut state_chain_client = MockStateChainClient::new();
		state_chain_client
			.expect_storage_map::<pallet_cf_validator::AccountPeerMapping<Runtime>, Vec<_>>()
			.with(eq(block_hash))
			.once()
			.return_once({
				let account = account.clone();
				move |_| Ok(vec![(account, (pubkey, PORT, ip().into()))])
			});

		assert_eq!(
			get_current_peer_infos(&Arc::new(state_chain_client), block_hash).await.unwrap(),
			vec![PeerInfo::new(account, pubkey, ip(), PORT)]
		);
	}
}
