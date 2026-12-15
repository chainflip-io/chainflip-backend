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

//! Every validator must now be managed by an operator, and only governance can create operators.
//! This migration removes every operator that isn't on the network's whitelist, together with its
//! validators and delegations. It then removes every validator that has no operator.
//!
//! Independent key holders can't be removed, since that would break signing with the keys they
//! hold. They must accept an operator before the upgrade: `post_upgrade` fails if any remain.

use crate::{AccountId, BlockNumber, Runtime};
use cf_primitives::AccountRole;
use cf_runtime_utilities::genesis_hashes;
use frame_support::{
	migrations::VersionedMigration,
	storage::with_storage_layer,
	traits::{HandleLifetime, UncheckedOnRuntimeUpgrade},
	weights::Weight,
};
use sp_runtime::Percent;
use sp_std::vec::Vec;

#[cfg(feature = "try-runtime")]
use cf_traits::HistoricalEpoch;
#[cfg(feature = "try-runtime")]
use codec::{Decode, Encode};
#[cfg(feature = "try-runtime")]
use sp_runtime::DispatchError;

pub type Migration = VersionedMigration<
	10,
	11,
	NetworkLockdownMigration,
	pallet_cf_validator::Pallet<Runtime>,
	<Runtime as frame_system::Config>::DbWeight,
>;

/// Mainnet operators that may keep running validators.
const BERGHAIN_OPERATORS: &[[u8; 32]] = &[
	// Nox 🌙: cFKBmsMXwSBEiyhiiNRqLwyzY8bBM2GCgLRXNUyNo4dCP6vTX
	hex_literal::hex!("3a30037878b7cf8c5ee105e7cb71ada05a115817457c2f7d01ac3858085df65a"),
	// Elemental: cFLE8ygdoLnz6a6QZUvxocNNXmDqkiUcwcQdodbJLuCRMQXUf
	hex_literal::hex!("6839cc27256d4bee7e8460c955ad0989e69c84b9f40c567fc747bb63d6061714"),
	// Ninja 🥷 Staking: cFMKGuLCxBtM9qsTwg9j4JkYc5dw7whs89kGxcwY2hSxX3wPn
	hex_literal::hex!("9860ef8d18c2b8acbea7e0486579bb589343f08b5cd6d90595fdac9215d75912"),
	// Imaginary (formerly OPTF): cFNbNQd9NR8tsgkCGVk5LmB6RhqM57EU8HDXjgondqmAGUiM7
	hex_literal::hex!("d0e3a094bf79e55574759d9b5c7d23e0e677bb84cf2ce5662c9316709a067d14"),
	// Freescale: cFPSkUgCr6tvFfyuYCLUqVyMrta6Hfn2qXuFiB8GXc2XVzr8i
	hex_literal::hex!("f68cf226e152bea220cf412b107bba2af31823dbedd04bf2f503a07b6973a22a"),
	// Regulus 🜲: cFL9TM3Qemauqpfo5KXomWrDcewSiAYWwZwf52Uc89ey5Bc8F
	hex_literal::hex!("64a76749f3c60056a94c0d168c6b9e83e4660f44f13596176bcfe0fc469b4a46"),
	// CFG Industries Operator: cFNoXpvvfxncQHx4P1NVSSNVGrVCWMsorrDsHMJuFyssXBBYH
	hex_literal::hex!("da2a4791c00d48e3f17b78f5665e27938d38c815c287b1182abe1c3a742a9a43"),
	// BCV Finance | bcvfinance.eth: cFMfhSj9X2sYaKy5ySTmiYFRMesSnDYGPEADLL796vi5hTb7n
	hex_literal::hex!("a7f4750c79585ae7bab99fab1d1ddca1be6b74512e810f202850c816953cdb27"),
	// SweetWater: cFLufbuiLrcVag6BPVx3zFgNzUJ2jeaKx6pmh58V3uMWESSSs
	hex_literal::hex!("865f75b2ce08efad7a8712fb380be671231bfc678bfb54c5edfa93cd7bb0e64b"),
	// Jean-Luc Picard: cFJ9P4oSG6PDsbe1XgbAETKJV53WEHte6UQduGisQa1xpTTM1
	hex_literal::hex!("0c20875c223309da3298fdd78b7a9fd415faa98116981f0979569d7cfff95a3d"),
	// Green: cFJg2VB1RHJ7NyHzUboeCKG8irMnoc91eRDFfZTsBKrp8yrmm
	hex_literal::hex!("237fdbc80f82c1c80616e8bcd73e29142cce106d66061dec1adb021b2ad0cb6f"),
	// Chainflip operator: cFJF4Y3rH3x9UcqtgoQowbYdpxy7nHAaEkvPvTJGoRsA3k8ry
	hex_literal::hex!("10759f7ae56a11af65aa98c507bb3bee5ae3fe67e2bc30b6ab60a70ef3502a09"),
	// Triton: cFKjaUWQEMSLHTuwR1cnUNDhv6qyyzC4dzfpeXRfGyrtWsToN
	hex_literal::hex!("527182db2c355c6f5d977d09def0547f717506ec55e047cfe40ba73a7935b363"),
	// Poker Staking: cFJbcsNELqfPRHtq8TU6fw9ACiDVcCnK9HMrAJ1h1vDJp9Lef
	hex_literal::hex!("20235fb1b122fa21227fae3ed97596402ca993149f18a600ce2aabf994c40645"),
	// The Webway: cFMudCxPTrcznwUAZzRqmsaLrB5r86nYsrVgLKvVyrL2wn5W4
	hex_literal::hex!("b293a0dd4ac3e3a0ac5b77ba49fc23ccdb05ae9e896346cf600c218e7793dc7c"),
];

const PERSEVERANCE_OPERATORS: &[[u8; 32]] = &[
	// Chainflip perseverance: cFK6QiRocPE98hnGYGYcUH42R9UWKJ8tFYYmdz696Mw1qLuuY
	hex_literal::hex!("3618937e8e05997b87c7235056ca4ec5c3a2bddd2920525712e156d3a97f377d"),
	// DashNode: cFKigV7ntbTEF6d65xtCr3zaDREMX1wGjBry4AL9P7KbrBKHD
	hex_literal::hex!("51c27fbc5a24cd5410b36d8d286d4434db34e6134fffcf8ec5370e780ffad67e"),
	// FG: cFKjaUWQEMSLHTuwR1cnUNDhv6qyyzC4dzfpeXRfGyrtWsToN
	hex_literal::hex!("527182db2c355c6f5d977d09def0547f717506ec55e047cfe40ba73a7935b363"),
	// Sleipnir: cFMYpmgY3HizVjj7EnSPjwZQF7Q1F5wPndFfDADFnSxM6Defh
	hex_literal::hex!("a2b66754661aff33a943b05819200fb55e7c793d8aa72897e6f5d73e019a575e"),
	// LUK: cFNZ9zdPs5kS6H3CiM5GHNDAkmWfhgRFDwZuaD1wzCCDA6kwZ
	hex_literal::hex!("cf335920e8bf2c77ffeb8c0815fb53be6ceef243d34eb201993629fab3f861ca"),
];

const SISYPHOS_OPERATORS: &[[u8; 32]] = &[
	// cFLNgLA8psN3PZKdG6T3mnkfg9KjQwgeajDtsMGwMwr1sYH9K, managing bashful, doc and dopey.
	hex_literal::hex!("6ebd4de80ad5a2e1ae54728225114034f47ebf22bcb35c7a2560b823911ec757"),
];

/// The operators that may stay on this network. `None` on networks without a whitelist, such as
/// localnets, where operators are left alone.
fn whitelist() -> Option<&'static [[u8; 32]]> {
	match genesis_hashes::genesis_hash::<Runtime>() {
		genesis_hashes::BERGHAIN => Some(BERGHAIN_OPERATORS),
		genesis_hashes::PERSEVERANCE => Some(PERSEVERANCE_OPERATORS),
		genesis_hashes::SISYPHOS => Some(SISYPHOS_OPERATORS),
		_ => None,
	}
}

/// Operators that aren't on the whitelist.
pub fn removed_operators(whitelist: Option<&[[u8; 32]]>) -> Vec<AccountId> {
	let Some(whitelist) = whitelist else { return Vec::new() };
	pallet_cf_account_roles::AccountRoles::<Runtime>::iter()
		.filter(|(_, role)| *role == AccountRole::Operator)
		.map(|(account_id, _)| account_id)
		.filter(|account_id| !whitelist.contains(account_id.as_ref()))
		.collect()
}

/// Validators with no operator.
pub fn independent_validators() -> Vec<AccountId> {
	pallet_cf_account_roles::AccountRoles::<Runtime>::iter()
		.filter(|(_, role)| *role == AccountRole::Validator)
		.map(|(account_id, _)| account_id)
		.filter(|account_id| {
			!pallet_cf_validator::OperatorChoice::<Runtime>::contains_key(account_id)
		})
		.collect()
}

/// Deregistration releases one consumer reference for the role and, for validators, one for their
/// session keys. Older accounts are missing some of these references, which would underflow the
/// consumer count, so add the missing ones first, as `reap_old_accounts` does.
fn restore_consumers(account_id: &AccountId) {
	let expected = 1 + u32::from(pallet_session::NextKeys::<Runtime>::contains_key(account_id));
	for _ in frame_system::Pallet::<Runtime>::consumers(account_id)..expected {
		let _ = frame_system::Consumer::<Runtime>::created(account_id);
	}
}

/// Runs `f` as if the auction phase had not started, so that bidding validators can be withdrawn
/// from the auction. The auction itself only reads the bidders when the rotation starts.
fn outside_auction_phase<R>(f: impl FnOnce() -> R) -> R {
	let redemption_period = pallet_cf_validator::RedemptionPeriodAsPercentage::<Runtime>::get();
	let epoch_duration = pallet_cf_validator::EpochDuration::<Runtime>::get();
	pallet_cf_validator::RedemptionPeriodAsPercentage::<Runtime>::put(Percent::from_percent(100));
	pallet_cf_validator::EpochDuration::<Runtime>::put(BlockNumber::MAX);
	let result = f();
	pallet_cf_validator::RedemptionPeriodAsPercentage::<Runtime>::put(redemption_period);
	pallet_cf_validator::EpochDuration::<Runtime>::put(epoch_duration);
	result
}

fn lock_down(whitelist: Option<&[[u8; 32]]>) -> Weight {
	// Deregistration emits `PeerIdDeregistered`, which engines need to drop the peers.
	pallet_cf_cfe_interface::Pallet::<Runtime>::preserve_upgrade_events(|| {
		outside_auction_phase(|| {
			let operators = removed_operators(whitelist);
			let operator_validators: usize = operators
				.iter()
				.map(|operator| {
					pallet_cf_validator::ManagedValidators::<Runtime>::get(operator).len()
				})
				.sum();
			let mut operators_deregistered = 0u32;
			for operator in &operators {
				// Migrations aren't transactional: revert a partial deregistration on error.
				match with_storage_layer(|| {
					restore_consumers(operator);
					pallet_cf_validator::ManagedValidators::<Runtime>::get(operator)
						.iter()
						.for_each(restore_consumers);
					pallet_cf_validator::Pallet::<Runtime>::deregister_operator(operator)
				}) {
					Ok(()) => operators_deregistered += 1,
					Err(error) => log::error!(
						"Network lockdown: could not deregister operator {operator:?} ({error:?})."
					),
				}
			}
			log::info!(
				"Network lockdown: deregistered {operators_deregistered} of {} operators that aren't whitelisted.",
				operators.len()
			);

			let validators = independent_validators();
			let mut validators_deregistered = 0u32;
			for account_id in &validators {
				match with_storage_layer(|| {
					restore_consumers(account_id);
					pallet_cf_validator::Pallet::<Runtime>::deregister_validator(account_id)
				}) {
					Ok(()) => validators_deregistered += 1,
					Err(error) => log::error!(
						"Network lockdown: could not deregister validator {account_id:?} ({error:?})."
					),
				}
			}
			log::info!(
				"Network lockdown: deregistered {validators_deregistered} of {} independent validators.",
				validators.len()
			);

			// Deregistration touches a few dozen storage items per account across several
			// pallets. Undelegating iterates all delegations once per operator.
			let db = <Runtime as frame_system::Config>::DbWeight::get();
			let delegations = pallet_cf_validator::DelegationChoice::<Runtime>::iter_keys().count();
			db.reads_writes(50, 50)
				.saturating_mul((validators.len() + operator_validators + operators.len()) as u64)
				.saturating_add(db.reads(delegations as u64).saturating_mul(operators.len() as u64))
				.saturating_add(db.reads(
					2 * pallet_cf_account_roles::AccountRoles::<Runtime>::iter_keys().count()
						as u64,
				))
		})
	})
}

pub struct NetworkLockdownMigration;

impl UncheckedOnRuntimeUpgrade for NetworkLockdownMigration {
	fn on_runtime_upgrade() -> Weight {
		lock_down(whitelist())
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, DispatchError> {
		// Operators can't be deregistered mid-rotation.
		frame_support::ensure!(
			pallet_cf_validator::CurrentRotationPhase::<Runtime>::get() ==
				pallet_cf_validator::RotationPhase::Idle,
			DispatchError::Other("Network lockdown: a rotation is in progress")
		);
		let operators = removed_operators(whitelist());
		let validators = independent_validators();
		log::info!(
			"Network lockdown: {} operators and {} independent validators to remove.",
			operators.len(),
			validators.len()
		);
		for key_holder in validators.iter().filter(|account_id| {
			pallet_cf_validator::EpochHistory::<Runtime>::is_keyholder(account_id)
		}) {
			log::error!(
				"Network lockdown: independent key holder {key_holder:?} can't be removed. It must accept an operator before the upgrade."
			);
		}

		Ok(operators.encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), DispatchError> {
		let operators = Vec::<AccountId>::decode(&mut &state[..])
			.map_err(|_| DispatchError::Other("Failed to decode pre-upgrade state"))?;
		frame_support::ensure!(
			removed_operators(whitelist()).is_empty(),
			DispatchError::Other("An operator that isn't whitelisted kept its role")
		);
		frame_support::ensure!(
			pallet_cf_validator::DelegationChoice::<Runtime>::iter_values()
				.all(|(delegated_to, _)| !operators.contains(&delegated_to)),
			DispatchError::Other("A removed operator kept its delegators")
		);
		frame_support::ensure!(
			independent_validators().is_empty(),
			DispatchError::Other("A validator without an operator is still registered")
		);
		frame_support::ensure!(
			pallet_cf_validator::OperatorChoice::<Runtime>::iter_values().all(|operator| {
				pallet_cf_account_roles::AccountRoles::<Runtime>::get(&operator) ==
					Some(AccountRole::Operator)
			}),
			DispatchError::Other("A validator is managed by an account that isn't an operator")
		);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use cf_primitives::FlipBalance;
	use cf_traits::{AccountRoleRegistry, Funding, FundingInfo};
	use frame_support::traits::OnRuntimeUpgrade;
	use sp_core::ed25519;

	const NOW: BlockNumber = 1_000_000;
	const STAKE: FlipBalance = 1_000_000_000_000_000_000_000;

	fn operator(seed: u8) -> AccountId {
		let account_id = funded_account(seed);
		assert!(
			pallet_cf_account_roles::Pallet::<Runtime>::register_as_operator(&account_id).is_ok()
		);
		account_id
	}

	fn manage(operator: &AccountId, validator: &AccountId) {
		pallet_cf_validator::OperatorChoice::<Runtime>::insert(validator, operator);
		pallet_cf_validator::ManagedValidators::<Runtime>::mutate(operator, |validators| {
			validators.insert(validator.clone())
		});
	}

	fn funded_account(seed: u8) -> AccountId {
		let account_id = AccountId::from([seed; 32]);
		frame_system::Pallet::<Runtime>::inc_providers(&account_id);
		// Funds are credited out of the off-chain total, which starts at zero in empty storage.
		pallet_cf_flip::OffchainFunds::<Runtime>::mutate(|funds| *funds += STAKE);
		assert_eq!(
			<pallet_cf_flip::Pallet<Runtime> as Funding>::credit_funds(&account_id, STAKE),
			STAKE
		);
		pallet_cf_account_roles::AccountRoles::<Runtime>::insert(
			&account_id,
			AccountRole::Unregistered,
		);
		account_id
	}

	fn validator(seed: u8, peer: u8) -> AccountId {
		let account_id = funded_account(seed);
		assert!(
			pallet_cf_account_roles::Pallet::<Runtime>::register_as_validator(&account_id).is_ok()
		);
		pallet_cf_validator::AccountPeerMapping::<Runtime>::insert(
			&account_id,
			(ed25519::Public::from_raw([peer; 32]), 8078, 1u128),
		);
		pallet_cf_validator::MappedPeers::<Runtime>::insert(
			ed25519::Public::from_raw([peer; 32]),
			(),
		);
		account_id
	}

	fn heartbeat(account_id: &AccountId, at: BlockNumber) {
		pallet_cf_reputation::LastHeartbeat::<Runtime>::insert(account_id, at);
	}

	#[test]
	fn removes_independent_validators_but_cannot_remove_key_holders() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			frame_system::Pallet::<Runtime>::set_block_number(NOW);
			// Bidders are withdrawn even during the auction phase.
			pallet_cf_validator::CurrentEpochStartedAt::<Runtime>::put(NOW - 900);
			pallet_cf_validator::EpochDuration::<Runtime>::put(1_000);
			pallet_cf_validator::RedemptionPeriodAsPercentage::<Runtime>::put(
				Percent::from_percent(50),
			);
			assert!(pallet_cf_validator::Pallet::<Runtime>::is_auction_phase());

			let running_independent = validator(1, 1);
			heartbeat(&running_independent, NOW - 100);

			let bidding_independent = validator(2, 2);
			pallet_cf_validator::ActiveBidder::<Runtime>::mutate(|bidders| {
				bidders.insert(bidding_independent.clone())
			});

			let managed = validator(3, 3);
			pallet_cf_validator::OperatorChoice::<Runtime>::insert(
				&managed,
				AccountId::from([99; 32]),
			);

			let key_holder = validator(4, 4);
			pallet_cf_validator::HistoricalActiveEpochs::<Runtime>::insert(
				&key_holder,
				vec![(1, 0)],
			);

			NetworkLockdownMigration::on_runtime_upgrade();

			assert_eq!(pallet_cf_validator::EpochDuration::<Runtime>::get(), 1_000);
			assert_eq!(
				pallet_cf_validator::RedemptionPeriodAsPercentage::<Runtime>::get(),
				Percent::from_percent(50)
			);

			for removed in [&running_independent, &bidding_independent] {
				assert!(!pallet_cf_validator::AccountPeerMapping::<Runtime>::contains_key(removed));
				assert!(!pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
					removed,
					AccountRole::Validator
				));
				// Funds stay in the account.
				assert_eq!(
					<pallet_cf_flip::Pallet<Runtime> as FundingInfo>::total_balance_of(removed),
					STAKE
				);
			}
			assert!(
				!pallet_cf_validator::ActiveBidder::<Runtime>::get().contains(&bidding_independent)
			);
			assert!(!pallet_cf_validator::MappedPeers::<Runtime>::contains_key(
				ed25519::Public::from_raw([1; 32])
			));

			for kept in [&managed, &key_holder] {
				assert!(pallet_cf_validator::AccountPeerMapping::<Runtime>::contains_key(kept));
				assert!(pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
					kept,
					AccountRole::Validator
				));
			}
		});
	}

	#[test]
	fn peer_deregistrations_reach_the_engines() {
		use frame_support::traits::Hooks;
		use pallet_cf_cfe_interface::{CfeEvent, CfeEvents};

		sp_io::TestExternalities::new_empty().execute_with(|| {
			frame_system::Pallet::<Runtime>::set_block_number(NOW);
			let removed = validator(1, 1);
			// Left over from the previous block, which the engines have already processed.
			let stale = CfeEvent::<Runtime>::PeerIdDeregistered {
				account_id: AccountId::from([50; 32]),
				pubkey: ed25519::Public::from_raw([50; 32]),
			};
			CfeEvents::<Runtime>::put(vec![stale.clone()]);

			NetworkLockdownMigration::on_runtime_upgrade();
			// Existing events are left for `on_initialize` to clear.
			assert_eq!(CfeEvents::<Runtime>::get(), vec![stale]);
			<pallet_cf_cfe_interface::Pallet<Runtime> as Hooks<_>>::on_initialize(NOW + 1);

			assert_eq!(
				CfeEvents::<Runtime>::get(),
				vec![CfeEvent::<Runtime>::PeerIdDeregistered {
					account_id: removed,
					pubkey: ed25519::Public::from_raw([1; 32]),
				}]
			);

			// Published once only.
			<pallet_cf_cfe_interface::Pallet<Runtime> as Hooks<_>>::on_initialize(NOW + 2);
			assert!(CfeEvents::<Runtime>::get().is_empty());
		});
	}

	#[test]
	fn removes_operators_not_on_the_whitelist() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			frame_system::Pallet::<Runtime>::set_block_number(NOW);

			let active_operator = operator(10);
			// Whitelisted operators stay even if they don't run any validators yet.
			let idle_operator = operator(30);
			let authority = validator(11, 11);
			manage(&active_operator, &authority);
			pallet_cf_validator::HistoricalActiveEpochs::<Runtime>::insert(
				&authority,
				vec![(1, 0)],
			);

			let stale_operator = operator(20);
			// Its validator is still running, but is removed with the operator.
			let running_validator = validator(21, 21);
			heartbeat(&running_validator, NOW - 100);
			manage(&stale_operator, &running_validator);
			let delegator = funded_account(22);
			pallet_cf_validator::DelegationChoice::<Runtime>::insert(
				&delegator,
				(stale_operator.clone(), STAKE),
			);

			lock_down(Some(&[[10; 32], [30; 32]]));

			// The product learns about the removals from the same events as voluntary exits.
			let events: Vec<crate::RuntimeEvent> = frame_system::Pallet::<Runtime>::events()
				.into_iter()
				.map(|record| record.event)
				.collect();
			for expected in [
				crate::RuntimeEvent::Validator(
					pallet_cf_validator::Event::ValidatorRemovedFromOperator {
						validator: running_validator.clone(),
						operator: stale_operator.clone(),
					},
				),
				crate::RuntimeEvent::AccountRoles(
					pallet_cf_account_roles::Event::AccountRoleDeregistered {
						account_id: running_validator.clone(),
						role: AccountRole::Validator,
					},
				),
				crate::RuntimeEvent::Validator(pallet_cf_validator::Event::Undelegated {
					delegator: delegator.clone(),
					operator: stale_operator.clone(),
					max_bid: STAKE,
				}),
				crate::RuntimeEvent::AccountRoles(
					pallet_cf_account_roles::Event::AccountRoleDeregistered {
						account_id: stale_operator.clone(),
						role: AccountRole::Operator,
					},
				),
			] {
				assert!(events.contains(&expected), "missing {expected:?}");
			}

			for kept in [&active_operator, &idle_operator] {
				assert!(pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
					kept,
					AccountRole::Operator
				));
			}
			assert!(pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
				&authority,
				AccountRole::Validator
			));
			assert_eq!(
				pallet_cf_validator::OperatorChoice::<Runtime>::get(&authority),
				Some(active_operator)
			);

			for removed in [&stale_operator, &running_validator] {
				assert!(pallet_cf_account_roles::Pallet::<Runtime>::is_unregistered(removed));
			}
			assert!(!pallet_cf_validator::AccountPeerMapping::<Runtime>::contains_key(
				&running_validator
			));
			assert!(!pallet_cf_validator::DelegationChoice::<Runtime>::contains_key(&delegator));
			assert_eq!(
				<pallet_cf_flip::Pallet<Runtime> as FundingInfo>::total_balance_of(&delegator),
				STAKE
			);
		});
	}

	#[test]
	fn operators_are_left_alone_on_networks_without_a_whitelist() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			frame_system::Pallet::<Runtime>::set_block_number(NOW);
			let operator = operator(30);

			assert_eq!(whitelist(), None);
			NetworkLockdownMigration::on_runtime_upgrade();

			assert!(pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
				&operator,
				AccountRole::Operator
			));

			frame_system::BlockHash::<Runtime>::insert(0, sp_core::H256(genesis_hashes::BERGHAIN));
			assert_eq!(whitelist(), Some(BERGHAIN_OPERATORS));
		});
	}

	#[test]
	fn versioned_migration_only_runs_once() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			use frame_support::traits::{GetStorageVersion, StorageVersion};
			frame_system::Pallet::<Runtime>::set_block_number(NOW);
			StorageVersion::new(10).put::<pallet_cf_validator::Pallet<Runtime>>();

			Migration::on_runtime_upgrade();
			assert_eq!(
				pallet_cf_validator::Pallet::<Runtime>::on_chain_storage_version(),
				StorageVersion::new(11)
			);

			// A later upgrade must not run the cleanup again.
			let independent = validator(1, 1);
			Migration::on_runtime_upgrade();
			assert!(pallet_cf_account_roles::Pallet::<Runtime>::has_account_role(
				&independent,
				AccountRole::Validator
			));
		});
	}
}
