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
use super::*;
use cf_amm::math::{Price, PriceLimits};
use ethereum_eip712::{build_eip712_data::build_eip712_typed_data, eip712::Eip712};
use serde_json;
use sp_core::U256;
use state_chain_runtime::RuntimeCall;

#[test]
fn test_cancel_orders_batch_call() {
	use cf_amm::common::Side;
	use cf_primitives::Asset;
	use pallet_cf_pools::CloseOrder;
	let hash = test_build_eip712_typed_data(RuntimeCall::LiquidityPools(
		pallet_cf_pools::Call::cancel_orders_batch {
			orders: vec![
				CloseOrder::Limit {
					base_asset: Asset::Sol,
					quote_asset: Asset::Usdc,
					side: Side::Buy,
					id: 5000,
				},
				CloseOrder::Range { base_asset: Asset::Btc, quote_asset: Asset::Usdc, id: 6000 },
			]
			.try_into()
			.unwrap(),
		},
	));

	assert_eq!(hash, "2f8dd74cd7633f61320eb43b946a6d5efe166a02b8b8b0f05a08a676927d106a");
}

#[test]
fn test_cancel_orders_batch_call_empty() {
	let hash = test_build_eip712_typed_data(RuntimeCall::LiquidityPools(
		pallet_cf_pools::Call::cancel_orders_batch { orders: Default::default() },
	));

	assert_eq!(hash, "fd5f6e97b39464062331c45f79e47567c2ce73a1800c49c6ba402323646c155c");
}

#[test]
fn test_swap_request_call() {
	let hash = test_build_eip712_typed_data(RuntimeCall::LiquidityProvider(pallet_cf_lp::Call::schedule_swap {
			amount: 12345u128,
			input_asset: cf_primitives::Asset::Sol,
			output_asset: cf_primitives::Asset::Btc,
			retry_duration: 543u32,
			price_limits: PriceLimits {
				min_price: Price::from_raw(U256::from_dec_str("115792089237316195423570985008687907853269984665640564039457584007913129639935").unwrap()),
				max_oracle_price_slippage: Some(98u16),
			},
			dca_params: None,
		}));

	assert_eq!(hash, "d613a823c65a8c2c2f283b979f14da0cb66451efdf47bb23cb23016e1575a8a6");
}

fn test_build_eip712_typed_data(call: RuntimeCall) -> String {
	let chainflip_network = cf_primitives::ChainflipNetwork::Mainnet;

	let transaction_metadata = TransactionMetadata { nonce: 1, expiry_block: 1000 };
	let spec_version = 1;

	let typed_data_result = build_eip712_typed_data(
		pallet_cf_environment::submit_runtime_call::ChainflipExtrinsic {
			call: call.clone(),
			transaction_metadata,
		},
		chainflip_network.as_str().to_string(),
		spec_version,
	)
	.unwrap();

	println!(
		"Typed Data: {:#?}",
		serde_json::to_writer_pretty(
			std::io::stdout(),
			&to_json_typed_data(typed_data_result.clone()).unwrap()
		)
		.unwrap()
	);

	hex::encode(ethereum_eip712::hash::keccak256(typed_data_result.encode_eip712().unwrap()))
}
