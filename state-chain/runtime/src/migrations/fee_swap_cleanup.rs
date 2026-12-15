// Copyright 2026 Chainflip Labs GmbH
// SPDX-License-Identifier: Apache-2.0

//! Discard protocol fee swaps without changing user swaps or balances.

use crate::Runtime;
use cf_runtime_utilities::genesis_hashes;
use frame_support::{traits::OnRuntimeUpgrade, weights::Weight};
#[cfg(feature = "try-runtime")]
use {
	codec::{Decode, Encode},
	pallet_cf_swapping::migrations::{fee_swap_cleanup_state, FeeSwapCleanupState},
	sp_runtime::DispatchError,
	sp_std::vec::Vec,
};

pub struct Migration;

impl OnRuntimeUpgrade for Migration {
	fn on_runtime_upgrade() -> Weight {
		if genesis_hashes::genesis_hash::<Runtime>() != genesis_hashes::BERGHAIN {
			return <Runtime as frame_system::Config>::DbWeight::get().reads(1)
		}
		let (requests, scheduled) = pallet_cf_swapping::migrations::discard_fee_swaps::<Runtime>();
		log::info!(target: "runtime::fee_swap_cleanup", "discarded fee swaps requests={requests} scheduled={scheduled}");
		// Temporary budget pending measured weights.
		<Runtime as frame_system::Config>::BlockWeights::get()
			.max_block
			.saturating_div(100)
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, sp_runtime::TryRuntimeError> {
		if genesis_hashes::genesis_hash::<Runtime>() != genesis_hashes::BERGHAIN {
			return Ok(None::<FeeSwapCleanupState>.encode())
		}
		Ok(Some(fee_swap_cleanup_state::<Runtime>()).encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
		let before = Option::<FeeSwapCleanupState>::decode(&mut state.as_slice())
			.map_err(|_| DispatchError::Other("Invalid fee-swap cleanup pre-upgrade state"))?;
		if let Some(before) = before {
			let after = fee_swap_cleanup_state::<Runtime>();
			frame_support::ensure!(
				after.fee_requests == 0,
				"Fee swap requests remain after cleanup"
			);
			frame_support::ensure!(
				after.non_fee_requests == before.non_fee_requests,
				"Non-fee request count changed during cleanup"
			);
			frame_support::ensure!(
				after.non_fee_swaps == before.non_fee_swaps,
				"Non-fee scheduled swap count changed during cleanup"
			);
			frame_support::ensure!(
				after.non_fee_hash == before.non_fee_hash,
				"Non-fee requests or scheduled swaps changed during cleanup"
			);
		}
		Ok(())
	}
}
