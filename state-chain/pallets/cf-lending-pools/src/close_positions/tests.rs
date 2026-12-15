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
use crate::mocks::*;
use cf_chains::ForeignChain;
use cf_test_utilities::assert_has_event;
use cf_traits::mocks::{
	balance_api::{MockBalance, MockRefundAddressRegistry},
	price_feed_api::MockPriceFeedApi,
};
use frame_support::{assert_noop, assert_ok};

const LENDER_1: AccountId = BOOSTER_1;
const LENDER_2: AccountId = BOOSTER_2;
const BORROWER: AccountId = LP;

const LOAN_ASSET: Asset = Asset::Btc;
const COLLATERAL_ASSET: Asset = Asset::Eth;
const AMOUNT: AssetAmount = 1_000_000_000;

fn set_prices() {
	MockPriceFeedApi::set_price_usd_fine(LOAN_ASSET, 1);
	MockPriceFeedApi::set_price_usd_fine(COLLATERAL_ASSET, 1);
}

fn supply(lender: AccountId, asset: Asset, amount: AssetAmount) {
	if GeneralLendingPools::<Test>::get(asset).is_none() {
		assert_ok!(LendingPools::new_lending_pool(asset));
	}
	MockBalance::credit_account(&lender, asset, amount);
	assert_ok!(LendingPools::add_lender_funds(RuntimeOrigin::signed(lender), asset, amount));
}

/// `LENDER_1` supplies `LOAN_ASSET`, `LENDER_2` supplies `COLLATERAL_ASSET`, and `BORROWER`
/// borrows `LOAN_ASSET` against `COLLATERAL_ASSET`.
fn setup_live_loan() {
	set_prices();
	supply(LENDER_1, LOAN_ASSET, 2 * AMOUNT);
	supply(LENDER_2, COLLATERAL_ASSET, AMOUNT);
	supply(BORROWER, COLLATERAL_ASSET, 2 * AMOUNT);
	MockRefundAddressRegistry::register_refund_address(BORROWER, ForeignChain::Bitcoin);
	assert_ok!(LendingPools::new_loan(BORROWER, LOAN_ASSET, AMOUNT, None));
}

#[test]
fn closes_every_position_in_pool_without_loans() {
	new_test_ext().execute_with(|| {
		set_prices();
		supply(LENDER_1, COLLATERAL_ASSET, AMOUNT);
		supply(LENDER_2, COLLATERAL_ASSET, 3 * AMOUNT);

		assert_eq!(LendingPools::close_lending_pool_positions(COLLATERAL_ASSET), Ok(()));

		assert_eq!(MockBalance::get_balance(&LENDER_1, COLLATERAL_ASSET), AMOUNT);
		assert_eq!(MockBalance::get_balance(&LENDER_2, COLLATERAL_ASSET), 3 * AMOUNT);
		assert_eq!(GeneralLendingPools::<Test>::get(COLLATERAL_ASSET), Some(LendingPool::new()));

		for (lender_id, unlocked_amount) in [(LENDER_1, AMOUNT), (LENDER_2, 3 * AMOUNT)] {
			assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LendingFundsRemoved {
				lender_id,
				asset: COLLATERAL_ASSET,
				unlocked_amount,
				action_type: SupplyRemovedActionType::SystemWithdrawal,
			}));
		}
	});
}

#[test]
fn closing_is_not_subject_to_safe_mode() {
	new_test_ext().execute_with(|| {
		set_prices();
		supply(LENDER_1, COLLATERAL_ASSET, AMOUNT);
		<MockRuntimeSafeMode as cf_traits::SetSafeMode<MockRuntimeSafeMode>>::set_code_red();

		assert_eq!(LendingPools::close_lending_pool_positions(COLLATERAL_ASSET), Ok(()));
		assert_eq!(MockBalance::get_balance(&LENDER_1, COLLATERAL_ASSET), AMOUNT);
	});
}

#[test]
fn refuses_pool_with_outstanding_loans() {
	new_test_ext().execute_with(|| {
		setup_live_loan();

		assert_noop!(
			LendingPools::close_lending_pool_positions(LOAN_ASSET),
			Error::<Test>::PoolHasOutstandingLoans
		);
	});
}

#[test]
fn refuses_missing_pool() {
	new_test_ext().execute_with(|| {
		assert_noop!(
			LendingPools::close_lending_pool_positions(LOAN_ASSET),
			Error::<Test>::PoolDoesNotExist
		);
	});
}

#[test]
fn refuses_pool_backing_a_loan() {
	new_test_ext().execute_with(|| {
		setup_live_loan();

		assert_noop!(
			LendingPools::close_lending_pool_positions(COLLATERAL_ASSET),
			Error::<Test>::PoolBacksLoans
		);
	});
}

#[test]
fn close_all_rolls_back_failed_pools_and_reports_them() {
	new_test_ext().execute_with(|| {
		setup_live_loan();
		MockPriceFeedApi::set_price_usd_fine(Asset::Usdc, 1);
		supply(LENDER_1, Asset::Usdc, AMOUNT);
		let loan_pool_before = GeneralLendingPools::<Test>::get(LOAN_ASSET);
		let collateral_pool_before = GeneralLendingPools::<Test>::get(COLLATERAL_ASSET);

		assert_eq!(
			LendingPools::close_all_lending_positions(),
			vec![
				(COLLATERAL_ASSET, Error::<Test>::PoolBacksLoans.into()),
				(LOAN_ASSET, Error::<Test>::PoolHasOutstandingLoans.into()),
			]
		);

		assert_eq!(GeneralLendingPools::<Test>::get(LOAN_ASSET), loan_pool_before);
		assert_eq!(GeneralLendingPools::<Test>::get(COLLATERAL_ASSET), collateral_pool_before);
		assert_eq!(MockBalance::get_balance(&LENDER_1, Asset::Usdc), AMOUNT);
		assert_eq!(GeneralLendingPools::<Test>::get(Asset::Usdc), Some(LendingPool::new()));
	});
}

mod boost {
	use super::*;
	use crate::boost::BOOST_FEE;
	use cf_primitives::PrewitnessedDepositId;
	use cf_test_utilities::assert_has_matching_event;

	const BOOST_ASSET: Asset = Asset::Eth;
	const BOOSTER_AMOUNT: AssetAmount = 500_000_000;
	const DEPOSIT_AMOUNT: AssetAmount = 250_000_000;
	const DEPOSIT_ID: PrewitnessedDepositId = PrewitnessedDepositId(1);

	fn setup_boost_pool_with_boosters() {
		BoostConfig::<Test>::mutate(|config| {
			config.network_fee_deduction_from_boost_percent = Percent::zero();
		});
		assert_ok!(LendingPools::new_boost_pool(BoostPoolId {
			asset: BOOST_ASSET,
			tier: BOOST_FEE
		}));
		for booster in [BOOSTER_1, BOOSTER_2] {
			MockBalance::credit_account(&booster, BOOST_ASSET, BOOSTER_AMOUNT);
			assert_ok!(LendingPools::add_boost_funds(
				RuntimeOrigin::signed(booster),
				BOOST_ASSET,
				BOOSTER_AMOUNT,
				BOOST_FEE
			));
		}
	}

	fn boost_core_pool() -> CoreLendingPool<AccountId> {
		let core_pool_id = BoostPools::<Test>::get(BOOST_ASSET, BOOST_FEE).unwrap().core_pool_id;
		CorePools::<Test>::get(BOOST_ASSET, core_pool_id).unwrap()
	}

	#[test]
	fn closes_boost_positions_including_pending_boosts() {
		new_test_ext().execute_with(|| {
			setup_boost_pool_with_boosters();
			assert_ok!(LendingPools::try_boosting(
				DEPOSIT_ID,
				BOOST_ASSET,
				DEPOSIT_AMOUNT,
				BOOST_FEE
			));

			assert_ok!(LendingPools::close_boost_pool_positions(BOOST_ASSET, BOOST_FEE));

			let core_pool = boost_core_pool();
			assert!(core_pool.amounts.is_empty());
			assert_eq!(core_pool.get_available_amount(), 0);

			const BOOST_FEE_AMOUNT: AssetAmount = DEPOSIT_AMOUNT * BOOST_FEE as u128 / 10_000;
			const LOCKED_PER_BOOSTER: AssetAmount = (DEPOSIT_AMOUNT - BOOST_FEE_AMOUNT) / 2;
			for booster in [BOOSTER_1, BOOSTER_2] {
				assert_eq!(
					MockBalance::get_balance(&booster, BOOST_ASSET),
					BOOSTER_AMOUNT - LOCKED_PER_BOOSTER
				);
				assert_has_matching_event!(
					Test,
					RuntimeEvent::LendingPools(Event::StoppedBoosting {
						booster_id,
						pending_boosts,
						..
					}) if *booster_id == booster && *pending_boosts == BTreeSet::from([DEPOSIT_ID])
				);
			}

			LendingPools::finalise_boost(DEPOSIT_ID, BOOST_ASSET);

			for booster in [BOOSTER_1, BOOSTER_2] {
				assert_eq!(
					MockBalance::get_balance(&booster, BOOST_ASSET),
					BOOSTER_AMOUNT + BOOST_FEE_AMOUNT / 2
				);
			}
		});
	}

	#[test]
	fn close_all_closes_every_boost_pool() {
		new_test_ext().execute_with(|| {
			setup_boost_pool_with_boosters();

			assert_eq!(LendingPools::close_all_boost_positions(), vec![]);

			assert!(boost_core_pool().amounts.is_empty());
			for booster in [BOOSTER_1, BOOSTER_2] {
				assert_eq!(MockBalance::get_balance(&booster, BOOST_ASSET), BOOSTER_AMOUNT);
			}
		});
	}

	#[test]
	fn closing_boost_positions_is_not_subject_to_safe_mode() {
		new_test_ext().execute_with(|| {
			setup_boost_pool_with_boosters();
			<MockRuntimeSafeMode as cf_traits::SetSafeMode<MockRuntimeSafeMode>>::set_code_red();

			assert_ok!(LendingPools::close_boost_pool_positions(BOOST_ASSET, BOOST_FEE));

			assert!(boost_core_pool().amounts.is_empty());
			for booster in [BOOSTER_1, BOOSTER_2] {
				assert_eq!(MockBalance::get_balance(&booster, BOOST_ASSET), BOOSTER_AMOUNT);
			}
		});
	}

	/// Boost loans borrow from the lending pool too, so a pending boost blocks closing it.
	#[test]
	fn pending_boost_loan_blocks_closing_lending_pool() {
		new_test_ext().execute_with(|| {
			set_prices();
			supply(LENDER_1, BOOST_ASSET, AMOUNT);
			assert_ok!(LendingPools::try_boosting(
				DEPOSIT_ID,
				BOOST_ASSET,
				DEPOSIT_AMOUNT,
				BOOST_FEE
			));

			assert_noop!(
				LendingPools::close_lending_pool_positions(BOOST_ASSET),
				Error::<Test>::PoolHasOutstandingLoans
			);

			LendingPools::finalise_boost(DEPOSIT_ID, BOOST_ASSET);

			assert_eq!(LendingPools::close_lending_pool_positions(BOOST_ASSET), Ok(()));
			assert_eq!(GeneralLendingPools::<Test>::get(BOOST_ASSET), Some(LendingPool::new()));
		});
	}
}
