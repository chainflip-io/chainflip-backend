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

use crate::genesis::GENESIS_BALANCE;

use super::{genesis, network, *};
use cf_primitives::{FLIPPERINOS_PER_FLIP, GENESIS_EPOCH};
use cf_test_utilities::TestExternalities;
use cf_traits::{offence_reporting::OffenceReporter, AccountInfo, EpochInfo};
use mock_runtime::MIN_FUNDING;
use pallet_cf_flip::PalletConfigUpdate;
use pallet_cf_funding::{pallet::Error, RedemptionAmount};
use pallet_cf_validator::CurrentRotationPhase;
use sp_runtime::{FixedPointNumber, FixedU64};
use state_chain_runtime::chainflip::{calculate_account_apy, Offence};

#[test]
// Nodes cannot redeem when we are out of the redeeming period (50% of the epoch)
// We have a set of nodes that are funded and can redeem in the redeeming period and
// not redeem when out of the period
fn cannot_redeem_funds_out_of_redemption_period() {
	const EPOCH_DURATION_BLOCKS: u32 = 100;
	const MAX_AUTHORITIES: AuthorityCount = 3;
	let snapshot = super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_DURATION_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let mut nodes = Validator::current_authorities();
			let (mut testnet, mut extra_nodes) = network::Network::create(0, &nodes);

			for extra_node in extra_nodes.clone() {
				network::Cli::start_bidding(&extra_node);
			}

			nodes.append(&mut extra_nodes);

			// Fund these nodes so that they are included in the next epoch
			for node in &nodes {
				testnet
					.state_chain_gateway_contract
					.fund_account(node.clone(), genesis::GENESIS_BALANCE);
			}

			// Move forward one block to process events
			testnet.move_forward_blocks(1);

			assert_eq!(
				GENESIS_EPOCH,
				Validator::epoch_index(),
				"We should be in the genesis epoch"
			);

			(testnet, nodes)
		})
		.snapshot();

	TestExternalities::<Runtime, _>::from_snapshot(snapshot.clone()).then_execute_with(
		|(_testnet, nodes)| {
			// We should be able to redeem outside of an auction
			for node in &nodes {
				assert_ok!(Funding::redeem(
					RuntimeOrigin::signed(node.clone()),
					(MIN_FUNDING + 1).into(),
					ETH_DUMMY_ADDR,
					Default::default()
				));
			}
		},
	);

	// If instead we advance to the auction period we should not be able to redeem
	TestExternalities::<Runtime, _>::from_snapshot(snapshot.clone()).then_execute_with(
		|(mut testnet, nodes)| {
			let end_of_redemption_period =
				EPOCH_DURATION_BLOCKS * REDEMPTION_PERIOD_AS_PERCENTAGE as u32 / 100;

			System::set_block_number(end_of_redemption_period + 1);
			// We will try to redeem
			for node in &nodes {
				assert_noop!(
					Funding::redeem(
						RuntimeOrigin::signed(node.clone()),
						(MIN_FUNDING + 1).into(),
						ETH_DUMMY_ADDR,
						Default::default()
					),
					pallet_cf_validator::Error::<Runtime>::StillBidding
				);
			}

			assert_eq!(1, Validator::epoch_index(), "We should still be in the first epoch");

			// Move to new epoch
			testnet.move_to_the_next_epoch();
			// TODO: figure out how to avoid this.
			<pallet_cf_reputation::Pallet<Runtime> as OffenceReporter>::forgive_all(
				Offence::MissedAuthorshipSlot,
			);
			<pallet_cf_reputation::Pallet<Runtime> as OffenceReporter>::forgive_all(
				Offence::GrandpaEquivocation,
			);

			assert_eq!(
				2,
				Validator::epoch_index(),
				"Rotation still in phase {:?}",
				CurrentRotationPhase::<Runtime>::get(),
			);

			// Redemption is still blocked but now due to bond violation (ie. the auction phase
			// check didn't trigger)
			for node in &nodes {
				assert_noop!(
					Funding::redeem(
						RuntimeOrigin::signed(node.clone()),
						(MIN_FUNDING + 1).into(),
						ETH_DUMMY_ADDR,
						Default::default()
					),
					Error::<Runtime>::BondViolation
				);
			}
		},
	);
}

#[test]
fn validator_can_redeem_balance_above_max_bid_bond_after_auction() {
	const NUM_BACKUPS: AuthorityCount = 3;
	// One extra seat: the genesis operator pools the stake of its two validators behind one of
	// them, which also outbids the capped validator.
	const MAX_AUTHORITIES: AuthorityCount = NUM_BACKUPS + 1;
	const INITIAL_FUNDING: FlipBalance = GENESIS_BALANCE * 2;
	const MAX_BID: FlipBalance = GENESIS_BALANCE * 3 / 2;

	super::genesis::with_test_defaults()
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, new_validators) =
				crate::authorities::fund_authorities_and_join_auction(NUM_BACKUPS);
			let validator = new_validators.first().expect("a validator was created");

			assert_ok!(Validator::set_validator_max_bid(
				RuntimeOrigin::signed(validator.clone()),
				Some(MAX_BID),
			));
			assert_eq!(Flip::balance(validator), INITIAL_FUNDING);

			testnet.move_to_the_next_epoch();

			assert!(Validator::current_authorities().contains(validator));
			assert_eq!(Flip::bond(validator), MAX_BID);
			let balance_before_redemption = Flip::balance(validator);

			assert_ok!(Funding::redeem(
				RuntimeOrigin::signed(validator.clone()),
				RedemptionAmount::Max,
				ETH_DUMMY_ADDR,
				None,
			));

			assert_eq!(Flip::balance(validator), MAX_BID);
			assert_eq!(
				pallet_cf_flip::PendingRedemptionsReserve::<Runtime>::get(validator),
				Some(
					balance_before_redemption -
						MAX_BID - pallet_cf_funding::RedemptionTax::<Runtime>::get()
				),
			);
		});
}

#[test]
fn validator_info_includes_bid_and_max_bid() {
	use state_chain_runtime::runtime_apis::custom_api::runtime_decl_for_custom_runtime_api::CustomRuntimeApi;

	const MAX_BID: FlipBalance = GENESIS_BALANCE / 2;

	super::genesis::with_test_defaults().build().execute_with(|| {
		let (_, _, new_validators) = crate::authorities::fund_authorities_and_join_auction(1);
		let validator = new_validators.first().expect("a validator was created");

		assert_ok!(Validator::set_validator_max_bid(
			RuntimeOrigin::signed(validator.clone()),
			Some(MAX_BID),
		));
		let validator_info = Runtime::cf_validator_info(validator);
		assert_eq!(validator_info.max_bid, Some(MAX_BID));
		assert_eq!(validator_info.bid, MAX_BID);
	});
}

#[test]
fn operator_info_managed_validator_bid_respects_max_bid() {
	use state_chain_runtime::runtime_apis::custom_api::runtime_decl_for_custom_runtime_api::CustomRuntimeApi;

	const MAX_BID: FlipBalance = GENESIS_BALANCE / 2;

	let validator = &AccountId::from([0xcf; 32]);
	let operator = AccountId::from([0xee; 32]);
	super::genesis::with_test_defaults()
		.with_operator(operator.clone(), [(validator.clone(), GENESIS_BALANCE)])
		.build()
		.execute_with(|| {
			assert_ok!(Validator::set_validator_max_bid(
				RuntimeOrigin::signed(validator.clone()),
				Some(MAX_BID),
			));
			assert!(Flip::balance(validator) > MAX_BID);

			assert_eq!(
				Runtime::cf_operator_info(&operator).managed_validators.get(validator),
				Some(&MAX_BID)
			);
		});
}

#[test]
fn can_calculate_account_apy() {
	use state_chain_runtime::runtime_apis::custom_api::runtime_decl_for_custom_runtime_api::CustomRuntimeApi;

	const EPOCH_BLOCKS: u32 = 1_000;
	const MAX_AUTHORITIES: u32 = 10;
	const NUM_BACKUPS: u32 = 20;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut network, _, _) =
				crate::authorities::fund_authorities_and_join_auction(NUM_BACKUPS);
			network.move_to_the_next_epoch();

			let validator = Validator::current_authorities().into_iter().next().unwrap();

			// Normal account returns None
			let no_reward = AccountId::from([0xff; 32]);
			assert!(!Validator::current_authorities().contains(&no_reward));
			assert!(calculate_account_apy(&no_reward).is_none());

			// APY rate is correct for current Authority
			let total = Flip::balance(&validator);
			let reward = Emissions::current_authority_emission_per_block() * YEAR as u128 / 10u128;
			let apy_basis_point =
				FixedU64::from_rational(reward, total).checked_mul_int(10_000u32).unwrap();
			assert_eq!(apy_basis_point, 49u32);
			assert_eq!(calculate_account_apy(&validator), Some(apy_basis_point));

			// Once FLIP 2.1 is active, we dont return an apy since we move to the rewards
			// distrubtion rpc
			assert_ok!(Flip::update_pallet_config(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				vec![PalletConfigUpdate::SetFeeRewardsActivationEpoch(Validator::epoch_index())]
					.try_into()
					.unwrap(),
			));
			assert!(Flip::is_flip_2_1_activated());
			assert!(Runtime::cf_validator_info(&validator).apy_bp.is_none());
		});
}

#[test]
fn apy_can_be_above_100_percent() {
	const EPOCH_BLOCKS: u32 = 1_000;
	const MAX_AUTHORITIES: u32 = 2;
	const NUM_BACKUPS: u32 = 2;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut network, _, _) =
				crate::authorities::fund_authorities_and_join_auction(NUM_BACKUPS);
			network.move_to_the_next_epoch();

			let validator = Validator::current_authorities().into_iter().next().unwrap();

			// Set the validator yield to very high
			assert_ok!(Emissions::update_current_authority_emission_inflation(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				1_000_000_000u32
			));

			network.move_to_the_next_epoch();

			// APY rate of > 100% can be calculated correctly.
			let total = Flip::balance(&validator);
			let reward = Emissions::current_authority_emission_per_block() * YEAR as u128 /
				MAX_AUTHORITIES as u128;
			let apy_basis_point =
				FixedU64::from_rational(reward, total).checked_mul_int(10_000u32).unwrap();
			assert_eq!(apy_basis_point, 241_377_726u32);
			assert_eq!(calculate_account_apy(&validator), Some(apy_basis_point));
		});
}

#[test]
fn min_auction_bid_qualification() {
	const GENESIS_BALANCE_IN_FLIP: u32 = (GENESIS_BALANCE / FLIPPERINOS_PER_FLIP) as u32;
	super::genesis::with_test_defaults().build().execute_with(|| {
		let _ = crate::authorities::fund_authorities_and_join_auction(0);

		assert_ok!(Validator::update_pallet_config(
			pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
			pallet_cf_validator::PalletConfigUpdate::MinimumValidatorStake {
				min_stake: GENESIS_BALANCE_IN_FLIP
			}
		));
		assert!(
			Validator::get_qualified_bidders::<
				<Runtime as pallet_cf_validator::Config>::KeygenQualification,
			>()
			.len() == Validator::current_authorities().len(),
			"All genesis authorities should be qualified as bidders."
		);
		assert_ok!(Validator::update_pallet_config(
			pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
			pallet_cf_validator::PalletConfigUpdate::MinimumValidatorStake {
				min_stake: GENESIS_BALANCE_IN_FLIP + 1
			}
		));
		assert!(
			Validator::get_qualified_bidders::<
				<Runtime as pallet_cf_validator::Config>::KeygenQualification,
			>()
			.is_empty(),
			"No authorities should be qualified if minimum stake is above their balance. Qualified bidders: {:?}",
			Validator::get_qualified_bidders::<
				<Runtime as pallet_cf_validator::Config>::KeygenQualification,
			>()
		);
	});
}

#[test]
fn registered_validator_must_retain_minimum_stake() {
	use cf_traits::{FundAccount, FundingSource};

	const VALIDATOR: AccountId = AccountId::new([0xe2; 32]);
	const MIN_STAKE_IN_FLIP: u32 = 1_000;
	const MIN_STAKE: FlipBalance = MIN_STAKE_IN_FLIP as FlipBalance * FLIPPERINOS_PER_FLIP;
	const EXCESS: FlipBalance = 100 * FLIPPERINOS_PER_FLIP;

	super::genesis::with_test_defaults().build().execute_with(|| {
		assert_ok!(Validator::update_pallet_config(
			pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
			pallet_cf_validator::PalletConfigUpdate::MinimumValidatorStake {
				min_stake: MIN_STAKE_IN_FLIP
			}
		));
		Funding::fund_account(
			VALIDATOR.clone(),
			MIN_STAKE + EXCESS,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		network::Cli::register_as_validator(
			&VALIDATOR,
			&network::register_operator_for(&VALIDATOR),
		);

		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(VALIDATOR.clone()),
				RedemptionAmount::Exact(EXCESS + 1),
				ETH_DUMMY_ADDR,
				None,
			),
			Error::<Runtime>::BelowRequiredStake
		);
		let recipient = Validator::current_authorities().first().cloned().unwrap();
		assert_noop!(
			Funding::rebalance(
				RuntimeOrigin::signed(VALIDATOR.clone()),
				recipient,
				None,
				RedemptionAmount::Exact(EXCESS + 1),
			),
			Error::<Runtime>::BelowRequiredStake
		);

		// Redeeming the max only takes what is above the minimum stake.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(VALIDATOR.clone()),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			None,
		));
		assert_eq!(Flip::balance(&VALIDATOR), MIN_STAKE);
		assert_ok!(Funding::redeemed(
			VALIDATOR.clone(),
			EXCESS - pallet_cf_funding::RedemptionTax::<Runtime>::get(),
			Default::default()
		));

		// Deregistering removes the required stake, so the rest can be redeemed.
		assert_ok!(Validator::deregister_as_validator(RuntimeOrigin::signed(VALIDATOR.clone())));
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(VALIDATOR.clone()),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			None,
		));
		assert_eq!(Flip::balance(&VALIDATOR), 0);
	});
}

#[test]
fn full_redemption_deregisters_liquidity_provider() {
	use cf_chains::address::EncodedAddress;
	use cf_primitives::{AccountRole, Asset, AssetAmount};
	use cf_traits::{FundAccount, FundingSource};
	use state_chain_runtime::LiquidityProvider;

	const LP: AccountId = AccountId::new([0xe1; 32]);
	const LP_BALANCE: FlipBalance = 100 * FLIPPERINOS_PER_FLIP;
	const FREE_BALANCE: AssetAmount = 1_000_000_000_000_000_000;

	super::genesis::with_test_defaults().build().execute_with(|| {
		network::new_account(&LP, AccountRole::LiquidityProvider);
		network::register_refund_addresses(&LP);
		Funding::fund_account(
			LP.clone(),
			LP_BALANCE - Flip::balance(&LP),
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);

		// An LP that still holds funds in the protocol can't be deregistered, and the
		// deregistration hook says exactly why.
		crate::swapping::credit_account(&LP, Asset::Eth, FREE_BALANCE);
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(LP.clone()),
				RedemptionAmount::Max,
				ETH_DUMMY_ADDR,
				None,
			),
			pallet_cf_asset_balances::Error::<Runtime>::FundsRemaining
		);

		// A partial redemption is unaffected: it doesn't empty the account.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(LP.clone()),
			RedemptionAmount::Exact(LP_BALANCE / 2),
			ETH_DUMMY_ADDR,
			None,
		));
		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&LP),
			Some(AccountRole::LiquidityProvider)
		);
		assert_ok!(Funding::redeemed(LP.clone(), LP_BALANCE / 2, Default::default()));

		// Once the LP has no state left in the protocol, redeeming the remaining balance
		// deregisters the account - no separate deregistration extrinsic needed.
		assert_ok!(LiquidityProvider::withdraw_asset(
			RuntimeOrigin::signed(LP.clone()),
			FREE_BALANCE,
			Asset::Eth,
			EncodedAddress::Eth(Default::default()),
		));
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(LP.clone()),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			None,
		));
		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&LP),
			Some(AccountRole::Unregistered)
		);
		// Refund addresses outlive deregistration and are only cleaned up once the account is
		// reaped.
		assert!(pallet_cf_asset_balances::RefundAddresses::<Runtime>::iter_prefix(&LP)
			.next()
			.is_some());
		assert_ok!(Funding::redeemed(LP.clone(), LP_BALANCE / 2, Default::default()));
		assert!(!frame_system::Pallet::<Runtime>::account_exists(&LP));
		assert!(pallet_cf_asset_balances::RefundAddresses::<Runtime>::iter_prefix(&LP)
			.next()
			.is_none());
	});
}

#[test]
fn whitelisted_lp_can_only_move_flip_on_chain_once_bound_to_a_whitelisted_address() {
	use cf_chains::{address::EncodedAddress, AccountOrAddress};
	use cf_primitives::{AccountRole, Asset};
	use pallet_cf_asset_balances::whitelist::WhitelistChange;
	use state_chain_runtime::{AssetBalances, LiquidityProvider};

	const UNBOUND_LP: AccountId = AccountId::new([0xe2; 32]);
	const MISBOUND_LP: AccountId = AccountId::new([0xe3; 32]);
	const BOUND_LP: AccountId = AccountId::new([0xe4; 32]);
	const REFUND_BOUND_LP: AccountId = AccountId::new([0xe5; 32]);
	const WHITELISTED: EvmAddress = EvmAddress::repeat_byte(0xaa);
	const AMOUNT: FlipBalance = 3 * MIN_FUNDING;

	let transfer = |lp: &AccountId| {
		LiquidityProvider::transfer_flip_to_on_chain_balance(
			RuntimeOrigin::signed(lp.clone()),
			AMOUNT,
		)
	};

	super::genesis::with_test_defaults().build().execute_with(|| {
		// Transfers to the on-chain balance are only available once Flip 2.1 is active.
		assert_ok!(Flip::update_pallet_config(
			pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
			vec![PalletConfigUpdate::SetFeeRewardsActivationEpoch(Validator::epoch_index())]
				.try_into()
				.unwrap(),
		));

		for lp in [&UNBOUND_LP, &MISBOUND_LP, &BOUND_LP, &REFUND_BOUND_LP] {
			network::new_account(lp, AccountRole::LiquidityProvider);
			crate::swapping::credit_account(lp, Asset::Flip, AMOUNT);
			assert_ok!(AssetBalances::update_whitelist(
				RuntimeOrigin::signed(lp.clone()),
				WhitelistChange::Allow(AccountOrAddress::ExternalAddress(EncodedAddress::Eth(
					WHITELISTED.0
				))),
			));
		}

		assert_noop!(transfer(&UNBOUND_LP), pallet_cf_lp::Error::<Runtime>::RedeemAddressNotBound);

		assert_ok!(Funding::bind_redeem_address(
			RuntimeOrigin::signed(MISBOUND_LP.clone()),
			ETH_DUMMY_ADDR
		));
		assert_noop!(
			transfer(&MISBOUND_LP),
			pallet_cf_asset_balances::Error::<Runtime>::DestinationNotAllowed
		);

		assert_ok!(Funding::bind_redeem_address(
			RuntimeOrigin::signed(BOUND_LP.clone()),
			WHITELISTED
		));
		assert_ok!(transfer(&BOUND_LP));

		// The registered Ethereum refund address is implicitly whitelisted, so it can be bound to
		// without a whitelist entry.
		let refund_address = pallet_cf_asset_balances::RefundAddresses::<Runtime>::get(
			&REFUND_BOUND_LP,
			cf_chains::ForeignChain::Ethereum,
		)
		.and_then(|address| match address {
			cf_chains::ForeignChainAddress::Eth(address) => Some(address),
			_ => None,
		})
		.unwrap();
		assert_ne!(refund_address, WHITELISTED);
		assert_ok!(Funding::bind_redeem_address(
			RuntimeOrigin::signed(REFUND_BOUND_LP.clone()),
			refund_address
		));
		assert_ok!(transfer(&REFUND_BOUND_LP));

		// The Flip that is now on-chain can only be redeemed to the whitelisted address.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(BOUND_LP.clone()),
				RedemptionAmount::Exact(MIN_FUNDING),
				ETH_DUMMY_ADDR,
				None,
			),
			Error::<Runtime>::AccountBindingRestrictionViolated
		);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(BOUND_LP.clone()),
			RedemptionAmount::Exact(MIN_FUNDING),
			WHITELISTED,
			None,
		));
	});
}
