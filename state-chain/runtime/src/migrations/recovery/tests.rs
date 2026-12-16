// Copyright 2026 Chainflip Labs GmbH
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
use crate::{AccountId, EvmInstance};
use cf_chains::evm::{Address, AggKey};
use cf_primitives::chains::assets::{eth, tron};
use frame_support::storage::unhashed;
use hex_literal::hex;
use sp_core::H256;

fn seed_pending_redemption(account_id: &AccountId, amount: u128, redeem_address: Address) {
	let funded = amount + 123;
	pallet_cf_flip::TotalIssuance::<Runtime>::mutate(|total| *total += funded);
	pallet_cf_flip::OffchainFunds::<Runtime>::mutate(|total| *total += funded);
	<crate::Flip as cf_traits::Funding>::credit_funds(account_id, funded);
	<crate::Flip as cf_traits::Funding>::try_initiate_redemption(account_id, amount).unwrap();
	pallet_cf_funding::PendingRedemptions::<Runtime>::insert(
		account_id,
		pallet_cf_funding::PendingRedemptionInfo { total: amount, restricted: 0, redeem_address },
	);
}

fn setup() {
	frame_system::BlockHash::<Runtime>::insert(0, H256::from(genesis_hashes::BERGHAIN));
	frame_system::Pallet::<Runtime>::set_block_number(1);
	pallet_cf_threshold_signature::CurrentKeyEpoch::<Runtime, EvmInstance>::put(1);
	pallet_cf_threshold_signature::Keys::<Runtime, EvmInstance>::insert(
		1,
		AggKey::from_private_key_bytes([1; 32]),
	);
	pallet_cf_environment::EthereumSupportedAssets::<Runtime>::insert(
		eth::Asset::Usdt,
		Address::from(hex!("dac17f958d2ee523a2206206994597c13d831ec7")),
	);
	pallet_cf_environment::EthereumChainId::<Runtime>::put(1);
	pallet_cf_environment::EthereumVaultAddress::<Runtime>::put(Address::repeat_byte(3));
	pallet_cf_environment::EthereumKeyManagerAddress::<Runtime>::put(Address::repeat_byte(5));
	pallet_cf_chain_tracking::CurrentChainState::<Runtime, EthereumInstance>::put(
		cf_chains::ChainState::<Ethereum> { block_height: 200, tracked_data: Default::default() },
	);
	broadcast::BroadcastIdCounter::<Runtime, EthereumInstance>::put(300000);
	pallet_cf_environment::TronSupportedAssets::<Runtime>::insert(
		tron::Asset::TrxUsdt,
		Address::from(hex!("a614f803b6fd780986a42c78ec9c7f77e6ded13c")),
	);
	pallet_cf_environment::TronChainId::<Runtime>::put(728126428);
	pallet_cf_environment::TronVaultAddress::<Runtime>::put(Address::repeat_byte(4));
	pallet_cf_environment::TronKeyManagerAddress::<Runtime>::put(Address::repeat_byte(6));
	pallet_cf_chain_tracking::CurrentChainState::<Runtime, TronInstance>::put(
		cf_chains::ChainState::<Tron> { block_height: 200, tracked_data: Default::default() },
	);
	broadcast::BroadcastIdCounter::<Runtime, TronInstance>::put(20000);
	broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::put(BTreeSet::from([299726]));
	broadcast::AbortedBroadcasts::<Runtime, TronInstance>::put(BTreeSet::from([15123, 15165]));
	let redemption = records::redemption();
	seed_pending_redemption(&redemption.account_id, redemption.amount, redemption.redeem_address);
}

fn run_migration() {
	#[cfg(feature = "try-runtime")]
	let before = Migration::pre_upgrade().unwrap();
	Migration::on_runtime_upgrade();
	#[cfg(feature = "try-runtime")]
	Migration::post_upgrade(before).unwrap();
}

#[test]
fn fetches_remaining_usdt_from_deployed_ethereum_channel() {
	use cf_chains::{
		eth::api::EthereumApi,
		evm::{api::EvmCall, Token},
	};
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		run_migration();
		assert_eq!(broadcast::BroadcastIdCounter::<Runtime, EthereumInstance>::get(), 300001);
		assert!(broadcast::PendingBroadcasts::<Runtime, EthereumInstance>::get().contains(&300001));
		let calls =
			pallet_cf_threshold_signature::RequestCallback::<Runtime, EvmInstance>::iter_values()
				.filter_map(|callback| match callback {
					crate::RuntimeCall::EthereumBroadcaster(
						broadcast::Call::on_signature_ready {
							broadcast_id: 300001,
							should_broadcast: true,
							api_call,
							..
						},
					) => Some(api_call),
					_ => None,
				})
				.collect::<Vec<_>>();
		assert_eq!(calls.len(), 1);
		let EthereumApi::AllBatch(transaction) = *calls.into_iter().next().unwrap() else {
			panic!("Expected an Ethereum allBatch call")
		};
		assert_eq!(transaction.replay_protection.contract_address, Address::repeat_byte(3));
		assert_eq!(transaction.chain_id(), 1);
		assert_eq!(
			transaction.call.function_call_args(),
			vec![
				Token::Array(vec![]),
				Token::Array(vec![Token::Tuple(vec![
					Token::Address(Address::from(hex!("cecc278e2ec0edba38d5e4d29b61f26fe9de96da"))),
					Token::Address(Address::from(hex!("dac17f958d2ee523a2206206994597c13d831ec7"))),
				])]),
				Token::Array(vec![]),
			]
		);
	});
}

#[test]
fn fetch_signing_requests_reach_the_engines() {
	use frame_support::traits::Hooks;
	use pallet_cf_cfe_interface::{CfeEvent, CfeEvents};

	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		// A signer for the key's epoch, so the requests are sent to the engines.
		pallet_cf_validator::HistoricalAuthorities::<Runtime>::insert(
			1,
			vec![AccountId::new([1; 32])],
		);
		run_migration();
		<pallet_cf_cfe_interface::Pallet<Runtime> as Hooks<_>>::on_initialize(2);

		// One for the Ethereum fetch and one for the batched Tron fetches.
		assert_eq!(
			CfeEvents::<Runtime>::get()
				.into_iter()
				.filter(|event| matches!(
					event,
					CfeEvent::<Runtime>::EvmThresholdSignatureRequest(_)
				))
				.count(),
			2
		);
	});
}

#[test]
fn unsupported_ethereum_recovery_asset_rolls_back_cleanup_and_signing() {
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		pallet_cf_environment::EthereumSupportedAssets::<Runtime>::remove(eth::Asset::Usdt);
		let before = sp_io::storage::root(sp_runtime::StateVersion::V1);
		assert!(migrate().is_err());
		assert_eq!(sp_io::storage::root(sp_runtime::StateVersion::V1), before);
	});
}

#[test]
fn imports_swap_claims_and_restores_unpaid_withdrawals_and_reimbursements() {
	use cf_primitives::{Asset, AssetAmount};
	use pallet_cf_asset_balances::{ExternalOwner, FreeBalances, Liabilities};
	use sp_std::collections::btree_map::BTreeMap;
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		let lp = AccountId::new(hex_literal::hex!(
			"d2da68c05abc48968a261becb6c85e4a0882ed9b73b3590e634c084271758e48"
		));
		FreeBalances::<Runtime>::insert(&lp, Asset::Usdc, 12345);
		let validator = cf_chains::ForeignChainAddress::Eth(Address::from(hex_literal::hex!(
			"20161dd5a8486ede75382cf379d041a26513ca47"
		)));
		Liabilities::<Runtime>::insert(
			Asset::Eth,
			BTreeMap::from([(ExternalOwner::Account(validator.clone()), 987)]),
		);
		run_migration();
		let payouts = InFlightPayouts::<Runtime>::iter_values().collect::<Vec<_>>();
		assert_eq!(payouts.len(), 71);
		let mut totals = BTreeMap::<Asset, AssetAmount>::new();
		for payout in payouts {
			*totals.entry(payout.asset).or_default() += payout.amount;
		}
		assert_eq!(
			totals,
			BTreeMap::from([
				(Asset::Btc, 1_361_030_473),
				(Asset::Usdc, 148_666_805_078),
				(Asset::Usdt, 92_156_014_528),
				(Asset::Eth, 1_180_725_166_104_229_281),
			])
		);
		assert_eq!(FreeBalances::<Runtime>::get(lp, Asset::Usdc), 57_857_544_681 + 12345);
		assert_eq!(
			FreeBalances::<Runtime>::iter().map(|(_, _, amount)| amount).sum::<u128>(),
			322_594_270_394 + 12345
		);
		assert_eq!(
			Liabilities::<Runtime>::get(Asset::Eth)
				.get(&ExternalOwner::Account(validator))
				.copied(),
			Some(49_502_662_538_315_652 + 987)
		);
		assert_eq!(
			Liabilities::<Runtime>::get(Asset::Eth).values().copied().sum::<u128>(),
			368_701_446_048_986_732 + 987
		);
		let (mut swaps, mut refunds, mut rejected, mut withdrawals, mut reimbursements) =
			(0, 0, 0, 0, 0);
		for event in frame_system::Pallet::<Runtime>::events() {
			match event.event {
				crate::RuntimeEvent::AssetBalances(
					pallet_cf_asset_balances::Event::InFlightPayoutRecorded {
						payout_id,
						asset,
						amount,
						source,
						..
					},
				) => {
					let payout = InFlightPayouts::<Runtime>::get(payout_id).unwrap();
					assert_eq!((asset, amount), (payout.asset, payout.amount));
					match source {
						RecoverySource::Swap { is_refund: false, .. } => swaps += 1,
						RecoverySource::Swap { is_refund: true, .. } => refunds += 1,
						RecoverySource::RejectedDeposit { deposit_transaction_hash } => {
							rejected += 1;
							assert_eq!(
								deposit_transaction_hash,
								hex_literal::hex!(
									"b9c44e612db8bbdf0b993bf4163efc021e35991530de4ba3977a842af403a54d"
								)
							);
							assert_eq!(payout.refund_address, payout.destination);
							assert_eq!(payout.amount, 59_178_626_719_672_000);
						},
						_ => panic!(
							"Only swap and rejected-deposit claims belong in the external inventory"
						),
					}
				},
				crate::RuntimeEvent::AssetBalances(
					pallet_cf_asset_balances::Event::RecoveryBalanceRestored { source, .. },
				) => match source {
					RecoverySource::LpWithdrawal { .. } => withdrawals += 1,
					RecoverySource::ValidatorReimbursement { .. } => reimbursements += 1,
					_ => panic!("Unexpected balance restoration"),
				},
				_ => {},
			}
		}
		assert_eq!((swaps, refunds, rejected, withdrawals, reimbursements), (69, 1, 1, 6, 51));
	});
}

#[test]
fn replaces_signed_wallets_in_restored_and_existing_liabilities() {
	use cf_primitives::Asset;
	use pallet_cf_asset_balances::{ExternalOwner, Liabilities};
	use sp_std::collections::btree_map::BTreeMap;
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		// chud: owed a restored reimbursement, and both wallets are already owed on other chains.
		let (old, new) = (
			Address::from(hex!("66c1ef322e20bfcbaa994d8e34621b20c4161681")),
			Address::from(hex!("eb7273cb221c7a99ea3fe176b43cafb714006b95")),
		);
		let unrelated = ForeignChainAddress::Tron(Address::repeat_byte(9));
		let owner = |address| ExternalOwner::Account(address);
		Liabilities::<Runtime>::insert(
			Asset::ArbEth,
			BTreeMap::from([(owner(ForeignChainAddress::Arb(old)), 5)]),
		);
		Liabilities::<Runtime>::insert(
			Asset::Trx,
			BTreeMap::from([
				(owner(ForeignChainAddress::Tron(old)), 7),
				(owner(ForeignChainAddress::Tron(new)), 11),
				(owner(unrelated.clone()), 13),
			]),
		);

		run_migration();

		assert_eq!(
			Liabilities::<Runtime>::get(Asset::ArbEth),
			BTreeMap::from([(owner(ForeignChainAddress::Arb(new)), 5)])
		);
		assert_eq!(
			Liabilities::<Runtime>::get(Asset::Trx),
			BTreeMap::from([
				(owner(ForeignChainAddress::Tron(new)), 7 + 11),
				(owner(unrelated), 13)
			])
		);
		assert!(!Liabilities::<Runtime>::contains_key(Asset::Bnb));
		let eth = Liabilities::<Runtime>::get(Asset::Eth);
		for (old, new) in records::wallet_replacements() {
			let restored = recovery_transfers()
				.into_iter()
				.filter(|transfer| {
					transfer.destination == ForeignChainAddress::Eth(old) &&
						matches!(transfer.source, RecoverySource::ValidatorReimbursement { .. })
				})
				.map(|transfer| transfer.amount)
				.sum::<u128>();
			assert!(!eth.contains_key(&owner(ForeignChainAddress::Eth(old))));
			assert_eq!(
				eth.get(&owner(ForeignChainAddress::Eth(new))).copied().unwrap_or_default(),
				restored
			);
		}
	});
}

#[test]
fn overflowing_replaced_liability_rolls_back_recovery() {
	use cf_primitives::Asset;
	use pallet_cf_asset_balances::{ExternalOwner, Liabilities};
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		let (old, new) = records::wallet_replacements()[0];
		Liabilities::<Runtime>::insert(
			Asset::Trx,
			sp_std::collections::btree_map::BTreeMap::from([
				(ExternalOwner::Account(ForeignChainAddress::Tron(old)), 1),
				(ExternalOwner::Account(ForeignChainAddress::Tron(new)), u128::MAX),
			]),
		);
		let before = sp_io::storage::root(sp_runtime::StateVersion::V1);
		assert!(migrate().is_err());
		assert_eq!(sp_io::storage::root(sp_runtime::StateVersion::V1), before);
	});
}

#[test]
fn links_payouts_to_original_swap_actions_and_source_refund_addresses() {
	use cf_chains::ForeignChainAddress;
	use cf_primitives::{Asset, SwapRequestId};
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		run_migration();
		let (id, source, reference) = frame_system::Pallet::<Runtime>::events()
			.into_iter()
			.find_map(|event| match event.event {
				crate::RuntimeEvent::AssetBalances(
					pallet_cf_asset_balances::Event::InFlightPayoutRecorded {
						payout_id,
						source,
						reference,
						..
					},
				) if reference.broadcast_id == 185913 => Some((payout_id, source, reference)),
				_ => None,
			})
			.unwrap();
		let refund_address = ForeignChainAddress::Tron(Address::from(hex_literal::hex!(
			"23846ef6beebf6e8b48e57aa7d06ecbefc72a3dc"
		)));
		assert_eq!(
			source,
			RecoverySource::Swap {
				swap_request_id: SwapRequestId(2131339),
				egress_id: (ForeignChain::Bitcoin, 191905),
				refund_address: refund_address.clone(),
				is_refund: false
			}
		);
		assert_eq!((reference.block_number, reference.event_index), (15787909, 700));
		let payout = InFlightPayouts::<Runtime>::get(id).unwrap();
		assert_eq!(
			(payout.asset, payout.amount, payout.refund_address),
			(Asset::Btc, 175888225, refund_address)
		);
	});
}

#[test]
fn expires_aborted_registration_and_preserves_unrelated_redemptions() {
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		let redemption = records::redemption();
		let owner = redemption.account_id;
		let pending = pallet_cf_funding::PendingRedemptions::<Runtime>::get(&owner).unwrap();
		pallet_cf_funding::RestrictedAddresses::<Runtime>::insert(pending.redeem_address, ());
		pallet_cf_funding::RestrictedBalances::<Runtime>::insert(
			&owner,
			sp_std::collections::btree_map::BTreeMap::from([(pending.redeem_address, 10)]),
		);
		pallet_cf_funding::PendingRedemptions::<Runtime>::mutate(&owner, |pending| {
			pending.as_mut().unwrap().restricted = 100;
		});
		let unrelated = AccountId::new([42; 32]);
		seed_pending_redemption(&unrelated, 1000, Address::repeat_byte(42));
		let unrelated_pending = pallet_cf_funding::PendingRedemptions::<Runtime>::get(&unrelated);
		let issuance = pallet_cf_flip::TotalIssuance::<Runtime>::get();

		run_migration();

		assert_eq!(crate::Flip::total_balance_of(&owner), 123 + pending.total);
		assert!(!pallet_cf_funding::PendingRedemptions::<Runtime>::contains_key(&owner));
		assert!(!pallet_cf_flip::PendingRedemptionsReserve::<Runtime>::contains_key(&owner));
		assert_eq!(
			pallet_cf_funding::RestrictedBalances::<Runtime>::get(&owner)
				.get(&pending.redeem_address),
			Some(&110)
		);
		assert_eq!(pallet_cf_flip::TotalIssuance::<Runtime>::get(), issuance);
		assert_eq!(
			pallet_cf_funding::PendingRedemptions::<Runtime>::get(&unrelated),
			unrelated_pending
		);
		assert_eq!(
			pallet_cf_flip::PendingRedemptionsReserve::<Runtime>::get(&unrelated),
			Some(1000)
		);
		assert_eq!(crate::Flip::total_balance_of(&unrelated), 123);
		cf_test_utilities::assert_has_matching_event!(
			Runtime,
			crate::RuntimeEvent::AssetBalances(
				pallet_cf_asset_balances::Event::RecoveryRedemptionRestored {
					account_id,
					amount,
					reference,
				}
			) if account_id == &owner && *amount == pending.total && reference == &redemption.reference
		);
	});
}

#[test]
fn cleans_aborted_broadcasts_and_preserves_pending_attempts() {
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		let aborted = 42;
		let pending = 185913;
		broadcast::AbortedBroadcasts::<Runtime, BitcoinInstance>::put(BTreeSet::from([aborted]));
		broadcast::PendingBroadcasts::<Runtime, BitcoinInstance>::put(BTreeSet::from([pending]));
		for id in [aborted, pending] {
			unhashed::put_raw(
				&broadcast::PendingApiCalls::<Runtime, BitcoinInstance>::hashed_key_for(id),
				&[0xff],
			);
		}
		broadcast::DelayedBroadcastRetryQueue::<Runtime, BitcoinInstance>::insert(
			10,
			BTreeSet::from([aborted, pending]),
		);

		run_migration();

		assert_eq!(
			broadcast::PendingBroadcasts::<Runtime, BitcoinInstance>::get(),
			BTreeSet::from([pending])
		);
		assert_eq!(
			unhashed::get_raw(
				&broadcast::PendingApiCalls::<Runtime, BitcoinInstance>::hashed_key_for(pending)
			),
			Some(vec![0xff])
		);
		assert_eq!(
			broadcast::DelayedBroadcastRetryQueue::<Runtime, BitcoinInstance>::get(10),
			BTreeSet::from([pending])
		);
	});
}

#[test]
fn overflowing_restored_balances_roll_back_claims_and_cleanup() {
	use cf_primitives::Asset;
	use pallet_cf_asset_balances::{ExternalOwner, FreeBalances, Liabilities};
	for liability in [false, true] {
		sp_io::TestExternalities::default().execute_with(|| {
			setup();
			let transfer = recovery_transfers()
				.into_iter()
				.find(|entry| {
					if liability {
						matches!(entry.source, RecoverySource::ValidatorReimbursement { .. })
					} else {
						matches!(entry.source, RecoverySource::LpWithdrawal { .. })
					}
				})
				.unwrap();
			if let RecoverySource::LpWithdrawal { account_id, .. } = transfer.source {
				FreeBalances::<Runtime>::insert(account_id, transfer.asset, u128::MAX);
			} else {
				Liabilities::<Runtime>::insert(
					Asset::Eth,
					sp_std::collections::btree_map::BTreeMap::from([(
						ExternalOwner::Account(transfer.destination),
						u128::MAX,
					)]),
				);
			}
			let before = sp_io::storage::root(sp_runtime::StateVersion::V1);
			assert!(migrate().is_err());
			assert_eq!(sp_io::storage::root(sp_runtime::StateVersion::V1), before);
		});
	}
}

#[test]
fn runs_only_once() {
	sp_io::TestExternalities::default().execute_with(|| {
		setup();
		run_migration();
		assert!(InFlightPayouts::<Runtime>::iter_keys().next().is_some());
		// As if a broadcast had aborted before a later upgrade.
		broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::put(BTreeSet::from([299725]));
		let before = sp_io::storage::root(sp_runtime::StateVersion::V1);
		run_migration();
		assert_eq!(sp_io::storage::root(sp_runtime::StateVersion::V1), before);
	});
}

#[test]
fn leaves_other_networks_untouched() {
	sp_io::TestExternalities::default().execute_with(|| {
		broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::put(BTreeSet::from([299725]));
		Migration::on_runtime_upgrade();
		assert_eq!(
			broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::get(),
			BTreeSet::from([299725])
		);
		assert!(InFlightPayouts::<Runtime>::iter_keys().next().is_none());
	});
}
