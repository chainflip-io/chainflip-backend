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

//! Close-out of every loan account at fixed prices, for winding down lending without swaps.

#[cfg(test)]
mod tests;

use crate::{
	general_lending::{LiquidationStatus, LoanAccount},
	*,
};
use cf_amm_math::Price;
use frame_support::{
	sp_runtime::{helpers_128bit::multiply_by_rational_with_rounding, Rounding},
	storage::with_storage_layer,
};

/// What [Pallet::close_out_all_loans_at_fixed_prices] leaves unbalanced.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FixedPriceCloseOutOutcome {
	/// Per asset: loans repaid with cash the pool never received. The pool's supply positions
	/// still include it, and it isn't held anywhere.
	pub repaid_on_paper: BTreeMap<Asset, AssetAmount>,
	/// Per asset: the debited collateral. It stays in the vault, held by the protocol and owned
	/// by no account.
	pub collateral_taken: BTreeMap<Asset, AssetAmount>,
	/// Debt the collateral couldn't cover.
	pub unrecovered_usd: AssetAmount,
}

impl<T: Config> Pallet<T> {
	/// Closes out every loan account at the given prices: aborts any liquidation in progress,
	/// repays every loan on paper, debits collateral in proportion to its USD value and removes
	/// the loan account. Not subject to safe mode, and not exposed through any extrinsic.
	///
	/// All or nothing: fails without changing anything if an asset used by any account is
	/// unpriced. All loans are repaid before any collateral is debited, because a collateral
	/// pool's cash can be lent out to another borrower, and debiting is capped by the pool's
	/// available amount.
	///
	/// The pools are left short of `repaid_on_paper` (see [FixedPriceCloseOutOutcome]). Until
	/// that is resolved, the caller must not let suppliers of those pools withdraw it as cash.
	/// Incident recovery does this by sweeping
	/// the affected assets into recovery balances.
	pub fn close_out_all_loans_at_fixed_prices(
		prices: &BTreeMap<Asset, Price>,
	) -> Result<FixedPriceCloseOutOutcome, DispatchError> {
		with_storage_layer(|| {
			let accounts: Vec<LoanAccount<T>> = LoanAccounts::<T>::iter_values().collect();

			for account in &accounts {
				for asset in account
					.loans
					.values()
					.map(|loan| loan.asset)
					.chain(account.get_total_collateral().into_keys())
				{
					ensure!(
						prices.get(&asset).is_some_and(|price| *price != Price::default()),
						Error::<T>::CloseOutPriceMissing
					);
				}
			}

			let repaid: Vec<_> = accounts.into_iter().map(repay_borrower_loans_in_full).collect();

			let mut outcome = FixedPriceCloseOutOutcome::default();
			for (borrower_id, loans) in repaid {
				for loan in &loans {
					outcome
						.repaid_on_paper
						.entry(loan.asset)
						.or_default()
						.saturating_accrue(loan.total());
				}

				let CollateralDebit { debited, unrecovered_usd } =
					apply_collateral_debit::<T>(borrower_id, loans, prices)?;
				for (asset, amount) in debited {
					outcome.collateral_taken.entry(asset).or_default().saturating_accrue(amount);
				}
				outcome.unrecovered_usd.saturating_accrue(unrecovered_usd);
			}

			Ok(outcome)
		})
	}
}

/// A loan repaid on paper.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub struct RepaidLoan {
	pub loan_id: LoanId,
	pub asset: Asset,
	pub principal: AssetAmount,
	pub interest: AssetAmount,
}

impl RepaidLoan {
	pub fn total(&self) -> AssetAmount {
		self.principal.saturating_add(self.interest)
	}
}

/// Aborts any liquidation in progress, repays every remaining loan on paper and removes the
/// loan account. Interest is collected as for a normal full repayment.
fn repay_borrower_loans_in_full<T: Config>(
	mut account: LoanAccount<T>,
) -> (T::AccountId, Vec<RepaidLoan>) {
	if account.liquidation_status != LiquidationStatus::NoLiquidation {
		account.abort_liquidation_swaps(
			LiquidationCompletionReason::FixedPriceCloseOut,
			&LendingConfig::<T>::get(),
		);
	}

	let mut repaid = Vec::new();
	for (loan_id, mut loan) in core::mem::take(&mut account.loans) {
		let principal = loan.owed_principal;
		let total_owed = loan.total_owed();
		let excess = loan.repay_principal_and_pending_interest(
			total_owed,
			LoanRepaidActionType::FixedPriceCloseOut,
		);
		let interest = total_owed.saturating_sub(excess).saturating_sub(principal);

		repaid.push(RepaidLoan { loan_id, asset: loan.asset, principal, interest });
		loan.settle(true);
	}

	LoanAccounts::<T>::remove(&account.borrower_id);

	(account.borrower_id, repaid)
}

fn apply_collateral_debit<T: Config>(
	borrower_id: T::AccountId,
	loans: Vec<RepaidLoan>,
	prices: &BTreeMap<Asset, Price>,
) -> Result<CollateralDebit, DispatchError> {
	if loans.is_empty() {
		return Ok(CollateralDebit::default());
	}

	let collateral: BTreeMap<_, _> = get_collateral_in_supply_pools::<T>(&borrower_id)
		.into_iter()
		.filter(|(_, amount)| *amount > 0)
		.collect();

	let mut owed = BTreeMap::<Asset, AssetAmount>::new();
	for loan in &loans {
		owed.entry(loan.asset).or_default().saturating_accrue(loan.total());
	}

	let usd_value = |asset, amount| usd_value_at(prices, asset, amount);
	let debit = compute_collateral_debit(&owed, &collateral, usd_value);

	for (asset, amount) in debit.debited.iter().filter(|(_, amount)| **amount > 0) {
		let withdrawn_amount = GeneralLendingPools::<T>::try_mutate(asset, |maybe_pool| {
			let pool = maybe_pool.as_mut().ok_or(Error::<T>::PoolDoesNotExist)?;
			let WithdrawnAndRemainingAmounts { withdrawn_amount, .. } =
				pool.remove_funds(&borrower_id, Some(*amount)).map_err(Error::<T>::from)?;
			Ok::<_, DispatchError>(withdrawn_amount)
		})?;
		ensure!(withdrawn_amount == *amount, Error::<T>::InsufficientLiquidity);

		Pallet::<T>::deposit_event(Event::<T>::LendingFundsRemoved {
			lender_id: borrower_id.clone(),
			asset: *asset,
			unlocked_amount: withdrawn_amount,
			action_type: SupplyRemovedActionType::SystemLiquidation,
		});
	}

	let used_prices = owed
		.keys()
		.chain(collateral.keys())
		.filter_map(|asset| prices.get(asset).map(|price| (*asset, *price)))
		.collect();

	Pallet::<T>::deposit_event(Event::<T>::LoanAccountClosedOutAtFixedPrices {
		borrower_id,
		prices: used_prices,
		loans,
		collateral_debited: debit.debited.clone(),
		unrecovered_usd: debit.unrecovered_usd,
	});

	Ok(debit)
}

/// USD value of `amount` of `asset`, rounded up like [OraclePriceCache::usd_value_of]. Prices are
/// checked up front, so a missing one values the amount at zero.
fn usd_value_at(prices: &BTreeMap<Asset, Price>, asset: Asset, amount: AssetAmount) -> AssetAmount {
	prices
		.get(&asset)
		.and_then(|price| price.output_amount_ceil(amount))
		.map(UniqueSaturatedInto::unique_saturated_into)
		.unwrap_or_default()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct CollateralDebit {
	pub debited: BTreeMap<Asset, AssetAmount>,
	/// USD value owed that the collateral couldn't cover.
	pub unrecovered_usd: AssetAmount,
}

/// Collateral to debit to cover `owed`. Debt and collateral in a single, common asset are
/// debited 1:1, avoiding rounding through USD; otherwise every collateral asset is debited by
/// the same fraction of its USD value.
pub(crate) fn compute_collateral_debit(
	owed: &BTreeMap<Asset, AssetAmount>,
	collateral: &BTreeMap<Asset, AssetAmount>,
	usd_value: impl Fn(Asset, AssetAmount) -> AssetAmount,
) -> CollateralDebit {
	if let ([(owed_asset, owed_amount)], [(collateral_asset, collateral_amount)]) = (
		owed.iter().collect::<Vec<_>>().as_slice(),
		collateral.iter().collect::<Vec<_>>().as_slice(),
	) {
		if owed_asset == collateral_asset {
			return same_asset_debit(**owed_asset, **owed_amount, **collateral_amount, usd_value);
		}
	}

	let owed_usd = owed
		.iter()
		.fold(0u128, |total, (asset, amount)| total.saturating_add(usd_value(*asset, *amount)));
	proportional_debit(owed_usd, collateral, usd_value)
}

/// Debt and collateral in the same `asset`: debits 1:1, capped at the collateral. Only the
/// shortfall goes through USD.
pub(crate) fn same_asset_debit(
	asset: Asset,
	owed: AssetAmount,
	collateral: AssetAmount,
	usd_value: impl Fn(Asset, AssetAmount) -> AssetAmount,
) -> CollateralDebit {
	let debit = core::cmp::min(owed, collateral);
	CollateralDebit {
		debited: BTreeMap::from([(asset, debit)]),
		unrecovered_usd: usd_value(asset, owed.saturating_sub(debit)),
	}
}

/// Debits every collateral asset by the same fraction of its USD value to cover `owed_usd`,
/// rounded up. Takes all the collateral if it's worth no more than `owed_usd`.
pub(crate) fn proportional_debit(
	owed_usd: AssetAmount,
	collateral: &BTreeMap<Asset, AssetAmount>,
	usd_value: impl Fn(Asset, AssetAmount) -> AssetAmount,
) -> CollateralDebit {
	let collateral_usd = collateral
		.iter()
		.fold(0u128, |total, (asset, amount)| total.saturating_add(usd_value(*asset, *amount)));

	if owed_usd >= collateral_usd {
		return CollateralDebit {
			debited: collateral.clone(),
			unrecovered_usd: owed_usd - collateral_usd,
		};
	}

	CollateralDebit {
		debited: collateral
			.iter()
			.map(|(asset, amount)| {
				// `owed_usd < collateral_usd`, so the result never exceeds `amount`.
				let debit = multiply_by_rational_with_rounding(
					*amount,
					owed_usd,
					collateral_usd,
					Rounding::Up,
				)
				.unwrap_or(*amount);
				(*asset, core::cmp::min(debit, *amount))
			})
			.collect(),
		unrecovered_usd: 0,
	}
}
