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

#![cfg_attr(not(feature = "std"), no_std)]
#![feature(generic_const_items)]

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

use cf_core_definitions::{protocol::server_process_message, SingleValue};
use cf_core_statechain_protocols::statechain_multisigner_protocol_v1::{
	self, StatechainMultisignerProtocolV1,
};
use cf_primitives::frame_storage::{ConstReference, FrameStorage, StorageReference};
use cf_traits::{AccountRoleRegistry, Chainflip};
use frame_support::{pallet_prelude::*, traits::OnKilledAccount};
use frame_system::pallet_prelude::*;
pub use pallet::*;

pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(0);

#[frame_support::pallet]
pub mod pallet {

	use cf_core_definitions::{BasicTypes, ProtocolVersionRange};

	use super::*;

	#[pallet::pallet]
	#[pallet::without_storage_info]
	#[pallet::storage_version(STORAGE_VERSION)]
	pub struct Pallet<T>(_);

	#[pallet::config]
	#[pallet::disable_frame_system_supertrait_check]
	pub trait Config: Chainflip {
		/// The number of blocks within which signer liveness is checked.
		#[pallet::constant]
		type SignerHeartbeatBlockInterval: Get<BlockNumberFor<Self>>;
	}

	#[pallet::storage]
	pub type SupportedStatechainMultisignerProtocolVersions<T: Config> =
		StorageValue<_, ProtocolVersionRange, OptionQuery>;

	#[pallet::storage]
	pub type MultisignerHeartbeats<T: Config> =
		StorageMap<_, Identity, T::AccountId, BlockNumberFor<T>, OptionQuery>;

	/// Signer version.
	#[pallet::storage]
	pub type MultisignerVersions<T: Config> =
		StorageMap<_, Identity, T::AccountId, cf_core_definitions::SemVer, OptionQuery>;

	#[pallet::storage]
	pub type MultisignerKeysets<T: Config> = StorageMap<
		_,
		Identity,
		T::AccountId,
		statechain_multisigner_protocol_v1::Keyset,
		OptionQuery,
	>;

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		#[pallet::call_index(0)]
		#[pallet::weight(Weight::zero())]
		pub fn submit_multisigner_message_v1(
			origin: OriginFor<T>,
			message: statechain_multisigner_protocol_v1::ToStatechain<ConfiguredStatechainTypes<T>>,
		) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			let mut shared_state = STATECHAIN_MULTISIGNER_PROTOCOL_V1_STATE;
			shared_state.current_request = SingleValue(Some(todo!()));
			let server = todo!();

			// let account_id = wire_types::AccountId32::from_wire_variant(account_id);

			let messages = server_process_message::<
				StatechainMultisignerProtocolV1<ConfiguredStatechainTypes<T>>,
				FrameStorage,
			>(&account_id, &(), message, &mut shared_state, server);

			// ToStatechain::process(account_id, message, &mut state);
			// let message = StatechainSignerProtocolV1::server(&state, todo!());
			// ToSigner::process((), message, &mut state);

			// let shared_state = statechain_signer_protocol_v1::State::<FrameStorage> {
			// 	heartbeat: storage_map_ref::<
			// 		T::AccountId,
			// 		BlockNumberFor<T>,
			// 		pallet::SignerHeartbeats<T>,
			// 	>(),
			// 	version: todo!(),
			// 	keys: todo!(),
			// 	heartbeat_block_interval: todo!(),
			// 	current_request: SingleValue(account_id),
			// };

			Ok(())
		}
	}

	pub struct ConfiguredStatechainTypes<T: Config>(sp_std::marker::PhantomData<T>);
	impl<T: Config> BasicTypes for ConfiguredStatechainTypes<T> {
		type AccountId = T::AccountId;
		type BlockNumber = BlockNumberFor<T>;
		type ValidatorId = T::ValidatorId;
		type BlockHash = u8;
	}

	const STATECHAIN_MULTISIGNER_PROTOCOL_V1_STATE<T: Config>: statechain_multisigner_protocol_v1::State<ConfiguredStatechainTypes<T>, FrameStorage> =
		statechain_multisigner_protocol_v1::State {
			heartbeat: StorageReference::<pallet::MultisignerHeartbeats<T>>::as_map(),
			version: StorageReference::<pallet::MultisignerVersions<T>>::as_map(),
			keys: StorageReference::<pallet::MultisignerKeysets<T>>::as_map(),
			heartbeat_block_interval: ConstReference::<T::SignerHeartbeatBlockInterval>::as_single(),
			current_request: SingleValue(None),
		};
}

impl<T: Config> OnKilledAccount<T::AccountId> for Pallet<T> {
	fn on_killed_account(account_id: &T::AccountId) {
		MultisignerHeartbeats::<T>::remove(account_id);
		MultisignerVersions::<T>::remove(account_id);
		MultisignerKeysets::<T>::remove(account_id);
	}
}
