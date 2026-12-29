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

use crate::{
	mock::*, pallet, BoundExecutorAddress, Error, EthereumAddress, Event, FundingSource,
	PendingRedemptions, Redemption, RedemptionAmount, RedemptionTax,
};
use cf_primitives::{AccountRole, Asset, FlipBalance, SwapRequestId};
use cf_test_utilities::assert_event_sequence;
use cf_traits::{
	mocks::{
		account_role_registry::MockAccountRoleRegistry, flip_move_to_gateway::MockMoveFlipToGateway,
	},
	AccountInfo, AccountRoleRegistry, Bonding, Chainflip, FundAccount, SetSafeMode,
};
use sp_core::H160;

use crate::{BoundRedeemAddress, EthereumDeposit, EthereumDepositAndSCCall};
use cf_traits::SpawnAccount;
use frame_support::{assert_noop, assert_ok, traits::OriginTrait};
use pallet_cf_flip::Bonder;
use sp_runtime::AccountId32;

mod proptests;

const ETH_DUMMY_ADDR: EthereumAddress = H160([42u8; 20]);
const ETH_ZERO_ADDRESS: EthereumAddress = H160([0u8; 20]);
const TX_HASH: pallet::EthTransactionHash = [211u8; 32];

#[test]
fn funded_amount_is_added_and_subtracted() {
	new_test_ext().execute_with(|| {
		const AMOUNT_A1: u128 = 500;
		const AMOUNT_A2: u128 = 200;
		const REDEMPTION_A: u128 = 400;
		const AMOUNT_B: u128 = 800;
		const REDEMPTION_B: RedemptionAmount<FlipBalance> = RedemptionAmount::Max;

		// Accounts don't exist yet.
		assert!(!frame_system::Pallet::<Test>::account_exists(&ALICE));
		assert!(!frame_system::Pallet::<Test>::account_exists(&BOB));

		Funding::fund_account(
			ALICE,
			AMOUNT_A1,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		// Read pallet storage and assert the balance was added.
		assert_eq!(Flip::total_balance_of(&ALICE), AMOUNT_A1);

		// Add some more
		Funding::fund_account(
			ALICE,
			AMOUNT_A2,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		Funding::fund_account(
			BOB,
			AMOUNT_B,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// Both accounts should now be created.
		assert!(frame_system::Pallet::<Test>::account_exists(&ALICE));
		assert!(frame_system::Pallet::<Test>::account_exists(&BOB));

		// Check storage again.
		assert_eq!(Flip::total_balance_of(&ALICE), AMOUNT_A1 + AMOUNT_A2);
		assert_eq!(Flip::total_balance_of(&BOB), AMOUNT_B);

		// Now redeem some FLIP.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			REDEMPTION_A.into(),
			ETH_DUMMY_ADDR,
			Default::default(),
		));
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(BOB),
			REDEMPTION_B,
			ETH_DUMMY_ADDR,
			Default::default()
		));

		// Make sure it was subtracted.
		assert_eq!(
			Flip::total_balance_of(&ALICE),
			AMOUNT_A1 + AMOUNT_A2 - REDEMPTION_A - REDEMPTION_TAX
		);
		assert_eq!(Flip::total_balance_of(&BOB), 0);

		// Check the pending redemptions
		assert!(PendingRedemptions::<Test>::get(ALICE).is_some());
		assert!(PendingRedemptions::<Test>::get(BOB).is_some());

		// Two broadcasts should have been initiated by the two redemptions.
		assert_eq!(MockFundingBroadcaster::get_pending_api_calls().len(), 2);

		const TOTAL_A: u128 = AMOUNT_A1 + AMOUNT_A2;
		assert_event_sequence!(
			Test,
			RuntimeEvent::System(frame_system::Event::NewAccount { account: ALICE }),
			RuntimeEvent::Funding(Event::Funded {
				account_id: ALICE,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: AMOUNT_A1,
				total_balance: AMOUNT_A1
			}),
			RuntimeEvent::Funding(Event::Funded {
				account_id: ALICE,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: AMOUNT_A2,
				total_balance: TOTAL_A,
			}),
			RuntimeEvent::System(frame_system::Event::NewAccount { account: BOB }),
			RuntimeEvent::Funding(Event::Funded {
				account_id: BOB,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: AMOUNT_B,
				total_balance: AMOUNT_B
			})
		);
	});
}

#[test]
fn redeeming_unredeemable_is_err() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 100;

		// Redeem FLIP before it is funded.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				AMOUNT.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::InsufficientBalance
		);

		// Make sure account balance hasn't been touched.
		assert_eq!(Flip::total_balance_of(&ALICE), 0u128);

		// Add some funds.
		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// Try to, and fail, redeem an amount that would leave the balance below the minimum.
		let excessive_redemption = AMOUNT - MIN_FUNDING + 1;
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				excessive_redemption.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::BelowMinimumFunding
		);

		// Redeem FLIP from another account.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(BOB),
				AMOUNT.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::InsufficientBalance
		);

		// Make sure storage hasn't been touched.
		assert_eq!(Flip::total_balance_of(&ALICE), AMOUNT);

		assert_event_sequence!(
			Test,
			RuntimeEvent::System(frame_system::Event::NewAccount { account: ALICE }),
			RuntimeEvent::Funding(Event::Funded {
				account_id: ALICE,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: AMOUNT,
				total_balance: AMOUNT
			})
		);
	});
}

#[test]
fn cannot_double_redeem() {
	new_test_ext().execute_with(|| {
		let (amount_a1, amount_a2) = (45u128, 21u128);

		// Add some funds.
		Funding::fund_account(
			ALICE,
			amount_a1 + amount_a2,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// Redeem a portion.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			amount_a1.into(),
			ETH_DUMMY_ADDR,
			Default::default()
		));

		// Redeeming the rest should not be possible yet.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				amount_a1.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			<Error<Test>>::PendingRedemption
		);

		assert_ok!(Funding::redeemed(ALICE, amount_a1, Default::default()));
		assert!(PendingRedemptions::<Test>::get(&ALICE).is_none());

		// Should now be able to redeem the rest.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));

		assert_ok!(Funding::redeemed(
			ALICE,
			amount_a2 - RedemptionTax::<Test>::get(),
			Default::default()
		));
		assert!(PendingRedemptions::<Test>::get(&ALICE).is_none());

		// Remaining amount should be zero
		assert_eq!(Flip::total_balance_of(&ALICE), 0u128);
	});
}

#[test]
fn redemption_cannot_occur_without_funding_first() {
	new_test_ext().execute_with(|| {
		const FUNDING_AMOUNT: u128 = 45;
		const REDEEMED_AMOUNT: u128 = FUNDING_AMOUNT;

		// Account doesn't exist yet.
		assert!(!frame_system::Pallet::<Test>::account_exists(&ALICE));

		// Add some funds.
		Funding::fund_account(
			ALICE,
			FUNDING_AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// The act of funding creates the account.
		assert!(frame_system::Pallet::<Test>::account_exists(&ALICE));

		// Redeem it.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));

		// Redeem should kick off a broadcast request.
		assert_eq!(MockFundingBroadcaster::get_pending_api_calls().len(), 1);

		// Invalid Redeemed Event from Ethereum: wrong account.
		assert_noop!(
			Funding::redeemed(BOB, FUNDING_AMOUNT, Default::default()),
			<Error<Test>>::NoPendingRedemption
		);

		// Valid Redeemed Event from Ethereum.
		assert_ok!(Funding::redeemed(ALICE, REDEEMED_AMOUNT, Default::default()));

		// The account balance is now zero, it should have been reaped.
		assert!(!frame_system::Pallet::<Test>::account_exists(&ALICE));

		assert_event_sequence!(
			Test,
			RuntimeEvent::System(frame_system::Event::NewAccount { account: ALICE }),
			RuntimeEvent::Funding(Event::Funded {
				account_id: ALICE,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: FUNDING_AMOUNT,
				total_balance: FUNDING_AMOUNT
			}),
			RuntimeEvent::Funding(Event::RedemptionRequested {
				account_id: ALICE,
				amount: REDEEMED_AMOUNT,
				broadcast_id: 1,
				expiry_time: 10,
			}),
			RuntimeEvent::System(frame_system::Event::KilledAccount { account: ALICE }),
			RuntimeEvent::Funding(Event::RedemptionSettled {
				account_id: ALICE,
				amount: REDEEMED_AMOUNT,
				tx_hash: _
			})
		);
	});
}

#[test]
fn cannot_redeem_bond() {
	new_test_ext().execute_with(|| {
		assert_ok!(Funding::update_redemption_tax(RuntimeOrigin::root(), 0));
		assert_ok!(Funding::update_minimum_funding(RuntimeOrigin::root(), 1));
		const AMOUNT: u128 = 200;
		const BOND: u128 = 102;
		MockEpochInfo::set_bond(BOND);
		MockEpochInfo::add_authorities(ALICE);

		// Alice and Bob fund the same amount.
		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		Funding::fund_account(
			BOB,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// Alice becomes an authority
		Bonder::<Test>::update_bond(&ALICE, BOND);

		// Bob can withdraw all, but not Alice.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(BOB),
			AMOUNT.into(),
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				AMOUNT.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::BondViolation
		);

		// Alice *can* withdraw 100
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			(AMOUNT - BOND).into(),
			ETH_DUMMY_ADDR,
			Default::default()
		));

		// Even if she redeems, the remaining 100 are blocked
		assert_ok!(Funding::redeemed(ALICE, AMOUNT - BOND, Default::default()));
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				1.into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::BondViolation,
		);

		// Once she is no longer bonded, Alice can redeem her funds.
		Bonder::<Test>::update_bond(&ALICE, 0u128);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			BOND.into(),
			ETH_DUMMY_ADDR,
			Default::default()
		));
	});
}

#[test]
fn cannot_withdraw_below_required_stake() {
	new_test_ext().execute_with(|| {
		assert_ok!(Funding::update_redemption_tax(RuntimeOrigin::root(), 0));
		assert_ok!(Funding::update_minimum_funding(RuntimeOrigin::root(), 1));
		const AMOUNT: u128 = 200;
		const REQUIRED_STAKE: u128 = 150;
		const EXCESS: u128 = AMOUNT - REQUIRED_STAKE;

		for account in [ALICE, BOB] {
			Funding::fund_account(
				account,
				AMOUNT,
				FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
			);
		}
		MockRedemptionChecker::set_required_stake(ALICE, REQUIRED_STAKE);

		// Every way of moving funds out of the account respects the required stake.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				(EXCESS + 1).into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::BelowRequiredStake
		);
		assert_noop!(
			Funding::rebalance(RuntimeOrigin::signed(ALICE), BOB, (EXCESS + 1).into()),
			Error::<Test>::BelowRequiredStake
		);
		assert_noop!(
			frame_support::storage::with_storage_layer(|| Funding::spawn_sub_account(
				&ALICE,
				0,
				EXCESS + 1
			)),
			Error::<Test>::BelowRequiredStake
		);

		// Only the excess is redeemable, both as reported by the RPC and via `Max`.
		let estimate =
			|| Redemption::<Test>::for_rpc(&ALICE).map(|r| r.redeem_amount).unwrap_or_default();
		assert_eq!(estimate(), EXCESS);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert_eq!(Flip::total_balance_of(&ALICE), REQUIRED_STAKE);
		assert_ok!(Funding::redeemed(ALICE, EXCESS, Default::default()));
		assert_eq!(estimate(), 0);

		// Once no stake is required (e.g. after deregistering), the rest can be withdrawn.
		MockRedemptionChecker::set_required_stake(ALICE, 0);
		assert_eq!(estimate(), REQUIRED_STAKE);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert_eq!(Flip::total_balance_of(&ALICE), 0);
	});
}

#[test]
fn larger_of_bond_and_required_stake_applies() {
	new_test_ext().execute_with(|| {
		assert_ok!(Funding::update_redemption_tax(RuntimeOrigin::root(), 0));
		assert_ok!(Funding::update_minimum_funding(RuntimeOrigin::root(), 1));
		const AMOUNT: u128 = 200;
		const LOW: u128 = 50;
		const HIGH: u128 = 120;

		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		let estimate =
			|| Redemption::<Test>::for_rpc(&ALICE).map(|r| r.redeem_amount).unwrap_or_default();
		let redeem = |amount: u128| {
			Funding::redeem(RuntimeOrigin::signed(ALICE), amount.into(), ETH_DUMMY_ADDR, None)
		};

		// Only the larger of the two stays in the account, whichever one it is.
		for (bond, required_stake, error) in [
			(HIGH, LOW, Error::<Test>::BondViolation),
			(LOW, HIGH, Error::<Test>::BelowRequiredStake),
		] {
			Bonder::<Test>::update_bond(&ALICE, bond);
			MockRedemptionChecker::set_required_stake(ALICE, required_stake);

			assert_eq!(estimate(), AMOUNT - HIGH);
			assert_noop!(redeem(AMOUNT - HIGH + 1), error);
		}
	});
}

#[test]
fn can_only_redeem_if_redemption_check_passes() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 45;

		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		assert_ok!(<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_validator(
			&ALICE
		));

		MockRedemptionChecker::set_can_redeem(ALICE, false);

		// Redeem fails if RedemptionCheck fails.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				(AMOUNT / 2).into(),
				ETH_DUMMY_ADDR,
				Default::default()
			),
			BIDDING_ERR
		);

		// Can redeem now
		MockRedemptionChecker::set_can_redeem(ALICE, true);

		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			(AMOUNT / 2).into(),
			ETH_DUMMY_ADDR,
			Default::default()
		),);
	});
}

#[test]
fn test_redeem_all() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 100;
		const BOND: u128 = 55;

		// Add some funds.
		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		// Alice becomes an authority.
		Bonder::<Test>::update_bond(&ALICE, BOND);

		// Redeem all available funds.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert_eq!(Flip::total_balance_of(&ALICE), BOND);

		// We should have a redemption for the full funded amount minus the bond.
		assert_event_sequence!(
			Test,
			RuntimeEvent::System(frame_system::Event::NewAccount { account: ALICE }),
			RuntimeEvent::Funding(Event::Funded {
				account_id: ALICE,
				source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
				funds_added: AMOUNT,
				total_balance: AMOUNT
			})
		);
	});
}

#[test]
fn cannot_redeem_max_when_liquid_balance_is_below_redemption_fee() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 100;
		// Bonded such that the liquid balance (AMOUNT - BOND) is smaller than the redemption
		// fee (REDEMPTION_TAX), so `RedemptionAmount::Max` can't actually cover the fee.
		const BOND: u128 = AMOUNT - REDEMPTION_TAX + 1;

		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		Bonder::<Test>::update_bond(&ALICE, BOND);

		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				RedemptionAmount::Max,
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::InsufficientBalance
		);
	});
}

// The rpc estimate is queried for every account, including fully bonded validators that have
// nothing to redeem.
#[test]
fn rpc_redeemable_balance_estimate() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 100;

		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);

		let estimate =
			|| Redemption::<Test>::for_rpc(&ALICE).map(|r| r.redeem_amount).unwrap_or_default();

		// Unbonded: the whole balance is redeemable, and the fee is waived.
		assert_eq!(estimate(), AMOUNT);

		// Partially bonded: the fee is deducted from the liquid balance.
		Bonder::<Test>::update_bond(&ALICE, AMOUNT / 2);
		assert_eq!(estimate(), AMOUNT / 2 - REDEMPTION_TAX);

		// Liquid balance below the fee, and fully bonded: nothing is redeemable.
		Bonder::<Test>::update_bond(&ALICE, AMOUNT - REDEMPTION_TAX);
		assert_eq!(estimate(), 0);
		Bonder::<Test>::update_bond(&ALICE, AMOUNT);
		assert_eq!(estimate(), 0);
	});
}

#[test]
fn redemption_expiry_removes_redemption() {
	new_test_ext().execute_with(|| {
		const TOTAL_FUNDS: u128 = 100;
		const TO_REDEEM: u128 = 45;

		Funding::fund_account(
			ALICE,
			TOTAL_FUNDS,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_DUMMY_ADDR },
		);
		let redeem = || {
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				TO_REDEEM.into(),
				ETH_DUMMY_ADDR,
				Default::default(),
			)
		};
		assert_ok!(redeem());
		assert_noop!(redeem(), Error::<Test>::PendingRedemption);
		assert_eq!(Flip::total_balance_of(&ALICE), TOTAL_FUNDS - REDEMPTION_TAX - TO_REDEEM);

		assert_ok!(Funding::redemption_expired(ALICE, Default::default()));

		// Tax was paid, rest is returned.
		assert_eq!(Flip::total_balance_of(&ALICE), TOTAL_FUNDS - REDEMPTION_TAX);
		assert_noop!(
			Funding::redeemed(ALICE, TOTAL_FUNDS, Default::default()),
			Error::<Test>::NoPendingRedemption
		);

		// Success, can request redemption again since the last one expired.
		assert_ok!(redeem());
	});
}

#[test]
fn runtime_safe_mode_blocks_redemption_requests() {
	new_test_ext().execute_with(|| {
		Funding::fund_account(
			ALICE,
			1_000,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);

		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				RedemptionAmount::Max,
				ETH_DUMMY_ADDR,
				Default::default()
			),
			Error::<Test>::RedeemDisabled
		);

		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_green();
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));
	});
}

#[test]
fn can_update_redemption_tax() {
	new_test_ext().execute_with(|| {
		let amount = 1_000;
		assert_ok!(Funding::update_minimum_funding(RuntimeOrigin::root(), amount + 1));
		assert_ok!(Funding::update_redemption_tax(RuntimeOrigin::root(), amount));
		assert_eq!(RedemptionTax::<Test>::get(), amount);
		System::assert_last_event(RuntimeEvent::Funding(Event::RedemptionTaxAmountUpdated {
			amount,
		}));
	});
}

#[test]
fn redemption_tax_cannot_be_larger_than_minimum_funding() {
	new_test_ext().execute_with(|| {
		let amount = 1_000;
		assert_ok!(Funding::update_minimum_funding(RuntimeOrigin::root(), amount));
		assert_noop!(
			Funding::update_redemption_tax(RuntimeOrigin::root(), amount),
			Error::<Test>::InvalidRedemptionTaxUpdate
		);
	});
}

#[test]
fn redeem_and_executor_bindings_are_enforced() {
	const BOUND_REDEEM: EthereumAddress = H160([0x01; 20]);
	const BOUND_EXECUTOR: EthereumAddress = H160([0x02; 20]);
	const OTHER: EthereumAddress = H160([0x03; 20]);
	const AMOUNT: u128 = 100;

	#[track_caller]
	fn do_test(
		bind_redeem: bool,
		bind_executor: bool,
		address: EthereumAddress,
		executor: Option<EthereumAddress>,
	) {
		new_test_ext().execute_with(|| {
			Funding::fund_account(
				ALICE,
				AMOUNT * 2,
				FundingSource::EthTransaction { tx_hash: TX_HASH, funder: OTHER },
			);
			if bind_redeem {
				assert_ok!(Funding::bind_redeem_address(
					RuntimeOrigin::signed(ALICE),
					BOUND_REDEEM
				));
			}
			if bind_executor {
				assert_ok!(Funding::bind_executor_address(
					RuntimeOrigin::signed(ALICE),
					BOUND_EXECUTOR
				));
			}

			let expected = if bind_executor && executor != Some(BOUND_EXECUTOR) {
				Err(Error::<Test>::ExecutorBindingRestrictionViolated.into())
			} else if bind_redeem && address != BOUND_REDEEM {
				Err(Error::<Test>::AccountBindingRestrictionViolated.into())
			} else {
				Ok(())
			};
			assert_eq!(
				Funding::redeem(RuntimeOrigin::signed(ALICE), AMOUNT.into(), address, executor),
				expected,
				"bind_redeem: {bind_redeem}, bind_executor: {bind_executor}, address: {address:?}, executor: {executor:?}",
			);
		});
	}

	for bind_redeem in [false, true] {
		for bind_executor in [false, true] {
			for address in [BOUND_REDEEM, OTHER] {
				for executor in [None, Some(BOUND_EXECUTOR), Some(OTHER)] {
					do_test(bind_redeem, bind_executor, address, executor);
				}
			}
		}
	}
}

#[test]
fn cannot_redeem_lower_than_redemption_tax() {
	new_test_ext().execute_with(|| {
		const TOTAL_FUNDS: FlipBalance = REDEMPTION_TAX * 10;
		Funding::fund_account(
			ALICE,
			TOTAL_FUNDS,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);

		// Can't withdraw TOTAL_FUNDS otherwise not enough is left to pay the tax.
		assert_noop!(
			Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				RedemptionAmount::Exact(TOTAL_FUNDS - REDEMPTION_TAX + 1),
				Default::default(),
				Default::default()
			),
			crate::Error::<Test>::InsufficientBalance
		);

		// In order to withdraw TOTAL_FUNDS, use RedemptionAmount::Max.
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			Default::default(),
			Default::default()
		));
	});
}

#[test]
fn can_bind_redeem_address() {
	new_test_ext().execute_with(|| {
		const REDEEM_ADDRESS: EthereumAddress = H160([0x01; 20]);
		assert_ok!(Funding::bind_redeem_address(RuntimeOrigin::signed(ALICE), REDEEM_ADDRESS));
		assert_event_sequence!(
			Test,
			RuntimeEvent::Funding(Event::BoundRedeemAddress {
				account_id: ALICE,
				address,
			}) if address == REDEEM_ADDRESS,
		);
		assert!(BoundRedeemAddress::<Test>::contains_key(ALICE));
		assert_eq!(BoundRedeemAddress::<Test>::get(ALICE).unwrap(), REDEEM_ADDRESS);
	});
}

#[test]
fn cannot_bind_redeem_address_twice() {
	new_test_ext().execute_with(|| {
		const REDEEM_ADDRESS: EthereumAddress = H160([0x01; 20]);
		assert_ok!(Funding::bind_redeem_address(RuntimeOrigin::signed(ALICE), REDEEM_ADDRESS));
		assert_noop!(
			Funding::bind_redeem_address(RuntimeOrigin::signed(ALICE), REDEEM_ADDRESS),
			crate::Error::<Test>::AccountAlreadyBound
		);
	});
}

#[test]
fn max_redemption_is_net_exact_is_gross() {
	const TOTAL_BALANCE: FlipBalance = 200;
	const BOND: FlipBalance = 100;

	#[track_caller]
	fn do_test(
		bond: FlipBalance,
		redemption_amount: RedemptionAmount<FlipBalance>,
		expected_amount: FlipBalance,
	) {
		new_test_ext().execute_with(|| {
			Funding::fund_account(
				ALICE,
				TOTAL_BALANCE,
				FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_DUMMY_ADDR },
			);
			Bonder::<Test>::update_bond(&ALICE, bond);
			assert_ok!(Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				redemption_amount,
				ETH_DUMMY_ADDR,
				Default::default(),
			));

			assert!(
				matches!(
					cf_test_utilities::last_event::<Test>(),
					RuntimeEvent::Funding(Event::RedemptionRequested {
						account_id: ALICE,
						amount,
						..
					}) if amount == expected_amount
				),
				"Test failed with bond: {:?}, redemption_amount: {:?}, expected_amount: {:?}. Got: {:#?}",
				bond, redemption_amount, expected_amount, cf_test_utilities::last_event::<Test>()
			);
		});
	}

	// Redeem as much as possible while part of the balance has to stay.
	do_test(BOND, RedemptionAmount::Max, TOTAL_BALANCE - BOND - REDEMPTION_TAX);
	// Redeem everything, the tax is waived.
	do_test(0, RedemptionAmount::Max, TOTAL_BALANCE);
	// Redeem exact amounts, should be reflected in the event.
	do_test(BOND, RedemptionAmount::Exact(50), 50);
	do_test(0, RedemptionAmount::Exact(150), 150);
}

#[test]
fn skip_redemption_of_zero_flip() {
	new_test_ext().execute_with(|| {
		Funding::fund_account(
			ALICE,
			100,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Exact(0),
			Default::default(),
			Default::default()
		));
		assert_event_sequence! {
			Test,
			_,
			RuntimeEvent::Funding(Event::Funded {..}),
			RuntimeEvent::Funding(Event::RedemptionAmountZero {..}),
		};
	});
}

#[test]
fn ignore_redemption_tax_when_redeeming_all() {
	new_test_ext().execute_with(|| {
		Funding::fund_account(
			ALICE,
			100,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(ALICE),
			RedemptionAmount::Max,
			Default::default(),
			Default::default()
		));
		assert_event_sequence! {
			Test,
			_,
			RuntimeEvent::Funding(Event::Funded {..}),
			RuntimeEvent::Funding(Event::RedemptionRequested { amount: 100, .. }),
		};
	});
}

#[test]
fn bind_executor_address() {
	new_test_ext().execute_with(|| {
		const EXECUTOR_ADDRESS: EthereumAddress = H160([0x01; 20]);
		assert_ok!(Funding::bind_executor_address(RuntimeOrigin::signed(ALICE), EXECUTOR_ADDRESS));
		assert_event_sequence!(
			Test,
			RuntimeEvent::Funding(Event::BoundExecutorAddress {
				account_id: ALICE,
				address,
			}) if address == EXECUTOR_ADDRESS,
		);
		assert!(BoundExecutorAddress::<Test>::contains_key(ALICE));
		assert_eq!(BoundExecutorAddress::<Test>::get(ALICE).unwrap(), EXECUTOR_ADDRESS);
		assert_noop!(
			Funding::bind_executor_address(RuntimeOrigin::signed(ALICE), EXECUTOR_ADDRESS),
			Error::<Test>::ExecutorAddressAlreadyBound
		);
	});
}

#[test]
fn account_references_must_be_zero_for_full_redeem() {
	const FUNDING_AMOUNT: FlipBalance = 100;
	new_test_ext().execute_with(|| {
		Funding::fund_account(
			ALICE,
			FUNDING_AMOUNT,
			FundingSource::EthTransaction { tx_hash: Default::default(), funder: Default::default() }
		);
		assert_eq!(
			frame_system::Pallet::<Test>::providers(&ALICE),
			1,
			"Funding pallet should increment the provider count on account creation."
		);

		<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_validator(&ALICE).unwrap();

		assert_noop!(
			Funding::redeem(
				OriginTrait::signed(ALICE),
				RedemptionAmount::Max,
				Default::default(),
				Default::default()
			),
			Error::<Test>::AccountMustBeUnregistered,
		);

		<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::deregister_as_validator(&ALICE).unwrap();

		assert_ok!(Funding::redeem(
			OriginTrait::signed(ALICE),
			RedemptionAmount::Max,
			Default::default(),
			Default::default()
		),);

		assert_ok!(Funding::redeemed(
			ALICE,
			FUNDING_AMOUNT,
			Default::default()
		),);

		assert_eq!(
			frame_system::Pallet::<Test>::providers(&ALICE),
			0,
			"Funding pallet should decrement the provider count on final redemption."
		);
	});
}

#[test]
fn full_redemption_deregisters_liquidity_provider() {
	const FUNDING_AMOUNT: FlipBalance = 100;
	const PARTIAL_AMOUNT: FlipBalance = 50;
	new_test_ext().execute_with(|| {
		Funding::fund_account(
			ALICE,
			FUNDING_AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
		);
		assert_ok!(
			<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_liquidity_provider(
				&ALICE
			)
		);

		// A partial redemption leaves the account intact.
		assert_ok!(Funding::redeem(
			OriginTrait::signed(ALICE),
			PARTIAL_AMOUNT.into(),
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert_ok!(Funding::redeemed(ALICE, PARTIAL_AMOUNT, TX_HASH));
		assert!(<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(
			&ALICE,
			AccountRole::LiquidityProvider
		));

		// Redeeming the remaining balance deregisters the account, no prior deregistration
		// required.
		assert_ok!(Funding::redeem(
			OriginTrait::signed(ALICE),
			RedemptionAmount::Max,
			ETH_DUMMY_ADDR,
			Default::default()
		));
		assert!(<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::is_unregistered(&ALICE));

		assert_ok!(Funding::redeemed(
			ALICE,
			FUNDING_AMOUNT - PARTIAL_AMOUNT - REDEMPTION_TAX,
			TX_HASH
		));
		assert_eq!(
			frame_system::Pallet::<Test>::providers(&ALICE),
			0,
			"Account should have been reaped on final redemption."
		);
	});
}

#[test]
fn full_redemption_requires_explicit_deregistration_of_other_roles() {
	const FUNDING_AMOUNT: FlipBalance = 100;
	new_test_ext().execute_with(|| {
		for (account_id, role) in [(ALICE, AccountRole::Broker), (BOB, AccountRole::Operator)] {
			Funding::fund_account(
				account_id.clone(),
				FUNDING_AMOUNT,
				FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
			);
			assert_ok!(
				<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_account_role(
					&account_id,
					role,
				)
			);

			// Roles whose deregistration cleans up state outside of the deregistration hooks
			// have to be deregistered explicitly.
			assert_noop!(
				Funding::redeem(
					OriginTrait::signed(account_id),
					RedemptionAmount::Max,
					ETH_DUMMY_ADDR,
					Default::default()
				),
				Error::<Test>::AccountMustBeUnregistered,
			);
		}
	});
}

#[test]
fn only_governance_can_update_settings() {
	new_test_ext().execute_with(|| {
		assert_noop!(
			Funding::update_minimum_funding(RuntimeOrigin::signed(ALICE), 0),
			sp_runtime::traits::BadOrigin,
		);
		assert_noop!(
			Funding::update_redemption_tax(RuntimeOrigin::signed(ALICE), 0),
			sp_runtime::traits::BadOrigin,
		);
	});
}

pub mod ethereum_sc_calls {
	use super::*;

	const CALLER: EthereumAddress = H160([7u8; 20]);
	const CALLER_32: AccountId32 = AccountId32::new([3u8; 32]);
	const FUND_AMOUNT: u128 = 1000u128;
	const VALID_CALL_BYTES: [u8; 1] = [0];
	const INVALID_CALL_BYTES: [u8; 2] = [12, 3];

	#[test]
	fn execute_sc_call_successfully() {
		new_test_ext().execute_with(|| {
			assert_ok!(Funding::execute_sc_call(
				RuntimeOrigin::root(),
				EthereumDepositAndSCCall {
					deposit: EthereumDeposit::FlipToSCGateway { amount: FUND_AMOUNT },
					call: VALID_CALL_BYTES.to_vec().try_into().unwrap()
				},
				CALLER,
				CALLER_32,
				TX_HASH
			));
			assert_event_sequence!(
				Test,
				RuntimeEvent::System(frame_system::Event::NewAccount { account: CALLER_32 }),
				RuntimeEvent::Funding(Event::Funded {
					account_id: CALLER_32,
					source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
					funds_added: FUND_AMOUNT,
					total_balance: FUND_AMOUNT,
				}),
				RuntimeEvent::Funding(Event::SCCallExecuted {
					caller: CALLER_32,
					sc_call: _,
					eth_tx_hash: TX_HASH
				})
			);
		});
	}

	#[test]
	fn cannot_decode_sc_call() {
		new_test_ext().execute_with(|| {
			assert_ok!(Funding::execute_sc_call(
				RuntimeOrigin::root(),
				EthereumDepositAndSCCall {
					deposit: EthereumDeposit::FlipToSCGateway { amount: FUND_AMOUNT },
					call: INVALID_CALL_BYTES.to_vec().try_into().unwrap()
				},
				CALLER,
				CALLER_32,
				TX_HASH
			));
			assert_event_sequence!(
				Test,
				RuntimeEvent::System(frame_system::Event::NewAccount { account: CALLER_32 }),
				RuntimeEvent::Funding(Event::Funded {
					account_id: CALLER_32,
					source: FundingSource::EthTransaction { tx_hash: TX_HASH, funder: _ },
					funds_added: FUND_AMOUNT,
					total_balance: FUND_AMOUNT,
				}),
				RuntimeEvent::Funding(Event::SCCallCannotBeDecoded {
					caller: CALLER_32,
					sc_call_bytes: _,
					eth_tx_hash: TX_HASH
				})
			);
		});
	}

	#[test]
	fn no_deposit_only_call() {
		new_test_ext().execute_with(|| {
			assert_ok!(Funding::execute_sc_call(
				RuntimeOrigin::root(),
				EthereumDepositAndSCCall {
					deposit: EthereumDeposit::NoDeposit,
					call: VALID_CALL_BYTES.to_vec().try_into().unwrap()
				},
				CALLER,
				CALLER_32,
				TX_HASH
			));
			assert_event_sequence!(
				Test,
				RuntimeEvent::Funding(Event::SCCallExecuted {
					caller: CALLER_32,
					sc_call: _,
					eth_tx_hash: TX_HASH
				})
			);
		});
	}
}
mod utils {
	use super::*;
	use cf_primitives::AccountRole;

	#[derive(Debug, Clone)]
	pub struct AccountSetup {
		account: AccountId32,
		initial_balance: u128,
		funding_address: Option<EthereumAddress>,
		deposits: Vec<(u128, EthereumAddress)>,
		bound_redeem_address: Option<EthereumAddress>,
		bound_executor_address: Option<EthereumAddress>,
		bond: Option<u128>,
		role: Option<AccountRole>,
		can_redeem: bool,
	}

	impl AccountSetup {
		pub fn new(account: AccountId32) -> Self {
			Self {
				account,
				// default is not zero because an account with zero balance can't exist.
				initial_balance: MIN_FUNDING,
				funding_address: None,
				deposits: Vec::new(),
				bound_redeem_address: None,
				bound_executor_address: None,
				bond: None,
				role: None,
				can_redeem: true,
			}
		}

		pub fn account(&self) -> AccountId32 {
			self.account.clone()
		}

		pub fn with_balance(
			mut self,
			initial_balance: u128,
			funding_address: Option<EthereumAddress>,
		) -> Self {
			self.initial_balance = initial_balance;
			self.funding_address = funding_address;
			self
		}

		pub fn with_bound_redeem_address(mut self, address: EthereumAddress) -> Self {
			self.bound_redeem_address = Some(address);
			self
		}

		pub fn with_bound_executor_address(mut self, address: EthereumAddress) -> Self {
			self.bound_executor_address = Some(address);
			self
		}

		pub fn with_bond(mut self, bond: u128) -> Self {
			self.bond = Some(bond);
			self
		}

		pub fn with_role(mut self, role: AccountRole) -> Self {
			self.role = Some(role);
			self
		}

		pub fn with_validator_role(self) -> Self {
			self.with_role(AccountRole::Validator)
		}

		pub fn with_can_redeem(mut self, can_redeem: bool) -> Self {
			self.can_redeem = can_redeem;
			self
		}
	}

	pub fn setup_test(accounts: Vec<AccountSetup>) -> Result<(), sp_runtime::DispatchError> {
		// Set up accounts
		for setup in accounts {
			if let Some(role) = setup.role {
				<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_account_role(
					&setup.account,
					role,
				)?;
			}

			MockRedemptionChecker::set_can_redeem(setup.account(), setup.can_redeem);

			if setup.initial_balance > 0 {
				let funding_address = setup.funding_address.unwrap_or_default();
				Funding::fund_account(
					setup.account(),
					setup.initial_balance,
					FundingSource::EthTransaction { tx_hash: TX_HASH, funder: funding_address },
				);
			} else {
				panic!("Account setup requires a non-zero initial balance.");
			}

			for (amount, address) in setup.deposits.clone().into_iter().rev() {
				Funding::fund_account(
					setup.account(),
					amount,
					FundingSource::EthTransaction { tx_hash: TX_HASH, funder: address },
				);
			}

			if let Some(address) = setup.bound_redeem_address {
				Funding::bind_redeem_address(RuntimeOrigin::signed(setup.account()), address)?;
			}

			if let Some(address) = setup.bound_executor_address {
				Funding::bind_executor_address(RuntimeOrigin::signed(setup.account()), address)?;
			}

			if let Some(bond) = setup.bond {
				Bonder::<Test>::update_bond(&setup.account, bond);
			}
		}

		Ok(())
	}
}

pub mod rebalancing {
	use super::{utils::*, *};

	#[test]
	fn rebalance_unrestricted_funds() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const UNRESTRICTED_ADDRESS: EthereumAddress = H160([0x01; 20]);

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE).with_balance(AMOUNT, Some(UNRESTRICTED_ADDRESS)),
				AccountSetup::new(BOB),
			]));

			// ALICE funds BOB with 100 unrestricted FLIP.
			assert_ok!(Funding::rebalance(OriginTrait::signed(ALICE), BOB, AMOUNT.into()));
			assert_event_sequence!(
				Test,
				RuntimeEvent::System(frame_system::Event::NewAccount { account: ALICE }),
				RuntimeEvent::Funding(Event::Funded {
					account_id: ALICE,
					source: FundingSource::EthTransaction { tx_hash: _, funder: _ },
					funds_added: AMOUNT,
					total_balance: AMOUNT
				}),
				RuntimeEvent::System(frame_system::Event::NewAccount { account: BOB }),
				RuntimeEvent::Funding(Event::Funded {
					account_id: BOB,
					source: FundingSource::EthTransaction { tx_hash: _, funder: _ },
					funds_added: MIN_FUNDING,
					total_balance: MIN_FUNDING
				}),
				RuntimeEvent::Funding(Event::Rebalance {
					source_account_id: ALICE,
					recipient_account_id: BOB,
					amount: AMOUNT,
				}),
			);
			assert_eq!(
				Flip::total_balance_of(&BOB),
				AMOUNT + MIN_FUNDING,
				"Total balance to be correct."
			);
		});
	}

	#[test]
	fn rebalancing_all_funds_deregisters_liquidity_provider() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE)
					.with_balance(AMOUNT, None)
					.with_role(AccountRole::LiquidityProvider),
				AccountSetup::new(BOB),
			]));

			// Moving the entire balance away empties the account, so its role is deregistered.
			assert_ok!(Funding::rebalance(OriginTrait::signed(ALICE), BOB, RedemptionAmount::Max));

			assert!(<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::is_unregistered(
				&ALICE
			));
			assert!(!frame_system::Pallet::<Test>::account_exists(&ALICE));
			assert_eq!(Flip::total_balance_of(&BOB), AMOUNT + MIN_FUNDING);
		});
	}

	#[test]
	fn ensure_bound_address_restrictions_enforced_during_rebalance() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const ADDRESS_A: EthereumAddress = H160([0x01; 20]);
			const ADDRESS_B: EthereumAddress = H160([0x02; 20]);

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE)
					.with_balance(AMOUNT, None)
					.with_bound_redeem_address(ADDRESS_A),
				AccountSetup::new(BOB)
					.with_balance(AMOUNT, None)
					.with_bound_redeem_address(ADDRESS_B),
				AccountSetup::new(CHARLIE).with_balance(AMOUNT, None),
			]));

			// Case: Rebalance to account with different bound address.
			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, MIN_FUNDING.into()),
				Error::<Test>::AccountBindingRestrictionViolated
			);
			// Case: Rebalance to account with no bound address.
			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), CHARLIE, MIN_FUNDING.into()),
				Error::<Test>::AccountBindingRestrictionViolated
			);
			// Case: Rebalance from account with no bound address to account with bound address.
			assert_noop!(
				Funding::rebalance(OriginTrait::signed(CHARLIE), ALICE, MIN_FUNDING.into()),
				Error::<Test>::AccountBindingRestrictionViolated
			);
			// Case: Rebalance to account with the same bound address.
			BoundRedeemAddress::<Test>::insert(BOB, ADDRESS_A);
			assert_ok!(Funding::rebalance(OriginTrait::signed(ALICE), BOB, MIN_FUNDING.into()));
		});
	}

	#[test]
	fn rebalancing_amount_must_be_above_min_funding() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE).with_balance(AMOUNT, None),
				AccountSetup::new(BOB),
			]));

			// Try to rebalance with an amount below the minimum funding.
			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, (MIN_FUNDING - 1).into()),
				Error::<Test>::MinimumRebalanceAmount
			);
			// Rebalance with the minimum funding amount.
			assert_ok!(Funding::rebalance(OriginTrait::signed(ALICE), BOB, MIN_FUNDING.into()));
		});
	}

	#[test]
	fn balances_are_conserved_when_rebalancing_and_redeeming() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const REBALANCE_AMOUNT: u128 = 50;

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE).with_balance(AMOUNT, None),
				AccountSetup::new(BOB),
			]));

			assert_ok!(Funding::rebalance(
				OriginTrait::signed(ALICE),
				BOB,
				REBALANCE_AMOUNT.into()
			));
			assert_eq!(Flip::total_balance_of(&ALICE), AMOUNT - REBALANCE_AMOUNT);
			assert_eq!(Flip::total_balance_of(&BOB), MIN_FUNDING + REBALANCE_AMOUNT);

			for account in [ALICE, BOB] {
				assert_ok!(Funding::redeem(
					OriginTrait::signed(account.clone()),
					RedemptionAmount::Max,
					ETH_DUMMY_ADDR,
					Default::default()
				));
				assert_eq!(Flip::total_balance_of(&account), 0);
				assert!(PendingRedemptions::<Test>::get(account).is_some());
			}

			// Note: No tax is taken during the redemption since we redeem all.
			assert_eq!(
				MockFundingBroadcaster::get_pending_api_calls()
					.into_iter()
					.map(|call| call.amount)
					.collect::<Vec<_>>(),
				vec![AMOUNT - REBALANCE_AMOUNT, MIN_FUNDING + REBALANCE_AMOUNT]
			);
		});
	}

	#[test]
	fn rebalance_during_redemption_does_not_lead_to_double_spending() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const AMOUNT_TO_REDEEM: u128 = 50;
			const REBALANCE_AMOUNT_TO_HIGH: u128 = 60;
			const REBALANCE_AMOUNT: u128 = 30;
			const TAX: u128 = 5;
			const UNRESTRICTED_ADDRESS: EthereumAddress = H160([0x01; 20]);

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE)
					.with_validator_role()
					.with_balance(AMOUNT, Some(UNRESTRICTED_ADDRESS)),
				AccountSetup::new(BOB).with_validator_role(),
			]));

			assert_ok!(Funding::redeem(
				OriginTrait::signed(ALICE),
				RedemptionAmount::Exact(AMOUNT_TO_REDEEM),
				UNRESTRICTED_ADDRESS,
				Default::default()
			));

			assert_noop!(
				Funding::rebalance(
					OriginTrait::signed(ALICE),
					BOB,
					REBALANCE_AMOUNT_TO_HIGH.into()
				),
				Error::<Test>::InsufficientBalance
			);

			assert_ok!(Funding::rebalance(
				OriginTrait::signed(ALICE),
				BOB,
				REBALANCE_AMOUNT.into()
			));

			let on_chain_balance_alice = Flip::total_balance_of(&ALICE);
			let on_chain_balance_bob = Flip::total_balance_of(&BOB);

			assert_eq!(on_chain_balance_alice, AMOUNT - AMOUNT_TO_REDEEM - REBALANCE_AMOUNT - TAX);
			assert_eq!(on_chain_balance_bob, MIN_FUNDING + REBALANCE_AMOUNT);

			assert!(PendingRedemptions::<Test>::get(ALICE).is_some());

			let mut api_calls = MockFundingBroadcaster::get_pending_api_calls();
			assert_eq!(api_calls.len(), 1);

			let api_call_1 = api_calls.pop().unwrap();

			let successful_redemption_amount = api_call_1.amount;

			assert_eq!(successful_redemption_amount, AMOUNT_TO_REDEEM);

			assert_eq!(
				AMOUNT + MIN_FUNDING, // MIN_FUNDING is the initial balance of BOB
				on_chain_balance_alice + on_chain_balance_bob + successful_redemption_amount + TAX
			);
		});
	}

	const BOUND_ADDRESS: EthereumAddress = H160([0x01; 20]);
	const REDEEMED_AMOUNT: u128 = 50;

	/// ALICE requests a redemption, then rebalances the rest of her balance away to BOB.
	fn empty_account_with_pending_redemption() {
		assert_ok!(setup_test(vec![
			AccountSetup::new(ALICE)
				.with_balance(2 * REDEEMED_AMOUNT, None)
				.with_bound_redeem_address(BOUND_ADDRESS),
			AccountSetup::new(BOB)
				.with_balance(2 * REDEEMED_AMOUNT, None)
				.with_bound_redeem_address(BOUND_ADDRESS),
		]));

		assert_ok!(Funding::redeem(
			OriginTrait::signed(ALICE),
			RedemptionAmount::Exact(REDEEMED_AMOUNT),
			BOUND_ADDRESS,
			Default::default()
		));

		// Emptying the account must not reap it while the redemption is pending, otherwise its
		// bound redeem address would be dropped before the funds return on expiry.
		assert_ok!(Funding::rebalance(OriginTrait::signed(ALICE), BOB, RedemptionAmount::Max));
		assert_eq!(Flip::total_balance_of(&ALICE), 0);
		assert!(frame_system::Pallet::<Test>::account_exists(&ALICE));
		assert_eq!(BoundRedeemAddress::<Test>::get(ALICE), Some(BOUND_ADDRESS));
	}

	#[test]
	fn account_emptied_with_pending_redemption_is_reaped_once_redeemed() {
		new_test_ext().execute_with(|| {
			empty_account_with_pending_redemption();

			assert_ok!(Funding::redeemed(ALICE, REDEEMED_AMOUNT, Default::default()));
			assert!(!frame_system::Pallet::<Test>::account_exists(&ALICE));
		});
	}

	#[test]
	fn account_emptied_with_pending_redemption_keeps_its_binding_if_redemption_expires() {
		new_test_ext().execute_with(|| {
			const OTHER_ADDRESS: EthereumAddress = H160([0x02; 20]);

			empty_account_with_pending_redemption();

			assert_ok!(Funding::redemption_expired(ALICE, Default::default()));
			assert!(frame_system::Pallet::<Test>::account_exists(&ALICE));
			assert_noop!(
				Funding::redeem(
					OriginTrait::signed(ALICE),
					RedemptionAmount::Max,
					OTHER_ADDRESS,
					Default::default()
				),
				Error::<Test>::AccountBindingRestrictionViolated
			);
		});
	}

	#[test]
	fn rebalance_to_non_bidding_validator_fails() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const REBALANCE_AMOUNT: u128 = 30;
			const UNRESTRICTED_ADDRESS: EthereumAddress = H160([0x01; 20]);

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE)
					.with_validator_role()
					.with_balance(AMOUNT, Some(UNRESTRICTED_ADDRESS))
					.with_can_redeem(false),
				AccountSetup::new(BOB).with_validator_role(),
			]));

			// ALICE is bidding, BOB not, so rebalance should fail
			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, REBALANCE_AMOUNT.into()),
				Error::<Test>::CanNotRebalanceToNotBiddingValidator
			);

			MockRedemptionChecker::set_can_redeem(BOB, false);

			// IF ALICE is bidding, and BOB is as well, rebalance should succeed
			assert_ok!(Funding::rebalance(
				OriginTrait::signed(ALICE),
				BOB,
				REBALANCE_AMOUNT.into()
			));
		});
	}

	#[test]
	fn ensure_executor_address_restriction_is_enforced_during_rebalance() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const ADDRESS_A: EthereumAddress = H160([0x01; 20]);
			const ADDRESS_B: EthereumAddress = H160([0x02; 20]);

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE).with_bound_executor_address(ADDRESS_A),
				AccountSetup::new(BOB),
			]));

			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, AMOUNT.into()),
				Error::<Test>::ExecutorBindingRestrictionViolated
			);

			// Update BOB's bound executor address
			assert_ok!(Funding::bind_executor_address(RuntimeOrigin::signed(BOB), ADDRESS_B));

			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, AMOUNT.into()),
				Error::<Test>::ExecutorBindingRestrictionViolated
			);

			BoundExecutorAddress::<Test>::insert(BOB, ADDRESS_A);

			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, AMOUNT.into()),
				Error::<Test>::InsufficientBalance
			);
		});
	}

	#[test]
	fn cannot_rebalance_illiquid_funds() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;

			assert_ok!(setup_test(vec![
				AccountSetup::new(ALICE).with_balance(AMOUNT, None).with_bond(AMOUNT),
				AccountSetup::new(BOB),
			]));

			assert_noop!(
				Funding::rebalance(OriginTrait::signed(ALICE), BOB, AMOUNT.into()),
				Error::<Test>::BondViolation,
			);
		});
	}
}

pub mod sub_accounts {
	use super::{utils::*, *};
	use crate::MinimumFunding;
	use sp_runtime::traits::Zero;

	#[test]
	fn cannot_spawn_account_if_parent_account_is_bidding() {
		new_test_ext().execute_with(|| {
			MockRedemptionChecker::set_can_redeem(ALICE, false);
			assert_noop!(
				Funding::spawn_sub_account(&ALICE, 0, MinimumFunding::<Test>::get()),
				Error::<Test>::CannotSpawnDuringAuctionPhase,
			);
		});
	}

	#[test]
	fn can_spawn_sub_account_and_fund_it_via_rebalance() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const INITIAL_BALANCE: u128 = 10;
			assert_ok!(setup_test(vec![AccountSetup::new(ALICE).with_balance(AMOUNT, None)]));
			let sub_account_id = Funding::spawn_sub_account(&ALICE, 0, INITIAL_BALANCE).unwrap();

			assert_eq!(Flip::total_balance_of(&ALICE), AMOUNT - INITIAL_BALANCE);
			assert_eq!(Flip::total_balance_of(&sub_account_id), INITIAL_BALANCE);
		});
	}

	#[test]
	fn cannot_spawn_sub_account_twice() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const SUB_ACCT_INDEX: u8 = 0;
			assert_ok!(setup_test(vec![AccountSetup::new(ALICE).with_balance(AMOUNT, None)]));
			Funding::spawn_sub_account(&ALICE, SUB_ACCT_INDEX, MinimumFunding::<Test>::get())
				.unwrap();
			assert_noop!(
				Funding::spawn_sub_account(&ALICE, SUB_ACCT_INDEX, MinimumFunding::<Test>::get()),
				Error::<Test>::AccountAlreadyExists,
			);
		});
	}

	#[test]
	fn restrictions_are_getting_inherited_to_sub_accounts() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const SUB_ACCT_INDEX: u8 = 0;

			const RESTRICTED_ADDRESS_A: EthereumAddress = H160([0x01; 20]);
			const RESTRICTED_ADDRESS_B: EthereumAddress = H160([0x02; 20]);

			BoundRedeemAddress::<Test>::insert(ALICE, RESTRICTED_ADDRESS_A);
			BoundExecutorAddress::<Test>::insert(ALICE, RESTRICTED_ADDRESS_B);

			assert_ok!(setup_test(vec![AccountSetup::new(ALICE).with_balance(AMOUNT, None)]));

			let sub_account_id =
				Funding::spawn_sub_account(&ALICE, SUB_ACCT_INDEX, MinimumFunding::<Test>::get())
					.unwrap();

			assert_eq!(
				BoundRedeemAddress::<Test>::get(&sub_account_id),
				Some(RESTRICTED_ADDRESS_A)
			);
			assert_eq!(
				BoundExecutorAddress::<Test>::get(&sub_account_id),
				Some(RESTRICTED_ADDRESS_B)
			);
		});
	}

	#[test]
	fn cannot_remove_parent_account_before_sub_accounts() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const SUB_ACCT_INDEX: u8 = 0;
			assert_ok!(setup_test(vec![AccountSetup::new(ALICE).with_balance(AMOUNT, None)]));

			let sub_account_id =
				Funding::spawn_sub_account(&ALICE, SUB_ACCT_INDEX, MinimumFunding::<Test>::get())
					.unwrap();

			// Try to redeem all funds from parent account, which should fail
			// because the parent account has remaining consumers (sub-accounts)
			assert_noop!(
				Funding::redeem(
					RuntimeOrigin::signed(ALICE),
					RedemptionAmount::Max,
					H160::from([1; 20]),
					None
				),
				Error::<Test>::AccountHasRemainingConsumers
			);

			// Verify that parent account still exists and has the expected balance
			assert!(!Flip::balance(&ALICE).is_zero());
			assert!(frame_system::Pallet::<Test>::account_exists(&ALICE));
			assert!(frame_system::Pallet::<Test>::account_exists(&sub_account_id));

			// Move funds from the sub-account back to the parent account, removing the sub-account
			// in the process.
			assert_ok!(Funding::rebalance(
				OriginTrait::signed(sub_account_id.clone()),
				ALICE,
				RedemptionAmount::Max
			));
			assert!(!frame_system::Pallet::<Test>::account_exists(&sub_account_id));
			assert_eq!(Flip::balance(&ALICE), AMOUNT);

			// Now redeem all funds from the parent account, which should succeed.
			assert_ok!(Funding::redeem(
				RuntimeOrigin::signed(ALICE),
				RedemptionAmount::Max,
				H160::from([1; 20]),
				None
			));
		});
	}

	#[test]
	fn cannot_spawn_sub_account_from_sub_account() {
		new_test_ext().execute_with(|| {
			const AMOUNT: u128 = 100;
			const SUB_ACCT_INDEX: u8 = 0;
			assert_ok!(setup_test(vec![AccountSetup::new(ALICE).with_balance(AMOUNT, None)]));

			// First, spawn a sub-account from the parent account
			let sub_account_id =
				Funding::spawn_sub_account(&ALICE, SUB_ACCT_INDEX, MinimumFunding::<Test>::get())
					.unwrap();

			// Now try to spawn a sub-account from the sub-account, which should fail
			assert_noop!(
				Funding::spawn_sub_account(
					&sub_account_id,
					SUB_ACCT_INDEX,
					MinimumFunding::<Test>::get()
				),
				Error::<Test>::CannotSpawnFromSubAccount
			);

			// Verify that the original sub-account still exists
			assert!(frame_system::Pallet::<Test>::account_exists(&sub_account_id));
		});
	}
}

#[test]
fn funding_from_free_balance_earmarks_a_transfer_to_the_gateway() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 1_000;

		// Funds arriving via the Gateway are already backed, so nothing is earmarked.
		Funding::fund_account(
			ALICE,
			AMOUNT,
			FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_DUMMY_ADDR },
		);
		assert_eq!(MockMoveFlipToGateway::peek_flip_to_be_sent_to_gateway(), 0);

		// Funds moved from a free balance are backed by Flip in the Vault, so the same amount
		// must be earmarked for transfer to the Gateway.
		Funding::fund_account(ALICE, AMOUNT, FundingSource::FreeBalance);
		assert_eq!(MockMoveFlipToGateway::peek_flip_to_be_sent_to_gateway(), AMOUNT);

		Funding::fund_account(BOB, AMOUNT * 2, FundingSource::FreeBalance);
		assert_eq!(MockMoveFlipToGateway::peek_flip_to_be_sent_to_gateway(), AMOUNT * 3);
	});
}

/// Only a deposit into the Gateway arrives already backed. Every other source credits Flip that
/// is sitting in the Vault, so it must be earmarked for transfer to keep the Gateway whole.
#[test]
fn every_source_but_a_gateway_deposit_is_earmarked() {
	new_test_ext().execute_with(|| {
		const AMOUNT: u128 = 1_000;

		for (i, source) in [
			FundingSource::InitialFunding { channel_id: Some(1), asset: Asset::Eth },
			FundingSource::InitialFunding { channel_id: Some(2), asset: Asset::Flip },
			FundingSource::Swap { swap_request_id: SwapRequestId(1) },
			FundingSource::FreeBalance,
		]
		.into_iter()
		.enumerate()
		{
			Funding::fund_account(ALICE, AMOUNT, source.clone());
			assert_eq!(
				MockMoveFlipToGateway::peek_flip_to_be_sent_to_gateway(),
				AMOUNT * (i as u128 + 1),
				"expected {source:?} to be earmarked"
			);
		}
	});
}
