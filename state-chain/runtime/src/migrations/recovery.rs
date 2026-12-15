// Copyright 2026 Chainflip Labs GmbH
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

//! Record the reconciled in-flight operations and restart fetches already attributed to accounts.

use crate::{
	ArbitrumInstance, AssethubInstance, BitcoinInstance, BscInstance, EthereumInstance, Runtime,
	SolanaInstance, TronInstance,
};
use cf_chains::{evm::Address, AllBatch, Ethereum, FetchAssetParams, ForeignChainAddress, Tron};
#[cfg(feature = "try-runtime")]
use cf_primitives::BroadcastId;
use cf_primitives::ForeignChain;
use cf_runtime_utilities::genesis_hashes;
use cf_traits::TargetChainOf;
#[cfg(feature = "try-runtime")]
use codec::{Decode, Encode};
use frame_support::{
	ensure, storage::with_storage_layer, traits::OnRuntimeUpgrade, weights::Weight,
};
use pallet_cf_asset_balances::{InFlightPayout, InFlightPayouts, RecoverySource};
use pallet_cf_broadcast as broadcast;
use pallet_cf_ingress_egress as ingress;
use sp_runtime::DispatchError;
use sp_std::{collections::btree_set::BTreeSet, vec, vec::Vec};

const LOG_TARGET: &str = "runtime::recovery";

mod records;
use records::{recovery_transfers, RecoveredTransfer};

fn cleanup_broadcasts<I: 'static>(chain: ForeignChain)
where
	Runtime: broadcast::Config<I> + ingress::Config<I>,
{
	let aborted = broadcast::AbortedBroadcasts::<Runtime, I>::take();
	if aborted.is_empty() {
		return
	}
	for id in &aborted {
		let action = ingress::BroadcastActions::<Runtime, I>::take(id);
		// Remove the call before using the pallet helper so it never decodes the payload.
		broadcast::PendingApiCalls::<Runtime, I>::remove(id);
		let _ = broadcast::Pallet::<Runtime, I>::clean_up_broadcast_storage(*id);
		broadcast::FailedBroadcasters::<Runtime, I>::remove(id);
		log::info!(target: LOG_TARGET, "cleaned aborted chain={chain:?} broadcast_id={id} ingress_action={action:?}");
	}
	// Also remove orphaned forward mappings, even if the reverse list was incomplete.
	for (out_id, (id, _)) in
		broadcast::TransactionOutIdToBroadcastId::<Runtime, I>::iter().collect::<Vec<_>>()
	{
		if aborted.contains(&id) {
			broadcast::TransactionOutIdToBroadcastId::<Runtime, I>::remove(out_id);
		}
	}
	for (block, mut ids) in
		broadcast::DelayedBroadcastRetryQueue::<Runtime, I>::iter().collect::<Vec<_>>()
	{
		let previous_len = ids.len();
		ids.retain(|id| !aborted.contains(id));
		if ids.len() != previous_len {
			if ids.is_empty() {
				broadcast::DelayedBroadcastRetryQueue::<Runtime, I>::remove(block);
			} else {
				broadcast::DelayedBroadcastRetryQueue::<Runtime, I>::insert(block, ids);
			}
		}
	}
	broadcast::Timeouts::<Runtime, I>::mutate(|timeouts| {
		timeouts.retain(|(_, id, _)| !aborted.contains(id))
	});
	broadcast::PendingBroadcasts::<Runtime, I>::mutate(|pending| {
		pending.retain(|id| !aborted.contains(id))
	});
	broadcast::BroadcastBarriers::<Runtime, I>::mutate(|barriers| {
		barriers.retain(|id| !aborted.contains(id))
	});
	if broadcast::IncomingKeyAndBroadcastId::<Runtime, I>::get()
		.is_some_and(|(_, id)| aborted.contains(&id))
	{
		broadcast::IncomingKeyAndBroadcastId::<Runtime, I>::kill();
	}
	for (epoch, mut calls) in
		ingress::FailedForeignChainCalls::<Runtime, I>::iter().collect::<Vec<_>>()
	{
		let previous_len = calls.len();
		calls.retain(|call| !aborted.contains(&call.broadcast_id));
		if calls.len() != previous_len {
			if calls.is_empty() {
				ingress::FailedForeignChainCalls::<Runtime, I>::remove(epoch);
			} else {
				ingress::FailedForeignChainCalls::<Runtime, I>::insert(epoch, calls);
			}
		}
	}
	log::info!(target: LOG_TARGET, "cleanup chain={chain:?} removed={}", aborted.len());
}

fn apply_recoveries(transfers: Vec<RecoveredTransfer>) -> Result<(), DispatchError> {
	use cf_primitives::{Asset, EgressId};
	use cf_traits::{BalanceApi, LiabilityTracker};
	use pallet_cf_asset_balances::{ExternalOwner, Liabilities};
	type Balances = pallet_cf_asset_balances::Pallet<Runtime>;

	fn egress(source: &RecoverySource<crate::AccountId>) -> Option<EgressId> {
		match source {
			RecoverySource::Swap { egress_id, .. } |
			RecoverySource::LpWithdrawal { egress_id, .. } |
			RecoverySource::ValidatorReimbursement { egress_id } => Some(*egress_id),
			RecoverySource::RejectedDeposit { .. } => None,
		}
	}
	let mut next_id = match InFlightPayouts::<Runtime>::iter_keys().max() {
		Some(id) => id.checked_add(1).ok_or(DispatchError::Other("Payout ID overflow"))?,
		None => 0,
	};
	let mut seen = BTreeSet::new();
	for transfer in transfers {
		ensure!(
			transfer.amount != 0 &&
				ForeignChain::from(transfer.asset) == transfer.destination.chain(),
			"Invalid recovery transfer"
		);
		if let Some(egress_id) = egress(&transfer.source) {
			ensure!(
				egress_id.0 == ForeignChain::from(transfer.asset),
				"Recovery egress chain mismatch"
			);
			ensure!(seen.insert(egress_id), "Duplicate recovery egress");
		}
		match &transfer.source {
			RecoverySource::Swap { .. } | RecoverySource::RejectedDeposit { .. } => {
				let refund_address = match &transfer.source {
					RecoverySource::Swap { refund_address, .. } => refund_address.clone(),
					_ => transfer.destination.clone(),
				};
				InFlightPayouts::<Runtime>::insert(
					next_id,
					InFlightPayout {
						amount: transfer.amount,
						asset: transfer.asset,
						refund_address,
						destination: transfer.destination.clone(),
					},
				);
				Balances::deposit_event(pallet_cf_asset_balances::Event::InFlightPayoutRecorded {
					payout_id: next_id,
					asset: transfer.asset,
					amount: transfer.amount,
					source: transfer.source.clone(),
					reference: transfer.reference.clone(),
				});
				next_id =
					next_id.checked_add(1).ok_or(DispatchError::Other("Payout ID overflow"))?;
				continue
			},
			RecoverySource::LpWithdrawal { account_id, .. } => {
				Balances::try_credit_account(account_id, transfer.asset, transfer.amount)?;
			},
			RecoverySource::ValidatorReimbursement { .. } => {
				ensure!(transfer.asset == Asset::Eth, "Unexpected validator reimbursement asset");
				// Reconciliation removed the original liability when scheduling this unpaid egress.
				Liabilities::<Runtime>::get(transfer.asset)
					.get(&ExternalOwner::Account(transfer.destination.clone()))
					.copied()
					.unwrap_or_default()
					.checked_add(transfer.amount)
					.ok_or(DispatchError::Other("Recovery liability overflow"))?;
				Balances::record_liability(
					transfer.destination.clone(),
					transfer.asset,
					transfer.amount,
				);
			},
		}
		Balances::deposit_event(pallet_cf_asset_balances::Event::RecoveryBalanceRestored {
			amount: transfer.amount,
			asset: transfer.asset,
			destination: transfer.destination,
			source: transfer.source,
			reference: transfer.reference,
		});
	}
	Ok(())
}

fn restore_redemption() -> Result<(), DispatchError> {
	let records::Redemption { account_id, amount, redeem_address, reference } =
		records::redemption();
	let broadcast_id = reference.broadcast_id;
	ensure!(
		pallet_cf_funding::PendingRedemptions::<Runtime>::get(&account_id).is_some_and(|pending| {
			pending.total == amount && pending.redeem_address == redeem_address
		}) && pallet_cf_flip::PendingRedemptionsReserve::<Runtime>::get(&account_id) ==
			Some(amount),
		"Recorded FLIP redemption differs from its reserve"
	);
	let expected_balance = crate::Flip::total_balance_of(&account_id)
		.checked_add(amount)
		.ok_or(DispatchError::Other("Recovered FLIP balance overflow"))?;
	// A zero tx hash identifies this synthetic expiry, not an Ethereum event.
	crate::Funding::redemption_expired(account_id.clone(), Default::default())?;
	ensure!(
		crate::Flip::total_balance_of(&account_id) == expected_balance &&
			!pallet_cf_flip::PendingRedemptionsReserve::<Runtime>::contains_key(&account_id),
		"Aborted redemption was not fully returned"
	);
	crate::AssetBalances::deposit_event(
		pallet_cf_asset_balances::Event::RecoveryRedemptionRestored {
			account_id: account_id.clone(),
			amount,
			reference,
		},
	);
	log::info!(target: LOG_TARGET, "restored redemption broadcast_id={broadcast_id} account_id={account_id:?} amount={amount} synthetic_expiry=true");
	Ok(())
}

type WalletAddress = fn(Address) -> ForeignChainAddress;

/// Chains whose liabilities are owed to the broadcasting validator's own address.
const WALLET_CHAINS: [(ForeignChain, WalletAddress); 4] = [
	(ForeignChain::Ethereum, ForeignChainAddress::Eth),
	(ForeignChain::Arbitrum, ForeignChainAddress::Arb),
	(ForeignChain::Bsc, ForeignChainAddress::Bsc),
	(ForeignChain::Tron, ForeignChainAddress::Tron),
];

/// Runs after the restored reimbursements, some of which are owed to replaced wallets.
fn replace_liability_wallets() -> Result<(), DispatchError> {
	use pallet_cf_asset_balances::{ExternalOwner, Liabilities};

	let replacements = records::wallet_replacements();
	let old_wallets = replacements.iter().map(|(old, _)| *old).collect::<BTreeSet<_>>();
	ensure!(
		old_wallets.len() == replacements.len() &&
			replacements.iter().all(|(_, new)| !old_wallets.contains(new)),
		"Ambiguous wallet replacement"
	);
	for (chain, address) in WALLET_CHAINS {
		Liabilities::<Runtime>::try_mutate_exists(chain.gas_asset(), |liabilities| {
			let Some(liabilities) = liabilities else { return Ok(()) };
			for (old, new) in replacements {
				let Some(amount) = liabilities.remove(&ExternalOwner::Account(address(old))) else {
					continue
				};
				let owed = liabilities.entry(ExternalOwner::Account(address(new))).or_default();
				*owed = owed
					.checked_add(amount)
					.ok_or(DispatchError::Other("Replaced liability overflow"))?;
				log::info!(target: LOG_TARGET, "replaced liability wallet chain={chain:?} old={old:?} new={new:?} amount={amount}");
			}
			Ok::<_, DispatchError>(())
		})?;
	}
	Ok(())
}

struct Fetches {
	ethereum: Vec<FetchAssetParams<Ethereum>>,
	tron: Vec<FetchAssetParams<Tron>>,
}

/// Tron fetches replace aborted ones, so this must run before the cleanup clears them.
fn fetches() -> Fetches {
	let tron = broadcast::AbortedBroadcasts::<Runtime, TronInstance>::get();
	Fetches {
		ethereum: records::ethereum_fetches().into(),
		tron: records::tron_fetches()
			.into_iter()
			.filter_map(|(id, fetch)| tron.contains(&id).then_some(fetch))
			.collect(),
	}
}

fn apply_recovery() -> Result<(), DispatchError> {
	let ethereum = broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::get();
	let transfers = recovery_transfers();

	cleanup_broadcasts::<EthereumInstance>(ForeignChain::Ethereum);
	cleanup_broadcasts::<BitcoinInstance>(ForeignChain::Bitcoin);
	cleanup_broadcasts::<ArbitrumInstance>(ForeignChain::Arbitrum);
	cleanup_broadcasts::<SolanaInstance>(ForeignChain::Solana);
	cleanup_broadcasts::<AssethubInstance>(ForeignChain::Assethub);
	cleanup_broadcasts::<TronInstance>(ForeignChain::Tron);
	cleanup_broadcasts::<BscInstance>(ForeignChain::Bsc);
	apply_recoveries(transfers)?;
	replace_liability_wallets()?;
	if ethereum.contains(&records::redemption().reference.broadcast_id) {
		restore_redemption()?;
	}
	Ok(())
}

fn broadcast_fetches<I: 'static>(
	chain: ForeignChain,
	fetches: Vec<FetchAssetParams<TargetChainOf<Runtime, I>>>,
) -> Result<(), DispatchError>
where
	Runtime: ingress::Config<I>,
{
	use cf_traits::Broadcaster;
	if fetches.is_empty() {
		return Ok(())
	}
	let mut calls = <<Runtime as ingress::Config<I>>::ChainApiCall as AllBatch<_>>::new_unsigned(
		fetches,
		vec![],
	)
	.map_err(|error| {
		log::error!(target: LOG_TARGET, "fetch chain={chain:?} build_error={error:?}");
		DispatchError::Other("Unable to build recovery fetches")
	})?;
	ensure!(calls.len() == 1, "Expected one recovery fetch batch");
	let (call, _) = calls.pop().ok_or(DispatchError::Other("Missing recovery fetch batch"))?;
	let (id, request) =
		<<Runtime as ingress::Config<I>>::Broadcaster as Broadcaster<_>>::threshold_sign_and_broadcast(call);
	log::info!(target: LOG_TARGET, "fetch chain={chain:?} broadcast_id={id} signature_request={request}");
	Ok(())
}

fn migrate() -> Result<(), DispatchError> {
	with_storage_layer(|| {
		let Fetches { ethereum, tron } = fetches();
		apply_recovery()?;
		broadcast_fetches::<TronInstance>(ForeignChain::Tron, tron)?;
		broadcast_fetches::<EthereumInstance>(ForeignChain::Ethereum, ethereum)?;
		Ok(())
	})
}

pub struct Migration;

/// Only this migration records in-flight payouts, so any existing means it has already run.
fn should_run() -> bool {
	genesis_hashes::genesis_hash::<Runtime>() == genesis_hashes::BERGHAIN &&
		InFlightPayouts::<Runtime>::iter_keys().next().is_none()
}

#[cfg(feature = "try-runtime")]
#[derive(Encode, Decode)]
struct PreState {
	ethereum_fetch_expected: bool,
	tron_fetch_expected: bool,
	expected_payout_count: u64,
	ethereum_counter: BroadcastId,
	tron_counter: BroadcastId,
	aborted: Vec<(ForeignChain, BTreeSet<BroadcastId>)>,
	event_count: u32,
}

#[cfg(feature = "try-runtime")]
fn check_cleaned<I: 'static>(ids: &BTreeSet<BroadcastId>) -> Result<(), sp_runtime::TryRuntimeError>
where
	Runtime: broadcast::Config<I> + ingress::Config<I>,
{
	for id in ids {
		ensure!(
			!broadcast::AbortedBroadcasts::<Runtime, I>::get().contains(id) &&
				!broadcast::PendingBroadcasts::<Runtime, I>::get().contains(id) &&
				!broadcast::BroadcastBarriers::<Runtime, I>::get().contains(id),
			"Cleaned broadcast remains in an index"
		);
		ensure!(
			!broadcast::PendingApiCalls::<Runtime, I>::contains_key(id) &&
				!broadcast::AwaitingBroadcast::<Runtime, I>::contains_key(id) &&
				!broadcast::BroadcastAttemptCount::<Runtime, I>::contains_key(id) &&
				!broadcast::FailedBroadcasters::<Runtime, I>::contains_key(id) &&
				!broadcast::TransactionMetadata::<Runtime, I>::contains_key(id) &&
				!broadcast::BroadcastIdToTransactionOutIds::<Runtime, I>::contains_key(id) &&
				!ingress::BroadcastActions::<Runtime, I>::contains_key(id),
			"Cleaned broadcast retains per-ID state"
		);
	}
	ensure!(
		!broadcast::TransactionOutIdToBroadcastId::<Runtime, I>::iter_values()
			.any(|(id, _)| ids.contains(&id)),
		"Cleaned broadcast retains a transaction lookup"
	);
	ensure!(
		!broadcast::DelayedBroadcastRetryQueue::<Runtime, I>::iter_values()
			.flatten()
			.any(|id| ids.contains(&id)),
		"Cleaned broadcast remains queued for retry"
	);
	ensure!(
		!broadcast::Timeouts::<Runtime, I>::get()
			.iter()
			.any(|(_, id, _)| ids.contains(id)),
		"Cleaned broadcast retains a timeout"
	);
	ensure!(
		!ingress::FailedForeignChainCalls::<Runtime, I>::iter_values()
			.flatten()
			.any(|call| ids.contains(&call.broadcast_id)),
		"Cleaned broadcast retains a failed-call reference"
	);
	ensure!(
		!broadcast::IncomingKeyAndBroadcastId::<Runtime, I>::get()
			.is_some_and(|(_, id)| ids.contains(&id)),
		"Cleaned broadcast retains an incoming-key reference"
	);
	Ok(())
}

#[cfg(feature = "try-runtime")]
fn check_fetched<I: 'static>(
	counter_before: BroadcastId,
	fetch_expected: bool,
) -> Result<(), sp_runtime::TryRuntimeError>
where
	Runtime: broadcast::Config<I>,
	crate::RuntimeCall: frame_support::traits::IsSubType<broadcast::Call<Runtime, I>>,
{
	use frame_support::traits::IsSubType;
	let expected_calls = u32::from(fetch_expected);
	ensure!(
		counter_before.checked_add(expected_calls) ==
			Some(broadcast::BroadcastIdCounter::<Runtime, I>::get()),
		"Unexpected recovery fetch broadcast count"
	);
	// Ethereum and Tron both sign with the EVM key.
	let new_calls =
		pallet_cf_threshold_signature::RequestCallback::<Runtime, crate::EvmInstance>::iter_values(
		)
		.filter(|callback| {
			matches!(
				<crate::RuntimeCall as IsSubType<broadcast::Call<Runtime, I>>>::is_sub_type(callback),
				Some(broadcast::Call::on_signature_ready {
					broadcast_id, should_broadcast: true, ..
				}) if *broadcast_id > counter_before
			)
		})
		.count();
	ensure!(
		new_calls == expected_calls as usize,
		"Unexpected recovery fetch signing callback count"
	);
	Ok(())
}

impl OnRuntimeUpgrade for Migration {
	fn on_runtime_upgrade() -> Weight {
		if !should_run() {
			log::info!(target: LOG_TARGET, "Recovery not required");
			return <Runtime as frame_system::Config>::DbWeight::get().reads(2)
		}
		// The fetches' signing requests must reach the engines, but `on_initialize` clears CFE
		// events emitted before it.
		if let Err(error) =
			pallet_cf_cfe_interface::Pallet::<Runtime>::preserve_upgrade_events(migrate)
		{
			log::error!(target: LOG_TARGET, "Recovery cleanup rolled back: {error:?}");
		}
		// Temporary budget: leave headroom for the other runtime-upgrade hooks.
		<Runtime as frame_system::Config>::BlockWeights::get()
			.max_block
			.saturating_div(4)
			.saturating_mul(3)
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, sp_runtime::TryRuntimeError> {
		if !should_run() {
			return Ok(None::<PreState>.encode())
		}
		// Restored LP withdrawals are credited to free balances, which only the incident
		// recovery's sweep turns into recovery balances.
		ensure!(
			pallet_cf_asset_balances::RecoveryBalances::<Runtime>::iter_keys()
				.next()
				.is_none(),
			"Recovery must run before the incident recovery sweep"
		);
		let expected_payout_count = (InFlightPayouts::<Runtime>::iter_keys().count() as u64)
			.saturating_add(
				recovery_transfers()
					.into_iter()
					.filter(|transfer| {
						matches!(
							transfer.source,
							RecoverySource::Swap { .. } | RecoverySource::RejectedDeposit { .. }
						)
					})
					.count() as u64,
			);
		let fetches = fetches();
		let aborted = vec![
			(
				ForeignChain::Ethereum,
				broadcast::AbortedBroadcasts::<Runtime, EthereumInstance>::get(),
			),
			(
				ForeignChain::Bitcoin,
				broadcast::AbortedBroadcasts::<Runtime, BitcoinInstance>::get(),
			),
			(
				ForeignChain::Arbitrum,
				broadcast::AbortedBroadcasts::<Runtime, ArbitrumInstance>::get(),
			),
			(ForeignChain::Solana, broadcast::AbortedBroadcasts::<Runtime, SolanaInstance>::get()),
			(
				ForeignChain::Assethub,
				broadcast::AbortedBroadcasts::<Runtime, AssethubInstance>::get(),
			),
			(ForeignChain::Tron, broadcast::AbortedBroadcasts::<Runtime, TronInstance>::get()),
			(ForeignChain::Bsc, broadcast::AbortedBroadcasts::<Runtime, BscInstance>::get()),
		];
		Ok(Some(PreState {
			ethereum_fetch_expected: !fetches.ethereum.is_empty(),
			tron_fetch_expected: !fetches.tron.is_empty(),
			expected_payout_count,
			ethereum_counter: broadcast::BroadcastIdCounter::<Runtime, EthereumInstance>::get(),
			tron_counter: broadcast::BroadcastIdCounter::<Runtime, TronInstance>::get(),
			aborted,
			event_count: frame_system::Pallet::<Runtime>::event_count(),
		})
		.encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
		let before = Option::<PreState>::decode(&mut state.as_slice())
			.map_err(|_| DispatchError::Other("Invalid recovery pre-upgrade state"))?;
		if let Some(before) = before {
			for (chain, ids) in before.aborted {
				match chain {
					ForeignChain::Ethereum => check_cleaned::<EthereumInstance>(&ids)?,
					ForeignChain::Bitcoin => check_cleaned::<BitcoinInstance>(&ids)?,
					ForeignChain::Polkadot => {},
					ForeignChain::Arbitrum => check_cleaned::<ArbitrumInstance>(&ids)?,
					ForeignChain::Solana => check_cleaned::<SolanaInstance>(&ids)?,
					ForeignChain::Assethub => check_cleaned::<AssethubInstance>(&ids)?,
					ForeignChain::Tron => check_cleaned::<TronInstance>(&ids)?,
					ForeignChain::Bsc => check_cleaned::<BscInstance>(&ids)?,
				}
			}
			check_fetched::<EthereumInstance>(
				before.ethereum_counter,
				before.ethereum_fetch_expected,
			)?;
			check_fetched::<TronInstance>(before.tron_counter, before.tron_fetch_expected)?;
			ensure!(
				InFlightPayouts::<Runtime>::iter_keys().count() as u64 ==
					before.expected_payout_count,
				"Unexpected in-flight payout count"
			);
			for (chain, address) in WALLET_CHAINS {
				let liabilities =
					pallet_cf_asset_balances::Liabilities::<Runtime>::get(chain.gas_asset());
				ensure!(
					records::wallet_replacements().iter().all(|(old, _)| {
						!liabilities.contains_key(
							&pallet_cf_asset_balances::ExternalOwner::Account(address(*old)),
						)
					}),
					"Replaced wallet is still owed a liability"
				);
			}
			for (index, record) in frame_system::Pallet::<Runtime>::read_events_no_consensus()
				.enumerate()
				.skip(before.event_count as usize)
			{
				match record.event {
					crate::RuntimeEvent::AssetBalances(
						pallet_cf_asset_balances::Event::InFlightPayoutRecorded {
							payout_id,
							asset,
							amount,
							source,
							reference,
						},
					) => {
						log::debug!(target: "runtime::recovery::events", "event_index={index} event=InFlightPayoutRecorded payout_id={payout_id} asset={asset:?} amount={amount} source={source:?} reference={reference:?} payout={:?}", InFlightPayouts::<Runtime>::get(payout_id));
					},
					crate::RuntimeEvent::AssetBalances(
						pallet_cf_asset_balances::Event::RecoveryBalanceRestored {
							asset,
							amount,
							destination,
							source,
							reference,
						},
					) => {
						log::debug!(target: "runtime::recovery::events", "event_index={index} event=RecoveryBalanceRestored asset={asset:?} amount={amount} destination={destination:?} source={source:?} reference={reference:?}");
					},
					crate::RuntimeEvent::AssetBalances(
						pallet_cf_asset_balances::Event::RecoveryRedemptionRestored {
							account_id,
							amount,
							reference,
						},
					) => {
						log::debug!(target: "runtime::recovery::events", "event_index={index} event=RecoveryRedemptionRestored account_id={account_id:?} amount={amount} reference={reference:?}");
					},
					crate::RuntimeEvent::AssetBalances(
						pallet_cf_asset_balances::Event::AccountCredited {
							account_id,
							asset,
							amount_credited,
							new_balance,
						},
					) => {
						log::debug!(target: "runtime::recovery::events", "event_index={index} event=AccountCredited account_id={account_id:?} asset={asset:?} amount_credited={amount_credited} new_balance={new_balance}");
					},
					crate::RuntimeEvent::Funding(pallet_cf_funding::Event::RedemptionExpired {
						account_id,
						tx_hash,
					}) => {
						log::debug!(target: "runtime::recovery::events", "event_index={index} event=RedemptionExpired account_id={account_id:?} tx_hash={tx_hash:?}");
					},
					_ => {},
				}
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests;
