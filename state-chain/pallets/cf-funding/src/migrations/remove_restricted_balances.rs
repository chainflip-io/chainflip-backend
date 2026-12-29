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

use crate::{Config, PendingRedemptionInfo, PendingRedemptions};
use frame_support::{
	traits::{Get, UncheckedOnRuntimeUpgrade},
	weights::Weight,
};
use sp_std::marker::PhantomData;

#[cfg(feature = "try-runtime")]
use codec::{Decode, Encode};
#[cfg(feature = "try-runtime")]
use frame_support::pallet_prelude::DispatchError;
#[cfg(feature = "try-runtime")]
use sp_std::{collections::btree_map::BTreeMap, vec::Vec};

mod old {
	use crate::{AccountId, Config, EthereumAddress, FlipBalance, Pallet};
	use codec::{Decode, Encode};
	use frame_support::{pallet_prelude::ValueQuery, storage_alias, Blake2_128Concat};
	use sp_std::collections::btree_map::BTreeMap;

	#[derive(Encode, Decode)]
	pub struct PendingRedemptionInfo<FlipBalance> {
		pub total: FlipBalance,
		pub restricted: FlipBalance,
		pub redeem_address: EthereumAddress,
	}

	#[cfg(any(test, feature = "try-runtime"))]
	#[storage_alias]
	pub type PendingRedemptions<T: Config> = StorageMap<
		Pallet<T>,
		Blake2_128Concat,
		AccountId<T>,
		PendingRedemptionInfo<FlipBalance<T>>,
	>;

	#[storage_alias]
	pub type RestrictedAddresses<T: Config> =
		StorageMap<Pallet<T>, Blake2_128Concat, EthereumAddress, ()>;

	#[storage_alias]
	pub type RestrictedBalances<T: Config> = StorageMap<
		Pallet<T>,
		Blake2_128Concat,
		AccountId<T>,
		BTreeMap<EthereumAddress, FlipBalance<T>>,
		ValueQuery,
	>;
}

pub struct Migration<T>(PhantomData<T>);

impl<T: Config> UncheckedOnRuntimeUpgrade for Migration<T> {
	fn on_runtime_upgrade() -> Weight {
		let removed = old::RestrictedAddresses::<T>::clear(u32::MAX, None).unique +
			old::RestrictedBalances::<T>::clear(u32::MAX, None).unique;

		let mut translated = 0u32;
		PendingRedemptions::<T>::translate_values(
			|old::PendingRedemptionInfo { total, redeem_address, .. }| {
				translated += 1;
				Some(PendingRedemptionInfo { total, redeem_address })
			},
		);

		let touched = removed.saturating_add(translated).into();
		T::DbWeight::get().reads_writes(touched, touched)
	}

	#[cfg(feature = "try-runtime")]
	fn pre_upgrade() -> Result<Vec<u8>, DispatchError> {
		Ok(old::PendingRedemptions::<T>::iter()
			.map(|(account_id, info)| (account_id, (info.total, info.redeem_address)))
			.collect::<BTreeMap<_, _>>()
			.encode())
	}

	#[cfg(feature = "try-runtime")]
	fn post_upgrade(state: Vec<u8>) -> Result<(), DispatchError> {
		let expected = BTreeMap::<
			crate::AccountId<T>,
			(crate::FlipBalance<T>, crate::EthereumAddress),
		>::decode(&mut &state[..])
		.map_err(|_| "Failed to decode the pre-upgrade pending redemptions")?;

		frame_support::ensure!(
			PendingRedemptions::<T>::iter()
				.map(|(account_id, info)| (account_id, (info.total, info.redeem_address)))
				.collect::<BTreeMap<_, _>>() ==
				expected,
			"Pending redemptions should be preserved"
		);
		frame_support::ensure!(
			old::RestrictedAddresses::<T>::iter_keys().next().is_none() &&
				old::RestrictedBalances::<T>::iter_keys().next().is_none(),
			"Restricted addresses and balances should have been removed"
		);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		mock::{new_test_ext, Test, ALICE, BOB},
		EthereumAddress,
	};
	use sp_std::collections::btree_map::BTreeMap;

	#[test]
	fn removes_restrictions_and_preserves_pending_redemptions() {
		new_test_ext().execute_with(|| {
			const ADDRESS_1: EthereumAddress = EthereumAddress::repeat_byte(1);
			const ADDRESS_2: EthereumAddress = EthereumAddress::repeat_byte(2);

			old::RestrictedAddresses::<Test>::insert(ADDRESS_1, ());
			old::RestrictedBalances::<Test>::insert(ALICE, BTreeMap::from([(ADDRESS_1, 100)]));
			old::RestrictedBalances::<Test>::insert(BOB, BTreeMap::<EthereumAddress, u128>::new());
			old::PendingRedemptions::<Test>::insert(
				ALICE,
				old::PendingRedemptionInfo { total: 50, restricted: 40, redeem_address: ADDRESS_1 },
			);
			old::PendingRedemptions::<Test>::insert(
				BOB,
				old::PendingRedemptionInfo { total: 70, restricted: 0, redeem_address: ADDRESS_2 },
			);

			#[cfg(feature = "try-runtime")]
			let state = Migration::<Test>::pre_upgrade().unwrap();
			Migration::<Test>::on_runtime_upgrade();
			#[cfg(feature = "try-runtime")]
			Migration::<Test>::post_upgrade(state).unwrap();

			assert!(old::RestrictedAddresses::<Test>::iter_keys().next().is_none());
			assert!(old::RestrictedBalances::<Test>::iter_keys().next().is_none());
			assert_eq!(
				PendingRedemptions::<Test>::get(ALICE),
				Some(PendingRedemptionInfo { total: 50, redeem_address: ADDRESS_1 })
			);
			assert_eq!(
				PendingRedemptions::<Test>::get(BOB),
				Some(PendingRedemptionInfo { total: 70, redeem_address: ADDRESS_2 })
			);
		});
	}
}
