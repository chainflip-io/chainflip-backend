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

/*
use crate::{self as pallet_cf_multisigner_interface, Config};
use cf_traits::impl_mock_chainflip;
use frame_support::{derive_impl, traits::ConstU64};

type Block = frame_system::mocking::MockBlock<Test>;

frame_support::construct_runtime!(
	pub struct Test {
		System: frame_system,
		MultisignerInterface: pallet_cf_multisigner_interface,
	}
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig as frame_system::DefaultConfig)]
impl frame_system::Config for Test {
	type Block = Block;
	type OnKilledAccount = MultisignerInterface;
}

impl_mock_chainflip!(Test);

impl Config for Test {
	type SignerHeartbeatBlockInterval = ConstU64<150>;
}

cf_test_utilities::impl_test_helpers!(Test);
 */
