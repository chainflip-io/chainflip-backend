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

//! Protocol-initiated closing of lending and boost positions. Not subject to safe mode, and not
//! exposed through any extrinsic.

#[cfg(test)]
mod tests;

use super::*;
use frame_support::storage::with_storage_layer;

impl<T: Config> Pallet<T> {
	/// Closes every supply position in `asset`'s lending pool, crediting each owner's free
	/// balance. Fails if any of the pool's funds are lent out, since the credited amounts would
	/// then include cash the pool doesn't hold, or if any position is collateral for a loan:
	/// those loans must be closed first.
	pub fn close_lending_pool_positions(asset: Asset) -> DispatchResult {
		let mut closed = Vec::new();

		GeneralLendingPools::<T>::try_mutate(asset, |maybe_pool| {
			let pool = maybe_pool.as_mut().ok_or(Error::<T>::PoolDoesNotExist)?;
			ensure!(
				pool.total_amount == pool.available_amount,
				Error::<T>::PoolHasOutstandingLoans
			);

			ensure!(
				!pool.lender_shares.keys().any(LoanAccounts::<T>::contains_key),
				Error::<T>::PoolBacksLoans
			);

			let lenders: Vec<_> = pool.lender_shares.keys().cloned().collect();
			for lender_id in lenders {
				let WithdrawnAndRemainingAmounts { withdrawn_amount, .. } =
					pool.remove_funds(&lender_id, None).map_err(Error::<T>::from)?;
				closed.push((lender_id, withdrawn_amount));
			}

			Ok::<_, DispatchError>(())
		})?;

		for (lender_id, unlocked_amount) in closed {
			T::Balance::credit_account(&lender_id, asset, unlocked_amount);
			Self::deposit_event(Event::<T>::LendingFundsRemoved {
				lender_id,
				asset,
				unlocked_amount,
				action_type: SupplyRemovedActionType::SystemWithdrawal,
			});
		}

		Ok(())
	}

	/// Closes every boost position in the `asset`/`tier` boost pool. Funds locked in boosts
	/// awaiting finalisation are credited when the deposit finalises.
	pub fn close_boost_pool_positions(asset: Asset, tier: BoostPoolTier) -> DispatchResult {
		let boost_pool = BoostPools::<T>::get(asset, tier).ok_or(Error::<T>::PoolDoesNotExist)?;
		let boosters: Vec<_> = CorePools::<T>::get(asset, boost_pool.core_pool_id)
			.ok_or(Error::<T>::PoolDoesNotExist)?
			.amounts
			.into_keys()
			.collect();

		for booster in boosters {
			Self::do_stop_boosting(booster, asset, tier)?;
		}

		Ok(())
	}

	/// Closes every lending pool. Each pool is closed in its own storage layer, so a failure
	/// leaves that pool untouched. Failures are logged and returned.
	pub fn close_all_lending_positions() -> Vec<(Asset, DispatchError)> {
		let mut failures = Vec::new();
		for asset in GeneralLendingPools::<T>::iter_keys().collect::<BTreeSet<_>>() {
			if let Err(e) = with_storage_layer(|| Self::close_lending_pool_positions(asset)) {
				log::error!("Failed to close lending positions in {asset:?}: {e:?}");
				failures.push((asset, e));
			}
		}
		failures
	}

	/// Closes every boost pool. Each pool is closed in its own storage layer, so a failure leaves
	/// that pool untouched. Failures are logged and returned.
	pub fn close_all_boost_positions() -> Vec<(BoostPoolId, DispatchError)> {
		let mut failures = Vec::new();
		for (asset, tier) in BoostPools::<T>::iter_keys().collect::<BTreeSet<_>>() {
			if let Err(e) = with_storage_layer(|| Self::close_boost_pool_positions(asset, tier)) {
				log::error!("Failed to close boost positions in {asset:?} tier {tier}: {e:?}");
				failures.push((BoostPoolId { asset, tier }, e));
			}
		}
		failures
	}
}
