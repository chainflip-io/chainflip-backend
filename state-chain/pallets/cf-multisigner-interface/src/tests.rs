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

use crate::{mock::*, SignerHeartbeats, SignerKeys, SignerVersions};
use cf_core_definitions::SemVer;
use cf_core_statechain_signer_protocol::statechain_signer_protocol_v1::{Keyset, ToStatechain};
use codec::{Decode, Encode};
use frame_support::{assert_noop, assert_ok, pallet_prelude::DispatchError};

#[test]
fn reaping_an_account_cleans_up_its_signer_state() {
	new_test_ext().execute_with(|| {
		// Encode the protocol's keyset fields because its constructor is private.
		let keys = Keyset::decode(&mut (1u32, [2u8; 32], [3u8; 32]).encode().as_slice()).unwrap();
		let version = SemVer { major: 1, minor: 2, patch: 3 };
		for account in [1, 2] {
			System::inc_providers(&account);
			SignerHeartbeats::<Test>::insert(account, 100);
			SignerVersions::<Test>::insert(account, version);
			SignerKeys::<Test>::insert(account, &keys);
		}

		assert_ok!(System::dec_providers(&1));

		assert!(!SignerHeartbeats::<Test>::contains_key(1));
		assert!(!SignerVersions::<Test>::contains_key(1));
		assert!(!SignerKeys::<Test>::contains_key(1));
		assert_eq!(SignerHeartbeats::<Test>::get(2), Some(100));
		assert_eq!(SignerVersions::<Test>::get(2), Some(version));
		assert_eq!(SignerKeys::<Test>::get(2), Some(keys));
	});
}

#[test]
fn signer_messages_require_a_validator() {
	new_test_ext().execute_with(|| {
		for origin in [RuntimeOrigin::none(), RuntimeOrigin::root(), RuntimeOrigin::signed(1)] {
			assert_noop!(
				MultisignerInterface::submit_statechain_signer_message_v1(
					origin,
					ToStatechain::HeartBeat(),
				),
				DispatchError::BadOrigin
			);
		}
	});
}
