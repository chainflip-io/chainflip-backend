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

#[cfg(test)]
mod tests;

use super::*;
use sp_std::collections::btree_set::BTreeSet;

impl<T: Config> Pallet<T>
where
	Vec<(AccountId, Asset, AssetAmount)>:
		From<Vec<(<T as frame_system::Config>::AccountId, Asset, AssetAmount)>>,
{
	/// Moves every account's free balance in `assets` into its [RecoveryBalances], through the
	/// normal debit path.
	pub fn sweep_free_balances_into_recovery_balances(assets: &BTreeSet<Asset>) {
		let accounts: BTreeSet<T::AccountId> = FreeBalances::<T>::iter_keys()
			.filter(|(_, asset)| assets.contains(asset))
			.map(|(account_id, _)| account_id)
			.collect();

		for account_id in accounts {
			for asset in assets {
				let amount = FreeBalances::<T>::get(&account_id, asset);
				if amount == 0 {
					continue;
				}
				if let Err(e) = Self::try_debit_account(&account_id, *asset, amount) {
					log_or_panic!("Failed to debit {amount} {asset:?} from {account_id:?}: {e:?}");
					continue;
				}
				RecoveryBalances::<T>::mutate(&account_id, asset, |balance| {
					balance.saturating_accrue(amount)
				});
				Self::deposit_event(Event::RecoveryBalanceRecorded {
					account_id: account_id.clone(),
					asset: *asset,
					amount,
				});
			}
		}
	}
}
