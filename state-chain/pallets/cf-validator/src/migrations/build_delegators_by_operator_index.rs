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

//! Backfills the `DelegatorsByOperator` reverse index from `DelegationChoice`.

use crate::{Config, DelegationChoice, DelegatorsByOperator};
use frame_support::{
	pallet_prelude::Weight,
	traits::{Get, UncheckedOnRuntimeUpgrade},
};
use sp_std::marker::PhantomData;

#[cfg(feature = "try-runtime")]
use codec::{Decode, Encode};
#[cfg(feature = "try-runtime")]
use frame_support::pallet_prelude::DispatchError;
#[cfg(feature = "try-runtime")]
use sp_std::vec::Vec;

pub struct Migration<T>(PhantomData<T>);

impl<T: Config> UncheckedOnRuntimeUpgrade for Migration<T> {
	fn on_runtime_upgrade() -> Weight {
		let mut count: u64 = 0;
		for (delegator, (operator, _)) in DelegationChoice::<T>::iter() {
			DelegatorsByOperator::<T>::insert(operator, delegator, ());
			count += 1;
		}
		T::DbWeight::get().reads_writes(count, count)
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, DispatchError> {
		frame_support::ensure!(
			DelegatorsByOperator::<T>::iter_keys().next().is_none(),
			"DelegatorsByOperator should be empty before the migration"
		);
		Ok((DelegationChoice::<T>::iter_keys().count() as u64).encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), DispatchError> {
		let expected: u64 =
			Decode::decode(&mut &state[..]).map_err(|_| "failed to decode pre_upgrade state")?;

		frame_support::ensure!(
			DelegatorsByOperator::<T>::iter_keys().count() as u64 == expected,
			"DelegatorsByOperator size should match DelegationChoice"
		);
		<crate::Pallet<T> as frame_support::traits::Hooks<_>>::try_state(
			frame_system::Pallet::<T>::block_number(),
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::mock::{new_test_ext, Test, ALICE, BOB};

	#[test]
	fn builds_index_from_delegation_choice() {
		const CHARLIE: u64 = 1_001;
		const DAVE: u64 = 1_002;

		new_test_ext().execute_with(|| {
			DelegationChoice::<Test>::insert(CHARLIE, (ALICE, 1_000));
			DelegationChoice::<Test>::insert(DAVE, (BOB, 2_000));

			#[cfg(feature = "try-runtime")]
			let state = Migration::<Test>::pre_upgrade().unwrap();

			Migration::<Test>::on_runtime_upgrade();

			#[cfg(feature = "try-runtime")]
			Migration::<Test>::post_upgrade(state).unwrap();

			assert_eq!(
				DelegatorsByOperator::<Test>::iter()
					.collect::<sp_std::collections::btree_set::BTreeSet<_>>(),
				[(ALICE, CHARLIE, ()), (BOB, DAVE, ())].into_iter().collect()
			);
		});
	}
}
