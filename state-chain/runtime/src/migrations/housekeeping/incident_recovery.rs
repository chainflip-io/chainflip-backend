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

//! Recovery from the theft at state chain block 15787979, which drained the
//! Ethereum and Bitcoin vaults. Freezes the accounting and records each account's balance in
//! the affected assets as a recovery balance. Any distribution is a separate step.
//!
//! Runs on Berghain only, and only while no recovery balances exist, so it runs once.
//!
//! All or nothing, it closes every pool order and trading strategy, closes out every loan account
//! at the fixed prices in [prices], closes every lending and boost position, then sweeps free
//! balances in [AFFECTED_ASSETS] into recovery balances. The vault snapshot supplies the initial
//! balances of [RecoveryFund].

pub mod prices;

use crate::{AssetBalances, LendingPools, LiquidityPools, Runtime, TradingStrategy};
use cf_primitives::{Asset, AssetAmount};
use cf_runtime_utilities::{genesis_hashes, log_or_panic};
use cf_traits::PoolOrdersManager;
use frame_support::{storage::with_storage_layer, traits::OnRuntimeUpgrade, weights::Weight};
use pallet_cf_asset_balances::{RecoveryBalances, RecoveryFund, WithheldAssets};
use sp_runtime::{DispatchError, DispatchResult};
use sp_std::{collections::btree_set::BTreeSet, vec::Vec};

#[cfg(feature = "try-runtime")]
use crate::RuntimeEvent;
#[cfg(feature = "try-runtime")]
use codec::{Decode, Encode};
#[cfg(feature = "try-runtime")]
use frame_support::ensure;
#[cfg(feature = "try-runtime")]
use pallet_cf_asset_balances::FreeBalances;
#[cfg(feature = "try-runtime")]
use pallet_cf_lending_pools::{
	BoostPools, CorePools, Event as LendingEvent, GeneralLendingPools, LoanAccounts,
};
#[cfg(feature = "try-runtime")]
use sp_runtime::{traits::UniqueSaturatedInto, Saturating, TryRuntimeError};
#[cfg(feature = "try-runtime")]
use sp_std::collections::btree_map::BTreeMap;

/// The assets whose vault funds were stolen.
pub const AFFECTED_ASSETS: [Asset; 4] = [Asset::Eth, Asset::Usdc, Asset::Usdt, Asset::Btc];

/// Active vaults at Ethereum block 26,635,181 and Bitcoin block 980,269.
/// See recovery/vault-balances-2026-12-15.json for block hashes and verification details.
const VAULT_SNAPSHOT: [(Asset, AssetAmount); 4] = [
	(Asset::Eth, 8_664_313_431_846_417_642),
	(Asset::Usdc, 4_342_791_273),
	(Asset::Usdt, 10_816_044_841),
	(Asset::Btc, 747_625_314),
];

/// Only this migration records recovery balances, so any existing means it has already run.
fn should_run() -> bool {
	genesis_hashes::genesis_hash::<Runtime>() == genesis_hashes::BERGHAIN &&
		RecoveryBalances::<Runtime>::iter_keys().next().is_none()
}

#[cfg(feature = "try-runtime")]
#[derive(Encode, Decode)]
struct PreUpgradeState {
	/// Events already in storage from the snapshot's block, which `post_upgrade` skips.
	events_before: u32,
	loan_accounts: u32,
	free_balances: BTreeMap<Asset, AssetAmount>,
}

pub struct IncidentRecovery;

impl OnRuntimeUpgrade for IncidentRecovery {
	fn on_runtime_upgrade() -> Weight {
		if !should_run() {
			log::info!("🩹 Incident recovery not required.");
			return Weight::zero();
		}

		// All or nothing: the sweep only records what has reached free balances, so an order or
		// position left open would understate its owner's recovery balance, and the close-out
		// leaves pools short of cash until the sweep turns their positions into recovery balances.
		if let Err(e) = with_storage_layer(|| -> DispatchResult {
			// Closes every limit and range order in the liquidity pools into its owner's free
			// balance.
			log::info!("🩹 Closing all pool orders");
			close_all_pool_orders()?;

			// Closes every trading strategy, moving its funds into its owner's free balance.
			log::info!("🩹 Closing all trading strategies");
			close_all_strategies()?;

			// Closes out every loan account at the fixed prices in [prices]. Any liquidation in
			// progress is aborted, each loan is marked repaid (principal plus interest accrued so
			// far) and the borrower's collateral is debited by the USD value owed, spread across
			// collateral assets in proportion to their value. No liquidation fee is charged.
			//
			// Loans are repaid on paper, so a pool whose loans were covered by collateral in
			// another asset is left short of cash; the sweep below turns those positions into
			// recovery balances, so a pool may only be left short in an affected asset
			// (try-runtime checks this against the live state).
			//
			// The debited collateral is credited to no account: it stays in the vaults, held by
			// the protocol, and is recorded per borrower in the
			// `LoanAccountClosedOutAtFixedPrices` events. At the fixed prices it equals the loans
			// repaid on paper, and is reported alongside the recovery balances. Almost all of
			// it is in affected assets; the rest is SOL from two loans, at most around 15 SOL.
			// For that amount, allocating it in kind isn't worth a new mechanism in this migration,
			// and would hand accounts assets they didn't choose.
			log::info!("🩹 Closing out all loans at fixed prices");
			let outcome =
				LendingPools::close_out_all_loans_at_fixed_prices(&prices::fixed_prices())?;
			log::info!("🩹 Closed out all loans at fixed prices: {outcome:?}");

			// Closes every lending and boost position into its owner's free balance. Must follow
			// the loan close-out: a lending pool can't be closed while it has loans outstanding
			// or backs one as collateral.
			log::info!("🩹 Closing all lending and boost positions");
			let lending_failures = LendingPools::close_all_lending_positions();
			let boost_failures = LendingPools::close_all_boost_positions();
			if !lending_failures.is_empty() || !boost_failures.is_empty() {
				log::error!(
					"🩹 Failed to close positions. Lending: {lending_failures:?}, boost: {boost_failures:?}"
				);
				return Err(DispatchError::Other("failed to close all positions"));
			}

			// Moves every free balance in an affected asset into its owner's recovery balance.
			log::info!("🩹 Sweeping free balances in {AFFECTED_ASSETS:?} into recovery balances");
			AssetBalances::sweep_free_balances_into_recovery_balances(&BTreeSet::from(
				AFFECTED_ASSETS,
			));

			for (asset, amount) in VAULT_SNAPSHOT {
				RecoveryFund::<Runtime>::insert(asset, amount);
			}
			// The full ETH vault balance is recorded in the recovery fund. BTC reconciliation only
			// tracks the difference between estimated and actual mining fees.
			let withheld = WithheldAssets::<Runtime>::take(Asset::Eth);
			log::info!("🩹 Reset withheld ETH fees of {withheld} wei");
			Ok(())
		}) {
			log_or_panic!(
				"🩹 Incident recovery rolled back, orders, strategies, loans and positions left open: {e:?}"
			);
		}

		<Runtime as frame_system::Config>::DbWeight::get()
			.reads_writes(1, (VAULT_SNAPSHOT.len() as u64).saturating_add(1))
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, TryRuntimeError> {
		if !should_run() {
			return Ok(None::<PreUpgradeState>.encode());
		}

		let mut free_balances = BTreeMap::<Asset, AssetAmount>::new();
		for (_, asset, amount) in FreeBalances::<Runtime>::iter() {
			free_balances.entry(asset).or_default().saturating_accrue(amount);
		}
		let state = PreUpgradeState {
			events_before: frame_system::Pallet::<Runtime>::event_count(),
			loan_accounts: LoanAccounts::<Runtime>::iter_keys().count() as u32,
			free_balances,
		};
		log::info!(
			"🩹 Pre-upgrade: {} loan accounts, free balances {:?}",
			state.loan_accounts,
			state.free_balances
		);
		Ok(Some(state).encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), TryRuntimeError> {
		let Some(state) = Option::<PreUpgradeState>::decode(&mut &state[..])
			.map_err(|_| TryRuntimeError::Other("failed to decode pre-upgrade state"))?
		else {
			return Ok(());
		};

		ensure!(
			RecoveryBalances::<Runtime>::iter_keys().next().is_some(),
			"no recovery balances recorded"
		);
		ensure!(
			RecoveryFund::<Runtime>::iter().collect::<BTreeMap<_, _>>() ==
				BTreeMap::from(VAULT_SNAPSHOT),
			"recovery fund differs from the vault snapshot"
		);
		ensure!(WithheldAssets::<Runtime>::get(Asset::Eth) == 0, "ETH fees still withheld");

		check_everything_closed()?;
		check_close_outs(state.events_before as usize)?;

		for asset in AFFECTED_ASSETS {
			ensure!(
				FreeBalances::<Runtime>::iter()
					.all(|(_, swept_asset, amount)| swept_asset != asset || amount == 0),
				"free balance left in an affected asset"
			);
		}

		log_recovery_balances();
		Ok(())
	}
}

/// Closes every limit and range order in every pool, crediting owners' free balances.
fn close_all_pool_orders() -> DispatchResult {
	let pairs: Vec<_> = pallet_cf_pools::Pools::<Runtime>::iter_keys().collect();
	for pair in pairs {
		let assets = pair.assets();
		<LiquidityPools as PoolOrdersManager>::cancel_all_pool_orders(assets.base, assets.quote)
			.inspect_err(|e| {
				log::error!(
					"🩹 Failed to close orders in the {:?}/{:?} pool: {e:?}",
					assets.base,
					assets.quote
				)
			})?;
	}
	Ok(())
}

/// Closes every trading strategy, returning its funds to its owner so the sweep records them
/// against the LP rather than the strategy account.
fn close_all_strategies() -> DispatchResult {
	let strategies: Vec<_> = pallet_cf_trading_strategy::Strategies::<Runtime>::drain().collect();
	for (lp, strategy_id, strategy) in strategies {
		TradingStrategy::wind_down_strategy(&lp, &strategy_id, strategy.supported_assets())
			.inspect_err(|e| {
				log::error!("🩹 Failed to close strategy {strategy_id:?} of LP {lp:?}: {e:?}")
			})?;
	}
	Ok(())
}

#[cfg(feature = "try-runtime")]
fn check_everything_closed() -> Result<(), TryRuntimeError> {
	ensure!(
		pallet_cf_trading_strategy::Strategies::<Runtime>::iter_keys().next().is_none(),
		"trading strategies remain"
	);
	ensure!(LoanAccounts::<Runtime>::iter_keys().next().is_none(), "loan accounts remain");
	ensure!(
		GeneralLendingPools::<Runtime>::iter_values().all(|pool| pool.lender_shares.is_empty()),
		"supply positions remain"
	);
	for (asset, _, boost_pool) in BoostPools::<Runtime>::iter() {
		ensure!(
			CorePools::<Runtime>::get(asset, boost_pool.core_pool_id)
				.is_none_or(|pool| pool.amounts.is_empty()),
			"boost positions remain"
		);
	}
	ensure!(
		pallet_cf_pools::Pools::<Runtime>::iter_values().all(|pool| {
			pool.range_orders_cache.is_empty() &&
				pool.limit_orders_cache.base.is_empty() &&
				pool.limit_orders_cache.quote.is_empty()
		}),
		"pool orders remain"
	);
	Ok(())
}

#[cfg(feature = "try-runtime")]
/// Recomputes each borrower's close-out from its event, and checks that the close-out only left
/// pools short of cash in affected assets, whose positions the sweep turned into recovery
/// balances.
fn check_close_outs(events_before: usize) -> Result<(), TryRuntimeError> {
	let mut repaid_on_paper = BTreeMap::<Asset, AssetAmount>::new();
	let mut collateral_taken = BTreeMap::<Asset, AssetAmount>::new();
	let mut underwater = 0u32;

	for record in frame_system::Pallet::<Runtime>::read_events_no_consensus().skip(events_before) {
		let RuntimeEvent::LendingPools(LendingEvent::LoanAccountClosedOutAtFixedPrices {
			borrower_id,
			prices,
			loans,
			collateral_debited,
			unrecovered_usd,
		}) = record.event
		else {
			continue
		};

		let usd_value = |asset: &Asset, amount: AssetAmount| -> AssetAmount {
			prices
				.get(asset)
				.and_then(|price| price.output_amount_ceil(amount))
				.map(UniqueSaturatedInto::unique_saturated_into)
				.unwrap_or_default()
		};

		let mut owed_usd = 0u128;
		for loan in &loans {
			let owed = loan.total();
			owed_usd.saturating_accrue(usd_value(&loan.asset, owed));
			repaid_on_paper.entry(loan.asset).or_default().saturating_accrue(owed);
		}
		let mut debited_usd = 0u128;
		// Each collateral debit is rounded up by at most one atomic unit.
		let mut tolerance = 1u128;
		for (asset, amount) in &collateral_debited {
			debited_usd.saturating_accrue(usd_value(asset, *amount));
			tolerance.saturating_accrue(usd_value(asset, 1));
			collateral_taken.entry(*asset).or_default().saturating_accrue(*amount);
		}

		let covered_usd = debited_usd.saturating_add(unrecovered_usd);
		if covered_usd.abs_diff(owed_usd) > tolerance {
			log::error!(
				"🩹 Close-out of {borrower_id:?} doesn't add up: owed ${owed_usd}, debited \
				 ${debited_usd}, unrecovered ${unrecovered_usd}"
			);
			return Err("close-out doesn't recompute from its prices".into());
		}
		if unrecovered_usd > 0 {
			log::error!(
				"🩹 Underwater borrower {borrower_id:?}: unrecovered ${unrecovered_usd}, loans \
				 {loans:?}, collateral debited {collateral_debited:?}"
			);
			underwater.saturating_inc();
		}
	}

	ensure!(underwater == 0, "underwater borrowers need a decision before the upgrade");

	for (asset, repaid) in &repaid_on_paper {
		let taken = collateral_taken.get(asset).copied().unwrap_or_default();
		let shortfall = repaid.saturating_sub(taken);
		if shortfall > 0 {
			log::info!("🩹 {asset:?} pool short of cash by {shortfall}");
			ensure!(
				AFFECTED_ASSETS.contains(asset),
				"close-out left a pool short of cash in an unaffected asset"
			);
		}
	}
	for (asset, taken) in &collateral_taken {
		let repaid = repaid_on_paper.get(asset).copied().unwrap_or_default();
		// Collateral debited in excess of the loans repaid on paper in the same asset.
		let unassigned = taken.saturating_sub(repaid);
		if unassigned > 0 {
			log::info!(
				"🩹 {asset:?}: {unassigned} of debited collateral is credited to no account and \
				 stays in the vault, held by the protocol"
			);
		}
	}
	log::info!(
		"🩹 Close-out: repaid on paper {repaid_on_paper:?}, collateral taken {collateral_taken:?}"
	);

	Ok(())
}

#[cfg(feature = "try-runtime")]
/// Logs recovery balances as CSV, for comparison with the vault monitor.
fn log_recovery_balances() {
	use core::fmt::Write;
	use sp_core::crypto::{Ss58AddressFormat, Ss58Codec};

	// One log record, so the CSV can be copied without per-line log prefixes.
	let mut csv = scale_info::prelude::string::String::from("account,asset,amount\n");
	let mut totals = BTreeMap::<Asset, AssetAmount>::new();
	for (account_id, asset, amount) in RecoveryBalances::<Runtime>::iter() {
		let account = account_id.to_ss58check_with_version(Ss58AddressFormat::custom(
			cf_primitives::CHAINFLIP_SS58_PREFIX,
		));
		let _ = writeln!(csv, "{account},{asset:?},{amount}");
		totals.entry(asset).or_default().saturating_accrue(amount);
	}
	csv.push_str("\nasset,total\n");
	for (asset, total) in totals {
		let _ = writeln!(csv, "{asset:?},{total}");
	}
	log::info!("🩹 Recovery balances:\n{csv}");
}

#[cfg(test)]
mod tests {
	use super::*;
	use pallet_cf_asset_balances::FreeBalances;
	use sp_core::H256;

	#[test]
	fn records_vault_snapshot_once_without_offsetting_claims() {
		sp_io::TestExternalities::default().execute_with(|| {
			frame_system::BlockHash::<Runtime>::insert(0, H256::from(genesis_hashes::BERGHAIN));
			let account = crate::AccountId::new([1; 32]);
			FreeBalances::<Runtime>::insert(&account, Asset::Btc, 100);

			#[cfg(feature = "try-runtime")]
			IncidentRecovery::try_on_runtime_upgrade(true).unwrap();
			#[cfg(not(feature = "try-runtime"))]
			IncidentRecovery::on_runtime_upgrade();

			assert_eq!(RecoveryBalances::<Runtime>::get(&account, Asset::Btc), 100);
			assert_eq!(
				RecoveryFund::<Runtime>::iter_keys().collect::<BTreeSet<_>>(),
				BTreeSet::from(AFFECTED_ASSETS)
			);
			for (asset, amount) in VAULT_SNAPSHOT {
				assert_eq!(RecoveryFund::<Runtime>::get(asset), amount);
			}

			RecoveryFund::<Runtime>::insert(Asset::Btc, 1);
			IncidentRecovery::on_runtime_upgrade();
			assert_eq!(RecoveryFund::<Runtime>::get(Asset::Btc), 1);
		});
	}

	#[test]
	fn resets_only_withheld_eth_once() {
		sp_io::TestExternalities::default().execute_with(|| {
			frame_system::BlockHash::<Runtime>::insert(0, H256::from(genesis_hashes::BERGHAIN));
			FreeBalances::<Runtime>::insert(crate::AccountId::new([1; 32]), Asset::Eth, 100);
			WithheldAssets::<Runtime>::insert(Asset::Eth, 50);
			WithheldAssets::<Runtime>::insert(Asset::Btc, 40);
			WithheldAssets::<Runtime>::insert(Asset::ArbEth, 30);

			IncidentRecovery::on_runtime_upgrade();
			assert_eq!(WithheldAssets::<Runtime>::get(Asset::Eth), 0);
			assert_eq!(WithheldAssets::<Runtime>::get(Asset::Btc), 40);
			assert_eq!(WithheldAssets::<Runtime>::get(Asset::ArbEth), 30);

			WithheldAssets::<Runtime>::insert(Asset::Eth, 10);
			IncidentRecovery::on_runtime_upgrade();
			assert_eq!(WithheldAssets::<Runtime>::get(Asset::Eth), 10);
		});
	}

	#[test]
	fn skips_vault_snapshot_on_other_networks() {
		sp_io::TestExternalities::default().execute_with(|| {
			WithheldAssets::<Runtime>::insert(Asset::Eth, 50);
			IncidentRecovery::on_runtime_upgrade();
			assert!(RecoveryFund::<Runtime>::iter_keys().next().is_none());
			assert_eq!(WithheldAssets::<Runtime>::get(Asset::Eth), 50);
		});
	}
}
