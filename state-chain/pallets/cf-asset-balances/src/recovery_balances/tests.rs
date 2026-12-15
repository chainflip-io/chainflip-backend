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
use crate::mock::*;
use cf_test_utilities::assert_has_event;
use cf_traits::{BalanceApi, DeregistrationHooks};
use frame_support::traits::OnKilledAccount;

const ALICE: AccountId = AccountId::new([1; 32]);
const BOB: AccountId = AccountId::new([2; 32]);

fn swept_assets() -> BTreeSet<Asset> {
	BTreeSet::from([Asset::Eth, Asset::Usdc])
}

#[test]
fn sweeps_only_the_given_assets() {
	new_test_ext().execute_with(|| {
		AssetBalances::credit_account(&ALICE, Asset::Eth, 100);
		AssetBalances::credit_account(&ALICE, Asset::Flip, 50);
		AssetBalances::credit_account(&BOB, Asset::Usdc, 30);

		AssetBalances::sweep_free_balances_into_recovery_balances(&swept_assets());

		assert_eq!(FreeBalances::<Test>::get(ALICE, Asset::Eth), 0);
		assert_eq!(FreeBalances::<Test>::get(ALICE, Asset::Flip), 50);
		assert_eq!(FreeBalances::<Test>::get(BOB, Asset::Usdc), 0);
		assert_eq!(RecoveryBalances::<Test>::get(ALICE, Asset::Eth), 100);
		assert_eq!(RecoveryBalances::<Test>::get(ALICE, Asset::Flip), 0);
		assert_eq!(RecoveryBalances::<Test>::get(BOB, Asset::Usdc), 30);

		assert_has_event::<Test>(RuntimeEvent::AssetBalances(Event::AccountDebited {
			account_id: ALICE,
			asset: Asset::Eth,
			amount_debited: 100,
			new_balance: 0,
		}));
		assert_has_event::<Test>(RuntimeEvent::AssetBalances(Event::RecoveryBalanceRecorded {
			account_id: ALICE,
			asset: Asset::Eth,
			amount: 100,
		}));
	});
}

#[test]
fn sweeps_accumulate() {
	new_test_ext().execute_with(|| {
		AssetBalances::credit_account(&ALICE, Asset::Eth, 100);
		AssetBalances::sweep_free_balances_into_recovery_balances(&swept_assets());
		AssetBalances::credit_account(&ALICE, Asset::Eth, 20);
		AssetBalances::sweep_free_balances_into_recovery_balances(&swept_assets());

		assert_eq!(RecoveryBalances::<Test>::get(ALICE, Asset::Eth), 120);
	});
}

#[test]
fn recovery_balance_blocks_deregistration_and_outlives_the_account() {
	new_test_ext().execute_with(|| {
		AssetBalances::credit_account(&ALICE, Asset::Eth, 100);
		AssetBalances::sweep_free_balances_into_recovery_balances(&swept_assets());

		assert!(matches!(
			FreeBalancesDeregistrationCheck::<Test>::check(&ALICE),
			Err(Error::<Test>::RecoveryBalanceRemaining)
		));

		DeleteAccount::<Test>::on_killed_account(&ALICE);
		assert_eq!(RecoveryBalances::<Test>::get(ALICE, Asset::Eth), 100);
	});
}
