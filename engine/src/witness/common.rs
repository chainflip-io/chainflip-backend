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

pub mod block_height_witnesser;
pub mod block_witnesser;
pub mod traits;

use std::sync::Arc;

use engine_sc_client::extrinsic_api::signed::SignedExtrinsicApi;

pub async fn submit_sos_extrinsic<StateChainClient: SignedExtrinsicApi>(
	sos_client: Arc<StateChainClient>,
	task_name: cf_primitives::WitnessingTaskName,
) {
	let _ = sos_client
		.finalize_signed_extrinsic(pallet_cf_validator::Call::report_witnessing_task_restart {
			task: task_name,
		})
		.await;
}
