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

//! Constants and fixed-price helpers for the incident recovery migration.

use cf_amm::math::Price;
use cf_primitives::{Asset, AssetAmount};
use sp_core::U256;
use sp_runtime::{helpers_128bit::multiply_by_rational_with_rounding, Rounding};
use sp_std::collections::btree_map::BTreeMap;

/// Fixed USD prices of one whole token, with 8 decimals: the state chain oracle's latest price
/// at state chain block 15787979 (2026-11-21T06:41:30Z). Each comment gives the oracle timestamp
/// and the state chain block the price was last updated at.
mod usd_price {
	use cf_primitives::AssetAmount;

	/// 2026-11-21T06:38:35Z, SC block 15787953.
	pub const BTC: AssetAmount = 5_660_272_028_272;
	/// 2026-11-21T06:41:01Z, SC block 15787977.
	pub const ETH: AssetAmount = 158_520_330_890;
	/// 2026-11-21T06:39:52Z, SC block 15787965.
	pub const SOL: AssetAmount = 6_663_772_800;
	/// 2026-11-21T06:37:10Z, SC block 15787937.
	pub const USDC: AssetAmount = 99_985_938;
	/// 2026-11-21T06:39:02Z, SC block 15787965.
	pub const USDT: AssetAmount = 99_843_246;
}

pub const USD_PRICE_DECIMALS: u32 = 8;
/// USD values are reported with 6 decimals, the same scale as USDC.
pub const USD_VALUE_DECIMALS: u32 = 6;

/// The fixed USD price of one whole token of `asset`, with [USD_PRICE_DECIMALS] decimals, for the
/// assets used in lending; others have none.
pub const fn fixed_price_usd(asset: Asset) -> Option<AssetAmount> {
	match asset {
		Asset::Btc => Some(usd_price::BTC),
		Asset::Eth => Some(usd_price::ETH),
		Asset::Sol => Some(usd_price::SOL),
		Asset::Usdc => Some(usd_price::USDC),
		Asset::Usdt => Some(usd_price::USDT),
		_ => None,
	}
}

/// USD value of `amount` of `asset` at the fixed price, with [USD_VALUE_DECIMALS] decimals,
/// rounded down. Plain integer maths rather than `Price`, whose X128 truncation would value a
/// whole token slightly below its price.
pub fn usd_value(asset: Asset, amount: AssetAmount) -> Option<AssetAmount> {
	Some(
		multiply_by_rational_with_rounding(
			amount,
			fixed_price_usd(asset)?,
			10u128.pow(asset.decimals() + USD_PRICE_DECIMALS - USD_VALUE_DECIMALS),
			Rounding::Down,
		)
		.unwrap_or(AssetAmount::MAX),
	)
}

/// The fixed price of every priced asset as a [Price]: USD fine amount (6 decimals) per atomic
/// unit.
pub fn fixed_prices() -> BTreeMap<Asset, Price> {
	Asset::all()
		.filter_map(|asset| {
			let scale =
				U256::from(10u128.pow(asset.decimals() + USD_PRICE_DECIMALS - USD_VALUE_DECIMALS));
			let price = fixed_price_usd(asset)?;
			Some((asset, Price::from_raw((U256::from(price) << Price::FRACTIONAL_BITS) / scale)))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	const ONE_USD: AssetAmount = 10u128.pow(USD_VALUE_DECIMALS);

	#[test]
	fn whole_token_is_worth_its_fixed_price() {
		for asset in Asset::all() {
			assert_eq!(
				usd_value(asset, 10u128.pow(asset.decimals())),
				fixed_price_usd(asset)
					.map(|price| price / 10u128.pow(USD_PRICE_DECIMALS - USD_VALUE_DECIMALS)),
				"{asset:?}"
			);
		}
	}

	#[test]
	fn values_scale_with_decimals() {
		// 0.5 BTC (8 decimals): $28,301.360141
		assert_eq!(usd_value(Asset::Btc, 50_000_000), Some(28_301_360_141));
		// 0.5 ETH (18 decimals): $792.601654
		assert_eq!(usd_value(Asset::Eth, 500_000_000_000_000_000), Some(792_601_654));
		// 1,000 USDC (6 decimals): $999.85938
		assert_eq!(usd_value(Asset::Usdc, 1_000 * ONE_USD), Some(999_859_380));
	}

	#[test]
	fn large_amounts_do_not_overflow() {
		// 1 billion ETH.
		let amount = 10u128.pow(9 + 18);
		assert_eq!(
			usd_value(Asset::Eth, amount),
			Some(1_585_203_308_900_000_000 * ONE_USD / 1_000_000)
		);
	}

	#[test]
	fn fixed_prices_value_amounts_like_usd_value() {
		let prices = fixed_prices();
		for (asset, price) in &prices {
			let amount = 123 * 10u128.pow(asset.decimals());
			let priced = price.output_amount_floor(amount).unwrap().as_u128();
			let expected = usd_value(*asset, amount).unwrap();
			// X128 truncation can only value an amount below its exact value, by at most one unit.
			assert!(
				priced <= expected && expected - priced <= 1,
				"{asset:?}: {priced} vs {expected}"
			);
		}
	}
}
