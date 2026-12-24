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

#[cfg(test)]
mod mock;

mod benchmarking;
pub mod migrations;

pub mod weights;
use core::marker::PhantomData;

use frame_support::{Deserialize, Serialize};
pub use weights::WeightInfo;

#[cfg(test)]
mod tests;

use cf_chains::{evm::Address as EthereumAddress, RegisterRedemption};
use cf_primitives::{chains::assets::eth::Asset as EthAsset, AccountRole, AssetAmount};
use cf_runtime_utilities::log_or_panic;
use cf_traits::{
	impl_pallet_safe_mode, AccountInfo, AccountRoleRegistry, Broadcaster, Chainflip, FeePayment,
	FundAccount, Funding, FundingSource, GetMinimumFunding, MoveFlipToGateway,
	RedeemAddressBinding, RedemptionCheck, SpawnAccount,
};
use cf_utilities::derive_common_traits;
use codec::{Decode, DecodeWithMemTracking, Encode};
use frame_support::{
	dispatch::{DispatchResult, GetDispatchInfo},
	ensure,
	sp_runtime::{
		traits::{One, UniqueSaturatedInto, Zero},
		Saturating,
	},
	storage::TransactionOutcome,
	traits::{
		EnsureOrigin, HandleLifetime, IsType, OnKilledAccount, OriginTrait, StorageVersion,
		UnfilteredDispatchable, UnixTime,
	},
	transactional,
};
use frame_system::pallet_prelude::OriginFor;
pub use pallet::*;
use scale_info::TypeInfo;
use sp_runtime::{traits::ConstU32, BoundedVec, DispatchError};
use sp_std::{cmp::min, collections::btree_map::BTreeMap, fmt::Debug, prelude::*};

#[derive(Encode, Decode, PartialEq, Debug, TypeInfo)]
pub enum Pending {
	Pending,
}
pub const STORAGE_VERSION_U16: u16 = 4;
pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(STORAGE_VERSION_U16);

#[derive(Encode, Decode, PartialEq, Debug, TypeInfo)]
pub struct PendingRedemptionInfo<FlipBalance> {
	pub total: FlipBalance,
	pub restricted: FlipBalance,
	pub redeem_address: EthereumAddress,
}

#[derive(Copy, Clone, Debug)]
pub struct Redemption<T: Config> {
	/// The amount of FLIP that will be redeemed.
	pub redeem_amount: T::Amount,
	/// The Fee that will be charged for the redemption, on top of the redeem_amount.
	pub redemption_fee: T::Amount,
	/// The amount of the redemption that is restricted.
	pub restricted_redeem_amount: T::Amount,
	/// The account that is redeeming.
	pub account_id: T::AccountId,
	/// The Ethereum address to take into account for any redemption restrictions.
	pub redemption_address: Option<EthereumAddress>,
	/// Whether this redemption would leave the account with a zero balance, in which case the
	/// account's role needs to be deregistered before the funds can leave it.
	pub empties_account: bool,
}

impl<T: Config> Redemption<T> {
	pub fn for_redeem(
		account_id: &T::AccountId,
		amount: RedemptionAmount<FlipBalance<T>>,
		redemption_address: &EthereumAddress,
	) -> Result<Self, Error<T>> {
		Self::new(
			account_id,
			amount,
			Some(redemption_address),
			RedemptionTax::<T>::get(),
			&RestrictedBalances::<T>::get(account_id),
			Some(redemption_address),
			MinimumFunding::<T>::get(),
		)
	}
	pub fn for_rebalance(
		source_account_id: &T::AccountId,
		amount: RedemptionAmount<FlipBalance<T>>,
		redemption_address: Option<EthereumAddress>,
	) -> Result<Self, Error<T>> {
		Self::new(
			source_account_id,
			amount,
			redemption_address.as_ref(),
			Zero::zero(),
			&RestrictedBalances::<T>::get(source_account_id),
			redemption_address.as_ref(),
			MinimumFunding::<T>::get(),
		)
	}
	pub fn for_rpc(account_id: &T::AccountId) -> Result<Self, Error<T>> {
		Self::new(
			account_id,
			RedemptionAmount::Max,
			None,
			RedemptionTax::<T>::get(),
			&RestrictedBalances::<T>::get(account_id),
			None,
			MinimumFunding::<T>::get(),
		)
	}

	/// Creates a new Redemption instance, ensuring that the account has sufficient balance.
	fn new(
		account_id: &T::AccountId,
		amount: RedemptionAmount<FlipBalance<T>>,
		redemption_address: Option<&EthereumAddress>,
		redemption_fee: FlipBalance<T>,
		restricted_balances: &BTreeMap<EthereumAddress, FlipBalance<T>>,
		bound_redeem_address: Option<&EthereumAddress>,
		minimum_funding: FlipBalance<T>,
	) -> Result<Self, Error<T>> {
		if let Some(address) = redemption_address {
			if let Some(bound_address) = bound_redeem_address {
				ensure!(
					bound_address == address || restricted_balances.contains_key(address),
					Error::<T>::AccountBindingRestrictionViolated
				);
			}
		}

		let total_restricted = restricted_balances.values().copied().sum::<FlipBalance<T>>();
		let account_balance = T::Flip::balance(account_id);
		let bond = T::Flip::bond(account_id);

		// If the account balance is less than the total restricted balance, we need to
		// capture this deficit and account for it during balance checks. This scenario is
		// unlikely, but possible if an account is slashed, for example.
		//
		// Example:
		// - Account balance: 100
		// - Bond: 0
		// - Total restricted balance: 150 (A: 100, B: 50)
		// - Restricted deficit: 150 - 100 = 50
		//
		// In the above example, even before the withdrawal, the account is 50 FLIP short of the
		// total restricted balance. If we apply restricted balance checks naively (ignoring the
		// deficit), it would be impossible to redeem any funds because the remainder would
		// *always* be too little to cover the restricted total.
		//
		// This is what is captured by `restricted_deficit` below.
		let restricted_deficit = total_restricted.saturating_sub(account_balance);

		// Calculate how much restricted balance would remain after this redemption
		let (restricted_debit_amount, remaining_restricted) =
			if let Some(address) = redemption_address {
				// If redeeming from a specific restricted address, reduce that restriction
				let available_restricted =
					restricted_balances.get(address).copied().unwrap_or_default();
				let restricted_debit_amount = match amount {
					RedemptionAmount::Max => available_restricted,
					RedemptionAmount::Exact(desired) =>
						min(desired + redemption_fee, available_restricted),
				};
				(
					restricted_debit_amount,
					total_restricted
						.saturating_sub(restricted_deficit)
						.saturating_sub(restricted_debit_amount),
				)
			} else {
				// If not redeeming from a restricted address, only account for the deficit
				(Zero::zero(), total_restricted.saturating_sub(restricted_deficit))
			};

		let required_stake = T::RedemptionChecker::required_stake(account_id);

		// Available funds are total balance minus the largest amount that must stay in the account.
		let liquid_balance =
			account_balance.saturating_sub(bond.max(remaining_restricted).max(required_stake));

		let applied_fee = match amount {
			RedemptionAmount::Max if liquid_balance == account_balance => Zero::zero(),
			_ => redemption_fee,
		};

		let (debit_amount, redeem_amount) = match amount {
			RedemptionAmount::Max => {
				// Without this, the redeem amount would saturate to zero while the fee is still
				// charged in full, so the balance checks below would be applied to a debit amount
				// smaller than what is actually taken from the account.
				ensure!(liquid_balance > applied_fee, Error::<T>::InsufficientBalance);
				(liquid_balance, liquid_balance.saturating_sub(applied_fee))
			},
			RedemptionAmount::Exact(amount) => (amount.saturating_add(applied_fee), amount),
		};

		ensure!(debit_amount <= account_balance, Error::<T>::InsufficientBalance);
		let remaining_balance = account_balance.saturating_sub(debit_amount);
		ensure!(remaining_balance >= bond, Error::<T>::BondViolation);
		ensure!(remaining_balance >= required_stake, Error::<T>::BelowRequiredStake);
		ensure!(
			remaining_balance >= remaining_restricted,
			Error::<T>::InsufficientUnrestrictedFunds
		);
		ensure!(
			remaining_balance == Zero::zero() || remaining_balance >= minimum_funding,
			Error::<T>::BelowMinimumFunding
		);

		Ok(Redemption {
			redeem_amount,
			redemption_fee: applied_fee,
			// The bond or required stake can cap a `Max` redemption below the restricted balance:
			// only the restricted funds actually debited are restored if the redemption expires.
			restricted_redeem_amount: restricted_debit_amount
				.min(debit_amount)
				.saturating_sub(applied_fee),
			account_id: account_id.clone(),
			redemption_address: redemption_address.cloned(),
			empties_account: remaining_balance.is_zero(),
		})
	}

	/// Deregisters the account's role if this redemption would empty it, so that the account can be
	/// reaped once the redemption settles.
	pub fn deregister_account_if_emptied(&self) -> DispatchResult {
		if !self.empties_account {
			return Ok(())
		}

		match T::AccountRoleRegistry::account_role(&self.account_id) {
			AccountRole::Unregistered => {},
			AccountRole::LiquidityProvider =>
				T::AccountRoleRegistry::deregister_as_liquidity_provider(&self.account_id)?,
			_ => return Err(Error::<T>::AccountMustBeUnregistered.into()),
		}

		ensure!(
			frame_system::Pallet::<T>::can_dec_provider(&self.account_id),
			Error::<T>::AccountHasRemainingConsumers
		);

		Ok(())
	}

	/// Returns the total debit amount, which is the sum of the redeem amount and the redemption
	/// fee.
	pub fn total_debit_amount(&self) -> T::Amount {
		self.redeem_amount.saturating_add(self.redemption_fee)
	}

	pub fn take_fee(&self) -> Result<(), Error<T>> {
		ensure!(
			T::Flip::try_take_fee(&self.account_id, self.redemption_fee).is_ok(),
			Error::<T>::InsufficientBalance
		);
		Ok(())
	}

	/// Apply required changes to the restricted balances of affected accounts.
	///
	/// Restricted balances of the source account will be reduced by the total debit amount, and if
	/// a target account is provided, the restricted balance of the target account will be
	/// increased by the redeem amount.
	pub fn update_restricted_balances(
		&self,
		target: Option<&T::AccountId>,
	) -> Result<(), Error<T>> {
		let Some(restricted_address) = self.redemption_address else {
			// If no redemption address is specified, we don't need to update restricted balances.
			return Ok(());
		};

		RestrictedBalances::<T>::mutate(&self.account_id, |source_restricted_balances| {
			// If necessary, update account restrictions.
			if let Some(restricted_balance) =
				source_restricted_balances.get_mut(&restricted_address)
			{
				// Use the full debit amount here - fees are paid by restricted funds by default.
				restricted_balance.saturating_reduce(self.total_debit_amount());
				// ensure that the remaining restricted balance is zero or above MinimumFunding
				ensure!(
					restricted_balance.is_zero() ||
						*restricted_balance >= MinimumFunding::<T>::get(),
					Error::<T>::RestrictedBalanceBelowMinimumFunding
				);

				if restricted_balance.is_zero() {
					source_restricted_balances.remove(&restricted_address);
				}
				if let Some(target) = target {
					RestrictedBalances::<T>::mutate(target, |restrictions| {
						restrictions
							.entry(restricted_address)
							.and_modify(|balance| *balance += self.redeem_amount)
							.or_insert(self.redeem_amount);
					});
				}
				Ok(())
			} else {
				Ok(())
			}
		})
	}
}

impl_pallet_safe_mode!(PalletSafeMode; redeem_enabled);

#[frame_support::pallet]
pub mod pallet {
	use super::*;
	use cf_chains::eth::Ethereum;
	use cf_primitives::BroadcastId;
	use cf_traits::{Issuance, RedemptionCheck};
	use frame_support::{pallet_prelude::*, storage::with_transaction, Parameter};
	use frame_system::pallet_prelude::*;

	use sp_std::time::Duration;

	pub type AccountId<T> = <T as frame_system::Config>::AccountId;

	pub type RuntimeOrigin<T> = <T as frame_system::Config>::RuntimeOrigin;

	pub type FundingAttempt<Amount> = (EthereumAddress, Amount);

	pub type FlipBalance<T> = <T as Chainflip>::Amount;

	pub type EthTransactionHash = [u8; 32];

	#[derive(
		Copy,
		Clone,
		Debug,
		PartialEq,
		Eq,
		Encode,
		Decode,
		DecodeWithMemTracking,
		MaxEncodedLen,
		TypeInfo,
		Ord,
		PartialOrd,
		Serialize,
		Deserialize,
	)]
	pub enum RedemptionAmount<T> {
		Max,
		Exact(T),
	}

	impl<T> RedemptionAmount<T> {
		pub fn try_fmap<B, E>(
			self,
			f: impl FnOnce(T) -> Result<B, E>,
		) -> Result<RedemptionAmount<B>, E> {
			match self {
				RedemptionAmount::Max => Ok(RedemptionAmount::Max),
				RedemptionAmount::Exact(amount) => Ok(RedemptionAmount::Exact(f(amount)?)),
			}
		}
	}

	impl<T> From<T> for RedemptionAmount<T> {
		fn from(t: T) -> Self {
			Self::Exact(t)
		}
	}

	#[pallet::config]
	#[pallet::disable_frame_system_supertrait_check]
	pub trait Config: Chainflip {
		/// The type containing all calls that are dispatchable from the threshold source.
		type ThresholdCallable: From<Call<Self>>;

		type FunderId: AsRef<[u8; 32]> + IsType<<Self as frame_system::Config>::AccountId>;

		/// The Flip token implementation.
		type Flip: Funding<AccountId = <Self as frame_system::Config>::AccountId, Balance = Self::Amount>
			+ AccountInfo<AccountId = Self::AccountId, Amount = Self::Amount>
			+ FeePayment<Amount = Self::Amount, AccountId = <Self as frame_system::Config>::AccountId>
			+ Issuance<Balance = Self::Amount, AccountId = <Self as frame_system::Config>::AccountId>;

		type Broadcaster: Broadcaster<Ethereum, ApiCall = Self::RegisterRedemption>;

		/// Ensure that only threshold signature consensus can post a signature.
		type EnsureThresholdSigned: EnsureOrigin<Self::RuntimeOrigin>;

		/// The implementation of the register redemption transaction.
		type RegisterRedemption: RegisterRedemption + Member + Parameter;

		/// Something that provides the current time.
		type TimeSource: UnixTime;

		/// Provide information on current bidders
		type RedemptionChecker: RedemptionCheck<
			ValidatorId = Self::AccountId,
			Amount = Self::Amount,
		>;

		/// Calls that are dispatchable via ethereum contract
		type EthereumSCApi: UnfilteredDispatchable<RuntimeOrigin = Self::RuntimeOrigin>
			+ Member
			+ Parameter
			+ GetDispatchInfo;

		/// Safe Mode access.
		type SafeMode: Get<PalletSafeMode>;

		/// Earmarks Flip held in the Vault for transfer to the State Chain Gateway.
		type MoveFlipToGateway: MoveFlipToGateway;

		/// Benchmark stuff
		type WeightInfo: WeightInfo;
	}

	#[pallet::pallet]
	#[pallet::storage_version(STORAGE_VERSION)]
	#[pallet::without_storage_info]
	pub struct Pallet<T>(PhantomData<T>);

	/// PendingRedemptions stores a Pending enum for the account until the redemption is executed
	/// or the redemption expires.
	#[pallet::storage]
	pub type PendingRedemptions<T: Config> = StorageMap<
		_,
		Blake2_128Concat,
		AccountId<T>,
		PendingRedemptionInfo<FlipBalance<T>>,
		OptionQuery,
	>;

	/// The minimum amount a user can fund their account with, and therefore the minimum balance
	/// they must have remaining after they redeem.
	#[pallet::storage]
	pub type MinimumFunding<T: Config> = StorageValue<_, T::Amount, ValueQuery>;

	/// TTL for a redemption from the moment of issue.
	#[pallet::storage]
	pub type RedemptionTTLSeconds<T: Config> = StorageValue<_, u64, ValueQuery>;

	/// Registered addresses for an executor.
	#[pallet::storage]
	pub type BoundExecutorAddress<T: Config> =
		StorageMap<_, Blake2_128Concat, AccountId<T>, EthereumAddress, OptionQuery>;

	/// List of restricted addresses
	#[pallet::storage]
	pub type RestrictedAddresses<T: Config> =
		StorageMap<_, Blake2_128Concat, EthereumAddress, (), OptionQuery>;

	/// Map that bookkeeps the restricted balances for each address
	#[pallet::storage]
	pub type RestrictedBalances<T: Config> = StorageMap<
		_,
		Blake2_128Concat,
		AccountId<T>,
		BTreeMap<EthereumAddress, FlipBalance<T>>,
		ValueQuery,
	>;

	/// Map of bound addresses for accounts.
	#[pallet::storage]
	pub type BoundRedeemAddress<T: Config> =
		StorageMap<_, Blake2_128Concat, AccountId<T>, EthereumAddress>;

	/// The fee levied for every redemption request. Can be updated by Governance.
	#[pallet::storage]
	pub type RedemptionTax<T: Config> = StorageValue<_, T::Amount, ValueQuery>;

	/// Mapping of spawned accounts to their parent accounts.
	#[pallet::storage]
	pub type ParentAccount<T: Config> =
		StorageMap<_, Identity, T::AccountId, T::AccountId, OptionQuery>;

	#[pallet::event]
	#[pallet::generate_deposit(pub(super) fn deposit_event)]
	pub enum Event<T: Config> {
		/// An account has been funded with some FLIP.
		Funded {
			account_id: AccountId<T>,
			source: FundingSource,
			funds_added: FlipBalance<T>,
			// may include rewards earned
			total_balance: FlipBalance<T>,
		},

		// Someone has requested to redeem some FLIP into their Ethereum wallet.
		RedemptionRequested {
			account_id: AccountId<T>,
			amount: FlipBalance<T>,
			broadcast_id: BroadcastId,
			// Unix time.
			expiry_time: u64,
		},

		/// A node has redeemed their FLIP on the Ethereum chain. \[account_id,
		/// redeemed_amount\]
		RedemptionSettled {
			account_id: AccountId<T>,
			amount: FlipBalance<T>,
			tx_hash: EthTransactionHash,
		},

		/// A redemption has expired without being executed.
		RedemptionExpired { account_id: AccountId<T>, tx_hash: EthTransactionHash },

		/// A new restricted address has been added
		AddedRestrictedAddress { address: EthereumAddress },

		/// A restricted address has been removed
		RemovedRestrictedAddress { address: EthereumAddress },

		/// A funding attempt has failed.
		FailedFundingAttempt {
			account_id: AccountId<T>,
			withdrawal_address: EthereumAddress,
			amount: FlipBalance<T>,
		},

		/// The minimum funding amount has been updated.
		MinimumFundingUpdated { new_minimum: T::Amount },

		/// The Withdrawal Tax has been updated.
		RedemptionTaxAmountUpdated { amount: T::Amount },

		/// The redemption amount was zero, so no redemption was made. The tax was still levied.
		RedemptionAmountZero { account_id: AccountId<T> },

		/// An account has been bound to an address.
		BoundRedeemAddress { account_id: AccountId<T>, address: EthereumAddress },

		/// An account has been bound to an executor address.
		BoundExecutorAddress { account_id: AccountId<T>, address: EthereumAddress },

		/// A rebalance between two accounts has been executed.
		Rebalance {
			source_account_id: AccountId<T>,
			recipient_account_id: AccountId<T>,
			amount: FlipBalance<T>,
		},
		SCCallExecuted {
			caller: AccountId<T>,
			sc_call: T::EthereumSCApi,
			eth_tx_hash: EthTransactionHash,
		},
		SCCallCannotBeExecuted {
			caller: AccountId<T>,
			sc_call: T::EthereumSCApi,
			call_error: frame_support::dispatch::DispatchErrorWithPostInfo,
			eth_tx_hash: EthTransactionHash,
		},
		SCCallCannotBeDecoded {
			caller: AccountId<T>,
			sc_call_bytes: Vec<u8>,
			eth_tx_hash: EthTransactionHash,
		},
	}

	#[pallet::error]
	pub enum Error<T> {
		/// An invalid redemption has been witnessed: the account has no pending redemptions.
		NoPendingRedemption,

		/// The redeemer tried to redeem despite having a redemption already pending.
		PendingRedemption,

		/// When requesting a redemption, you must not have an amount below the minimum.
		BelowMinimumFunding,

		/// When requesting a redemption, all restricted balances must be above the minimum.
		RestrictedBalanceBelowMinimumFunding,

		/// There are not enough unrestricted funds to process the redemption.
		InsufficientUnrestrictedFunds,

		/// Minimum funding amount must be greater than the redemption tax.
		InvalidMinimumFundingUpdate,

		/// Redemption tax must be less than the minimum funding amount.
		InvalidRedemptionTaxUpdate,

		/// The account has insufficient funds to pay for the redemption.
		InsufficientBalance,

		/// The account is already bound to an address.
		AccountAlreadyBound,

		/// The account is bound to a withdrawal address.
		AccountBindingRestrictionViolated,

		/// Redeem is disabled due to Safe Mode.
		RedeemDisabled,

		/// The executor for this account is bound to another address.
		ExecutorBindingRestrictionViolated,

		/// The account is already bound to an executor address.
		ExecutorAddressAlreadyBound,

		/// The account cannot be reaped before it is unregistered.
		AccountMustBeUnregistered,

		/// During auction phase its not possible to rebalance to a non-bidding validator if the
		/// source validator is currently bidding.
		CanNotRebalanceToNotBiddingValidator,

		/// The withdrawal would leave the account with a balance below the bond.
		BondViolation,

		/// Funds can only be sent to accounts that already exist.
		AccountMustExist,

		/// The rebalance amount must be at least the minimum funding amount.
		MinimumRebalanceAmount,

		/// Cannot spawn an account that already exists.
		AccountAlreadyExists,

		/// Cannot spawn a sub-account if the parent account is bidding in an auction.
		CannotSpawnDuringAuctionPhase,

		/// Cannot spawn a sub-account from another sub-account.
		CannotSpawnFromSubAccount,

		/// The account has remaining consumers (eg. subaccounts), so it cannot be reaped.
		AccountHasRemainingConsumers,

		/// The sub-account ID derivation failed, should never happen.
		SubAccountIdDerivationFailed,

		/// The withdrawal would leave the account below the stake its role requires (e.g. the
		/// minimum validator stake). Deregister the account first to withdraw the rest.
		BelowRequiredStake,
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// Get FLIP that is held for me by the system, signed by my authority key.
		///
		/// On success, the implementation of [ThresholdSigner] should emit an event. The attached
		/// redemption request needs to be signed by a threshold of authorities in order to produce
		/// valid data that can be submitted to the StateChainGateway Smart Contract.
		///
		/// An account can only have one pending redemption at a time, the funds wrapped up in the
		/// pending redemption are inaccessible and are not counted towards a Validator's Auction
		/// Bid.
		#[pallet::call_index(1)]
		#[pallet::weight(T::WeightInfo::redeem())]
		pub fn redeem(
			origin: OriginFor<T>,
			amount: RedemptionAmount<FlipBalance<T>>,
			address: EthereumAddress,
			// Only this address can execute the redemption.
			executor: Option<EthereumAddress>,
		) -> DispatchResult {
			let account_id = ensure_signed(origin)?;

			ensure!(T::SafeMode::get().redeem_enabled, Error::<T>::RedeemDisabled);

			// The redemption must be executed before a new one can be requested.
			ensure!(
				!PendingRedemptions::<T>::contains_key(&account_id),
				Error::<T>::PendingRedemption
			);

			let restricted_balances = RestrictedBalances::<T>::get(&account_id);

			// Ignore executor binding restrictions for withdrawals of restricted funds.
			if !restricted_balances.contains_key(&address) {
				if let Some(bound_executor) = BoundExecutorAddress::<T>::get(&account_id) {
					ensure!(
						executor == Some(bound_executor),
						Error::<T>::ExecutorBindingRestrictionViolated
					);
				}
			}
			if let Some(bound_address) = BoundRedeemAddress::<T>::get(&account_id) {
				ensure!(
					bound_address == address || restricted_balances.contains_key(&address),
					Error::<T>::AccountBindingRestrictionViolated
				);
			}

			let redemption @ Redemption { redeem_amount, restricted_redeem_amount, .. } =
				Redemption::<T>::for_redeem(&account_id, amount, &address)?;

			T::RedemptionChecker::ensure_can_redeem_amount(
				&account_id,
				redemption.total_debit_amount(),
			)?;

			redemption.deregister_account_if_emptied()?;

			redemption.take_fee()?;
			redemption.update_restricted_balances(None)?;

			// Update the account balance.
			if redeem_amount > Zero::zero() {
				T::Flip::try_initiate_redemption(&account_id, redeem_amount)?;

				// Send the transaction.
				let contract_expiry =
					T::TimeSource::now().as_secs() + RedemptionTTLSeconds::<T>::get();
				let call = T::RegisterRedemption::new_unsigned(
					<T as Config>::FunderId::from_ref(&account_id).as_ref(),
					redeem_amount.unique_saturated_into(),
					address.as_fixed_bytes(),
					contract_expiry,
					executor,
				);

				PendingRedemptions::<T>::insert(
					&account_id,
					PendingRedemptionInfo {
						total: redeem_amount,
						restricted: restricted_redeem_amount,
						redeem_address: address,
					},
				);

				Self::deposit_event(Event::RedemptionRequested {
					account_id,
					amount: redeem_amount,
					broadcast_id: T::Broadcaster::threshold_sign_and_broadcast(call).0,
					expiry_time: contract_expiry,
				});
			} else {
				// The fee may have emptied the account, in which case it needs reaping here
				Self::kill_account_if_zero_balance(&account_id);
				Self::deposit_event(Event::RedemptionAmountZero { account_id })
			}

			Ok(())
		}

		/// Updates the minimum funding required for an account, the extrinsic is gated with
		/// governance.
		#[pallet::call_index(6)]
		#[pallet::weight(T::WeightInfo::update_minimum_funding())]
		pub fn update_minimum_funding(
			origin: OriginFor<T>,
			minimum_funding: T::Amount,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			ensure!(
				minimum_funding > RedemptionTax::<T>::get(),
				Error::<T>::InvalidMinimumFundingUpdate
			);
			MinimumFunding::<T>::put(minimum_funding);
			Self::deposit_event(Event::MinimumFundingUpdated { new_minimum: minimum_funding });
			Ok(())
		}

		/// Adds/Removes restricted addresses to the list of restricted addresses.
		#[pallet::call_index(7)]
		#[pallet::weight(T::WeightInfo::update_restricted_addresses(addresses_to_add.len() as u32, addresses_to_remove.len() as u32, 10_u32))]
		pub fn update_restricted_addresses(
			origin: OriginFor<T>,
			addresses_to_add: Vec<EthereumAddress>,
			addresses_to_remove: Vec<EthereumAddress>,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			for address in addresses_to_add {
				RestrictedAddresses::<T>::insert(address, ());
				Self::deposit_event(Event::AddedRestrictedAddress { address });
			}
			for address in addresses_to_remove {
				RestrictedAddresses::<T>::remove(address);
				for account_id in RestrictedBalances::<T>::iter_keys() {
					RestrictedBalances::<T>::mutate(&account_id, |balances| {
						if balances.contains_key(&address) {
							balances.remove(&address);
						}
					});
				}
				Self::deposit_event(Event::RemovedRestrictedAddress { address });
			}
			Ok(())
		}

		/// Binds an account to a redeem address. This is used to allow an account to redeem
		/// their funds only to a specific address.
		#[pallet::call_index(8)]
		#[pallet::weight(T::WeightInfo::bind_redeem_address())]
		pub fn bind_redeem_address(
			origin: OriginFor<T>,
			address: EthereumAddress,
		) -> DispatchResult {
			let account_id = ensure_signed(origin)?;
			ensure!(
				!BoundRedeemAddress::<T>::contains_key(&account_id),
				Error::<T>::AccountAlreadyBound
			);
			BoundRedeemAddress::<T>::insert(&account_id, address);
			Self::deposit_event(Event::BoundRedeemAddress { account_id, address });
			Ok(())
		}

		/// Updates the Withdrawal Tax, which is the amount levied on each withdrawal request.
		///
		/// Requires Governance
		#[pallet::call_index(9)]
		#[pallet::weight(T::WeightInfo::update_redemption_tax())]
		pub fn update_redemption_tax(origin: OriginFor<T>, amount: T::Amount) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			ensure!(amount < MinimumFunding::<T>::get(), Error::<T>::InvalidRedemptionTaxUpdate);
			RedemptionTax::<T>::set(amount);
			Self::deposit_event(Event::<T>::RedemptionTaxAmountUpdated { amount });
			Ok(())
		}

		/// Binds executor address to an account.
		#[pallet::call_index(10)]
		#[pallet::weight(T::WeightInfo::bind_executor_address())]
		pub fn bind_executor_address(
			origin: OriginFor<T>,
			executor_address: EthereumAddress,
		) -> DispatchResult {
			let account_id = ensure_signed(origin)?;
			ensure!(
				!BoundExecutorAddress::<T>::contains_key(&account_id),
				Error::<T>::ExecutorAddressAlreadyBound,
			);
			BoundExecutorAddress::<T>::insert(account_id.clone(), executor_address);
			Self::deposit_event(Event::BoundExecutorAddress {
				account_id,
				address: executor_address,
			});
			Ok(())
		}

		/// Rebalance funds between two validator accounts.
		///
		/// The minimum amount that can be rebalanced is the minimum funding amount.
		///
		/// The destination account must exist, and restrictions on the destination account must be
		/// at least as strict than the source account:
		///   - If the source account has a bound executor address, the destination account must
		///     also have the same bound executor address.
		///   - If the source account has a bound redeem address, the destination account must also
		///     have the same bound redeem address.
		///   - If the source account is currently bidding, the destination account must also be
		///     bidding. Bidding accounts cannot rebalance at all while a rotation is in progress.
		///   - If the funds to be transferred are associated with a restricted address, the
		///     restrictions will be transferred to the destination account.
		#[pallet::call_index(11)]
		#[pallet::weight(T::WeightInfo::rebalance())]
		pub fn rebalance(
			origin: OriginFor<T>,
			recipient_account_id: AccountId<T>,
			redemption_address: Option<EthereumAddress>,
			amount: RedemptionAmount<FlipBalance<T>>,
		) -> DispatchResult {
			let source_account_id = ensure_signed(origin)?;
			ensure!(
				frame_system::Pallet::<T>::account_exists(&recipient_account_id),
				Error::<T>::AccountMustExist
			);

			if let RedemptionAmount::Exact(amount) = amount {
				ensure!(amount >= MinimumFunding::<T>::get(), Error::<T>::MinimumRebalanceAmount);
			}

			ensure!(
				T::RedemptionChecker::can_transfer(&source_account_id, &recipient_account_id),
				Error::<T>::CanNotRebalanceToNotBiddingValidator
			);

			ensure!(
				BoundExecutorAddress::<T>::get(&source_account_id) ==
					BoundExecutorAddress::<T>::get(&recipient_account_id),
				Error::<T>::ExecutorBindingRestrictionViolated
			);

			ensure!(
				BoundRedeemAddress::<T>::get(&source_account_id) ==
					BoundRedeemAddress::<T>::get(&recipient_account_id),
				Error::<T>::AccountBindingRestrictionViolated
			);

			let redemption =
				Redemption::<T>::for_rebalance(&source_account_id, amount, redemption_address)?;
			redemption.deregister_account_if_emptied()?;
			redemption.take_fee()?;
			redemption.update_restricted_balances(Some(&recipient_account_id))?;

			T::Flip::try_transfer(
				redemption.redeem_amount,
				&source_account_id,
				&recipient_account_id,
			)?;

			Self::deposit_event(Event::Rebalance {
				source_account_id: source_account_id.clone(),
				recipient_account_id,
				amount: redemption.redeem_amount,
			});

			Self::kill_account_if_zero_balance(&source_account_id);

			Ok(())
		}

		/// Processes the deposit and sc call via ethereum. If the call cannot be decoded, we still
		/// process the deposit since those two are independent actions.
		#[pallet::call_index(12)]
		#[pallet::weight(T::WeightInfo::execute_sc_call().saturating_add(
			T::EthereumSCApi::decode(&mut &deposit_and_call.call[..])
			.map( |c| c.get_dispatch_info().call_weight)
			.unwrap_or(Weight::zero())))]
		pub fn execute_sc_call(
			origin: OriginFor<T>,
			deposit_and_call: EthereumDepositAndSCCall,
			caller: EthereumAddress,
			caller_account_id: AccountId<T>,
			// Required to ensure this call is unique per funding event.
			eth_tx_hash: EthTransactionHash,
		) -> DispatchResult {
			T::EnsureWitnessed::ensure_origin(origin)?;

			// process the deposit
			match deposit_and_call.deposit {
				EthereumDeposit::FlipToSCGateway { amount } =>
					if !frame_system::Pallet::<T>::account_exists(&caller_account_id) &&
						amount < MinimumFunding::<T>::get().into()
					{
						// Insufficient funds to create an account.
						T::Flip::burn_or_reserve_offchain(amount.into());
						Self::deposit_event(Event::FailedFundingAttempt {
							account_id: caller_account_id,
							withdrawal_address: caller,
							amount: amount.into(),
						});
						return Ok(())
					} else {
						Self::fund_account(
							caller_account_id.clone(),
							amount.into(),
							FundingSource::EthTransaction { tx_hash: eth_tx_hash, funder: caller },
						)
					},

				// nothing to do
				EthereumDeposit::NoDeposit => {},

				// Deposit via vault or transfers will be handled here in the future
				_ => {},
			}

			match T::EthereumSCApi::decode(&mut &deposit_and_call.call[..]) {
				Ok(call) => {
					// If the call fails to execute, we need to rollback the changes in the tx but
					// we still succeed this extrinsic since we need to successfully process
					// the deposit above. In this case, the deposit will be processed and no
					// call will be executed.
					match with_transaction(|| {
						match call.clone().dispatch_bypass_filter(RuntimeOrigin::<T>::signed(
							caller_account_id.clone(),
						)) {
							r @ Ok(_) => TransactionOutcome::Commit(r),
							r @ Err(_) => TransactionOutcome::Rollback(r),
						}
					}) {
						Ok(_) => {
							Self::deposit_event(Event::SCCallExecuted {
								caller: caller_account_id,
								sc_call: call,
								eth_tx_hash,
							});
						},
						Err(e) => {
							Self::deposit_event(Event::SCCallCannotBeExecuted {
								caller: caller_account_id,
								sc_call: call,
								call_error: e,
								eth_tx_hash,
							});
						},
					}
				},
				Err(_) => {
					Self::deposit_event(Event::SCCallCannotBeDecoded {
						caller: caller_account_id,
						sc_call_bytes: deposit_and_call.call.into_inner(),
						eth_tx_hash,
					});
				},
			}

			Ok(())
		}
	}

	#[pallet::genesis_config]
	pub struct GenesisConfig<T: Config> {
		pub genesis_accounts: Vec<(AccountId<T>, T::Amount)>,
		pub redemption_tax: T::Amount,
		pub minimum_funding: T::Amount,
		pub redemption_ttl: Duration,
	}

	impl<T: Config> Default for GenesisConfig<T> {
		fn default() -> Self {
			Self {
				genesis_accounts: Default::default(),
				redemption_tax: Default::default(),
				minimum_funding: One::one(),
				redemption_ttl: Default::default(),
			}
		}
	}

	#[pallet::genesis_build]
	impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
		fn build(&self) {
			assert!(
				self.redemption_tax < self.minimum_funding,
				"Redemption tax must be less than minimum funding. Redemption tax: {:?}, Minimum_funding: {:?}", 
				self.redemption_tax, self.minimum_funding,
			);
			MinimumFunding::<T>::set(self.minimum_funding);
			RedemptionTax::<T>::set(self.redemption_tax);
			RedemptionTTLSeconds::<T>::set(self.redemption_ttl.as_secs());
			for (account_id, amount) in self.genesis_accounts.iter() {
				Pallet::<T>::add_funds_to_account(account_id, *amount);
			}
		}
	}
}

impl<T: Config> Pallet<T> {
	/// Add funds to an account, creating the account if it doesn't exist. An account is not
	/// an implicit bidder and needs to start bidding explicitly.
	fn add_funds_to_account(account_id: &AccountId<T>, amount: T::Amount) -> T::Amount {
		if !frame_system::Pallet::<T>::account_exists(account_id) {
			// Creates an account
			let _ = frame_system::Provider::<T>::created(account_id);
		}

		T::Flip::credit_funds(account_id, amount)
	}

	fn kill_account_if_zero_balance(account_id: &T::AccountId) {
		// An account with a pending redemption is kept alive: if the redemption expires, the
		// funds return to it, and they must still be subject to its bound redeem address.
		if T::Flip::balance(account_id).is_zero() &&
			!PendingRedemptions::<T>::contains_key(account_id)
		{
			frame_system::Provider::<T>::killed(account_id).unwrap_or_else(|e| {
				log::error!(
					"Unexpected reference count error while reaping the account {:?}: {:?}.",
					account_id,
					e
				);
			});
			if let Some(parent) = ParentAccount::<T>::get(account_id) {
				frame_system::Consumer::<T>::killed(&parent).unwrap_or_else(|e| {
					log::error!(
						"Unexpected reference count error while reaping {:?}, a child account of {:?}: {:?}.",
						account_id,
						parent,
						e
					);
				});
			}
		}
	}

	#[transactional]
	pub fn redemption_expired(
		account_id: AccountId<T>,
		tx_hash: EthTransactionHash,
	) -> DispatchResult {
		let pending_redemption =
			PendingRedemptions::<T>::take(&account_id).ok_or(Error::<T>::NoPendingRedemption)?;

		T::Flip::revert_redemption(&account_id).inspect_err(|e| {
			log_or_panic!("Pending redemption for {account_id:?} has no reserve: {e:?}");
		})?;

		// If the address is still restricted, we update the restricted balances again.
		if RestrictedAddresses::<T>::contains_key(pending_redemption.redeem_address) {
			RestrictedBalances::<T>::mutate(&account_id, |restricted_balances| {
				restricted_balances
					.entry(pending_redemption.redeem_address)
					.and_modify(|balance| *balance += pending_redemption.restricted)
					.or_insert(pending_redemption.restricted);
			});
		}

		Self::deposit_event(Event::<T>::RedemptionExpired { account_id, tx_hash });
		Ok(())
	}

	#[transactional]
	pub fn redeemed(
		account_id: AccountId<T>,
		redeemed_amount: FlipBalance<T>,
		tx_hash: EthTransactionHash,
	) -> DispatchResult {
		let _ =
			PendingRedemptions::<T>::take(&account_id).ok_or(Error::<T>::NoPendingRedemption)?;

		// Called from an on_finalize hook, so this must not panic.
		T::Flip::finalize_redemption(&account_id).inspect_err(|e| {
			log_or_panic!("Pending redemption for {account_id:?} has no reserve: {e:?}");
		})?;

		Self::kill_account_if_zero_balance(&account_id);

		Self::deposit_event(Event::RedemptionSettled {
			account_id,
			amount: redeemed_amount,
			tx_hash,
		});
		Ok(())
	}
}

/// Ensure we clean up account specific items that definitely won't be required once the account
/// leaves the network.
impl<T: Config> OnKilledAccount<T::AccountId> for Pallet<T> {
	fn on_killed_account(account_id: &T::AccountId) {
		RestrictedBalances::<T>::remove(account_id);
		BoundExecutorAddress::<T>::remove(account_id);
		BoundRedeemAddress::<T>::remove(account_id);
		ParentAccount::<T>::remove(account_id);
	}
}

impl<T: Config> SpawnAccount for Pallet<T> {
	type AccountId = T::AccountId;
	type Amount = T::Amount;
	type Index = u8;

	fn spawn_sub_account(
		parent_account_id: &T::AccountId,
		index: Self::Index,
		initial_balance: T::Amount,
	) -> Result<T::AccountId, DispatchError> {
		ensure!(
			!ParentAccount::<T>::contains_key(parent_account_id),
			Error::<T>::CannotSpawnFromSubAccount
		);

		let sub_account_id = Self::derive_sub_account_id(parent_account_id, index)?;

		ensure!(
			!frame_system::Pallet::<T>::account_exists(&sub_account_id),
			Error::<T>::AccountAlreadyExists
		);
		ensure!(
			T::RedemptionChecker::can_transfer(parent_account_id, &sub_account_id),
			Error::<T>::CannotSpawnDuringAuctionPhase
		);

		// FRAME reference counting:
		// The sub-account needs a provider reference like any other account.
		// The parent account needs a consumer reference to ensure that the sub-account is
		// properly cleaned up before the parent account can be killed.
		frame_system::Provider::<T>::created(&sub_account_id)?;
		frame_system::Consumer::<T>::created(parent_account_id)?;
		ParentAccount::<T>::insert(&sub_account_id, parent_account_id);

		if let Some(executor_address) = BoundExecutorAddress::<T>::get(parent_account_id) {
			BoundExecutorAddress::<T>::insert(&sub_account_id, executor_address);
		}
		if let Some(redeem_address) = BoundRedeemAddress::<T>::get(parent_account_id) {
			BoundRedeemAddress::<T>::insert(&sub_account_id, redeem_address);
		}

		Self::rebalance(
			OriginFor::<T>::signed(parent_account_id.clone()),
			sub_account_id.clone(),
			None,
			RedemptionAmount::Exact(initial_balance),
		)?;

		Ok(sub_account_id)
	}

	fn derive_sub_account_id(
		parent_account_id: &Self::AccountId,
		index: Self::Index,
	) -> Result<Self::AccountId, DispatchError> {
		use frame_support::Hashable;
		use sp_runtime::traits::TrailingZeroInput;

		Ok(Decode::decode(&mut TrailingZeroInput::new(
			(*b"chainflip/subaccount", parent_account_id.clone(), index)
				.blake2_256()
				.as_ref(),
		))
		.map_err(|_| Error::<T>::SubAccountIdDerivationFailed)?)
	}
}

impl<T: Config> FundAccount for Pallet<T> {
	type AccountId = T::AccountId;
	type Amount = T::Amount;

	fn fund_account(account_id: Self::AccountId, amount: Self::Amount, source: FundingSource) {
		let total_balance = Self::add_funds_to_account(&account_id, amount);
		match source {
			// Deposited directly into the Gateway, so these funds are already backed.
			FundingSource::EthTransaction { funder, .. } =>
				if RestrictedAddresses::<T>::contains_key(funder) {
					RestrictedBalances::<T>::mutate(account_id.clone(), |map| {
						map.entry(funder)
							.and_modify(|balance| *balance += amount)
							.or_insert(amount);
					});
				},
			// Every other source credits Flip that is held in the Vault, so an equivalent amount
			// must be moved across to keep the Gateway fully backed.
			FundingSource::FreeBalance |
			FundingSource::Swap { .. } |
			FundingSource::InitialFunding { .. } =>
				T::MoveFlipToGateway::add_flip_to_be_sent_to_gateway(amount.into()),
		}

		Self::deposit_event(Event::Funded {
			account_id,
			source,
			funds_added: amount,
			total_balance,
		});
	}
}

impl<T: Config> RedeemAddressBinding for Pallet<T> {
	type AccountId = T::AccountId;

	fn bound_redeem_address(account_id: &Self::AccountId) -> Option<EthereumAddress> {
		BoundRedeemAddress::<T>::get(account_id)
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn bind_redeem_address(account_id: &Self::AccountId, address: EthereumAddress) {
		BoundRedeemAddress::<T>::insert(account_id, address);
	}
}

impl<T: Config> GetMinimumFunding for Pallet<T> {
	fn get_min_funding_amount() -> cf_primitives::AssetAmount {
		MinimumFunding::<T>::get().into()
	}
}

/// The maximum length of an encoded call submitted through the SC Utils contract. The runtime
/// checks in a test that every supported call fits.
pub const MAX_SC_CALL_LENGTH: u32 = 100;

/// Bounded so that a single Ethereum transaction can't push arbitrarily large payloads through
/// witnessing, which copies them once per authority.
pub type ScCallBytes = BoundedVec<u8, ConstU32<MAX_SC_CALL_LENGTH>>;

derive_common_traits! {
	#[derive(PartialOrd, Ord, TypeInfo)]
	pub struct EthereumDepositAndSCCall {
		pub deposit: EthereumDeposit,
		pub call: ScCallBytes,
	}
}

derive_common_traits! {
	#[derive(PartialOrd, Ord, TypeInfo)]
	pub enum EthereumDeposit {
		FlipToSCGateway { amount: AssetAmount },
		Vault { asset: EthAsset, amount: AssetAmount },
		Transfer { asset: EthAsset, amount: AssetAmount, destination: EthereumAddress },
		NoDeposit,
	}
}
