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

use std::collections::BTreeMap;

use chainflip_node::chain_spec::devnet::{HEARTBEAT_BLOCK_INTERVAL, YEAR};
use sp_std::collections::btree_set::BTreeSet;

use crate::{
	genesis::GENESIS_BALANCE,
	network::{self, Network},
	AccountId, AuthorityCount, RuntimeOrigin,
};

use cf_primitives::{AccountRole, AssetAmount, EpochIndex, FlipBalance};
use cf_test_utilities::assert_has_matching_event;
use cf_traits::{
	AccountInfo, AccountRoleRegistry, EpochInfo, FundAccount, FundingSource, HistoricalEpoch,
};
use frame_support::{assert_noop, assert_ok};
use pallet_cf_funding::RedemptionAmount;
use pallet_cf_validator::{DelegationAcceptance, OperatorSettings};
use sp_runtime::{traits::Zero, FixedPointNumber, FixedU64, PerU16, Permill};
use state_chain_runtime::{
	chainflip::calculate_account_apy, AccountRoles, Balance, Emissions, Flip, Funding,
	LiquidityProvider, Runtime, RuntimeEvent, Swapping, System, Validator,
};

pub(crate) fn setup_delegation(
	testnet: &mut Network,
	validator: AccountId,
	operator: AccountId,
	operator_cut: u32,
	delegators: BTreeMap<AccountId, Balance>,
) {
	// Validators can only join an operator while unregistered, so genesis validators are linked
	// to their operator at genesis (see `ExtBuilder::with_operator`).
	assert_eq!(
		pallet_cf_validator::OperatorChoice::<Runtime>::get(&validator),
		Some(operator.clone())
	);
	assert_ok!(Validator::update_operator_settings(
		RuntimeOrigin::signed(operator.clone()),
		OperatorSettings {
			fee_bps: operator_cut,
			delegation_acceptance: DelegationAcceptance::Allow,
		},
	));

	assert!(pallet_cf_validator::OperatorSettingsLookup::<Runtime>::get(operator.clone()).is_some());

	let delegators: BTreeMap<_, _> = delegators
		.into_iter()
		.map(|(d, stake)| {
			Funding::fund_account(
				d.clone(),
				stake,
				FundingSource::EthTransaction {
					tx_hash: Default::default(),
					funder: Default::default(),
				},
			);
			assert_ok!(Validator::delegate(
				RuntimeOrigin::signed(d.clone()),
				operator.clone(),
				pallet_cf_validator::DelegationAmount::Max
			));
			(d, stake)
		})
		.collect();

	// Move to the next for delegation to take affect
	testnet.move_to_the_next_epoch();

	let actual_delegator_set = pallet_cf_validator::DelegationChoice::<Runtime>::iter()
		.map(|(d, _)| d)
		.collect::<BTreeSet<_>>();
	assert_eq!(actual_delegator_set, delegators.keys().cloned().collect());
	testnet.move_to_the_next_epoch();
	assert!(pallet_cf_validator::CurrentAuthorities::<Runtime>::get().contains(&validator));
	assert!(Flip::balance(&validator) < pallet_cf_validator::Bond::<Runtime>::get());
}

/// Schedules FLIP 2.1 far enough ahead that it doesn't activate during the test, which is enough
/// to require the Liquidity Provider role for delegation.
pub(crate) fn require_lp_role_for_delegation() {
	assert_ok!(Flip::update_pallet_config(
		pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
		vec![pallet_cf_flip::PalletConfigUpdate::SetFeeRewardsActivationEpoch(EpochIndex::MAX - 1)]
			.try_into()
			.unwrap(),
	));
}

#[test]
fn block_author_rewards_are_distributed_among_delegators() {
	const EPOCH_DURATION_BLOCKS: u32 = 200;
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_DURATION_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			testnet.move_to_the_next_epoch();

			let operator = AccountId::from([0xe1; 32]);

			// Setup 3 delegator, operator and association with validator.
			let delegators = BTreeMap::from_iter([
				(AccountId::from([0xA0; 32]), 2 * GENESIS_BALANCE),
				(AccountId::from([0xA1; 32]), 4 * GENESIS_BALANCE),
				(AccountId::from([0xA2; 32]), 5 * GENESIS_BALANCE),
			]);
			setup_delegation(
				&mut testnet,
				managed_validator.clone(),
				operator.clone(),
				2000, // 20%
				delegators.clone(),
			);

			testnet.move_to_the_next_epoch();

			let epoch_index = pallet_cf_validator::Pallet::<Runtime>::epoch_index();
			let snapshot =
				pallet_cf_validator::DelegationSnapshots::<Runtime>::get(epoch_index, &operator)
					.expect("Snapshot should be registered on new epoch");
			assert!(
				pallet_cf_validator::ValidatorToOperator::<Runtime>::get(
					epoch_index,
					&managed_validator
				)
				.expect("Validator should be mapped to operator") ==
					operator
			);
			assert!(
				snapshot.validators.len() == 1 &&
					snapshot.validators.keys().any(|v| *v == managed_validator) &&
					snapshot.delegators == delegators,
				"Bad snapshot: {:#?}",
				snapshot,
			);

			let validator_pre_balance = Flip::balance(&managed_validator);
			let operator_pre_balance = Flip::balance(&operator);
			let total_delegators_pre_balance: FlipBalance =
				delegators.keys().map(Flip::balance).sum();

			// Move forward through all authorities to ensure the reward is distributed once.
			testnet.move_forward_blocks(
				pallet_cf_validator::CurrentAuthorities::<Runtime>::decode_len()
					.expect("at least one authority") as u32,
			);

			let validator_post_balance = Flip::balance(&managed_validator);
			let validator_cut = validator_post_balance - validator_pre_balance;

			let operator_post_balance = Flip::balance(&operator);
			let operator_cut = operator_post_balance - operator_pre_balance;

			let total_delegators_post_balance: FlipBalance =
				delegators.keys().map(Flip::balance).sum();
			let delegators_cut = total_delegators_post_balance - total_delegators_pre_balance;

			let block_reward =
				pallet_cf_emissions::Pallet::<Runtime>::current_authority_emission_per_block();

			let epsilon = block_reward / 10_000; // allow 0.01% error due to rounding

			assert!(block_reward > 0u128);
			assert!(validator_cut > 0u128);
			assert!(delegators_cut > 0u128);
			assert!(operator_cut > 0u128);
			assert!(FlipBalance::abs_diff(delegators_cut, operator_cut * 4) < epsilon,); // 20/80 split

			// Verify that rewards are distributed according to portion of bond..
			assert_eq!(
				PerU16::from_rational(validator_cut, block_reward,),
				PerU16::from_rational(
					validator_pre_balance,
					pallet_cf_validator::Bond::<Runtime>::get(),
				)
			);
		});
}

#[test]
fn slashings_are_distributed_among_delegators() {
	const EPOCH_DURATION_BLOCKS: u32 = 1_000;
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_DURATION_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let operator: sp_runtime::AccountId32 = AccountId::from([0xe1; 32]);
			// Setup 3 delegator, operator and association with validator.
			let delegators = BTreeMap::from_iter([
				(AccountId::from([0xA0; 32]), 2 * GENESIS_BALANCE),
				(AccountId::from([0xA1; 32]), 4 * GENESIS_BALANCE),
				(AccountId::from([0xA2; 32]), 5 * GENESIS_BALANCE),
			]);
			setup_delegation(
				&mut testnet,
				managed_validator.clone(),
				operator.clone(),
				2000, // 20%
				delegators.clone(),
			);

			// Set Validator as "offline" and reduce reputation
			pallet_cf_reputation::Reputations::<Runtime>::mutate(&managed_validator, |rep| {
				rep.online_blocks = Zero::zero();
				rep.reputation_points = -1;
			});
			testnet.set_active(&managed_validator, false);
			testnet.set_auto_heartbeat(&managed_validator, false);

			// Move to the block before the heartbeat.
			testnet.move_forward_blocks(
				HEARTBEAT_BLOCK_INTERVAL - System::block_number() % HEARTBEAT_BLOCK_INTERVAL - 1,
			);

			// Update pre-balance
			let validator_pre_balance = Flip::balance(&managed_validator);

			// Move forward 1 block so that the inactive validator is slashed
			testnet.move_forward_blocks(1);

			let mut slashes = frame_system::Pallet::<Runtime>::events()
				.into_iter()
				.filter_map(|e| match e.event {
					RuntimeEvent::Flip(pallet_cf_flip::Event::SlashingPerformed {
						who,
						amount,
					}) => Some((who, amount)),
					_ => None,
				})
				.collect::<BTreeMap<_, _>>();

			assert!(slashes.contains_key(&managed_validator));
			assert!(slashes.contains_key(&operator));
			for d in delegators.keys() {
				assert!(slashes.contains_key(d));
			}

			let validator_slash = slashes.remove(&managed_validator).unwrap();
			let operator_slash = slashes.remove(&operator).unwrap();
			let delegators_slash = slashes.values().sum::<FlipBalance>();

			let total_slashing = validator_slash + delegators_slash + operator_slash;

			let epsilon = total_slashing / 10_000; // allow 0.01% error due to rounding

			assert!(validator_slash > 0u128);
			assert!(delegators_slash > 0u128);
			assert!(
				FlipBalance::abs_diff(operator_slash * 4, delegators_slash) < epsilon,
				"Expected to be within {} but got a diff of {}",
				epsilon,
				FlipBalance::abs_diff(operator_slash * 4, delegators_slash)
			); // 20/80 split

			// Verify that slashings are distributed according to portion of bond.
			assert_eq!(
				PerU16::from_rational(validator_slash, total_slashing),
				PerU16::from_rational(
					validator_pre_balance,
					pallet_cf_validator::Bond::<Runtime>::get()
				)
			);
		});
}

#[test]
fn can_calculate_account_apy_for_validator_with_delegation() {
	const EPOCH_BLOCKS: u32 = 1_000;
	const MAX_AUTHORITIES: u32 = 10;
	const NUM_BACKUPS: u32 = 20;

	// Validator balance is lower than that of other nodes to make sure that it
	// will be sharing rewards with the delegator.
	const VALIDATOR_BALANCE: AssetAmount = GENESIS_BALANCE / 5;

	let validator: AccountId = AccountId::from([0xaa; 32]);

	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(AccountId::from([0xe1; 32]), [(validator.clone(), VALIDATOR_BALANCE)])
		.build()
		.execute_with(|| {
			let (mut network, _, _) =
				crate::authorities::fund_authorities_and_join_auction(NUM_BACKUPS);

			let operator = AccountId::from([0xe1; 32]);
			let delegator = AccountId::from([0xA0; 32]);

			crate::delegation::setup_delegation(
				&mut network,
				validator.clone(),
				operator.clone(),
				2500, // 25% operator fee
				BTreeMap::from_iter([(delegator, GENESIS_BALANCE * 2)]),
			);

			let validator_apy = calculate_account_apy(&validator).unwrap();

			let expected_apy_basis_point = {
				let total_reward = Emissions::current_authority_emission_per_block() * YEAR as u128 /
					MAX_AUTHORITIES as u128;
				let validator_reward =
					Permill::from_rational(VALIDATOR_BALANCE, GENESIS_BALANCE * 2) * total_reward;
				let validator_balance = Flip::balance(&validator);

				FixedU64::from_rational(validator_reward, validator_balance)
					.checked_mul_int(10_000u32)
					.unwrap()
			};

			assert_eq!(validator_apy, expected_apy_basis_point);
		});
}

#[test]
fn delegator_stays_bonded_until_rotation_after_undelegating_once_lp_role_is_required() {
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			require_lp_role_for_delegation();
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let delegator = AccountId::from([0xA0; 32]);
			setup_delegation(
				&mut testnet,
				managed_validator,
				AccountId::from([0xe1; 32]),
				2000,
				BTreeMap::from_iter([(delegator.clone(), 2 * GENESIS_BALANCE)]),
			);
			let bond = Flip::bond(&delegator);
			assert!(!bond.is_zero());

			// Undelegating removes the delegation choice, but the account stays in the current
			// epoch's snapshot, so it must keep both its bond and its role.
			assert_ok!(Validator::undelegate(
				RuntimeOrigin::signed(delegator.clone()),
				pallet_cf_validator::DelegationAmount::Max,
			));
			assert_eq!(Flip::bond(&delegator), bond);
			assert_eq!(
				<AccountRoles as AccountRoleRegistry<Runtime>>::account_role(&delegator),
				AccountRole::LiquidityProvider
			);
			assert_noop!(
				LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(delegator.clone())),
				pallet_cf_flip::Error::<Runtime>::AccountBonded
			);

			testnet.move_to_the_next_epoch();

			assert!(Flip::bond(&delegator).is_zero());
			assert_ok!(LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(
				delegator.clone()
			)));
		});
}

#[test]
fn pending_delegator_cannot_become_broker_during_rotation_once_lp_role_is_required() {
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			require_lp_role_for_delegation();
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let operator = AccountId::from([0xe1; 32]);
			setup_delegation(
				&mut testnet,
				managed_validator,
				operator.clone(),
				2000,
				BTreeMap::from_iter([(AccountId::from([0xA0; 32]), 2 * GENESIS_BALANCE)]),
			);

			let late_delegator = AccountId::from([0xA1; 32]);
			Funding::fund_account(
				late_delegator.clone(),
				GENESIS_BALANCE,
				FundingSource::EthTransaction {
					tx_hash: Default::default(),
					funder: Default::default(),
				},
			);
			assert_ok!(Validator::delegate(
				RuntimeOrigin::signed(late_delegator.clone()),
				operator.clone(),
				pallet_cf_validator::DelegationAmount::Max
			));

			// Start the rotation: the auction puts the delegator in the pending snapshot, but its
			// bond is only applied once the new epoch starts.
			testnet.move_to_the_end_of_epoch();
			testnet.move_forward_blocks(1);
			assert_ne!(
				pallet_cf_validator::CurrentRotationPhase::<Runtime>::get(),
				pallet_cf_validator::RotationPhase::Idle
			);
			assert!(pallet_cf_validator::DelegationSnapshots::<Runtime>::get(
				Validator::epoch_index() + 1,
				&operator
			)
			.unwrap()
			.delegators
			.contains_key(&late_delegator));
			assert!(Flip::bond(&late_delegator).is_zero());

			// Becoming a broker now would let it open a private channel, whose close sheds the
			// delegation bond applied in the meantime. Delegators are LPs, and can't undelegate or
			// deregister during the rotation.
			assert_noop!(
				Validator::undelegate(
					RuntimeOrigin::signed(late_delegator.clone()),
					pallet_cf_validator::DelegationAmount::Max,
				),
				pallet_cf_validator::Error::<Runtime>::RotationInProgress
			);
			assert_noop!(
				LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(
					late_delegator.clone()
				)),
				pallet_cf_validator::Error::<Runtime>::StillDelegating
			);
			assert_noop!(
				Swapping::register_as_broker(RuntimeOrigin::signed(late_delegator.clone())),
				pallet_cf_swapping::Error::<Runtime>::AccountIsDelegating
			);

			testnet.move_to_the_next_epoch();
			assert!(!Flip::bond(&late_delegator).is_zero());
		});
}

#[test]
fn bonded_delegator_cannot_shed_its_bond() {
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let becomes_broker = AccountId::from([0xA0; 32]);
			let becomes_lp = AccountId::from([0xA1; 32]);
			setup_delegation(
				&mut testnet,
				managed_validator,
				AccountId::from([0xe1; 32]),
				2000,
				BTreeMap::from_iter([
					(becomes_broker.clone(), 2 * GENESIS_BALANCE),
					(becomes_lp.clone(), 2 * GENESIS_BALANCE),
				]),
			);
			for delegator in [&becomes_broker, &becomes_lp] {
				assert!(!Flip::bond(delegator).is_zero());
				assert_ok!(Validator::undelegate(
					RuntimeOrigin::signed(delegator.clone()),
					pallet_cf_validator::DelegationAmount::Max,
				));
			}

			// A bonded broker can't open a private channel, which would replace the bond.
			assert_ok!(Swapping::register_as_broker(RuntimeOrigin::signed(becomes_broker.clone())));
			assert_noop!(
				Swapping::open_private_btc_channel(RuntimeOrigin::signed(becomes_broker.clone())),
				pallet_cf_swapping::Error::<Runtime>::AccountBonded
			);

			// A bonded LP can't deregister.
			assert_ok!(LiquidityProvider::register_lp_account(RuntimeOrigin::signed(
				becomes_lp.clone()
			)));
			assert_noop!(
				LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(becomes_lp.clone())),
				pallet_cf_flip::Error::<Runtime>::AccountBonded
			);

			testnet.move_to_the_next_epoch();

			assert!(Flip::bond(&becomes_broker).is_zero());
			assert_ok!(Swapping::open_private_btc_channel(RuntimeOrigin::signed(
				becomes_broker.clone()
			)));
			assert!(Flip::bond(&becomes_lp).is_zero());
			assert_ok!(LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(
				becomes_lp.clone()
			)));
		});
}

#[test]
fn pending_delegator_cannot_become_broker_during_rotation() {
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let operator = AccountId::from([0xe1; 32]);
			setup_delegation(
				&mut testnet,
				managed_validator,
				operator.clone(),
				2000,
				BTreeMap::from_iter([(AccountId::from([0xA0; 32]), 2 * GENESIS_BALANCE)]),
			);

			let late_delegator = AccountId::from([0xA1; 32]);
			Funding::fund_account(
				late_delegator.clone(),
				GENESIS_BALANCE,
				FundingSource::EthTransaction {
					tx_hash: Default::default(),
					funder: Default::default(),
				},
			);
			assert_ok!(Validator::delegate(
				RuntimeOrigin::signed(late_delegator.clone()),
				operator.clone(),
				pallet_cf_validator::DelegationAmount::Max
			));

			// Start the rotation: the auction puts the delegator in the pending snapshot, but its
			// bond is only applied once the new epoch starts.
			testnet.move_to_the_end_of_epoch();
			testnet.move_forward_blocks(1);
			assert_ne!(
				pallet_cf_validator::CurrentRotationPhase::<Runtime>::get(),
				pallet_cf_validator::RotationPhase::Idle
			);
			assert!(pallet_cf_validator::DelegationSnapshots::<Runtime>::get(
				Validator::epoch_index() + 1,
				&operator
			)
			.unwrap()
			.delegators
			.contains_key(&late_delegator));
			assert!(Flip::bond(&late_delegator).is_zero());

			// Becoming a broker now would let it open a private channel, whose close sheds the
			// delegation bond applied in the meantime.
			assert_noop!(
				Validator::undelegate(
					RuntimeOrigin::signed(late_delegator.clone()),
					pallet_cf_validator::DelegationAmount::Max,
				),
				pallet_cf_validator::Error::<Runtime>::RotationInProgress
			);
			assert_noop!(
				Swapping::register_as_broker(RuntimeOrigin::signed(late_delegator.clone())),
				pallet_cf_swapping::Error::<Runtime>::AccountIsDelegating
			);

			testnet.move_to_the_next_epoch();
			assert!(!Flip::bond(&late_delegator).is_zero());
		});
}

#[test]
fn scheduling_flip_2_1_gives_existing_delegators_the_lp_role() {
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let managed_validator: AccountId = AccountId::from([0xcf; 32]);
	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.with_operator(
			AccountId::from([0xe1; 32]),
			[(managed_validator.clone(), GENESIS_BALANCE / 5)],
		)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = network::fund_authorities_and_join_auction(MAX_AUTHORITIES);

			let delegator = AccountId::from([0xA0; 32]);
			setup_delegation(
				&mut testnet,
				managed_validator,
				AccountId::from([0xe1; 32]),
				2000,
				BTreeMap::from_iter([(delegator.clone(), 2 * GENESIS_BALANCE)]),
			);
			let account_role =
				|| <AccountRoles as AccountRoleRegistry<Runtime>>::account_role(&delegator);
			assert_eq!(account_role(), AccountRole::Unregistered);

			let activation_epoch = Validator::epoch_index() + 1;
			assert_ok!(Flip::update_pallet_config(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				vec![pallet_cf_flip::PalletConfigUpdate::SetFeeRewardsActivationEpoch(
					activation_epoch
				)]
				.try_into()
				.unwrap(),
			));

			assert_eq!(account_role(), AccountRole::LiquidityProvider);
			assert_has_matching_event!(
				Runtime,
				RuntimeEvent::AccountRoles(pallet_cf_account_roles::Event::AccountRoleRegistered {
					account_id,
					role: AccountRole::LiquidityProvider,
				}) if account_id == &delegator
			);
			assert!(!Flip::is_flip_2_1_activated());

			testnet.move_to_the_next_epoch();

			assert!(Flip::is_flip_2_1_activated());
			assert!(!Flip::bond(&delegator).is_zero());
		});
}

/// The full lifecycle of a validator: an operator onboards it, it wins a seat and earns rewards
/// under the operator's fee, leaves the authority set, and is deregistered with its operator once
/// it no longer holds keys, after which it can redeem.
#[test]
fn validator_onboarding_and_exit_through_an_operator() {
	const EPOCH_DURATION_BLOCKS: u32 = 200;
	const MAX_AUTHORITIES: AuthorityCount = 4;
	const OPERATOR_FEE_BPS: u32 = 2000;
	let operator = AccountId::from([0xe1; 32]);
	let delegator = AccountId::from([0xa0; 32]);
	let fund = |account_id: &AccountId, amount: FlipBalance| {
		Funding::fund_account(
			account_id.clone(),
			amount,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		)
	};
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_DURATION_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _) = Network::create(0, &Validator::current_authorities());

			// Governance registers the operator.
			fund(&operator, GENESIS_BALANCE);
			assert_ok!(Validator::register_operator(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				operator.clone(),
				OperatorSettings {
					fee_bps: OPERATOR_FEE_BPS,
					delegation_acceptance: DelegationAcceptance::Allow,
				},
				b"Operator".to_vec().try_into().unwrap(),
			));

			// A fresh account is claimed by the operator and accepts, which registers it.
			let validator = testnet.create_engine();
			testnet
				.state_chain_gateway_contract
				.fund_account(validator.clone(), GENESIS_BALANCE);
			testnet.move_forward_blocks(2);
			assert_eq!(
				<AccountRoles as AccountRoleRegistry<Runtime>>::account_role(&validator),
				AccountRole::Unregistered
			);
			assert_ok!(Validator::claim_validator(
				RuntimeOrigin::signed(operator.clone()),
				validator.clone()
			));
			frame_system::Pallet::<Runtime>::reset_events();
			assert_ok!(Validator::accept_operator(
				RuntimeOrigin::signed(validator.clone()),
				operator.clone()
			));
			assert_eq!(
				<AccountRoles as AccountRoleRegistry<Runtime>>::account_role(&validator),
				AccountRole::Validator
			);
			// Indexers depend on this order.
			assert_eq!(
				frame_system::Pallet::<Runtime>::events()
					.into_iter()
					.filter_map(|record| match record.event {
						e @ (RuntimeEvent::AccountRoles(
							pallet_cf_account_roles::Event::AccountRoleRegistered { .. },
						) |
						RuntimeEvent::Validator(
							pallet_cf_validator::Event::OperatorAcceptedByValidator { .. },
						)) => Some(e),
						_ => None,
					})
					.collect::<Vec<_>>(),
				vec![
					RuntimeEvent::AccountRoles(
						pallet_cf_account_roles::Event::AccountRoleRegistered {
							account_id: validator.clone(),
							role: AccountRole::Validator,
						}
					),
					RuntimeEvent::Validator(
						pallet_cf_validator::Event::OperatorAcceptedByValidator {
							validator: validator.clone(),
							operator: operator.clone(),
						}
					),
				]
			);

			// It sets up its session keys and peer id, starts bidding and wins a seat.
			network::setup_account_and_peer_mapping(&validator);
			network::Cli::start_bidding(&validator);
			fund(&delegator, 2 * GENESIS_BALANCE);
			assert_ok!(Validator::delegate(
				RuntimeOrigin::signed(delegator.clone()),
				operator.clone(),
				pallet_cf_validator::DelegationAmount::Max
			));
			testnet.move_to_the_next_epoch();
			assert!(pallet_cf_validator::CurrentAuthorities::<Runtime>::get().contains(&validator));

			// The operator takes its fee from the delegator's share of the rewards.
			let balances = || [&validator, &operator, &delegator].map(Flip::balance);
			let pre_balances = balances();
			testnet.move_forward_blocks(
				pallet_cf_validator::CurrentAuthorities::<Runtime>::decode_len()
					.expect("at least one authority") as u32,
			);
			let [validator_cut, operator_cut, delegator_cut] =
				core::array::from_fn(|i| balances()[i] - pre_balances[i]);
			assert!(validator_cut > 0);
			assert!(operator_cut > 0);
			let block_reward = Emissions::current_authority_emission_per_block();
			assert!(
				FlipBalance::abs_diff(delegator_cut, operator_cut * 4) < block_reward / 10_000,
				"Expected a 20/80 operator/delegator split, got {operator_cut}/{delegator_cut}",
			);

			// It leaves the authority set at the next rotation, but holds keys until its last
			// epoch expires a rotation later, which keeps the operator from deregistering.
			network::Cli::stop_bidding(&validator);
			testnet.move_to_the_next_epoch();
			assert!(!pallet_cf_validator::CurrentAuthorities::<Runtime>::get().contains(&validator));
			assert!(pallet_cf_validator::EpochHistory::<Runtime>::is_keyholder(&validator));
			assert_noop!(
				Validator::deregister_as_operator(RuntimeOrigin::signed(operator.clone())),
				pallet_cf_validator::Error::<Runtime>::OperatorStillActive
			);

			testnet.move_to_the_next_epoch();
			assert!(!pallet_cf_validator::EpochHistory::<Runtime>::is_keyholder(&validator));

			// Deregistering the operator deregisters its validator and undelegates its delegator.
			assert_ok!(Validator::deregister_as_operator(RuntimeOrigin::signed(operator.clone())));
			assert!(AccountRoles::is_unregistered(&operator));
			assert!(AccountRoles::is_unregistered(&validator));
			assert!(!pallet_cf_validator::DelegationChoice::<Runtime>::contains_key(&delegator));

			// The validator's funds are no longer bonded, so it can redeem them.
			assert!(Flip::bond(&validator).is_zero());
			network::Cli::redeem(&validator, RedemptionAmount::Max, Default::default());
		});
}
