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

use core::cell::RefCell;

use crate::{self as pallet_cf_swapping, PalletSafeMode, WeightInfo};
use cf_chains::AnyChain;
use cf_primitives::{Asset, AssetAmount, ChainflipNetwork, ChannelId, STABLE_ASSET};
use cf_traits::{
	impl_mock_chainflip, impl_mock_runtime_safe_mode,
	mocks::{
		account_role_registry::{MockAccountRoleRegistry, MockAccountRoleRegistryWithHooks},
		address_converter::MockAddressConverter,
		balance_api::MockBalance,
		bonding::MockBonderFor,
		delegation_info::MockDelegationInfo,
		deposit_handler::MockDepositHandler,
		egress_handler::MockEgressHandler,
		fee_payment::MockFeePayment,
		ingress_egress_fee_handler::MockIngressEgressFeeHandler,
		lending_pools::MockLendingSystemApi,
		minimum_funding::MockMinimumFundingProvider,
		pool_price_api::MockPoolPriceApi,
		price_feed_api::MockPriceFeedApi,
		withdrawal_address_restriction::MockWithdrawalAddressRestriction,
	},
	AccountRoleRegistry, ChannelIdAllocator, SwappingApi,
};
use frame_support::{derive_impl, pallet_prelude::DispatchError, parameter_types, weights::Weight};
use sp_core::ConstU32;
use sp_runtime::BoundedBTreeMap;

type Block = frame_system::mocking::MockBlock<Test>;

// Configure a mock runtime to test the pallet.
frame_support::construct_runtime!(
	pub enum Test {
		System: frame_system,
		Swapping: pallet_cf_swapping,
	}
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig as frame_system::DefaultConfig)]
impl frame_system::Config for Test {
	type Block = Block;
}

impl_mock_chainflip!(
	Test,
	AccountRoleRegistry = MockAccountRoleRegistryWithHooks<
		crate::PalletDeregistrationHooks<Test>,
	>
);
impl_mock_runtime_safe_mode! { swapping: PalletSafeMode }

// NOTE: the use of u128 lets us avoid type conversions in tests:
pub const DEFAULT_SWAP_RATE: u128 = 2;

parameter_types! {
	pub static Swaps: Vec<(Asset, Asset, AssetAmount)> = vec![];
	pub static SwapRate: f64 = DEFAULT_SWAP_RATE as f64;
	pub storage Liquidity: BoundedBTreeMap<Asset, AssetAmount, ConstU32<100>> = Default::default();
	pub storage NextChannelId: u64 = 0;
}

/// Controls which swaps the [`MockSwappingApi`] should make fail.
#[derive(Clone, Default)]
pub enum SwapFailureMode {
	/// Every swap fails.
	All,
	/// Only swaps involving any of the listed assets fail (matched on either leg of the swap).
	Assets(Vec<Asset>),
	/// No swaps fail.
	#[default]
	None,
}

thread_local! {
	pub static SWAP_FAILURE_MODE: RefCell<SwapFailureMode> = RefCell::new(SwapFailureMode::None);
	/// Per-asset simulated prices in USD cents, overriding [`SwapRate`] for swaps between the
	/// asset and the stable asset. Needed because the global rate is a single multiplier applied
	/// to every pair, which cannot represent plausible prices for more than one asset at a time.
	///
	/// Cents rather than a float rate so the arithmetic is exact and identical on every platform.
	pub static ASSET_PRICES_USD_CENTS: RefCell<sp_std::collections::btree_map::BTreeMap<Asset, u128>> =
		RefCell::new(Default::default());
}

pub struct MockSwappingApi;

impl MockSwappingApi {
	pub fn set_swaps_should_fail(mode: SwapFailureMode) {
		SWAP_FAILURE_MODE.with(|cell| *cell.borrow_mut() = mode);
	}

	/// Set the simulated price of `asset` in USD cents, overriding the global [`SwapRate`] for
	/// swaps between `asset` and the stable asset. Unlike the global rate this is direction-aware,
	/// so the buy and sell sides of the same asset agree.
	pub fn set_asset_price_usd_cents(asset: Asset, cents: u128) {
		ASSET_PRICES_USD_CENTS.with(|prices| {
			prices.borrow_mut().insert(asset, cents);
		});
	}

	/// One whole unit of `asset` expressed in Usdc-fine hundredths, i.e. the divisor that turns a
	/// cents price into a fine-amount ratio. Mirrors `Price::from_usd_cents`.
	fn cents_scale(asset: Asset) -> u128 {
		100u128.saturating_mul(10u128.pow(asset.decimals() - Asset::Usdc.decimals()))
	}

	fn swap_at_asset_price(
		from: Asset,
		to: Asset,
		input_amount: AssetAmount,
	) -> Option<AssetAmount> {
		ASSET_PRICES_USD_CENTS.with(|prices| {
			let prices = prices.borrow();
			// Single-leg swaps always involve the stable asset, so the price is keyed on the
			// other leg.
			if to == STABLE_ASSET {
				let cents = *prices.get(&from)?;
				input_amount.checked_mul(cents).map(|v| v / Self::cents_scale(from))
			} else {
				let cents = *prices.get(&to)?;
				input_amount.checked_mul(Self::cents_scale(to)).map(|v| v / cents)
			}
		})
	}

	fn swap_should_fail(from: Asset, to: Asset) -> bool {
		SWAP_FAILURE_MODE.with(|cell| match &*cell.borrow() {
			SwapFailureMode::All => true,
			SwapFailureMode::Assets(assets) => assets.contains(&from) || assets.contains(&to),
			SwapFailureMode::None => false,
		})
	}

	pub fn add_liquidity(asset: Asset, amount: AssetAmount) {
		let liquidity = Liquidity::get()
			.try_mutate(|liquidity| {
				*liquidity.entry(asset).or_default() += amount;
			})
			.unwrap();

		Liquidity::set(&liquidity);
	}

	pub fn get_liquidity(asset: &Asset) -> AssetAmount {
		*Liquidity::get().get(asset).expect("liquidity not initialised for asset")
	}
}

impl SwappingApi for MockSwappingApi {
	fn swap_single_leg(
		from: Asset,
		to: Asset,
		input_amount: AssetAmount,
	) -> Result<AssetAmount, DispatchError> {
		if Self::swap_should_fail(from, to) {
			return Err(DispatchError::from("Test swap failed"))
		}
		assert!(
			from == STABLE_ASSET || to == STABLE_ASSET,
			"Pool does not exist. Only swaps involving the stable asset can be used in a single leg swap"
		);

		let mut swaps = Swaps::get();
		swaps.push((from, to, input_amount));
		Swaps::set(swaps);

		let output_amount = Self::swap_at_asset_price(from, to, input_amount)
			.unwrap_or_else(|| (input_amount as f64 * SwapRate::get()) as AssetAmount);

		let mut liquidity = Liquidity::get();

		// We only check/update liquidity if it has been initialised
		// (i.e. it is not checked in tests that don't use it):
		if let Some(asset_liquidity) = liquidity.get_mut(&to) {
			if let Some(remaining) = asset_liquidity.checked_sub(output_amount) {
				*asset_liquidity = remaining;
			} else {
				return Err(DispatchError::from("Insufficient liquidity"))
			}
		}

		if let Some(asset_liquidity) = liquidity.get_mut(&from) {
			*asset_liquidity += input_amount;
		}

		Liquidity::set(&liquidity);

		Ok(output_amount)
	}
}

pub struct MockWeightInfo;

impl WeightInfo for MockWeightInfo {
	fn request_swap_deposit_address() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn request_swap_deposit_address_with_affiliates() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn withdraw() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn register_as_broker() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn deregister_as_broker() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn open_private_btc_channel() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn close_private_btc_channel() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn register_affiliate() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn deregister_affiliate() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn affiliate_withdrawal_request() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn set_vault_swap_minimum_broker_fee() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn request_account_creation_deposit_address() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn bind_broker_fee_withdrawal_address() -> Weight {
		Weight::from_parts(100, 0)
	}

	fn link_recovery_account() -> Weight {
		Weight::from_parts(100, 0)
	}
}

pub struct MockChannelIdAllocator {}

impl ChannelIdAllocator for MockChannelIdAllocator {
	fn allocate_private_channel_id() -> Result<ChannelId, DispatchError> {
		let next_channel_id = NextChannelId::get();
		NextChannelId::set(&(next_channel_id + 1));
		Ok(next_channel_id)
	}
}

impl pallet_cf_swapping::Config for Test {
	type DepositHandler = MockDepositHandler<AnyChain, Self>;
	type EgressHandler = MockEgressHandler<AnyChain>;
	type AddressConverter = MockAddressConverter;
	type SwappingApi = MockSwappingApi;
	type SafeMode = MockRuntimeSafeMode;
	type WeightInfo = MockWeightInfo;
	type FeePayment = MockFeePayment<Self>;
	type LendingSystemApi = MockLendingSystemApi;
	type IngressEgressFeeHandler = MockIngressEgressFeeHandler<AnyChain>;
	type BalanceApi = MockBalance;
	type WithdrawalRestriction =
		MockWithdrawalAddressRestriction<<Self as frame_system::Config>::AccountId>;
	type ChannelIdAllocator = MockChannelIdAllocator;
	type Bonder = MockBonderFor<Self>;
	type DelegationInfo = MockDelegationInfo<Self::AccountId>;
	type PoolPriceApi = MockPoolPriceApi;
	type PriceFeedApi = MockPriceFeedApi;
	type FundAccount = MockFundingInfo<Test>;
	type RuntimeCall = RuntimeCall;
	type ChainflipNetwork = MockChainflipNetworkProvider;
	type MinimumFunding = MockMinimumFundingProvider;
}

pub const ALICE: <Test as frame_system::Config>::AccountId = 123u64;
pub const BOB: <Test as frame_system::Config>::AccountId = 789u64;
pub const BROKER: <Test as frame_system::Config>::AccountId = 456u64;
pub const LP_ACCOUNT: u64 = 119;

cf_test_utilities::impl_test_helpers! {
	Test,
	RuntimeGenesisConfig::default(),
	|| {
		<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_broker(&BROKER).unwrap();
		<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_liquidity_provider(
			&LP_ACCOUNT,
		).unwrap();
	},
}

pub struct MockChainflipNetworkProvider;

impl cf_traits::ChainflipNetworkInfo for MockChainflipNetworkProvider {
	fn chainflip_network() -> ChainflipNetwork {
		ChainflipNetwork::Development
	}
}
