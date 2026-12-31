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
#![doc = include_str!("../README.md")]
#![doc = include_str!("../../cf-doc-head.md")]

mod mock;
mod tests;

mod benchmarking;
pub mod migrations;

mod imbalances;
mod on_charge_transaction;

pub mod substrate_impls;

pub mod weights;
use scale_info::TypeInfo;
use sp_runtime::traits::Saturating;
pub use weights::WeightInfo;

use cf_primitives::EpochIndex;
use cf_traits::{
	AccountInfo, Bonding, DeregistrationHooks, DistributionStep, FeePayment, FundingInfo,
	RewardsDistribution, Slashing,
};
use imbalances::{Deficit, ImbalanceSource, Surplus};

pub use on_charge_transaction::{
	CallIndexer, FeeScalingRateConfig, FlipTransactionPayment, UP_FRONT_ESCROW_FEE,
};

use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use frame_support::{
	ensure,
	pallet_prelude::*,
	sp_runtime::{
		traits::{AtLeast32BitUnsigned, Zero},
		DispatchError, Permill,
	},
	traits::{Get, Imbalance, OnKilledAccount, SignedImbalance},
	weights::WeightMeter,
};
use frame_system::pallet_prelude::*;
use on_charge_transaction::CallIndexFor;
use sp_std::{collections::btree_map::BTreeMap, marker::PhantomData, prelude::*};

pub use pallet::*;

#[derive(
	CloneNoBound,
	Copy,
	DebugNoBound,
	PartialEqNoBound,
	EqNoBound,
	Encode,
	Decode,
	DecodeWithMemTracking,
	MaxEncodedLen,
	TypeInfo,
)]
pub enum PalletConfigUpdate {
	SetSlashingRate(Permill),
	// Set fee scaling rate for any calls that are scaled.
	SetFeeScalingRate(FeeScalingRateConfig),
}

#[derive(Encode, Decode, DecodeWithMemTracking, TypeInfo, Clone, PartialEq, Eq, Debug)]
#[scale_info(skip_type_params(T))]
pub struct OpaqueCallIndex<T: Config>(pub(crate) Vec<u8>, PhantomData<T>);

impl<T: Config> From<(T::AccountId, CallIndexFor<T>)> for OpaqueCallIndex<T> {
	fn from(v: (T::AccountId, CallIndexFor<T>)) -> Self {
		Self(v.encode(), PhantomData)
	}
}

impl<T: Config> MaxEncodedLen for OpaqueCallIndex<T> {
	fn max_encoded_len() -> usize {
		// 32 bytes for the account
		32 + CallIndexFor::<T>::max_encoded_len()
	}
}

/// An ended epoch's rewards that are being paid out over several blocks.
#[derive(
	Clone, PartialEq, Eq, Debug, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub struct RewardDistributionProgress<Balance, Cursor> {
	pub epoch_index: EpochIndex,
	/// The amount split between the epoch's payees, fixed when the epoch ends so that fees
	/// accruing in the meantime are left for the next epoch.
	pub total: Balance,
	/// The part of `total` that has not been paid out yet.
	pub undistributed: Balance,
	/// Where to resume, or `None` if nobody has been paid yet.
	pub resume_from: Option<Cursor>,
}

#[frame_support::pallet]
pub mod pallet {
	use super::*;
	use cf_traits::{Chainflip, WaivedFees};

	pub const STORAGE_VERSION_U16: u16 = 1;
	pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(STORAGE_VERSION_U16);

	/// A 4-byte identifier for different reserves.
	pub type ReserveId = [u8; 4];

	pub(crate) const ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID: ReserveId = *b"FEES";

	#[pallet::config]
	#[pallet::disable_frame_system_supertrait_check]
	pub trait Config: Chainflip<Amount = Self::Balance> {
		/// The balance of an account.
		type Balance: frame_support::traits::tokens::Balance
			+ From<u128>
			+ Into<u128>
			+ From<u64>
			+ TryInto<i128>;

		/// Blocks per day.
		#[pallet::constant]
		type BlocksPerDay: Get<BlockNumberFor<Self>>;

		/// Benchmark stuff
		type WeightInfo: WeightInfo;

		/// Handles the access of governance extrinsic
		type WaivedFees: WaivedFees<
			AccountId = Self::AccountId,
			RuntimeCall = <Self as frame_system::Config>::RuntimeCall,
		>;

		type CallIndexer: CallIndexer<<Self as frame_system::Config>::RuntimeCall>;

		/// An implementation of `RewardsDistribution` defining how to distribute rewards.
		type RewardsDistribution: RewardsDistribution<
			Balance = Self::Balance,
			AccountId = Self::AccountId,
		>;

		/// Required in order to inject a HoldReason for impls in [substrate_impls]
		type RuntimeHoldReason: Encode + TypeInfo + 'static;
	}

	#[pallet::pallet]
	#[pallet::storage_version(STORAGE_VERSION)]
	pub struct Pallet<T>(_);

	/// Funds belonging to on-chain accounts.
	#[pallet::storage]
	#[pallet::getter(fn account)]
	pub type Account<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, FlipAccount<T::Balance>, ValueQuery>;

	/// Funds belonging to on-chain reserves.
	#[pallet::storage]
	#[pallet::getter(fn reserve)]
	pub type Reserve<T: Config> =
		StorageMap<_, Blake2_128Concat, ReserveId, T::Balance, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn pending_redemptions_reserve)]
	pub type PendingRedemptionsReserve<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, T::Balance>;

	/// The total number of tokens issued.
	#[pallet::storage]
	#[pallet::getter(fn total_issuance)]
	pub type TotalIssuance<T: Config> = StorageValue<_, T::Balance, ValueQuery>;

	/// The per-day slashing rate expressed as a proportion of a validator's bond.
	#[pallet::storage]
	#[pallet::getter(fn slashing_rate)]
	pub type SlashingRate<T: Config> = StorageValue<_, Permill, ValueQuery>;

	/// The number of tokens currently off-chain.
	#[pallet::storage]
	#[pallet::getter(fn offchain_funds)]
	pub type OffchainFunds<T: Config> = StorageValue<_, T::Balance, ValueQuery>;

	// Counts the number of calls within a block against a particular call info id.
	#[pallet::storage]
	pub type CallCounter<T: Config> = StorageMap<_, Identity, OpaqueCallIndex<T>, u16, ValueQuery>;

	#[pallet::storage]
	pub type FeeScalingRate<T: Config> = StorageValue<_, FeeScalingRateConfig, ValueQuery>;

	#[pallet::storage]
	pub type FlipToDistribute<T: Config> = StorageValue<_, i128, ValueQuery>;

	/// The rewards of the last ended epoch, paid out in `on_idle`.
	#[pallet::storage]
	pub type PendingRewardDistribution<T: Config> = StorageValue<
		_,
		RewardDistributionProgress<
			T::Balance,
			<T::RewardsDistribution as RewardsDistribution>::Cursor,
		>,
		OptionQuery,
	>;

	#[pallet::event]
	#[pallet::generate_deposit(pub fn deposit_event)]
	pub enum Event<T: Config> {
		/// Some imbalance could not be settled and the remainder will be reverted.
		RemainingImbalance {
			who: ImbalanceSource<T::AccountId>,
			remaining_imbalance: T::Balance,
		},
		SlashingPerformed {
			who: T::AccountId,
			amount: T::Balance,
		},
		AccountReaped {
			who: T::AccountId,
			dust_burned: T::Balance,
		},
		PalletConfigUpdated {
			update: PalletConfigUpdate,
		},
		BondUpdated {
			account_id: T::AccountId,
			new_bond: T::Balance,
		},
		FlipDistributed {
			amounts: Vec<(T::AccountId, T::Balance)>,
		},
	}

	#[pallet::error]
	pub enum Error<T> {
		/// Not enough liquid funds.
		InsufficientLiquidity,
		/// Not enough reserves.
		InsufficientReserves,
		/// No pending redemption for this ID.
		NoPendingRedemptionForThisID,
		/// Account is bonded.
		AccountBonded,
		/// Not possible to transfer to the sender account.
		CanNotTransferToSelf,
	}

	#[pallet::hooks]
	impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
		fn on_initialize(_current_block: BlockNumberFor<T>) -> Weight {
			// Clear the call counter on every block. Do it in on_initialize (instead of
			// `on_finalize`) so it's inspectable.
			let _ = CallCounter::<T>::clear(u32::MAX, None);
			T::WeightInfo::on_initialize()
		}

		fn on_idle(_current_block: BlockNumberFor<T>, remaining_weight: Weight) -> Weight {
			let mut meter = WeightMeter::with_limit(remaining_weight);
			Self::continue_reward_distribution(
				&mut meter,
				T::WeightInfo::continue_reward_distribution,
			);
			meter.consumed()
		}
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// Apply a list of configuration updates to the pallet.
		///
		/// Requires Governance.
		#[pallet::call_index(0)]
		#[pallet::weight(T::WeightInfo::update_pallet_config())]
		pub fn update_pallet_config(
			origin: OriginFor<T>,
			updates: BoundedVec<PalletConfigUpdate, ConstU32<10>>,
		) -> DispatchResult {
			// Ensure the extrinsic was executed by the governance
			T::EnsureGovernance::ensure_origin(origin)?;

			for update in updates {
				match update {
					PalletConfigUpdate::SetSlashingRate(slashing_rate) => {
						SlashingRate::<T>::set(slashing_rate);
					},
					// You can used FixedU64::from_rational or from_float to convert the input
					// number to FixedU64.
					// The range is: [0.000000000, 18446744073.709551615]
					// i.e. there are 9 decimal places.
					PalletConfigUpdate::SetFeeScalingRate(fee_scaling_rate) => {
						FeeScalingRate::<T>::set(fee_scaling_rate);
					},
				};
				Self::deposit_event(Event::PalletConfigUpdated { update });
			}
			Ok(())
		}
	}

	#[pallet::genesis_config]
	pub struct GenesisConfig<T: Config> {
		pub total_issuance: T::Balance,
		pub daily_slashing_rate: Permill,
	}

	impl<T: Config> Default for GenesisConfig<T> {
		fn default() -> Self {
			use frame_support::sp_runtime::traits::Zero;
			Self { total_issuance: Zero::zero(), daily_slashing_rate: Permill::zero() }
		}
	}

	#[pallet::genesis_build]
	impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
		fn build(&self) {
			TotalIssuance::<T>::set(self.total_issuance);
			OffchainFunds::<T>::set(self.total_issuance);
			SlashingRate::<T>::set(self.daily_slashing_rate);
		}
	}
}

/// All balance information for a Flip account.
#[derive(
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
	MaxEncodedLen,
	Clone,
	PartialEq,
	Eq,
	Default,
	Debug,
)]
pub struct FlipAccount<Amount> {
	/// Total amount of funds in account. Includes any bonded and vesting funds. Excludes any funds
	/// in the process of being redeemed.
	balance: Amount,

	/// Amount that is bonded and cannot be withdrawn.
	bond: Amount,
}

impl<Balance: AtLeast32BitUnsigned + Copy> FlipAccount<Balance> {
	/// The total balance excludes any funds that are in a pending redemption request.
	pub fn total(&self) -> Balance {
		self.balance
	}

	/// Excludes the bond.
	pub fn liquid(&self) -> Balance {
		self.balance.saturating_sub(self.bond)
	}

	/// The current bond
	pub fn bond(&self) -> Balance {
		self.bond
	}

	/// Account can only be slashed if its balance is higher than 20% of the bond.
	pub fn can_be_slashed(&self, slash_amount: Balance) -> bool {
		self.balance.saturating_sub(slash_amount) > self.bond / 5u32.into()
	}
}

/// Convenient alias for [SignedImbalance].
pub type FlipImbalance<T> = SignedImbalance<<T as Config>::Balance, Surplus<T>>;

impl<T: Config> From<Surplus<T>> for FlipImbalance<T> {
	fn from(surplus: Surplus<T>) -> Self {
		SignedImbalance::Positive(surplus)
	}
}

impl<T: Config> From<Deficit<T>> for FlipImbalance<T> {
	fn from(deficit: Deficit<T>) -> Self {
		SignedImbalance::Negative(deficit)
	}
}

impl<T: Config> Pallet<T> {
	/// The total number of tokens currently on-chain.
	pub fn onchain_funds() -> T::Balance {
		TotalIssuance::<T>::get() - OffchainFunds::<T>::get()
	}

	/// Total funds stored in an account.
	pub fn total_balance_of(account_id: &T::AccountId) -> T::Balance {
		Account::<T>::get(account_id).total()
	}

	/// Amount of funds allocated to a [Reserve].
	pub fn reserved_balance(reserve_id: ReserveId) -> T::Balance {
		Reserve::<T>::get(reserve_id)
	}

	/// Debits an account balance.
	///
	/// *Warning:* Creates the flip account if it doesn't exist already, but *doesn't* ensure that
	/// the `System`-level account exists so should only be used with accounts that are known to
	/// exist.
	///
	/// Use [try_debit](Self::try_debit) instead when the existence of the account is unsure.
	///
	/// Debiting creates a surplus since we now have some funds that need to be allocated somewhere.
	pub fn debit(account_id: &T::AccountId, amount: T::Balance) -> Surplus<T> {
		Surplus::from_acct(account_id, amount)
	}

	/// Debits an account balance, if the account exists and sufficient funds are
	/// available, otherwise returns `None`. Unlike [debit](Self::debit), does not create the
	/// account if it doesn't exist.
	pub fn try_debit(account_id: &T::AccountId, amount: T::Balance) -> Option<Surplus<T>> {
		Surplus::try_from_acct(account_id, amount, false)
	}

	/// Like `try_debit` but debits only the accounts liquid balance. Ensures that we don't burn
	/// more than the available liquidity of the account and never touch the bonded balance.
	pub fn try_debit_from_liquid_funds(
		account_id: &T::AccountId,
		amount: T::Balance,
	) -> Option<Surplus<T>> {
		Surplus::try_from_acct(account_id, amount, true)
	}

	/// Credits an account with some funds. If the amount provided would result in overflow,
	/// does nothing.
	///
	/// Crediting an account creates a deficit since we need to take the credited funds from
	/// somewhere. In a sense we have spent money we don't have.
	pub fn credit(account_id: &T::AccountId, amount: T::Balance) -> Deficit<T> {
		Deficit::from_acct(account_id, amount)
	}

	/// Tries to settle an imbalance against an account. Returns `Ok(())` if the whole amount was
	/// settled, otherwise an `Err` containing any remaining imbalance.
	fn try_settle(
		account_id: &T::AccountId,
		imbalance: FlipImbalance<T>,
	) -> Result<(), FlipImbalance<T>> {
		match imbalance {
			SignedImbalance::Positive(surplus) => {
				let amount = surplus.peek();
				surplus
					.offset(Self::credit(account_id, amount))
					.same()
					.map(SignedImbalance::Positive)
					.unwrap_or_else(SignedImbalance::Negative)
			},
			SignedImbalance::Negative(deficit) => {
				let amount = deficit.peek();
				deficit
					.offset(Self::debit(account_id, amount))
					.same()
					.map(SignedImbalance::Negative)
					.unwrap_or_else(SignedImbalance::Positive)
			},
		}
		.drop_zero()
	}

	/// Settles an imbalance against an account. Any excess is reverted to source according to the
	/// rules defined in RevertImbalance.
	pub fn settle(account_id: &T::AccountId, imbalance: FlipImbalance<T>) {
		if let Err(remaining) = Self::try_settle(account_id, imbalance) {
			// Note `remaining` will be dropped and automatically reverted at the end of this
			// block.
			let (source, remainder) = match remaining {
				SignedImbalance::Positive(surplus) => (surplus.source.clone(), surplus.peek()),
				SignedImbalance::Negative(deficit) => (deficit.source.clone(), deficit.peek()),
			};
			Self::deposit_event(Event::<T>::RemainingImbalance {
				who: source,
				remaining_imbalance: remainder,
			});
		}
	}

	/// Create some funds that have been added to the chain from outside.
	fn bridge_in(amount: T::Balance) -> Surplus<T> {
		Surplus::from_offchain(amount)
	}

	/// Send some funds off-chain.
	fn bridge_out(amount: T::Balance) -> Deficit<T> {
		Deficit::from_offchain(amount)
	}

	/// Withdraws *up to* `amount` from a reserve.
	///
	/// *Warning:* if the reserve does not exist, it will be created as a side effect.
	pub fn withdraw_reserves(reserve_id: ReserveId, amount: T::Balance) -> Surplus<T> {
		Surplus::from_reserve(reserve_id, amount)
	}

	/// Tries to withdraw funds from a reserve. Fails if the reserve doesn't exist or has
	/// insufficient funds.
	pub fn try_withdraw_reserves(
		reserve_id: ReserveId,
		amount: T::Balance,
	) -> Result<Surplus<T>, DispatchError> {
		Surplus::try_from_reserve(reserve_id, amount)
			.ok_or_else(|| Error::<T>::InsufficientReserves.into())
	}

	/// Tries to withdraw funds from a pending redemption. Fails if the redemption doesn't exist
	pub fn try_withdraw_pending_redemption(
		account_id: &T::AccountId,
	) -> Result<Surplus<T>, DispatchError> {
		Surplus::try_from_pending_redemptions_reserve(account_id)
			.ok_or_else(|| Error::<T>::NoPendingRedemptionForThisID.into())
	}

	/// Deposit `amount` into the reserve identified by a `reserve_id`. Creates the reserve it it
	/// doesn't exist already.
	pub fn deposit_reserves(reserve_id: ReserveId, amount: T::Balance) -> Deficit<T> {
		Deficit::from_reserve(reserve_id, amount)
	}

	/// Create a pending redemptions reserve owned by some `account_id`.
	pub fn deposit_pending_redemption(account_id: &T::AccountId, amount: T::Balance) -> Deficit<T> {
		Deficit::from_pending_redemptions_reserve(account_id, amount)
	}

	/// Transfer liquid funds from one account to another.
	pub fn transfer(
		from: &T::AccountId,
		to: &T::AccountId,
		amount: T::Balance,
	) -> Result<(), DispatchError> {
		let surplus = Self::try_debit_from_liquid_funds(from, amount)
			.ok_or(Error::<T>::InsufficientLiquidity)?;
		match surplus.offset(Self::credit(to, amount)) {
			frame_support::traits::SameOrOther::None => Ok::<_, Error<T>>(()),
			frame_support::traits::SameOrOther::Same(s) =>
				s.drop_zero().map_err(|_| Error::<T>::InsufficientLiquidity),
			frame_support::traits::SameOrOther::Other(d) =>
				d.drop_zero().map_err(|_| Error::<T>::InsufficientLiquidity),
		}?;
		Ok(())
	}

	fn slash(account_id: &T::AccountId, slash_amount: T::Balance) {
		if !slash_amount.is_zero() && Account::<T>::get(account_id).can_be_slashed(slash_amount) {
			Pallet::<T>::settle(
				account_id,
				Pallet::<T>::burn_or_deposit_to_reserve(slash_amount).into(),
			);
			Self::deposit_event(Event::<T>::SlashingPerformed {
				who: account_id.clone(),
				amount: slash_amount,
			})
		}
	}

	/// Bridge in funds from off-chain and deposit them into the fee distribution reserve.
	fn bridge_in_to_distribution_reserve(amount: T::Balance) {
		let _ = Self::bridge_in(amount)
			.offset(Self::deposit_reserves(ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID, amount));
	}

	/// Bridges in the pending off-chain rewards and fixes the amount to pay out to `epoch_index`'s
	/// payees, which happens in `on_idle`. Returns the amount bridged in.
	pub fn trigger_flip_reward_distribution(epoch_index: EpochIndex) -> T::Balance {
		// Bridge in any pending offchain rewards and deposit them into the distribution reserve so
		// that everything is distributed from a single source.
		let offchain_flip_to_distribute = FlipToDistribute::<T>::take();
		let offchain_flip_bridged: T::Balance = if offchain_flip_to_distribute > Zero::zero() {
			let as_u128: u128 = offchain_flip_to_distribute
				.try_into()
				.expect("checked for positive number above");
			let amount: T::Balance = as_u128.into();
			Pallet::<T>::bridge_in_to_distribution_reserve(amount);
			amount
		} else {
			FlipToDistribute::<T>::put(offchain_flip_to_distribute);
			Zero::zero()
		};

		if let Some(unfinished) = PendingRewardDistribution::<T>::get() {
			cf_runtime_utilities::log_or_panic!(
				"Reward distribution for epoch {} did not finish before epoch {} ended; its remaining {:?} goes to that epoch's payees instead.",
				unfinished.epoch_index,
				epoch_index,
				unfinished.undistributed
			);
		}
		let total = Reserve::<T>::get(ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID);
		PendingRewardDistribution::<T>::put(RewardDistributionProgress {
			epoch_index,
			total,
			undistributed: total,
			resume_from: None,
		});

		offchain_flip_bridged
	}

	/// Pays out as much of the pending reward distribution as `meter` allows, with `weight` as
	/// described in [RewardsDistribution::distribute].
	pub(crate) fn continue_reward_distribution(
		meter: &mut WeightMeter,
		weight: impl Fn(u32, u32) -> Weight,
	) {
		if meter.try_consume(T::DbWeight::get().reads(1)).is_err() {
			return;
		}
		let Some(RewardDistributionProgress {
			epoch_index,
			total,
			mut undistributed,
			resume_from: previous_cursor,
		}) = PendingRewardDistribution::<T>::get()
		else {
			return;
		};
		// The fixed cost includes reading the epoch's payees, so it is charged before `distribute`.
		if meter.try_consume(weight(0, 0)).is_err() {
			return;
		}

		let mut flip_distributed_map = BTreeMap::new();
		let resume_from = T::RewardsDistribution::distribute(
			epoch_index,
			total,
			previous_cursor.clone(),
			|step| match step {
				DistributionStep::ReadGroup =>
					meter.try_consume(T::DbWeight::get().reads(1)).is_ok(),
				DistributionStep::LoadGroup { payees } =>
					meter.try_consume(weight(0, payees).saturating_sub(weight(0, 0))).is_ok(),
				DistributionStep::Pay { account, amount, group_size } => {
					if meter
						.try_consume(weight(1, group_size).saturating_sub(weight(0, group_size)))
						.is_err()
					{
						return false;
					}
					// Accounts reaped since the epoch ended forfeit their share to the next epoch,
					// since crediting them would recreate their balance without an account to own
					// it.
					if amount.is_zero() || !frame_system::Pallet::<T>::account_exists(account) {
						return true;
					}
					Pallet::<T>::settle(
						account,
						Pallet::<T>::withdraw_reserves(
							ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID,
							amount,
						)
						.into(),
					);
					undistributed.saturating_reduce(amount);
					flip_distributed_map
						.entry(account.clone())
						.and_modify(|e: &mut T::Balance| *e = e.saturating_add(amount))
						.or_insert(amount);
					true
				},
			},
		);

		if !flip_distributed_map.is_empty() {
			Self::deposit_event(Event::FlipDistributed {
				amounts: flip_distributed_map.into_iter().collect(),
			});
		}
		match resume_from {
			None => PendingRewardDistribution::<T>::kill(),
			Some(cursor) if Some(&cursor) != previous_cursor.as_ref() =>
				PendingRewardDistribution::<T>::put(RewardDistributionProgress {
					epoch_index,
					total,
					undistributed,
					resume_from: Some(cursor),
				}),
			Some(_) => {},
		}
	}

	/// Fee rewards pending distribution to authorities: the balance of the on-chain distribution
	/// reserve plus any off-chain accumulated fees, less what is still owed for an ended epoch.
	pub fn pending_rewards() -> u128 {
		let owed_for_ended_epoch = PendingRewardDistribution::<T>::get()
			.map(|distribution| distribution.undistributed.into())
			.unwrap_or_default();
		FlipToDistribute::<T>::get()
			.try_into()
			.unwrap_or(0u128)
			.saturating_add(Reserve::<T>::get(ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID).into())
			.saturating_sub(owed_for_ended_epoch)
	}

	/// Deposits `amount` into the reserve to be distributed to authorities as fee rewards.
	fn burn_or_deposit_to_reserve(amount: T::Balance) -> Deficit<T> {
		Self::deposit_reserves(ONCHAIN_FLIP_TO_DISTRIBUTE_RESERVE_ID, amount)
	}
}

impl<T: Config> FundingInfo for Pallet<T> {
	type AccountId = T::AccountId;
	type Balance = T::Balance;

	fn total_balance_of(account_id: &Self::AccountId) -> Self::Balance {
		Self::total_balance_of(account_id)
	}

	fn total_onchain_funds() -> Self::Balance {
		Self::onchain_funds()
	}
}

impl<T: Config> FeePayment for Pallet<T> {
	type Amount = T::Balance;
	type AccountId = T::AccountId;

	#[cfg(feature = "runtime-benchmarks")]
	fn credit_to_account(account_id: &Self::AccountId, amount: Self::Amount) {
		use frame_support::traits::HandleLifetime;
		if !frame_system::Pallet::<T>::account_exists(account_id) {
			frame_system::Provider::<T>::created(account_id)
				.expect("Cannot fail (see implementation).");
		}
		<Pallet<T> as cf_traits::Funding>::credit_funds(account_id, amount);
	}

	fn try_take_fee(
		account_id: &Self::AccountId,
		amount: Self::Amount,
	) -> frame_support::dispatch::DispatchResult {
		if let Some(surplus) = Pallet::<T>::try_debit_from_liquid_funds(account_id, amount) {
			let _ = surplus.offset(Pallet::<T>::burn_or_deposit_to_reserve(amount));
			Ok(())
		} else {
			Err(Error::<T>::InsufficientLiquidity.into())
		}
	}

	fn add_to_offchain_flip_to_be_distributed(amount: i128) {
		FlipToDistribute::<T>::mutate(|flip| flip.saturating_accrue(amount));
	}

	fn bridge_in_to_onchain_reserve(amount: Self::Amount) {
		Pallet::<T>::bridge_in_to_distribution_reserve(amount);
	}
}

pub struct Bonder<T>(PhantomData<T>);

impl<T: Config> Bonding for Bonder<T> {
	type AccountId = T::AccountId;
	type Amount = T::Balance;

	fn update_bond(account_id: &Self::AccountId, new_bond: Self::Amount) {
		Account::<T>::mutate(account_id, |FlipAccount { balance, bond }| {
			*bond = core::cmp::min(new_bond, *balance);
		});
		Pallet::<T>::deposit_event(Event::BondUpdated { account_id: account_id.clone(), new_bond });
	}

	fn bond(account_id: &Self::AccountId) -> Self::Amount {
		Account::<T>::get(account_id).bond()
	}
}

/// This pallet's deregistration hooks, in run order.
pub type PalletDeregistrationHooks<T> = Bonder<T>;

impl<T: Config> DeregistrationHooks for Bonder<T> {
	type AccountId = T::AccountId;
	type Error = Error<T>;

	fn check(account_id: &Self::AccountId) -> Result<(), Error<T>> {
		if Account::<T>::get(account_id).bond.is_zero() {
			Ok(())
		} else {
			Err(Error::AccountBonded)
		}
	}
}

impl<T: Config> AccountInfo for Pallet<T> {
	type AccountId = T::AccountId;
	type Amount = T::Amount;
	fn balance(account_id: &T::AccountId) -> T::Amount {
		Account::<T>::get(account_id).total()
	}

	fn bond(account_id: &T::AccountId) -> T::Amount {
		Account::<T>::get(account_id).bond()
	}

	fn liquid_funds(account_id: &T::AccountId) -> T::Amount {
		Account::<T>::get(account_id).liquid()
	}
}

impl<T: Config> cf_traits::Funding for Pallet<T> {
	type AccountId = T::AccountId;
	type Balance = T::Balance;

	fn credit_funds(account_id: &Self::AccountId, amount: Self::Balance) -> Self::Balance {
		let incoming = Self::bridge_in(amount);
		Self::settle(account_id, SignedImbalance::Positive(incoming));
		Self::total_balance_of(account_id)
	}

	fn try_initiate_redemption(
		account_id: &Self::AccountId,
		amount: Self::Balance,
	) -> Result<(), DispatchError> {
		ensure!(amount <= Self::liquid_funds(account_id), Error::<T>::InsufficientLiquidity);
		Self::settle(account_id, Self::deposit_pending_redemption(account_id, amount).into());

		Ok(())
	}

	fn finalize_redemption(account_id: &T::AccountId) -> Result<(), DispatchError> {
		// Get the total redemption amount.
		let imbalance: Surplus<T> = Self::try_withdraw_pending_redemption(account_id)?;
		let amount = imbalance.peek();
		let res = imbalance.offset(Self::bridge_out(amount));
		debug_assert!(
			res.try_none().is_ok(),
			"Bridge Out + Burned Fee should consume the entire Redemption amount."
		);
		Ok(())
	}

	fn revert_redemption(account_id: &Self::AccountId) -> Result<(), DispatchError> {
		// redemption reverts automatically when dropped
		let imbalance = Self::try_withdraw_pending_redemption(account_id)?;
		Self::settle(account_id, imbalance.into());
		Ok(())
	}

	fn try_transfer(
		amount: Self::Balance,
		from: &Self::AccountId,
		to: &Self::AccountId,
	) -> Result<(), DispatchError> {
		ensure!(from != to, Error::<T>::CanNotTransferToSelf);
		Pallet::<T>::transfer(from, to, amount)?;
		Ok(())
	}
}

pub struct BurnFlipAccount<T: Config>(PhantomData<T>);

/// Implementation of `OnKilledAccount` ensures that we reconcile any flip dust remaining in the
/// account by burning it.
impl<T: Config> OnKilledAccount<T::AccountId> for BurnFlipAccount<T> {
	fn on_killed_account(account_id: &T::AccountId) {
		let dust = Pallet::<T>::total_balance_of(account_id);
		Pallet::<T>::settle(account_id, Pallet::<T>::burn_or_deposit_to_reserve(dust).into());
		Account::<T>::remove(account_id);
		Pallet::<T>::deposit_event(Event::AccountReaped {
			who: account_id.clone(),
			dust_burned: dust,
		});
	}
}

pub struct FlipSlasher<T: Config>(PhantomData<T>);

impl<T: Config> Slashing for FlipSlasher<T> {
	type AccountId = T::AccountId;
	type BlockNumber = BlockNumberFor<T>;
	type Balance = T::Balance;

	fn slash_balance(account_id: &Self::AccountId, slash_amount: Self::Balance) {
		Pallet::<T>::slash(account_id, slash_amount);
	}

	fn calculate_slash_amount(
		account_id: &Self::AccountId,
		blocks_offline: Self::BlockNumber,
	) -> Self::Balance {
		// SlashingRate is for a full day, so need to scale it down to the number of blocks.
		let scaled_slashing_rate = Permill::from_rational(blocks_offline, T::BlocksPerDay::get()) *
			SlashingRate::<T>::get();

		scaled_slashing_rate * Account::<T>::get(account_id).bond
	}
}
