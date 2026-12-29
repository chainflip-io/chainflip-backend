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

use crate::{limit_orders, range_orders};
use cf_amm_math::{
	mul_div, mul_div_ceil_checked, mul_div_floor_checked, test_utilities::rng_u256_inclusive_bound,
	MAX_SQRT_PRICE, MAX_TICK, MIN_SQRT_PRICE, MIN_TICK,
};

use super::*;

use cf_utilities::{assert_matches, assert_ok, assert_panics};
use rand::{Rng, SeedableRng};

type LiquidityProvider = cf_primitives::AccountId;
type PoolState = super::PoolState<LiquidityProvider>;

fn mul_div_ceil(a: U256, b: U256, c: U256) -> U256 {
	mul_div_ceil_checked(a, b, c).unwrap()
}

fn mul_div_floor(a: U256, b: U256, c: U256) -> U256 {
	mul_div_floor_checked(a, b, c).unwrap()
}

/// The amounts used as parameters to input_amount_floor, input_amount_ceil, output_amount_floor are
/// guaranteed to be <= MAX_FIXED_POOL_LIQUIDITY. This test checks that MAX_FIXED_POOL_LIQUIDITY is
/// set low enough that those calculations don't overflow.
#[test]
fn max_liquidity() {
	fn checks<SD: SwapDirection>(price: Price) {
		SD::input_amount_floor(MAX_FIXED_POOL_LIQUIDITY, price);
		SD::input_amount_ceil(MAX_FIXED_POOL_LIQUIDITY, price);
		SD::output_amount_floor(MAX_FIXED_POOL_LIQUIDITY, price);
	}

	for price in [MIN_SQRT_PRICE, MAX_SQRT_PRICE].map(Price::from) {
		checks::<BaseToQuote>(price);
		checks::<QuoteToBase>(price);
	}
}

#[test]
fn test_float() {
	let mut rng = rand::rngs::StdRng::from_seed([8u8; 32]);

	fn rng_u256(rng: &mut impl rand::Rng) -> U256 {
		U256([(); 4].map(|()| rng.gen()))
	}

	fn rng_u256_numerator_denominator(rng: &mut impl rand::Rng) -> (U256, U256) {
		let numerator = rng_u256(rng);
		(numerator, rng_u256_inclusive_bound(rng, numerator..=U256::MAX))
	}

	for x in std::iter::repeat_n((), 16).map(|_| rng_u256(&mut rng)) {
		assert_eq!(FloatBetweenZeroAndOne::max(), FloatBetweenZeroAndOne::max().mul_div_ceil(x, x));
	}

	for ((x, y), z) in std::iter::repeat_n((), 16)
		.map(|_| (rng_u256_numerator_denominator(&mut rng), rng_u256(&mut rng)))
	{
		let f = FloatBetweenZeroAndOne::max().mul_div_ceil(x, y);

		assert_eq!((z, z), FloatBetweenZeroAndOne::integer_mul_div(z, &f, &f));
	}

	for ((x, y), z) in
		(0..16).map(|_| (rng_u256_numerator_denominator(&mut rng), rng_u256(&mut rng)))
	{
		let (floor, ceil) = FloatBetweenZeroAndOne::integer_mul_div(
			z,
			&FloatBetweenZeroAndOne::max().mul_div_ceil(x, y),
			&FloatBetweenZeroAndOne::max(),
		);
		let (bound_floor, bound_ceil) = mul_div(z, x, y);

		assert!(floor >= bound_floor && ceil >= bound_ceil);
	}

	for _ in 0..1024 {
		let initial_value = rng_u256(&mut rng);
		let initial_float = FloatBetweenZeroAndOne::max();

		let (final_value_floor, final_value_ceil, final_float) = (0..rng.gen_range(8..256))
			.map(|_| rng_u256_numerator_denominator(&mut rng))
			.fold(
				(initial_value, initial_value, initial_float.clone()),
				|(value_floor, value_ceil, float), (n, d)| {
					(
						mul_div_floor(value_floor, n, d),
						mul_div_ceil(value_ceil, n, d),
						float.mul_div_ceil(n, d),
					)
				},
			);

		let final_value_via_float =
			FloatBetweenZeroAndOne::integer_mul_div(initial_value, &final_float, &initial_float).0;

		assert!(final_value_ceil >= final_value_via_float);
		assert!(final_value_floor <= final_value_via_float);
	}

	{
		let low_mantissa =
			FloatBetweenZeroAndOne::max().mul_div_ceil(U256::one() << 255, U256::MAX);
		let high_mantissa = low_mantissa.mul_div_ceil(U256::MAX >> 1, U256::one() << 255);

		assert!(low_mantissa.normalised_mantissa < high_mantissa.normalised_mantissa);
		assert_eq!(
			FloatBetweenZeroAndOne::integer_mul_div(U256::MAX, &high_mantissa, &low_mantissa),
			(U256::MAX - 2, U256::MAX - 1)
		);
	}

	{
		let min_mantissa =
			FloatBetweenZeroAndOne::max().mul_div_ceil(U256::one() << 255, U256::MAX);

		assert_eq!(min_mantissa.normalised_mantissa, U256::one() << 255);

		let float = min_mantissa.mul_div_ceil(U256::one(), U256::MAX);

		assert_eq!(float.negative_exponent, U256::from(256));
		assert_eq!(float.normalised_mantissa, (U256::one() << 255) + U256::one());
	}

	{
		assert_panics!(FloatBetweenZeroAndOne::max().mul_div_ceil(2.into(), 1.into()));
		assert_panics!(
			FloatBetweenZeroAndOne::max().mul_div_ceil(U256::MAX, U256::MAX / U256::from(2))
		);
		assert_panics!(FloatBetweenZeroAndOne::max().mul_div_ceil(0.into(), 1.into()));
	}

	{
		assert_panics!(FloatBetweenZeroAndOne::integer_mul_div(
			1.into(),
			&FloatBetweenZeroAndOne::max(),
			&FloatBetweenZeroAndOne::max().mul_div_ceil(1.into(), 2.into())
		));
		assert_panics!(FloatBetweenZeroAndOne::integer_mul_div(
			U256::MAX,
			&FloatBetweenZeroAndOne::max(),
			&FloatBetweenZeroAndOne::max().mul_div_ceil(1.into(), 2.into())
		));
	}

	fn min_float() -> FloatBetweenZeroAndOne {
		FloatBetweenZeroAndOne {
			negative_exponent: U256::MAX,
			normalised_mantissa: U256::one() << 255,
		}
	}

	{
		assert_eq!(min_float(), min_float().mul_div_ceil(U256::one(), U256::from(256)));
		assert_eq!(min_float(), min_float().mul_div_ceil(U256::MAX - 1, U256::MAX));
	}

	{
		assert_eq!(
			(U256::zero(), U256::one()),
			FloatBetweenZeroAndOne::integer_mul_div(
				U256::MAX,
				&min_float(),
				&FloatBetweenZeroAndOne::max()
			)
		);
		assert_eq!(
			(U256::zero(), U256::one()),
			FloatBetweenZeroAndOne::integer_mul_div(
				U256::one(),
				&min_float(),
				&FloatBetweenZeroAndOne::max()
			)
		);
		assert_eq!(
			(U256::MAX, U256::MAX),
			FloatBetweenZeroAndOne::integer_mul_div(U256::MAX, &min_float(), &min_float())
		);
		assert_eq!(
			(U256::one() << 255, U256::one() << 255),
			FloatBetweenZeroAndOne::integer_mul_div(
				U256::MAX,
				&min_float(),
				&FloatBetweenZeroAndOne {
					normalised_mantissa: U256::MAX,
					negative_exponent: U256::MAX
				}
			)
		);
		assert_eq!(
			(U256::zero(), U256::zero()),
			FloatBetweenZeroAndOne::integer_mul_div(
				U256::zero(),
				&min_float(),
				&FloatBetweenZeroAndOne {
					normalised_mantissa: U256::MAX,
					negative_exponent: U256::MAX
				}
			)
		);
		assert_eq!(
			(U256::zero(), U256::one()),
			FloatBetweenZeroAndOne::integer_mul_div(
				U256::one(),
				&min_float(),
				&FloatBetweenZeroAndOne {
					normalised_mantissa: U256::MAX,
					negative_exponent: U256::MAX
				}
			)
		);
	}

	{
		assert!(FloatBetweenZeroAndOne::max() > min_float());
		assert!(min_float() <= min_float());
		assert!(FloatBetweenZeroAndOne::max() <= FloatBetweenZeroAndOne::max());
		assert!(
			FloatBetweenZeroAndOne { normalised_mantissa: U256::MAX, negative_exponent: U256::MAX } >
				min_float()
		);
		assert!(
			FloatBetweenZeroAndOne {
				normalised_mantissa: U256::one() << 255,
				negative_exponent: U256::MAX
			} <= min_float()
		);
		assert!(
			FloatBetweenZeroAndOne {
				normalised_mantissa: U256::one() << 255,
				negative_exponent: U256::MAX - 1
			} > min_float()
		);
	}

	{
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::MAX, U256::MAX),
			(U512::zero(), U512::MAX)
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::MAX, 512.into()),
			(U512::zero(), U512::MAX)
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::MAX, 511.into()),
			(U512::one(), U512::MAX >> 1)
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::MAX, 256.into()),
			(U256::MAX.into(), U256::MAX.into())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::MAX, 255.into()),
			(U512::MAX >> 255, (U256::MAX >> 1).into())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::zero(), U256::MAX),
			(U512::zero(), U512::zero())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::zero(), 512.into()),
			(U512::zero(), U512::zero())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::zero(), 511.into()),
			(U512::zero(), U512::zero())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::zero(), 255.into()),
			(U512::zero(), U512::zero())
		);
		assert_eq!(
			FloatBetweenZeroAndOne::right_shift_mod(U512::zero(), 128.into()),
			(U512::zero(), U512::zero())
		);
	}
}

#[test]
fn mint() {
	fn inner<SD: SwapDirection + limit_orders::SwapDirection + range_orders::SwapDirection>() {
		for good in [MIN_TICK, MAX_TICK] {
			let mut pool_state = PoolState::new();
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					good,
					1000.into()
				)),
				(Collected::default(), PositionInfo::new(1000.into()))
			);
		}

		for bad in [MIN_TICK - 1, MAX_TICK + 1] {
			let mut pool_state = PoolState::new();
			assert_matches!(
				pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					bad,
					1000.into()
				),
				Err(PositionError::InvalidTick)
			);
		}

		for good in [MAX_FIXED_POOL_LIQUIDITY, MAX_FIXED_POOL_LIQUIDITY - 1, 1.into()] {
			let mut pool_state = PoolState::new();
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					0,
					good
				)),
				(Collected::default(), PositionInfo::new(good))
			);
		}

		for bad in [MAX_FIXED_POOL_LIQUIDITY + 1, MAX_FIXED_POOL_LIQUIDITY + 2] {
			let mut pool_state = PoolState::new();
			assert_matches!(
				pool_state.collect_and_mint::<SD>(&LiquidityProvider::from([0; 32]), 0, bad),
				Err(PositionError::Other(MintError::MaximumLiquidity))
			);
		}
	}

	inner::<BaseToQuote>();
	inner::<QuoteToBase>();
}

#[test]
fn burn() {
	fn inner<SD: SwapDirection + limit_orders::SwapDirection + range_orders::SwapDirection>() {
		{
			let mut pool_state = PoolState::new();
			assert_matches!(
				pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					MIN_TICK - 1,
					1000.into()
				),
				Err(PositionError::InvalidTick)
			);
			assert_matches!(
				pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					MAX_TICK + 1,
					1000.into()
				),
				Err(PositionError::InvalidTick)
			);
		}
		{
			let mut pool_state = PoolState::new();
			assert_matches!(
				pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					120,
					1000.into()
				),
				Err(PositionError::NonExistent)
			);
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 120;
			let amount = U256::from(1000);
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(Collected::default(), PositionInfo::new(amount))
			);
			assert_eq!(
				assert_ok!(pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(
					amount,
					Collected { original_amount: amount, ..Default::default() },
					PositionInfo::default()
				)
			);
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 120;
			let amount = U256::from(1000);
			assert_ok!(pool_state.collect_and_mint::<SD>(&[1u8; 32].into(), tick, 56.into()));
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(Collected::default(), PositionInfo::new(amount))
			);
			assert_ok!(pool_state.collect_and_mint::<SD>(&[2u8; 32].into(), tick, 16.into()));
			assert_eq!(
				assert_ok!(pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(
					amount,
					Collected { original_amount: amount, ..Default::default() },
					PositionInfo::default()
				)
			);
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 0;
			let amount = U256::from(1000);
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(Collected::default(), PositionInfo::new(amount))
			);
			assert_eq!(pool_state.swap::<SD>(amount, None, 0), (amount, 0.into()));
			assert_eq!(
				assert_ok!(pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					0.into()
				)),
				(
					0.into(),
					Collected {
						sold_amount: amount,
						bought_amount: amount,
						original_amount: amount,
					},
					PositionInfo::default()
				)
			);
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 0;
			let amount = U256::from(1000);
			let swap = U256::from(500);
			let expected_output = U256::from(500);
			assert_eq!(
				assert_ok!(pool_state.collect_and_mint::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount
				)),
				(Collected::default(), PositionInfo::new(amount))
			);
			assert_eq!(pool_state.swap::<SD>(swap, None, 0), (expected_output, 0.into()));
			assert_eq!(
				assert_ok!(pool_state.collect_and_burn::<SD>(
					&LiquidityProvider::from([0; 32]),
					tick,
					amount - swap
				)),
				(
					amount - swap,
					Collected {
						sold_amount: swap,
						bought_amount: expected_output,
						original_amount: amount
					},
					PositionInfo::default()
				)
			);
		}
	}

	inner::<BaseToQuote>();
	inner::<QuoteToBase>();
}

#[test]
fn swap() {
	fn inner<SD: SwapDirection + limit_orders::SwapDirection + range_orders::SwapDirection>() {
		let swap = U256::from(20);
		let output = swap - 1;
		{
			let mut pool_state = PoolState::new();
			assert_ok!(pool_state.collect_and_mint::<SD>(
				&LiquidityProvider::from([0; 32]),
				0,
				1000.into()
			));
			assert_eq!(pool_state.swap::<SD>(swap, None, 0), (output, 0.into()));
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 0;
			assert_ok!(pool_state.collect_and_mint::<SD>(
				&LiquidityProvider::from([0; 32]),
				tick,
				500.into()
			));
			assert_ok!(pool_state.collect_and_mint::<SD>(
				&LiquidityProvider::from([0; 32]),
				tick,
				500.into()
			));
			assert_eq!(pool_state.swap::<SD>(swap, None, 0), (output, 0.into()));
		}
		{
			let mut pool_state = PoolState::new();
			let tick = 0;
			assert_ok!(pool_state.collect_and_mint::<SD>(&[1u8; 32].into(), tick, 500.into()));
			assert_ok!(pool_state.collect_and_mint::<SD>(&[2u8; 32].into(), tick, 500.into()));
			assert_eq!(pool_state.swap::<SD>(swap, None, 0), (output, 0.into()));
		}
	}

	inner::<BaseToQuote>();
	inner::<QuoteToBase>();

	// Partial liquidity, multiple prices
	{
		let tick = 0;
		for (range, offset) in [
			(U256::from(149990000)..=U256::from(150000000), 0),
			(U256::from(150000000)..=U256::from(150010000), 1),
		] {
			let mut pool_state = PoolState::new();
			assert_ok!(pool_state.collect_and_mint::<BaseToQuote>(
				&LiquidityProvider::from([0; 32]),
				tick,
				100000000.into()
			));
			assert_ok!(pool_state.collect_and_mint::<BaseToQuote>(
				&LiquidityProvider::from([0; 32]),
				offset +
					SqrtPrice::try_from_raw(
						SqrtPrice::from_tick(tick).as_raw() * U256::from(4).integer_sqrt()
					)
					.unwrap()
					.to_tick(),
				100000000.into()
			));
			let (output, remaining) = pool_state.swap::<BaseToQuote>(75000000.into(), None, 0);
			assert!(range.contains(&output));
			assert_eq!(remaining, Amount::zero());
		}
	}
	{
		let tick = 0;
		for (range, offset) in [
			(U256::from(120000000)..=U256::from(120002000), 0),
			(U256::from(119998000)..=U256::from(120000000), 1),
		] {
			let mut pool_state = PoolState::new();
			assert_ok!(pool_state.collect_and_mint::<QuoteToBase>(
				&LiquidityProvider::from([0; 32]),
				tick,
				100000000.into()
			));
			assert_ok!(pool_state.collect_and_mint::<QuoteToBase>(
				&LiquidityProvider::from([0; 32]),
				offset +
					SqrtPrice::try_from_raw(
						SqrtPrice::from_tick(tick).as_raw() * U256::from(4).integer_sqrt()
					)
					.unwrap()
					.to_tick(),
				100000000.into()
			));
			let (output, remaining) = pool_state.swap::<QuoteToBase>(180000000.into(), None, 0);
			assert!(range.contains(&output));
			assert_eq!(remaining, Amount::zero());
		}
	}

	// All liquidity, multiple prices
	{
		let mut pool_state = PoolState::new();
		let tick = 0;
		assert_ok!(pool_state.collect_and_mint::<BaseToQuote>(
			&LiquidityProvider::from([0; 32]),
			tick,
			100.into()
		));
		assert_ok!(pool_state.collect_and_mint::<BaseToQuote>(
			&LiquidityProvider::from([0; 32]),
			SqrtPrice::try_from_raw(
				SqrtPrice::from_tick(tick).as_raw() * U256::from(4).integer_sqrt()
			)
			.unwrap()
			.to_tick(),
			100.into()
		));
		assert_eq!(pool_state.swap::<BaseToQuote>(150.into(), None, 0), (200.into(), 24.into()));
	}
	{
		let mut pool_state = PoolState::new();
		let tick = 0;
		assert_ok!(pool_state.collect_and_mint::<QuoteToBase>(
			&LiquidityProvider::from([0; 32]),
			tick,
			100.into()
		));
		assert_ok!(pool_state.collect_and_mint::<QuoteToBase>(
			&LiquidityProvider::from([0; 32]),
			SqrtPrice::try_from_raw(
				SqrtPrice::from_tick(tick).as_raw() * U256::from(4).integer_sqrt()
			)
			.unwrap()
			.to_tick(),
			100.into()
		));
		assert_eq!(pool_state.swap::<QuoteToBase>(550.into(), None, 0), (200.into(), 50.into()));
	}
}

// Regression test: a limit order placed at the extreme boundary tick must still be matched by a
// swap with no price limit.
#[test]
fn boundary_tick_limit_order_consumed_without_price_limit() {
	for tick in [MIN_TICK, MAX_TICK] {
		let mut pool_state = PoolState::new();
		assert_ok!(pool_state.collect_and_mint::<BaseToQuote>(
			&LiquidityProvider::from([0; 32]),
			tick,
			1000.into()
		));
		assert_eq!(
			pool_state.swap::<BaseToQuote>(Amount::MAX, None, 0).0,
			1000.into(),
			"limit order at tick {tick} should be fully consumed by an unbounded swap"
		);
	}
}

#[cfg(feature = "slow-tests")]
#[test]
fn maximum_liquidity_swap() {
	let mut pool_state = PoolState::new();

	for tick in MIN_TICK..=MAX_TICK {
		assert_eq!(
			pool_state
				.collect_and_mint::<BaseToQuote>(
					&LiquidityProvider::from([0; 32]),
					tick,
					MAX_FIXED_POOL_LIQUIDITY
				)
				.unwrap(),
			(Default::default(), PositionInfo::new(MAX_FIXED_POOL_LIQUIDITY))
		);
	}

	assert_eq!(
		MAX_FIXED_POOL_LIQUIDITY * (1 + MAX_TICK - MIN_TICK),
		std::iter::repeat_with(|| { pool_state.swap::<BaseToQuote>(Amount::MAX, None, 0).0 })
			.take_while(|x| !x.is_zero())
			.fold(Amount::zero(), |acc, x| acc + x)
	);
}

#[test]
fn mul_div_ceil_mantissa_round_up_carries_into_exponent() {
	let one_half = FloatBetweenZeroAndOne {
		normalised_mantissa: U256::one() << 255,
		negative_exponent: U256::zero(),
	};

	// A fresh fixed pool's `percent_remaining` (just below 1.0) after one partial fill of 7/10.
	let just_below_seven_tenths = FloatBetweenZeroAndOne::max().mul_div_ceil(7.into(), 10.into());

	// 7/10 * 5/7 = 1/2: the exact product is below 1/2 by less than one mantissa unit.
	assert_eq!(just_below_seven_tenths.mul_div_ceil(5.into(), 7.into()), one_half);

	let scaled = |float: &FloatBetweenZeroAndOne| FloatBetweenZeroAndOne {
		normalised_mantissa: float.normalised_mantissa,
		negative_exponent: float.negative_exponent + 5,
	};
	assert_eq!(
		scaled(&just_below_seven_tenths).mul_div_ceil(5.into(), 7.into()),
		scaled(&one_half)
	);
}

#[test]
fn partial_fill_rounding_into_power_of_two_does_not_panic() {
	fn inner<SD: SwapDirection + limit_orders::SwapDirection + range_orders::SwapDirection>() {
		let lp = LiquidityProvider::from([0; 32]);
		// 7 * (2^27 - 1), so the first fill leaves exactly 2^27 available.
		let liquidity: Amount = 939_524_089u128.into();

		let mut pool_state = PoolState::new();
		assert_ok!(pool_state.collect_and_mint::<SD>(&lp, 0, liquidity));

		let (first_output, first_remaining) =
			pool_state.swap::<SD>(805_306_362u128.into(), None, 0);
		assert_eq!((first_output, first_remaining), (805_306_361u128.into(), Amount::zero()));

		let (second_output, second_remaining) =
			pool_state.swap::<SD>(16_777_216u128.into(), None, 0);
		assert_eq!(second_remaining, Amount::zero());
		assert!(second_output <= 16_777_216u128.into());
		assert!(first_output + second_output <= liquidity);

		assert_ok!(pool_state.collect::<SD>(&lp, 0));
	}
	inner::<BaseToQuote>();
	inner::<QuoteToBase>();
}
