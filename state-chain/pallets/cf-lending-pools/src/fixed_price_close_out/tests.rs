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
use crate::{general_lending::LiquidationType, mocks::*};
use cf_chains::ForeignChain;
use cf_test_utilities::assert_has_event;
use cf_traits::{
	mocks::{
		balance_api::{MockBalance, MockRefundAddressRegistry},
		price_feed_api::MockPriceFeedApi,
		swap_request_api::MockSwapRequestHandler,
	},
	SwapExecutionProgress,
};
use frame_support::{assert_noop, assert_ok};

const LENDER: AccountId = BOOSTER_1;
const BORROWER: AccountId = LP;
const OTHER_BORROWER: AccountId = OTHER_LP;

const LOAN_ASSET: Asset = Asset::Usdc;
const COLLATERAL_ASSET: Asset = Asset::Usdt;
const OTHER_COLLATERAL_ASSET: Asset = Asset::ArbUsdc;
const AMOUNT: AssetAmount = 1_000_000_000_000;

/// All three assets have 6 decimals, so a price of `n` USD-fine per unit is `$n` per token, and
/// USD values are exact.
fn set_oracle_prices() {
	for asset in [LOAN_ASSET, COLLATERAL_ASSET, OTHER_COLLATERAL_ASSET] {
		MockPriceFeedApi::set_price_usd_fine(asset, 1);
	}
}

fn fixed_prices(prices: &[(Asset, AssetAmount)]) -> BTreeMap<Asset, Price> {
	prices
		.iter()
		.map(|(asset, price)| (*asset, Price::from_usd_fine_amount(*price)))
		.collect()
}

fn one_dollar_prices() -> BTreeMap<Asset, Price> {
	fixed_prices(&[(LOAN_ASSET, 1), (COLLATERAL_ASSET, 1), (OTHER_COLLATERAL_ASSET, 1)])
}

fn supply(lender: AccountId, asset: Asset, amount: AssetAmount) {
	if GeneralLendingPools::<Test>::get(asset).is_none() {
		assert_ok!(LendingPools::new_lending_pool(asset));
	}
	MockBalance::credit_account(&lender, asset, amount);
	assert_ok!(LendingPools::add_lender_funds(RuntimeOrigin::signed(lender), asset, amount));
}

fn borrow(borrower: AccountId, asset: Asset, amount: AssetAmount) -> LoanId {
	MockRefundAddressRegistry::register_refund_address(borrower, ForeignChain::Ethereum);
	LendingPools::new_loan(borrower, asset, amount, None).unwrap()
}

fn owed_principal(borrower: AccountId, loan_id: LoanId) -> AssetAmount {
	LoanAccounts::<Test>::get(borrower).unwrap().loans[&loan_id].owed_principal
}

fn supply_position(lender: AccountId, asset: Asset) -> AssetAmount {
	GeneralLendingPools::<Test>::get(asset)
		.and_then(|pool| pool.get_supply_position_for_account(&lender).ok())
		.unwrap_or_default()
}

fn closed_out_event(borrower: AccountId) -> Event<Test> {
	System::events()
		.into_iter()
		.find_map(|record| match record.event {
			RuntimeEvent::LendingPools(
				event @ Event::LoanAccountClosedOutAtFixedPrices { borrower_id, .. },
			) if borrower_id == borrower => Some(event),
			_ => None,
		})
		.expect("borrower must be closed out")
}

/// No loans are left and every pool holds all of its funds, so every position can be closed.
fn assert_all_closed_out() {
	assert_eq!(LoanAccounts::<Test>::iter().count(), 0);
	for (asset, pool) in GeneralLendingPools::<Test>::iter() {
		assert_eq!(pool.total_amount, pool.available_amount, "{asset:?}");
	}
	assert_eq!(LendingPools::close_all_lending_positions(), vec![]);
}

#[test]
fn same_asset_loan_is_debited_one_to_one() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, LOAN_ASSET, 2 * AMOUNT);
		let loan_id = borrow(BORROWER, LOAN_ASSET, AMOUNT);
		let principal = owed_principal(BORROWER, loan_id);

		LoanAccounts::<Test>::mutate(BORROWER, |account| {
			let loan = account.as_mut().unwrap().loans.get_mut(&loan_id).unwrap();
			for _ in 0..1_000 {
				loan.charge_interest(&LendingConfig::<Test>::get());
			}
		});
		let network_fees_before = PendingNetworkFees::<Test>::get(LOAN_ASSET);

		assert_ok!(LendingPools::close_out_all_loans_at_fixed_prices(&one_dollar_prices()));

		let Event::LoanAccountClosedOutAtFixedPrices { loans, collateral_debited, .. } =
			closed_out_event(BORROWER)
		else {
			unreachable!()
		};
		let [RepaidLoan { principal: repaid_principal, interest, .. }] = loans[..] else {
			panic!("one loan")
		};
		assert_eq!(repaid_principal, principal);
		assert!(interest > 0);
		assert!(PendingNetworkFees::<Test>::get(LOAN_ASSET) > network_fees_before);

		let owed = principal + interest;
		assert_eq!(collateral_debited, BTreeMap::from([(LOAN_ASSET, owed)]));
		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LendingFundsRemoved {
			lender_id: BORROWER,
			asset: LOAN_ASSET,
			unlocked_amount: owed,
			action_type: SupplyRemovedActionType::SystemLiquidation,
		}));
		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LoanRepaid {
			loan_id,
			amount: owed,
			action_type: LoanRepaidActionType::FixedPriceCloseOut,
		}));
		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LoanSettled {
			loan_id,
			outstanding_principal: 0,
			via_liquidation: true,
		}));
		assert_all_closed_out();
	});
}

#[test]
fn cross_asset_loan_debits_collateral_by_usd_value() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, COLLATERAL_ASSET, 2 * AMOUNT);
		let loan_id = borrow(BORROWER, LOAN_ASSET, AMOUNT);
		let owed = owed_principal(BORROWER, loan_id);
		let loan_pool_before = GeneralLendingPools::<Test>::get(LOAN_ASSET).unwrap();

		// Collateral at $2 covers the debt with half as many tokens.
		let prices = fixed_prices(&[(LOAN_ASSET, 1), (COLLATERAL_ASSET, 2)]);
		let debit = owed.div_ceil(2);
		assert_eq!(
			LendingPools::close_out_all_loans_at_fixed_prices(&prices),
			Ok(FixedPriceCloseOutOutcome {
				repaid_on_paper: BTreeMap::from([(LOAN_ASSET, owed)]),
				collateral_taken: BTreeMap::from([(COLLATERAL_ASSET, debit)]),
				unrecovered_usd: 0,
			})
		);

		assert_has_event::<Test>(RuntimeEvent::LendingPools(
			Event::LoanAccountClosedOutAtFixedPrices {
				borrower_id: BORROWER,
				prices,
				loans: vec![RepaidLoan {
					loan_id,
					asset: LOAN_ASSET,
					principal: owed,
					interest: 0,
				}],
				collateral_debited: BTreeMap::from([(COLLATERAL_ASSET, debit)]),
				unrecovered_usd: 0,
			},
		));
		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LendingFundsRemoved {
			lender_id: BORROWER,
			asset: COLLATERAL_ASSET,
			unlocked_amount: debit,
			action_type: SupplyRemovedActionType::SystemLiquidation,
		}));
		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LoanRepaid {
			loan_id,
			amount: owed,
			action_type: LoanRepaidActionType::FixedPriceCloseOut,
		}));
		assert_eq!(supply_position(BORROWER, COLLATERAL_ASSET), 2 * AMOUNT - debit);

		// Suppliers of the loan asset are repaid in full, on paper.
		let loan_pool = GeneralLendingPools::<Test>::get(LOAN_ASSET).unwrap();
		assert_eq!(loan_pool.total_amount, loan_pool_before.total_amount);
		assert_eq!(supply_position(LENDER, LOAN_ASSET), loan_pool.total_amount);
		// The borrower keeps the funds they borrowed.
		assert_eq!(MockBalance::get_balance(&BORROWER, LOAN_ASSET), AMOUNT);
		assert_all_closed_out();
	});
}

#[test]
fn mixed_collateral_is_debited_in_proportion_to_usd_value() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, COLLATERAL_ASSET, AMOUNT);
		supply(BORROWER, OTHER_COLLATERAL_ASSET, 3 * AMOUNT);
		let loan_id = borrow(BORROWER, LOAN_ASSET, AMOUNT);
		let owed = owed_principal(BORROWER, loan_id);

		assert_ok!(LendingPools::close_out_all_loans_at_fixed_prices(&one_dollar_prices()));

		let Event::LoanAccountClosedOutAtFixedPrices { collateral_debited, .. } =
			closed_out_event(BORROWER)
		else {
			unreachable!()
		};
		assert_eq!(
			collateral_debited,
			BTreeMap::from([
				(COLLATERAL_ASSET, owed.div_ceil(4)),
				(OTHER_COLLATERAL_ASSET, (3 * owed).div_ceil(4)),
			])
		);
		assert_all_closed_out();
	});
}

#[test]
fn underwater_borrower_is_debited_all_collateral() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, COLLATERAL_ASSET, 2 * AMOUNT);
		let loan_id = borrow(BORROWER, LOAN_ASSET, AMOUNT);
		let owed = owed_principal(BORROWER, loan_id);
		let lender_position = supply_position(LENDER, LOAN_ASSET);

		let prices = fixed_prices(&[(LOAN_ASSET, 4), (COLLATERAL_ASSET, 1)]);
		assert_eq!(
			LendingPools::close_out_all_loans_at_fixed_prices(&prices),
			Ok(FixedPriceCloseOutOutcome {
				repaid_on_paper: BTreeMap::from([(LOAN_ASSET, owed)]),
				collateral_taken: BTreeMap::from([(COLLATERAL_ASSET, 2 * AMOUNT)]),
				unrecovered_usd: 4 * owed - 2 * AMOUNT,
			})
		);

		let Event::LoanAccountClosedOutAtFixedPrices {
			collateral_debited, unrecovered_usd, ..
		} = closed_out_event(BORROWER)
		else {
			unreachable!()
		};
		assert_eq!(collateral_debited, BTreeMap::from([(COLLATERAL_ASSET, 2 * AMOUNT)]));
		assert_eq!(unrecovered_usd, 4 * owed - 2 * AMOUNT);
		assert_eq!(supply_position(BORROWER, COLLATERAL_ASSET), 0);
		// Suppliers are not written off.
		assert_eq!(supply_position(LENDER, LOAN_ASSET), lender_position);
		assert_all_closed_out();
	});
}

#[test]
fn liquidation_in_progress_is_aborted() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, COLLATERAL_ASSET, 2 * AMOUNT);
		borrow(BORROWER, LOAN_ASSET, AMOUNT);

		LoanAccounts::<Test>::mutate(BORROWER, |account| {
			let account = account.as_mut().unwrap();
			let price_cache = OraclePriceCache::<Test>::default();
			let config = LendingConfig::<Test>::get();
			let collateral = account
				.prepare_collateral_for_liquidation(&price_cache, &config, LiquidationType::Hard)
				.unwrap();
			assert_ok!(account.init_liquidation_swaps(
				&BORROWER,
				collateral,
				LiquidationType::Hard,
				&price_cache,
				&config,
			));
		});
		let (swap_request_id, swap) =
			MockSwapRequestHandler::<Test>::get_swap_requests().pop_first().unwrap();
		MockSwapRequestHandler::<Test>::set_swap_request_progress(
			swap_request_id,
			SwapExecutionProgress {
				remaining_input_amount: swap.input_amount / 2,
				accumulated_output_amount: swap.input_amount / 2,
			},
		);

		assert_ok!(LendingPools::close_out_all_loans_at_fixed_prices(&one_dollar_prices()));

		assert_has_event::<Test>(RuntimeEvent::LendingPools(Event::LiquidationCompleted {
			borrower_id: BORROWER,
			reason: LiquidationCompletionReason::FixedPriceCloseOut,
		}));
		assert!(MockSwapRequestHandler::<Test>::get_swap_requests().is_empty());
		// The swapped half repaid part of the loan; the rest is closed out at fixed prices.
		let Event::LoanAccountClosedOutAtFixedPrices { loans, .. } = closed_out_event(BORROWER)
		else {
			unreachable!()
		};
		let [RepaidLoan { principal, .. }] = loans[..] else { panic!("one loan") };
		assert!(principal < AMOUNT);
		assert_all_closed_out();
	});
}

#[test]
fn closes_out_borrowers_whose_collateral_is_lent_to_each_other() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		LendingConfig::<Test>::mutate(|config| {
			config.liquidation_coverage_factor = Percent::zero();
		});
		// Each pool lends most of its cash to the other borrower, so neither borrower's
		// collateral could be debited before the other's loan is repaid.
		supply(BORROWER, COLLATERAL_ASSET, 10 * AMOUNT);
		supply(OTHER_BORROWER, LOAN_ASSET, 10 * AMOUNT);
		let loan_id = borrow(BORROWER, LOAN_ASSET, 7 * AMOUNT);
		let other_loan_id = borrow(OTHER_BORROWER, COLLATERAL_ASSET, 7 * AMOUNT);
		let owed = owed_principal(BORROWER, loan_id);
		let other_owed = owed_principal(OTHER_BORROWER, other_loan_id);

		// Totals add up across borrowers.
		assert_eq!(
			LendingPools::close_out_all_loans_at_fixed_prices(&one_dollar_prices()),
			Ok(FixedPriceCloseOutOutcome {
				repaid_on_paper: BTreeMap::from([
					(LOAN_ASSET, owed),
					(COLLATERAL_ASSET, other_owed)
				]),
				collateral_taken: BTreeMap::from([
					(LOAN_ASSET, other_owed),
					(COLLATERAL_ASSET, owed)
				]),
				unrecovered_usd: 0,
			})
		);

		closed_out_event(BORROWER);
		closed_out_event(OTHER_BORROWER);
		assert_all_closed_out();
	});
}

#[test]
fn missing_price_closes_out_nothing() {
	new_test_ext().execute_with(|| {
		set_oracle_prices();
		supply(LENDER, LOAN_ASSET, 2 * AMOUNT);
		supply(BORROWER, COLLATERAL_ASSET, 2 * AMOUNT);
		borrow(BORROWER, LOAN_ASSET, AMOUNT);

		for prices in [
			fixed_prices(&[(LOAN_ASSET, 1)]),
			fixed_prices(&[(LOAN_ASSET, 1), (COLLATERAL_ASSET, 0)]),
		] {
			assert_noop!(
				LendingPools::close_out_all_loans_at_fixed_prices(&prices),
				Error::<Test>::CloseOutPriceMissing
			);
		}
	});
}

mod compute_collateral_debit {
	use super::*;
	use proptest::prelude::*;

	const ASSETS: [Asset; 3] = [Asset::Btc, Asset::Eth, Asset::Usdc];

	/// Every asset has a whole-number USD price per unit, so USD values are exact.
	fn usd_value(
		prices: &BTreeMap<Asset, AssetAmount>,
	) -> impl Fn(Asset, AssetAmount) -> u128 + '_ {
		|asset, amount| amount.saturating_mul(prices[&asset])
	}

	fn total_usd(
		amounts: &BTreeMap<Asset, AssetAmount>,
		prices: &BTreeMap<Asset, AssetAmount>,
	) -> AssetAmount {
		amounts.iter().map(|(asset, amount)| usd_value(prices)(*asset, *amount)).sum()
	}

	fn amounts() -> impl Strategy<Value = BTreeMap<Asset, AssetAmount>> {
		prop::collection::btree_map(prop::sample::select(&ASSETS[..]), 1..10u128.pow(20), 1..=3)
	}

	fn prices() -> impl Strategy<Value = BTreeMap<Asset, AssetAmount>> {
		prop::collection::vec(1..10_000u128, 3)
			.prop_map(|prices| ASSETS.into_iter().zip(prices).collect())
	}

	proptest! {
		#[test]
		fn debit_covers_debt_up_to_rounding(
			owed in amounts(),
			collateral in amounts(),
			prices in prices(),
		) {
			let CollateralDebit { debited, unrecovered_usd } =
				compute_collateral_debit(&owed, &collateral, usd_value(&prices));

			prop_assert_eq!(debited.keys().collect::<Vec<_>>(), collateral.keys().collect::<Vec<_>>());
			for (asset, amount) in &debited {
				prop_assert!(*amount <= collateral[asset]);
			}

			let owed_usd = total_usd(&owed, &prices);
			let debited_usd = total_usd(&debited, &prices);
			if unrecovered_usd > 0 {
				prop_assert_eq!(debited_usd + unrecovered_usd, owed_usd);
				prop_assert_eq!(&debited, &collateral);
			} else {
				// Each asset's debit is rounded up by less than one unit.
				let max_rounding: AssetAmount = debited.keys().map(|asset| prices[asset]).sum();
				prop_assert!(debited_usd >= owed_usd);
				prop_assert!(debited_usd < owed_usd + max_rounding);
			}
		}

		#[test]
		fn same_asset_debit_is_exact(
			owed in 1..10u128.pow(20),
			collateral in 1..10u128.pow(20),
			prices in prices(),
		) {
			let asset = Asset::Btc;
			let CollateralDebit { debited, unrecovered_usd } = compute_collateral_debit(
				&BTreeMap::from([(asset, owed)]),
				&BTreeMap::from([(asset, collateral)]),
				usd_value(&prices),
			);

			let debit = owed.min(collateral);
			prop_assert_eq!(debited, BTreeMap::from([(asset, debit)]));
			prop_assert_eq!(unrecovered_usd, (owed - debit) * prices[&asset]);
		}
	}

	#[test]
	fn same_asset_debit_caps_at_collateral() {
		// $2 per unit, so the shortfall's USD value is visible.
		let debit = |owed, collateral| {
			same_asset_debit(Asset::Btc, owed, collateral, |_, amount| 2 * amount)
		};
		let expected = |debited, unrecovered_usd| CollateralDebit {
			debited: BTreeMap::from([(Asset::Btc, debited)]),
			unrecovered_usd,
		};
		assert_eq!(debit(100, 100), expected(100, 0));
		assert_eq!(debit(100, 40), expected(40, 120));
		assert_eq!(debit(40, 100), expected(40, 0));
	}

	#[test]
	fn proportional_debit_takes_same_fraction_of_each_asset() {
		// $1 per unit: $200 of collateral, half of it owed.
		let collateral = BTreeMap::from([(Asset::Btc, 50), (Asset::Eth, 150)]);
		assert_eq!(
			proportional_debit(100, &collateral, |_, amount| amount),
			CollateralDebit {
				debited: BTreeMap::from([(Asset::Btc, 25), (Asset::Eth, 75)]),
				unrecovered_usd: 0,
			}
		);
	}

	#[test]
	fn proportional_debit_takes_everything_when_underwater() {
		let collateral = BTreeMap::from([(Asset::Btc, 50), (Asset::Eth, 150)]);
		assert_eq!(
			proportional_debit(300, &collateral, |_, amount| amount),
			CollateralDebit { debited: collateral, unrecovered_usd: 100 }
		);
	}

	#[test]
	fn worthless_collateral_is_debited_in_full() {
		let collateral = BTreeMap::from([(Asset::Eth, 100)]);
		assert_eq!(
			compute_collateral_debit(
				&BTreeMap::from([(Asset::Btc, 10)]),
				&collateral,
				|asset, amount| {
					if asset == Asset::Eth {
						0
					} else {
						amount
					}
				}
			),
			CollateralDebit { debited: collateral, unrecovered_usd: 10 }
		);
	}
}
