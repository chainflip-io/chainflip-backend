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

use frame_support::{
	storage::unhashed, traits::OnRuntimeUpgrade, weights::Weight, StorageHasher, Twox128,
};

#[cfg(feature = "try-runtime")]
use sp_runtime::TryRuntimeError;
#[cfg(feature = "try-runtime")]
use sp_std::vec::Vec;

/// Clears the storage orphaned by removing the witnesser pallet from the runtime.
///
/// A single unbounded `clear_prefix` is safe: the pallet's maps are empty on all networks, leaving
/// only a handful of `StorageValue`s.
pub struct RemoveWitnesserStorage;

impl OnRuntimeUpgrade for RemoveWitnesserStorage {
	fn on_runtime_upgrade() -> Weight {
		let _ = unhashed::clear_prefix(&Twox128::hash(b"Witnesser"), None, None);

		Weight::zero()
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(_state: Vec<u8>) -> Result<(), TryRuntimeError> {
		frame_support::ensure!(
			!unhashed::contains_prefixed_key(&Twox128::hash(b"Witnesser")),
			"Witnesser storage prefix not cleared"
		);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use frame_support::{pallet_prelude::*, storage_alias};

	#[storage_alias]
	type EpochsToCull = StorageValue<Witnesser, Vec<u32>, ValueQuery>;

	#[storage_alias]
	type Votes = StorageDoubleMap<Witnesser, Twox64Concat, u32, Identity, [u8; 32], Vec<u8>>;

	#[test]
	fn clears_only_witnesser_storage() {
		sp_io::TestExternalities::default().execute_with(|| {
			EpochsToCull::put(vec![1, 2]);
			Votes::insert(1, [1; 32], vec![0xff]);
			crate::System::set_block_number(5);

			RemoveWitnesserStorage::on_runtime_upgrade();

			assert!(!unhashed::contains_prefixed_key(&Twox128::hash(b"Witnesser")));
			assert_eq!(crate::System::block_number(), 5);
		});
	}
}
