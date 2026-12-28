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

#![cfg(feature = "runtime-benchmarks")]

use super::*;

use crate::Pallet;
use frame_benchmarking::v2::*;
use frame_support::{assert_ok, traits::UnfilteredDispatchable};

#[instance_benchmarks]
mod benchmarks {
	use super::*;

	#[benchmark]
	fn initialize_chain() {
		let origin = T::EnsureGovernance::try_successful_origin().unwrap();
		let call = Call::<T, I>::initialize_chain {};

		#[block]
		{
			assert_ok!(call.dispatch_bypass_filter(origin));
		}

		assert!(ChainInitialized::<T, I>::get());
	}

	#[cfg(test)]
	use crate::mock::{new_test_ext, Test};

	impl_benchmark_test_suite!(Pallet, new_test_ext(), Test);
}
