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

use crate::{
	Config, Event, Pallet, ScheduledSwaps, SwapFailureReason, SwapRequestCompletionReason,
	SwapRequestState, SwapRequests, STORAGE_VERSION_U16,
};

use cf_runtime_utilities::PlaceholderMigration;
use sp_std::collections::btree_set::BTreeSet;

/// Discard protocol fee requests and executions without refunding collected fees.
pub fn discard_fee_swaps<T: Config>() -> (usize, usize) {
	let requests: BTreeSet<_> = SwapRequests::<T>::iter()
		.filter_map(|(id, request)| {
			matches!(
				request.state,
				SwapRequestState::NetworkFee | SwapRequestState::IngressEgressFee
			)
			.then_some(id)
		})
		.collect();
	if requests.is_empty() {
		return (0, 0)
	}
	let mut removed_swaps = 0;
	ScheduledSwaps::<T>::mutate_exists(|scheduled| {
		if let Some(swaps) = scheduled {
			let previous_len = swaps.len();
			swaps.retain(|_, swap| {
				if requests.contains(&swap.swap_request_id) {
					Pallet::<T>::deposit_event(Event::<T>::SwapAborted {
						swap_id: swap.swap_id,
						reason: SwapFailureReason::SafeModeActive,
					});
					false
				} else {
					true
				}
			});
			removed_swaps = previous_len.saturating_sub(swaps.len());
			if swaps.is_empty() {
				*scheduled = None;
			}
		}
	});
	for id in &requests {
		SwapRequests::<T>::remove(id);
		Pallet::<T>::deposit_event(Event::<T>::SwapRequestCompleted {
			swap_request_id: *id,
			reason: SwapRequestCompletionReason::Aborted,
		});
	}
	(requests.len(), removed_swaps)
}

#[cfg(feature = "try-runtime")]
#[derive(codec::Encode, codec::Decode)]
pub struct FeeSwapCleanupState {
	pub fee_requests: u64,
	pub non_fee_requests: u64,
	pub non_fee_swaps: u64,
	pub non_fee_hash: [u8; 32],
}

#[cfg(feature = "try-runtime")]
pub fn fee_swap_cleanup_state<T: Config>() -> FeeSwapCleanupState {
	use frame_support::Hashable;
	use sp_std::collections::btree_map::BTreeMap;

	let mut fee_requests = BTreeSet::new();
	let mut non_fee_requests = BTreeMap::new();
	for (id, request) in SwapRequests::<T>::iter() {
		if matches!(
			request.state,
			SwapRequestState::NetworkFee | SwapRequestState::IngressEgressFee
		) {
			fee_requests.insert(id);
		} else {
			non_fee_requests.insert(id, request);
		}
	}
	let non_fee_swaps: BTreeMap<_, _> = ScheduledSwaps::<T>::get()
		.into_iter()
		.filter(|(_, swap)| !fee_requests.contains(&swap.swap_request_id))
		.collect();
	FeeSwapCleanupState {
		fee_requests: fee_requests.len() as u64,
		non_fee_requests: non_fee_requests.len() as u64,
		non_fee_swaps: non_fee_swaps.len() as u64,
		non_fee_hash: (non_fee_requests, non_fee_swaps).blake2_256(),
	}
}

pub type PalletMigration<T> = (PlaceholderMigration<{ STORAGE_VERSION_U16 }, Pallet<T>>,);

#[cfg(test)]
const _: u16 =
	<PalletMigration<crate::mock::Test> as cf_runtime_utilities::MigrationSequence>::FROM;
