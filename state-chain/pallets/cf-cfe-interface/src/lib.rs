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

mod benchmarking;
pub mod migrations;
mod weights;

pub use weights::PalletWeight;
use weights::WeightInfo;

use cf_chains::{
	btc::BitcoinCrypto, dot::PolkadotCrypto, evm::EvmCrypto, sol::SolanaCrypto, Arbitrum, Assethub,
	Bitcoin, Bsc, Ethereum, Polkadot, Solana, Tron,
};
use cf_primitives::{Ed25519PublicKey, Ipv6Addr, Port};
use cf_traits::{CfeBroadcastRequest, CfeMultisigRequest, CfePeerRegistration, Chainflip};
use frame_support::{
	pallet_prelude::Hooks,
	storage::types::{StorageValue, ValueQuery},
	traits::{Get, StorageVersion},
};
use frame_system::pallet_prelude::*;
pub use pallet::*;
use sp_std::vec::Vec;

pub const STORAGE_VERSION_U16: u16 = 0;
pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(STORAGE_VERSION_U16);

pub type EventId = u64;

pub type CfeEvent<T> = cfe_events::CfeEvent<<T as Chainflip>::ValidatorId>;
pub type ThresholdSignatureRequest<T, C> =
	cfe_events::ThresholdSignatureRequest<<T as Chainflip>::ValidatorId, C>;
pub type KeyHandoverRequest<T, C> =
	cfe_events::KeyHandoverRequest<<T as Chainflip>::ValidatorId, C>;
pub type KeygenRequest<T> = cfe_events::KeygenRequest<<T as Chainflip>::ValidatorId>;
pub type TxBroadcastRequest<T, C> =
	cfe_events::TxBroadcastRequest<<T as Chainflip>::ValidatorId, C>;

#[frame_support::pallet]
pub mod pallet {

	use cf_traits::Chainflip;

	use super::*;

	#[pallet::pallet]
	#[pallet::storage_version(STORAGE_VERSION)]
	pub struct Pallet<T>(_);

	#[pallet::config]
	#[pallet::disable_frame_system_supertrait_check]
	pub trait Config: Chainflip {
		type WeightInfo: WeightInfo;
	}

	#[pallet::storage]
	#[pallet::getter(fn get_cfe_events)]
	#[pallet::unbounded]
	pub type CfeEvents<T: Config> = StorageValue<_, Vec<CfeEvent<T>>, ValueQuery>;

	/// Events emitted by runtime-upgrade migrations. Migrations run before `on_initialize` in the
	/// same block, so events they append to [`CfeEvents`] would be cleared before the engines
	/// see them. Migrations park them here instead (see [`Pallet::preserve_upgrade_events`]) and
	/// `on_initialize` publishes them.
	#[pallet::storage]
	#[pallet::unbounded]
	pub type RuntimeUpgradeEvents<T: Config> = StorageValue<_, Vec<CfeEvent<T>>, ValueQuery>;

	#[pallet::hooks]
	impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
		fn on_initialize(_block_number: BlockNumberFor<T>) -> frame_support::weights::Weight {
			CfeEvents::<T>::kill();
			let upgrade_events = RuntimeUpgradeEvents::<T>::take();
			if !upgrade_events.is_empty() {
				CfeEvents::<T>::put(upgrade_events);
			}

			T::WeightInfo::clear_events().saturating_add(T::DbWeight::get().reads(1))
		}
	}
}

impl<T: Config> Pallet<T> {
	/// Runs a migration step so that the CFE events it emits reach the engines.
	///
	/// Only events appended by `f` are moved: anything already in [`CfeEvents`] is left for
	/// `on_initialize` to clear as usual, since replaying the previous block's events would make
	/// the engines act on them twice.
	pub fn preserve_upgrade_events<R>(f: impl FnOnce() -> R) -> R {
		let existing = CfeEvents::<T>::decode_len().unwrap_or_default();
		let result = f();
		let mut events = CfeEvents::<T>::get();
		if events.len() > existing {
			let emitted = events.split_off(existing);
			if events.is_empty() {
				CfeEvents::<T>::kill();
			} else {
				CfeEvents::<T>::put(events);
			}
			RuntimeUpgradeEvents::<T>::mutate(|preserved| preserved.extend(emitted));
		}
		result
	}
}

impl<T: Config> CfeMultisigRequest<T, EvmCrypto> for Pallet<T> {
	fn keygen_request(req: KeygenRequest<T>) {
		CfeEvents::<T>::append(CfeEvent::<T>::EvmKeygenRequest(req))
	}

	fn signature_request(req: ThresholdSignatureRequest<T, EvmCrypto>) {
		CfeEvents::<T>::append(CfeEvent::<T>::EvmThresholdSignatureRequest(req))
	}
}

impl<T: Config> CfeMultisigRequest<T, BitcoinCrypto> for Pallet<T> {
	fn keygen_request(req: KeygenRequest<T>) {
		CfeEvents::<T>::append(CfeEvent::<T>::BtcKeygenRequest(req))
	}

	fn signature_request(req: ThresholdSignatureRequest<T, BitcoinCrypto>) {
		CfeEvents::<T>::append(CfeEvent::<T>::BtcThresholdSignatureRequest(req))
	}

	fn key_handover_request(req: KeyHandoverRequest<T, BitcoinCrypto>) {
		CfeEvents::<T>::append(CfeEvent::<T>::BtcKeyHandoverRequest(req))
	}
}

impl<T: Config> CfeMultisigRequest<T, PolkadotCrypto> for Pallet<T> {
	fn keygen_request(req: KeygenRequest<T>) {
		CfeEvents::<T>::append(CfeEvent::<T>::DotKeygenRequest(req))
	}

	fn signature_request(req: ThresholdSignatureRequest<T, PolkadotCrypto>) {
		CfeEvents::<T>::append(CfeEvent::<T>::DotThresholdSignatureRequest(req))
	}
}

impl<T: Config> CfeMultisigRequest<T, SolanaCrypto> for Pallet<T> {
	fn keygen_request(req: KeygenRequest<T>) {
		CfeEvents::<T>::append(CfeEvent::<T>::SolKeygenRequest(req))
	}

	fn signature_request(req: ThresholdSignatureRequest<T, SolanaCrypto>) {
		CfeEvents::<T>::append(CfeEvent::<T>::SolThresholdSignatureRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Polkadot> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Polkadot>) {
		CfeEvents::<T>::append(CfeEvent::<T>::DotTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Bitcoin> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Bitcoin>) {
		CfeEvents::<T>::append(CfeEvent::<T>::BtcTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Ethereum> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Ethereum>) {
		CfeEvents::<T>::append(CfeEvent::<T>::EthTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Arbitrum> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Arbitrum>) {
		CfeEvents::<T>::append(CfeEvent::<T>::ArbTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Bsc> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Bsc>) {
		CfeEvents::<T>::append(CfeEvent::<T>::BscTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Solana> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Solana>) {
		CfeEvents::<T>::append(CfeEvent::<T>::SolTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Assethub> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Assethub>) {
		CfeEvents::<T>::append(CfeEvent::<T>::HubTxBroadcastRequest(req))
	}
}

impl<T: Config> CfeBroadcastRequest<T, Tron> for Pallet<T> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T, Tron>) {
		CfeEvents::<T>::append(CfeEvent::<T>::TronTxBroadcastRequest(req))
	}
}

impl<T: Config> CfePeerRegistration<T> for Pallet<T> {
	fn peer_registered(
		account_id: T::ValidatorId,
		pubkey: Ed25519PublicKey,
		port: Port,
		ip: Ipv6Addr,
	) {
		CfeEvents::<T>::append(CfeEvent::<T>::PeerIdRegistered { account_id, pubkey, port, ip })
	}

	fn peer_deregistered(account_id: T::ValidatorId, pubkey: Ed25519PublicKey) {
		CfeEvents::<T>::append(CfeEvent::<T>::PeerIdDeregistered { account_id, pubkey })
	}
}
