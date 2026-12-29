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
use crate::MinimumFunding;
use frame_support::storage::with_storage_layer;
use proptest::{collection::vec, prelude::*, sample::select};

fn fund(account_id: AccountId32, amount: FlipBalance) {
	Funding::fund_account(
		account_id,
		amount,
		FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_DUMMY_ADDR },
	);
}

fn redemption_amount(max: FlipBalance) -> impl Strategy<Value = RedemptionAmount<FlipBalance>> {
	prop_oneof![
		1 => Just(RedemptionAmount::Max),
		3 => (0..=max).prop_map(RedemptionAmount::Exact),
	]
}

proptest! {
	#![proptest_config(ProptestConfig::with_cases(2000))]
	#[test]
	fn redemption_respects_all_limits(
		balance in 1..=300u128,
		// Zero is common in practice and is what allows an account to be emptied.
		bond in prop_oneof![Just(0), 0..=300u128],
		required_stake in prop_oneof![Just(0), 0..=300u128],
		(minimum_funding, tax) in (1..=50u128).prop_flat_map(|min| (Just(min), 0..min)),
		exact in 0..=350u128,
		excess in 1..=350u128,
	) {
		new_test_ext().execute_with(|| {
			fund(ALICE, balance);
			MinimumFunding::<Test>::put(minimum_funding);
			RedemptionTax::<Test>::put(tax);
			Bonder::<Test>::update_bond(&ALICE, bond);
			// The bond is capped at the account balance.
			let bond = Flip::bond(&ALICE);
			MockRedemptionChecker::set_required_stake(ALICE, required_stake);

			let is_allowed = |debit: FlipBalance| {
				balance.checked_sub(debit).is_some_and(|remaining| {
					remaining >= bond &&
						remaining >= required_stake &&
						(remaining == 0 || remaining >= minimum_funding)
				})
			};

			type Constructor =
				fn(&AccountId32, RedemptionAmount<FlipBalance>) -> Result<Redemption<Test>, Error<Test>>;
			for (new_redemption, tax) in [
				(Redemption::<Test>::for_redeem as Constructor, tax),
				(Redemption::<Test>::for_rebalance as Constructor, 0),
			] {
				let result = new_redemption(&ALICE, RedemptionAmount::Exact(exact));
				assert_eq!(result.is_ok(), is_allowed(exact + tax));
				if let Ok(redemption) = result {
					assert_eq!(redemption.redeem_amount, exact);
					assert_eq!(redemption.redemption_fee, tax);
					assert_eq!(redemption.empties_account, exact + tax == balance);
				}

				if let Ok(max) = new_redemption(&ALICE, RedemptionAmount::Max) {
					let debit = max.total_debit_amount();
					assert!(is_allowed(debit));
					assert_eq!(max.empties_account, debit == balance);
					assert_eq!(max.redemption_fee, if max.empties_account { 0 } else { tax });
					assert!(
						new_redemption(&ALICE, RedemptionAmount::Exact(max.redeem_amount + excess))
							.is_err(),
						"Max should be the largest amount that can be redeemed",
					);
				}
			}
		});
	}
}

#[derive(Clone, Debug)]
enum Operation {
	Fund(AccountId32, FlipBalance),
	Redeem(AccountId32, RedemptionAmount<FlipBalance>),
	Settle(AccountId32),
	Expire(AccountId32),
	Rebalance(AccountId32, AccountId32, RedemptionAmount<FlipBalance>),
	SetBond(AccountId32, FlipBalance),
}

const ACCOUNTS: [AccountId32; 3] = [ALICE, BOB, CHARLIE];

fn operation() -> impl Strategy<Value = Operation> {
	let account = || select(ACCOUNTS.to_vec());
	prop_oneof![
		(account(), MIN_FUNDING..=200).prop_map(|(a, amount)| Operation::Fund(a, amount)),
		(account(), redemption_amount(200)).prop_map(|(a, amount)| Operation::Redeem(a, amount)),
		account().prop_map(Operation::Settle),
		account().prop_map(Operation::Expire),
		(account(), account(), redemption_amount(200))
			.prop_map(|(from, to, amount)| Operation::Rebalance(from, to, amount)),
		(account(), prop_oneof![Just(0), 0..=200u128])
			.prop_map(|(a, bond)| Operation::SetBond(a, bond)),
	]
}

fn pending_amount(account_id: &AccountId32) -> Option<FlipBalance> {
	PendingRedemptions::<Test>::get(account_id).map(|pending| pending.total)
}

/// Applies the operation and returns the resulting change in the FLIP held on chain, including the
/// funds of pending redemptions.
fn apply(operation: Operation) -> i128 {
	match operation {
		Operation::Fund(account_id, amount) => {
			fund(account_id, amount);
			amount as i128
		},
		Operation::Redeem(account_id, amount) => {
			let balance = Flip::total_balance_of(&account_id);
			let had_pending = pending_amount(&account_id).is_some();
			let result = with_storage_layer(|| {
				Funding::redeem(
					RuntimeOrigin::signed(account_id.clone()),
					amount,
					ETH_DUMMY_ADDR,
					None,
				)
			});
			if result.is_err() {
				return 0;
			}
			assert!(!had_pending, "Only one redemption can be pending at a time");

			let remaining = Flip::total_balance_of(&account_id);
			let fee = balance - remaining - pending_amount(&account_id).unwrap_or_default();
			let is_fee_waived = amount == RedemptionAmount::Max && remaining == 0;
			assert_eq!(fee, if is_fee_waived { 0 } else { REDEMPTION_TAX });
			-(fee as i128)
		},
		Operation::Settle(account_id) => {
			let pending = pending_amount(&account_id);
			let result =
				Funding::redeemed(account_id, pending.unwrap_or_default(), Default::default());
			assert_eq!(result.is_ok(), pending.is_some());
			-(pending.unwrap_or_default() as i128)
		},
		Operation::Expire(account_id) => {
			let balance = Flip::total_balance_of(&account_id);
			let pending = pending_amount(&account_id);
			let result = Funding::redemption_expired(account_id.clone(), Default::default());
			assert_eq!(result.is_ok(), pending.is_some());
			assert_eq!(
				Flip::total_balance_of(&account_id),
				balance + pending.unwrap_or_default(),
				"The redeemed funds should return to the account",
			);
			0
		},
		Operation::Rebalance(from, to, amount) => {
			let _ =
				with_storage_layer(|| Funding::rebalance(OriginTrait::signed(from), to, amount));
			0
		},
		Operation::SetBond(account_id, bond) => {
			if frame_system::Pallet::<Test>::account_exists(&account_id) {
				Bonder::<Test>::update_bond(&account_id, bond);
			}
			0
		},
	}
}

proptest! {
	#[test]
	fn funds_and_accounts_are_consistent_after_any_operations(
		operations in vec(operation(), 1..60),
	) {
		new_test_ext().execute_with(|| {
			let mut expected_total = Flip::onchain_funds() as i128;

			for operation in operations {
				expected_total += apply(operation.clone());

				let mut total = 0;
				for account_id in ACCOUNTS {
					let balance = Flip::total_balance_of(&account_id);
					let pending = pending_amount(&account_id);
					total += balance + pending.unwrap_or_default();

					assert!(balance >= Flip::bond(&account_id), "Bond violated by {operation:?}");
					assert_eq!(
						pallet_cf_flip::PendingRedemptionsReserve::<Test>::get(&account_id),
						pending,
						"Pending redemption is not backed after {operation:?}",
					);
					assert_eq!(
						frame_system::Pallet::<Test>::account_exists(&account_id),
						balance > 0 || pending.is_some(),
						"Unexpected account lifecycle after {operation:?}",
					);
				}
				assert_eq!(total as i128, expected_total, "FLIP not conserved by {operation:?}");
			}
		});
	}
}
