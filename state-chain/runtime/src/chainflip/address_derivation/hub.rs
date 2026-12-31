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

use crate::Environment;
use cf_chains::{
	address::{AddressDerivationApi, AddressDerivationError},
	hub::{calculate_derived_address, FIRST_CCM_ACCOUNT_ID},
	Assethub, Chain,
};
use cf_primitives::ChannelId;

use super::AddressDerivation;

impl AddressDerivationApi<Assethub> for AddressDerivation {
	fn generate_address(
		_source_asset: <Assethub as Chain>::ChainAsset,
		channel_id: ChannelId,
	) -> Result<<Assethub as Chain>::ChainAccount, AddressDerivationError> {
		if channel_id >= FIRST_CCM_ACCOUNT_ID {
			return Err(AddressDerivationError::AssethubChannelIdTooLarge)
		}

		let master_account = Environment::assethub_vault_account()
			.ok_or(AddressDerivationError::MissingAssethubVault)?;

		Ok(calculate_derived_address(master_account, channel_id))
	}

	fn generate_address_and_state(
		source_asset: <Assethub as Chain>::ChainAsset,
		channel_id: ChannelId,
	) -> Result<
		(<Assethub as Chain>::ChainAccount, <Assethub as Chain>::DepositChannelState),
		AddressDerivationError,
	> {
		Ok((
			<Self as AddressDerivationApi<Assethub>>::generate_address(source_asset, channel_id)?,
			Default::default(),
		))
	}
}

#[cfg(test)]
mod test {
	use super::*;
	use crate::Runtime;
	use cf_chains::dot::PolkadotAccountId;
	use cf_primitives::chains::assets::hub;
	use frame_support::sp_runtime::app_crypto::Ss58Codec;
	use pallet_cf_environment::AssethubVaultAccountId;

	#[test]
	fn single_layer() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			let (account_id, address_format) =
				sp_runtime::AccountId32::from_ss58check_with_version(
					"15uPkKV7SsNXxw5VCu3LgnuaR5uSZ4QMyzxnLfDFE9J5nni9",
				)
				.unwrap();
			AssethubVaultAccountId::<Runtime>::put(PolkadotAccountId::from_aliased(
				*account_id.as_ref(),
			));

			assert_eq!(
				"12AeXofJkQErqQuiJmJapqwS4KiAZXBhAYoj9HZ2sYo36mRg",
				sp_runtime::AccountId32::new(
					*<AddressDerivation as AddressDerivationApi<Assethub>>::generate_address(
						hub::Asset::HubUsdc,
						6259
					)
					.unwrap()
					.aliased_ref()
				)
				.to_ss58check_with_version(address_format),
			);
		});
	}

	#[test]
	fn four_layers() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			let (alice, address_format) = sp_runtime::AccountId32::from_ss58check_with_version(
				"15oF4uVJwmo4TdGW7VfQxNLavjCXviqxT9S1MgbjMNHr6Sp5",
			)
			.unwrap();
			AssethubVaultAccountId::<Runtime>::put(PolkadotAccountId::from_aliased(
				*alice.as_ref(),
			));

			assert_eq!(
				// The following account was generated using nested utility.asDerivative calls in
				// PolkaJS. The wrapped call was system.remarkWithEvent, which emits the generated
				// address in its event.
				//
				// The call was dispatched from the Alice account.
				//
				// To see the call go to
				// extrinsics/decode/0x1a0101001a0102001a0103001a01040000071448414c4c4f
				// on any polkaJS instance connected to a polkadot node.
				//
				// Call details:
				// 1a01 is the utility.asDerivative call index.
				// 0007 is the system.remarkWithEvent call index.
				// Encoded call: 0x1a01 0100 1a01 0200 1a01 0300 1a01 0400 0007 1448414c4c4f
				//                 ---- -^-- ---- -^-- ---- -^-- ---- -^--      b"HALLO"
				"1422Jc2BYRh5ENjxWJchoHPSC2Rd4jFs8PDWHqBJue4yskEt",
				sp_runtime::AccountId32::new(
					*calculate_derived_address(
						Environment::assethub_vault_account().unwrap(),
						0x0004_0003_0002_0001
					)
					.aliased_ref()
				)
				.to_ss58check_with_version(address_format),
			);
		});
	}

	#[test]
	fn channel_ids_and_ccm_accounts_use_separate_ranges() {
		use crate::chainflip::HubEnvironment;
		use cf_chains::{hub::OutputAccountId, instances::AssethubInstance};
		use frame_support::traits::Get;
		use pallet_cf_environment::AssethubOutputAccountId;
		use pallet_cf_ingress_egress::ChannelIdCounter;

		let generate_address = |id| {
			<AddressDerivation as AddressDerivationApi<Assethub>>::generate_address(
				hub::Asset::HubDot,
				id,
			)
		};
		let next_ccm_account = || <HubEnvironment as Get<Option<OutputAccountId>>>::get();

		sp_io::TestExternalities::new_empty().execute_with(|| {
			AssethubVaultAccountId::<Runtime>::put(PolkadotAccountId::from_aliased([1; 32]));
			AssethubOutputAccountId::<Runtime>::put(8);
			ChannelIdCounter::<Runtime, AssethubInstance>::put(232);

			assert_eq!(next_ccm_account(), Some(FIRST_CCM_ACCOUNT_ID + 8));
			assert_eq!(next_ccm_account(), Some(FIRST_CCM_ACCOUNT_ID + 9));
			assert_eq!(ChannelIdCounter::<Runtime, AssethubInstance>::get(), 232);

			assert!(generate_address(FIRST_CCM_ACCOUNT_ID - 1).is_ok());
			assert!(matches!(
				generate_address(FIRST_CCM_ACCOUNT_ID),
				Err(AddressDerivationError::AssethubChannelIdTooLarge)
			));
		});
	}
}
