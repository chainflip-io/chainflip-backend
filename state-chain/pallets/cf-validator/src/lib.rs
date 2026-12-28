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
#![feature(iterator_try_collect)]

mod mock;
mod tests;

mod helpers;

pub mod weights;
pub use weights::WeightInfo;
pub mod migrations;

mod auction_resolver;
pub mod benchmarking;
mod delegation;
mod rotation_state;

pub use auction_resolver::*;
pub use delegation::*;

use cf_primitives::{
	AccountRole, AuthorityCount, CfeCompatibility, Ed25519PublicKey, EpochIndex, Ipv6Addr, SemVer,
	DEFAULT_MAX_AUTHORITY_SET_CONTRACTION, FLIPPERINOS_PER_FLIP,
};

use cf_traits::{
	impl_pallet_safe_mode, offence_reporting::OffenceReporter, AccountInfo, AccountRoleRegistry,
	AsyncResult, AuthoritiesCfeVersions, Bid, Bonding, CfePeerRegistration, Chainflip,
	DelegationInfo, DeregistrationHooks, EpochInfo, EpochTransitionHandler, ExecutionCondition,
	FundingInfo, HistoricalEpoch, KeyRotator, LpRoleRequiredForDelegation, MissedAuthorshipSlots,
	QualifyNode, RedemptionCheck, ReputationResetter, SetSafeMode, VanityName,
};
use cf_utilities::Port;
use frame_support::{
	pallet_prelude::*,
	sp_runtime::{
		traits::{BlockNumberProvider, One, Saturating, UniqueSaturatedInto, Zero},
		Percent, Permill,
	},
	traits::{EstimateNextSessionRotation, OnKilledAccount},
};
use frame_system::pallet_prelude::*;
use nanorand::{Rng, WyRand};
pub use pallet::*;
use sp_core::ed25519;
use sp_std::{
	collections::{btree_map::BTreeMap, btree_set::BTreeSet},
	prelude::*,
};

pub use crate::rotation_state::RotationState;

pub use pallet_grandpa::GrandpaVoteDelegation;
use sp_consensus_grandpa::AuthorityId as GrandpaAuthorityId;

type SessionIndex = u32;

type Version = SemVer;

type Ed25519Signature = ed25519::Signature;

#[derive(
	Clone, Debug, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub enum PalletConfigUpdate {
	/// Note the `min_stake` is in whole FLIP, not flipperinos.
	MinimumValidatorStake {
		min_stake: u32,
	},
	RedemptionPeriodAsPercentage {
		percentage: Percent,
	},
	EpochDuration {
		blocks: u32,
	},
	AuthoritySetMinSize {
		min_size: AuthorityCount,
	},
	AuctionParameters {
		parameters: SetSizeParameters,
	},
	MinimumReportedCfeVersion {
		version: SemVer,
	},
	MaxAuthoritySetContractionPercentage {
		percentage: Percent,
	},
	/// Note the `minimum_flip_bid` is in whole FLIP, not flipperinos.
	MinimumAuctionBid {
		minimum_flip_bid: u32,
	},
	MinimumOperatorFee {
		minimum_operator_fee_in_bps: u32,
	},
}

type RuntimeRotationState<T> =
	RotationState<<T as Chainflip>::ValidatorId, <T as Chainflip>::Amount>;

pub const STORAGE_VERSION_U16: u16 = 12;
pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(STORAGE_VERSION_U16);

// Might be better to add the enum inside a struct rather than struct inside enum
#[derive(
	Clone, PartialEq, Eq, Default, Encode, Decode, DecodeWithMemTracking, TypeInfo, DebugNoBound,
)]
#[scale_info(skip_type_params(T))]
pub enum RotationPhase<T: Config> {
	#[default]
	Idle,
	KeygensInProgress(RuntimeRotationState<T>),
	KeyHandoversInProgress(RuntimeRotationState<T>),
	ActivatingKeys(RuntimeRotationState<T>),
	NewKeysActivated(RuntimeRotationState<T>),
	SessionRotating(Vec<ValidatorIdOf<T>>, <T as Chainflip>::Amount),
}

impl<T: pallet::Config> RotationPhase<T> {
	pub fn to_str(&self) -> &'static str {
		match self {
			RotationPhase::Idle => "Idle",
			RotationPhase::KeygensInProgress(_) => "KeygensInProgress",
			RotationPhase::KeyHandoversInProgress(_) => "KeyHandoversInProgress",
			RotationPhase::ActivatingKeys(_) => "ActivatingKeys",
			RotationPhase::NewKeysActivated(_) => "NewKeysActivated",
			RotationPhase::SessionRotating(_, _) => "SessionRotating",
		}
	}
}
type ValidatorIdOf<T> = <T as Chainflip>::ValidatorId;

#[derive(Clone, Debug, PartialEq, Eq)]
enum RotationError {
	AuctionFailed { context: &'static str, error: AuctionError },
	NotEnoughCandidates { candidates: u32, min_size: u32 },
}

#[derive(
	Copy,
	Clone,
	Debug,
	PartialEq,
	Eq,
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
	MaxEncodedLen,
)]
pub enum PalletOffence {
	MissedAuthorshipSlot,
}

impl_pallet_safe_mode!(PalletSafeMode; authority_rotation_enabled, start_bidding_enabled, stop_bidding_enabled);

#[frame_support::pallet]
pub mod pallet {
	use super::*;
	use cf_traits::{
		AccountRoleRegistry, GetMinimumFunding, KeyRotationStatusOuter, RotationBroadcastsPending,
	};
	use frame_support::sp_runtime::app_crypto::RuntimePublic;
	use pallet_session::WeightInfo as SessionWeightInfo;

	#[pallet::pallet]
	#[pallet::without_storage_info]
	#[pallet::storage_version(STORAGE_VERSION)]
	pub struct Pallet<T>(_);

	#[pallet::config]
	pub trait Config:
		frame_system::Config + Chainflip + pallet_session::Config<ValidatorId = ValidatorIdOf<Self>>
	{
		/// The top-level offence type must support this pallet's offence type.
		type Offence: From<PalletOffence>;

		/// A handler for epoch lifecycle events
		type EpochTransitionHandler: EpochTransitionHandler;

		type KeyRotator: KeyRotator<ValidatorId = ValidatorIdOf<Self>>;

		/// checks if there are any rotation txs pending from the last rotation
		type RotationBroadcastsPending: RotationBroadcastsPending;

		/// For retrieving missed authorship slots.
		type MissedAuthorshipSlots: MissedAuthorshipSlots;

		/// Criteria that need to be fulfilled to qualify as a validator node (authority or backup).
		type KeygenQualification: QualifyNode<<Self as Chainflip>::ValidatorId>;

		/// For reporting missed authorship slots.
		type OffenceReporter: OffenceReporter<
			ValidatorId = ValidatorIdOf<Self>,
			Offence = Self::Offence,
		>;

		/// Updates the bond of an authority.
		type Bonder: Bonding<AccountId = ValidatorIdOf<Self>, Amount = Self::Amount>;

		/// This is used to reset the validator's reputation
		type ReputationResetter: ReputationResetter<ValidatorId = ValidatorIdOf<Self>>;

		/// Safe Mode access.
		type SafeMode: Get<PalletSafeMode> + SetSafeMode<PalletSafeMode>;

		type CfePeerRegistration: CfePeerRegistration<Self>;

		type MinimumFunding: GetMinimumFunding;

		/// Benchmark weights.
		type ValidatorWeightInfo: WeightInfo;

		/// GRANDPA vote delegation manager.
		type GrandpaDelegation: GrandpaVoteDelegation;

		type LpRoleRequiredForDelegation: LpRoleRequiredForDelegation;
	}

	/// Percentage of epoch we allow redemptions.
	#[pallet::storage]
	#[pallet::getter(fn redemption_period_as_percentage)]
	pub type RedemptionPeriodAsPercentage<T: Config> = StorageValue<_, Percent, ValueQuery>;

	/// The starting block number for the current epoch.
	#[pallet::storage]
	#[pallet::getter(fn current_epoch_started_at)]
	pub type CurrentEpochStartedAt<T: Config> = StorageValue<_, BlockNumberFor<T>, ValueQuery>;

	/// The duration of an epoch in blocks.
	#[pallet::storage]
	#[pallet::getter(fn epoch_duration)]
	pub type EpochDuration<T: Config> = StorageValue<_, BlockNumberFor<T>, ValueQuery>;

	/// Current epoch index.
	#[pallet::storage]
	#[pallet::getter(fn current_epoch)]
	pub type CurrentEpoch<T: Config> = StorageValue<_, EpochIndex, ValueQuery>;

	/// Defines a unique index for each authority for each epoch.
	#[pallet::storage]
	#[pallet::getter(fn authority_index)]
	pub type AuthorityIndex<T: Config> = StorageDoubleMap<
		_,
		Twox64Concat,
		EpochIndex,
		Blake2_128Concat,
		ValidatorIdOf<T>,
		AuthorityCount,
	>;

	/// The rotation phase we are currently at.
	#[pallet::storage]
	#[pallet::getter(fn current_rotation_phase)]
	pub type CurrentRotationPhase<T: Config> = StorageValue<_, RotationPhase<T>, ValueQuery>;

	/// A set of the current authorities.
	#[pallet::storage]
	pub type CurrentAuthorities<T: Config> = StorageValue<_, Vec<ValidatorIdOf<T>>, ValueQuery>;

	/// The bond of the current epoch.
	#[pallet::storage]
	#[pallet::getter(fn bond)]
	pub type Bond<T: Config> = StorageValue<_, T::Amount, ValueQuery>;

	/// Account to Peer Mapping.
	#[pallet::storage]
	#[pallet::getter(fn node_peer_id)]
	pub type AccountPeerMapping<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, (Ed25519PublicKey, Port, Ipv6Addr)>;

	/// Ed25519 public keys (aka peer ids) that are associated with account ids. (We keep track
	/// of them to ensure they don't somehow get reused between different account ids.)
	#[pallet::storage]
	#[pallet::getter(fn mapped_peer)]
	pub type MappedPeers<T: Config> = StorageMap<_, Blake2_128Concat, Ed25519PublicKey, ()>;

	/// Node CFE version.
	#[pallet::storage]
	#[pallet::getter(fn node_cfe_version)]
	pub type NodeCFEVersion<T: Config> =
		StorageMap<_, Blake2_128Concat, ValidatorIdOf<T>, Version, ValueQuery>;

	/// The last expired epoch index.
	#[pallet::storage]
	pub type LastExpiredEpoch<T: Config> = StorageValue<_, EpochIndex, ValueQuery>;

	/// A map storing the expiry block numbers for old epochs.
	#[pallet::storage]
	pub type EpochExpiries<T: Config> =
		StorageMap<_, Twox64Concat, BlockNumberFor<T>, EpochIndex, OptionQuery>;

	/// A map between an epoch and the set of authorities (participating in this epoch).
	#[pallet::storage]
	pub type HistoricalAuthorities<T: Config> =
		StorageMap<_, Twox64Concat, EpochIndex, Vec<ValidatorIdOf<T>>, ValueQuery>;

	/// A map between an epoch and the bonded balance (MAB)
	#[pallet::storage]
	pub type HistoricalBonds<T: Config> =
		StorageMap<_, Twox64Concat, EpochIndex, T::Amount, ValueQuery>;

	/// A map between an authority and a set of all the active epochs a node was an authority in
	#[pallet::storage]
	pub type HistoricalActiveEpochs<T: Config> =
		StorageMap<_, Twox64Concat, ValidatorIdOf<T>, Vec<(EpochIndex, T::Amount)>, ValueQuery>;

	/// The absolute minimum number of authority nodes for the next epoch.
	#[pallet::storage]
	#[pallet::getter(fn authority_set_min_size)]
	pub type AuthoritySetMinSize<T> = StorageValue<_, AuthorityCount, ValueQuery>;

	/// Auction parameters.
	#[pallet::storage]
	#[pallet::getter(fn auction_parameters)]
	pub(super) type AuctionParameters<T: Config> = StorageValue<_, SetSizeParameters, ValueQuery>;

	/// A validator's balance must be equal or above this amount to be qualified for the auction.
	#[pallet::storage]
	pub(super) type MinimumValidatorStake<T: Config> = StorageValue<_, T::Amount, ValueQuery>;

	/// Determines the minimum version that each CFE must report to be considered qualified
	/// for Keygen.
	#[pallet::storage]
	#[pallet::getter(fn minimum_reported_cfe_version)]
	pub(super) type MinimumReportedCfeVersion<T: Config> = StorageValue<_, SemVer, ValueQuery>;

	/// Determines the maximum allowed reduction of authority set size in percents between two
	/// consecutive epochs.
	#[pallet::storage]
	#[pallet::getter(fn max_authority_set_contraction_percentage)]
	pub(super) type MaxAuthoritySetContractionPercentage<T: Config> =
		StorageValue<_, Percent, ValueQuery>;

	/// Minimum bid amount (including delegated bids) required to enter the auction. The auction
	/// cannot resolve with a bond below this amount.
	#[pallet::storage]
	pub type MinimumAuctionBid<T: Config> = StorageValue<_, T::Amount, ValueQuery>;

	/// Minimum possible fee that the operators can charge, measured in Basis Points.
	#[pallet::storage]
	pub type MinimumOperatorFee<T: Config> =
		StorageValue<_, u32, ValueQuery, ConstU32<DEFAULT_MIN_OPERATOR_FEE>>;

	/// Store the list of validator accounts that are active bidders.
	#[pallet::storage]
	#[pallet::getter(fn active_bidder)]
	pub type ActiveBidder<T: Config> = StorageValue<_, BTreeSet<T::AccountId>, ValueQuery>;

	/// A validator's optional cap for its own auction bid.
	///
	/// When no cap is stored, the validator bids its full funding balance. The stored cap is not
	/// bounded by the account's balance, which can fall below it at any time (e.g. via slashing).
	#[pallet::storage]
	pub type ValidatorMaxBid<T: Config> =
		StorageMap<_, Identity, T::AccountId, T::Amount, OptionQuery>;

	/// Maps an operator account to it's exceptions. An exception is a delegator that is excluded
	/// from the operator's delegation acceptance configuration. If it's set to allow it means the
	/// delegator is not allowed to delegate if it's in the list of exceptions and vis versa for
	/// deny.
	#[pallet::storage]
	pub type Exceptions<T: Config> = StorageMap<
		_,
		Identity,
		T::AccountId,
		BoundedBTreeSet<T::AccountId, ConstU32<MAX_EXCEPTIONS_PER_OPERATOR>>,
		ValueQuery,
	>;

	/// Maps operators to a list of their managed validators.
	#[pallet::storage]
	pub type ManagedValidators<T: Config> =
		StorageMap<_, Identity, T::AccountId, BTreeSet<T::AccountId>, ValueQuery>;

	/// Maps a validator to the operators currently claiming it.
	#[pallet::storage]
	pub type ClaimedValidators<T: Config> =
		StorageMap<_, Identity, T::AccountId, BTreeSet<T::AccountId>, ValueQuery>;

	/// Maps an operator account to its configured settings.
	#[pallet::storage]
	pub type OperatorSettingsLookup<T: Config> =
		StorageMap<_, Identity, T::AccountId, OperatorSettings, OptionQuery>;

	/// Maps an delegator to an associated operator account and max bid.
	///
	/// The max bid determines how much of the delegator's balance can be used
	/// used by the operator when bidding for an authority slot.
	///
	/// Must only be written via `set_delegation_choice` / `take_delegation_choice`, which keep
	/// [`DelegatorsByOperator`] in sync. Checked in `try_state`.
	#[pallet::storage]
	pub type DelegationChoice<T: Config> =
		StorageMap<_, Identity, T::AccountId, (T::AccountId, T::Amount), OptionQuery>;

	/// Reverse index of [`DelegationChoice`]: operator -> delegator, so an operator's delegators
	/// can be found without scanning every delegator on the network.
	///
	/// Must only be written via `set_delegation_choice` / `take_delegation_choice`.
	#[pallet::storage]
	pub type DelegatorsByOperator<T: Config> =
		StorageDoubleMap<_, Identity, T::AccountId, Identity, T::AccountId, (), OptionQuery>;

	/// Maps a validator to the operator that manages it.
	#[pallet::storage]
	pub type OperatorChoice<T: Config> =
		StorageMap<_, Identity, T::AccountId, T::AccountId, OptionQuery>;

	/// Maps validators to their operators for each epoch.
	#[pallet::storage]
	pub type ValidatorToOperator<T: Config> = StorageDoubleMap<
		_,
		Twox64Concat,
		EpochIndex,
		Identity,
		T::AccountId,
		T::AccountId,
		OptionQuery,
	>;

	/// Stores delegation snapshots per epoch and operator.
	#[pallet::storage]
	pub type DelegationSnapshots<T: Config> = StorageDoubleMap<
		_,
		Twox64Concat,
		EpochIndex,
		Identity,
		T::AccountId,
		DelegationSnapshot<T::AccountId, T::Amount>,
		OptionQuery,
	>;

	#[pallet::event]
	#[pallet::generate_deposit(pub (super) fn deposit_event)]
	pub enum Event<T: Config> {
		/// The rotation is aborted
		RotationAborted,
		/// A new epoch has started \[epoch_index\]
		NewEpoch(EpochIndex),
		/// Rotation phase updated.
		RotationPhaseUpdated { new_phase: RotationPhase<T> },
		/// The CFE version has been updated.
		CFEVersionUpdated {
			account_id: ValidatorIdOf<T>,
			old_version: Version,
			new_version: Version,
		},
		/// An auction has a set of winners \[winners, bond\]
		AuctionCompleted(Vec<ValidatorIdOf<T>>, T::Amount),
		/// Some pallet configuration has been updated.
		PalletConfigUpdated { update: PalletConfigUpdate },
		/// An account has stopped bidding and will no longer take part in auctions.
		StoppedBidding { account_id: T::AccountId },
		/// A previously non-bidding account has started bidding.
		StartedBidding { account_id: T::AccountId },
		/// A validator updated the maximum bid used for its next auction.
		ValidatorMaxBidUpdated { validator: T::AccountId, max_bid: Option<T::Amount> },
		/// The rotation transaction(s) for the previous rotation are still pending to be
		/// successfully broadcast, therefore, cannot start a new epoch rotation.
		PreviousRotationStillPending,
		/// A delegator has been blocked from delegating to an operator.
		DelegatorBlocked { delegator: T::AccountId, operator: T::AccountId },
		/// A delegator has been allowed to delegate to an operator.
		DelegatorAllowed { delegator: T::AccountId, operator: T::AccountId },
		/// A validator has been claimed by an operator.
		ValidatorClaimed { validator: T::AccountId, operator: T::AccountId },
		/// A validator has accepted the claim of an operator.
		OperatorAcceptedByValidator { validator: T::AccountId, operator: T::AccountId },
		/// A validator has been removed from an operator's managed pool.
		ValidatorRemovedFromOperator { validator: T::AccountId, operator: T::AccountId },
		/// Operator settings have been updated.
		OperatorSettingsUpdated { operator: T::AccountId, settings: OperatorSettings },
		/// An account has undelegated from an operator.
		Undelegated { delegator: T::AccountId, operator: T::AccountId, max_bid: T::Amount },
		/// An account has delegated to an operator.
		Delegated { delegator: T::AccountId, operator: T::AccountId, max_bid: T::Amount },
		/// The undelegation process of an delegator has been finalized.
		UnDelegationFinalized { delegator: T::AccountId, epoch: EpochIndex },
		/// The maximum bit of an delegator was updated. If the value is None it means that the
		/// max_bid has been removed entirly.
		MaxBidUpdated { delegator: T::AccountId, change: Change<T::Amount> },
		/// A validator reported that a witnessing task crashed and was restarted.
		WitnessingTaskRestarted {
			task: cf_primitives::WitnessingTaskName,
			reporter: ValidatorIdOf<T>,
		},
	}

	#[pallet::error]
	pub enum Error<T> {
		/// Epoch duration supplied is invalid.
		InvalidEpochDuration,
		/// A rotation is in progress.
		RotationInProgress,
		/// Validator Peer mapping overlaps with an existing mapping.
		AccountPeerMappingOverlap,
		/// Invalid signature.
		InvalidAccountPeerMappingSignature,
		/// Invalid redemption period.
		InvalidRedemptionPeriod,
		/// Invalid minimum authority set size.
		InvalidAuthoritySetMinSize,
		/// Auction parameters are invalid.
		InvalidAuctionParameters,
		/// The dynamic set size ranges are inconsistent.
		InconsistentRanges,
		/// Not enough bidders were available to resolve the auction.
		NotEnoughBidders,
		/// Not enough funds to register as a validator.
		NotEnoughFunds,
		/// Rotations are currently disabled through SafeMode.
		RotationsDisabled,
		/// Validators cannot deregister until they are no longer key holders.
		StillKeyHolder,
		/// Validators cannot deregister until they stop bidding in the auction.
		StillBidding,
		/// Start Bidding is disabled due to Safe Mode.
		StartBiddingDisabled,
		/// Stop Bidding is disabled due to Safe Mode.
		StopBiddingDisabled,
		/// Can't stop bidding an account if it's already not bidding.
		AlreadyNotBidding,
		/// Can only start bidding if not already bidding.
		AlreadyBidding,
		/// We are in the auction phase
		AuctionPhase,
		/// Validator is already associated with an operator.
		AlreadyManagedByOperator,
		/// Validator is already claimed by this operator.
		AlreadyClaimedByOperator,
		/// Validator does not exist.
		ValidatorDoesNotExist,
		/// Not authorized to perform this action.
		NotAuthorized,
		/// The validator is not claimed by any operator.
		NotClaimedByOperator,
		/// The account already has a role, so it can't be claimed as a validator.
		AlreadyHasAnotherRole,
		/// The account is not delegating.
		AccountIsNotDelegating,
		/// Delegation is not available to validators or operators.
		DelegationNotAllowed,
		/// Can only delegate to accounts that are registered as operators.
		NotOperator,
		/// A delegator is either blocked or not explicitly allowed by the operator.
		DelegatorBlocked,
		/// The provided Operator fee is too low.
		OperatorFeeTooLow,
		/// The provided Operator fee is too high.
		OperatorFeeTooHigh,
		/// The operator still manages an active delegation.
		OperatorStillActive,
		/// The account does not exist.
		AccountDoesNotExist,
		/// The operator already manages the maximum number of validators.
		TooManyValidators,
		/// Delegation amount must be at least as large as minimum funding amount.
		DelegationAmountBelowMinimum,
		/// A validator's max bid must be at least as large as the minimum validator stake,
		/// otherwise the validator could never bid enough to be a qualified bidder.
		MaxBidBelowMinimumValidatorStake,
		/// The caller's GRANDPA key does not match their session key registration.
		GrandpaKeyOwnershipMismatch,
		/// The delegate key proof signature is invalid.
		InvalidDelegateProof,
		/// Cannot rotate session keys while a GRANDPA delegation is active. Revoke first.
		GrandpaDelegationActive,
		/// Delegator funds cannot be transferred between accounts.
		DelegatorTransferRestricted,
		/// Only accounts registered as a Liquidity Provider can delegate.
		NotLiquidityProvider,
		/// The account cannot deregister as a Liquidity Provider while actively delegating.
		StillDelegating,
		/// The operator's list of delegation exceptions is full.
		TooManyExceptions,
		/// This call has been removed.
		CallRemoved,
	}

	/// Pallet implements [`Hooks`] trait
	#[pallet::hooks]
	impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
		fn on_initialize(block_number: BlockNumberFor<T>) -> Weight {
			log::trace!(target: "cf-validator", "on_initialize: {:?}",CurrentRotationPhase::<T>::get());
			let mut weight = Weight::zero();

			weight.saturating_accrue(Self::punish_missed_authorship_slots());

			// Progress the authority rotation if necessary.
			weight.saturating_accrue(match CurrentRotationPhase::<T>::get() {
				RotationPhase::Idle => {
					if block_number.saturating_sub(CurrentEpochStartedAt::<T>::get()) >=
						EpochDuration::<T>::get() {
						if T::RotationBroadcastsPending::rotation_broadcasts_pending() {
							Self::deposit_event(Event::PreviousRotationStillPending);
							T::ValidatorWeightInfo::rotation_phase_idle()
						}
						else {
							Self::start_authority_rotation()
						}
					} else {
						T::ValidatorWeightInfo::rotation_phase_idle()
					}
				},
				RotationPhase::KeygensInProgress( rotation_state) => {
					let num_primary_candidates = rotation_state.num_primary_candidates();
					match T::KeyRotator::status() {
						AsyncResult::Ready(KeyRotationStatusOuter::KeygenComplete) => {
							Self::try_start_key_handover(rotation_state, block_number);
						},
						AsyncResult::Ready(KeyRotationStatusOuter::Failed(offenders)) => {
							if let Err(error) =
								Self::try_restart_keygen(rotation_state, &offenders, "keygen failure")
							{
								Self::handle_rotation_error(error);
								Self::abort_rotation();
								return T::ValidatorWeightInfo::rotation_phase_keygen(num_primary_candidates)
							}
						},
						AsyncResult::Pending => {
							log::debug!(target: "cf-validator", "awaiting keygen completion");
						},
						async_result => {
							debug_assert!(
								false,
								"Ready(KeygenComplete), Ready(Failed), Pending possible. Got: {async_result:?}"
							);
							log::error!(target: "cf-validator", "Ready(KeygenComplete), Ready(Failed), Pending possible. Got: {async_result:?}");
							Self::abort_rotation();
						},
					};
					T::ValidatorWeightInfo::rotation_phase_keygen(num_primary_candidates)
				},
				RotationPhase::KeyHandoversInProgress(mut rotation_state) => {
					let num_primary_candidates = rotation_state.num_primary_candidates();
					match T::KeyRotator::status() {
						AsyncResult::Ready(KeyRotationStatusOuter::KeyHandoverComplete) => {
							T::KeyRotator::activate_keys();
							Self::set_rotation_phase(RotationPhase::ActivatingKeys(rotation_state));
						},
						AsyncResult::Ready(KeyRotationStatusOuter::Failed(offenders)) => {
							// NOTE: we distinguish between candidates (nodes currently selected to become next authorities)
							// and non-candidates (current authorities *not* currently selected to become next authorities).
							// The outcome of this failure depends on whether any of the candidates caused it:
							let num_failed_candidates = offenders.intersection(&rotation_state.authority_candidates()).count();
							// TODO: Punish a bit more here? Some of these nodes are already an authority and have failed to participate in handover.
							// So given they're already not going to be in the set, excluding them from the set may not be enough punishment.
							if num_failed_candidates > 0 {
								log::warn!(
									"{num_failed_candidates} authority candidate(s) failed to participate in key handover. Retrying from keygen.",
								);
								if let Err(error) =
									Self::try_restart_keygen(rotation_state, &offenders, "handover failure")
								{
									Self::handle_rotation_error(error);
									Self::abort_rotation();
									return T::ValidatorWeightInfo::rotation_phase_keygen(num_primary_candidates)
								}
							} else {
								log::warn!(
									"Key handover attempt failed. Retrying with a new participant set.",
								);
								rotation_state.banned.extend(offenders);
								Self::try_start_key_handover(rotation_state, block_number)
							};
						},
						AsyncResult::Pending => {
							log::debug!(target: "cf-validator", "awaiting key handover completion");
						},
						async_result => {
							debug_assert!(
								false,
								"Ready(KeyHandoverComplete), Pending possible. Got: {async_result:?}"
							);
							log::error!(target: "cf-validator", "Ready(KeyHandoverComplete), Pending possible. Got: {async_result:?}");
							Self::abort_rotation();
						},
					}
					// TODO: Use correct weight
					T::ValidatorWeightInfo::rotation_phase_keygen(num_primary_candidates)
				}
				RotationPhase::ActivatingKeys(rotation_state) => {
					let num_primary_candidates = rotation_state.num_primary_candidates();
					match T::KeyRotator::status() {
						AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete) => {
							Self::set_rotation_phase(RotationPhase::NewKeysActivated(
								rotation_state,
							));
						},
						AsyncResult::Pending => {
							log::debug!(target: "cf-validator", "awaiting vault rotations");
						},
						async_result => {
							debug_assert!(
								false,
								"Pending, or Ready(RotationComplete) possible. Got: {async_result:?}"
							);
							log::error!(target: "cf-validator", "Pending and Ready(RotationComplete) possible. Got {async_result:?}");
							Self::abort_rotation();
						},
					}
					T::ValidatorWeightInfo::rotation_phase_activating_keys(num_primary_candidates)
				},
				// The new session will kick off the new epoch
				_ => Weight::from_parts(0, 0),
			});
			weight
		}

		fn on_idle(block_number: BlockNumberFor<T>, remaining_weight: Weight) -> Weight {
			// Check expiry of epoch and store last expired.
			if let Some(epoch_to_expire) = EpochExpiries::<T>::take(block_number) {
				Self::expire_epochs_up_to(epoch_to_expire, remaining_weight)
			} else {
				Default::default()
			}
		}

		#[cfg(feature = "try-runtime")]
		fn try_state(
			_n: BlockNumberFor<T>,
		) -> Result<(), frame_support::sp_runtime::TryRuntimeError> {
			for (delegator, (operator, _)) in DelegationChoice::<T>::iter() {
				frame_support::ensure!(
					DelegatorsByOperator::<T>::contains_key(&operator, &delegator),
					"DelegationChoice entry missing from DelegatorsByOperator"
				);
			}
			for (operator, delegator, ()) in DelegatorsByOperator::<T>::iter() {
				frame_support::ensure!(
					DelegationChoice::<T>::get(&delegator).is_some_and(|(op, _)| op == operator),
					"DelegatorsByOperator entry has no matching DelegationChoice"
				);
			}
			Ok(())
		}
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// [GOVERNANCE] Update a pallet config item.
		///
		/// The dispatch origin of this function must be governance.
		#[pallet::call_index(0)]
		#[pallet::weight(T::ValidatorWeightInfo::update_pallet_config())]
		pub fn update_pallet_config(
			origin: OriginFor<T>,
			update: PalletConfigUpdate,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			match update {
				PalletConfigUpdate::RedemptionPeriodAsPercentage { percentage } => {
					<RedemptionPeriodAsPercentage<T>>::put(percentage);
				},
				PalletConfigUpdate::MinimumValidatorStake { min_stake } => {
					<MinimumValidatorStake<T>>::set(
						FLIPPERINOS_PER_FLIP.saturating_mul(min_stake.into()).into(),
					);
				},
				PalletConfigUpdate::AuthoritySetMinSize { min_size } => {
					ensure!(
						min_size <= <Self as EpochInfo>::current_authority_count(),
						Error::<T>::InvalidAuthoritySetMinSize
					);

					AuthoritySetMinSize::<T>::put(min_size);
				},
				PalletConfigUpdate::EpochDuration { blocks } => {
					ensure!(blocks > 0, Error::<T>::InvalidEpochDuration);
					EpochDuration::<T>::set(blocks.into());
				},
				PalletConfigUpdate::AuctionParameters { parameters } => {
					Self::try_update_auction_parameters(parameters)?;
				},
				PalletConfigUpdate::MinimumReportedCfeVersion { version } => {
					MinimumReportedCfeVersion::<T>::put(version);
				},
				PalletConfigUpdate::MaxAuthoritySetContractionPercentage { percentage } => {
					MaxAuthoritySetContractionPercentage::<T>::put(percentage);
				},
				PalletConfigUpdate::MinimumAuctionBid { minimum_flip_bid } => {
					MinimumAuctionBid::<T>::set(
						FLIPPERINOS_PER_FLIP.saturating_mul(minimum_flip_bid.into()).into(),
					);
				},
				PalletConfigUpdate::MinimumOperatorFee { minimum_operator_fee_in_bps } => {
					MinimumOperatorFee::<T>::set(minimum_operator_fee_in_bps);
				},
			}

			Self::deposit_event(Event::PalletConfigUpdated { update });

			Ok(())
		}

		/// Force a new epoch. From the next block we will try to move to a new
		/// epoch and rotate our validators.
		///
		/// The dispatch origin of this function must be governance.
		///
		/// ## Weight
		///
		/// The weight is related to the number of bidders. Getting that number is quite expensive
		/// so we use 2 * authority_count as an approximation.
		#[pallet::call_index(1)]
		#[pallet::weight(T::ValidatorWeightInfo::start_authority_rotation(
			<Pallet<T> as EpochInfo>::current_authority_count().saturating_mul(2)
		))]
		pub fn force_rotation(origin: OriginFor<T>) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			ensure!(
				CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
				Error::<T>::RotationInProgress
			);
			ensure!(T::SafeMode::get().authority_rotation_enabled, Error::<T>::RotationsDisabled,);
			Self::start_authority_rotation();

			Ok(())
		}

		/// Allow a node to set their keys for upcoming sessions
		///
		/// The dispatch origin of this function must be signed.
		#[pallet::call_index(2)]
		#[pallet::weight((< T as pallet_session::Config >::WeightInfo::set_keys(), DispatchClass::Operational))]
		pub fn set_keys(origin: OriginFor<T>, keys: T::Keys, proof: Vec<u8>) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin.clone())?;
			let validator_id = ValidatorIdOf::<T>::from_ref(&account_id);

			// Block key rotation while a GRANDPA delegation is active.
			if let Some(grandpa_key) = Self::grandpa_key_for(validator_id) {
				ensure!(
					T::GrandpaDelegation::get_delegate(&grandpa_key).is_none(),
					Error::<T>::GrandpaDelegationActive
				);
			}

			<pallet_session::Pallet<T>>::set_keys(origin, keys, proof)?;
			Ok(())
		}

		/// Allow a node to link their validator id to a peer id
		///
		/// The dispatch origin of this function must be signed.
		#[pallet::call_index(3)]
		#[pallet::weight((T::ValidatorWeightInfo::register_peer_id(), DispatchClass::Operational))]
		pub fn register_peer_id(
			origin: OriginFor<T>,
			peer_id: Ed25519PublicKey,
			port: Port,
			ip_address: Ipv6Addr,
			signature: Ed25519Signature,
		) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;

			// Note: this signature is necessary to prevent "rogue key" attacks (by ensuring
			// that `account_id` holds the corresponding secret key for `peer_id`)
			// Note: This signature verify doesn't need replay protection as you need the
			// account_id's private key to pass the above ensure_validator which has replay
			// protection. Note: Decode impl for peer_id's type doesn't detect invalid PublicKeys,
			// so we rely on the RuntimePublic::verify call below to do that (which internally uses
			// ed25519_dalek::PublicKey::from_bytes to do it).
			ensure!(
				RuntimePublic::verify(&peer_id, &account_id.encode(), &signature),
				Error::<T>::InvalidAccountPeerMappingSignature
			);

			if let Some((existing_peer_id, existing_port, existing_ip_address)) =
				AccountPeerMapping::<T>::get(&account_id)
			{
				if (existing_peer_id, existing_port, existing_ip_address) ==
					(peer_id, port, ip_address)
				{
					// Mapping hasn't changed
					return Ok(())
				}

				if existing_peer_id != peer_id {
					ensure!(
						!MappedPeers::<T>::contains_key(peer_id),
						Error::<T>::AccountPeerMappingOverlap
					);
					MappedPeers::<T>::remove(existing_peer_id);
					MappedPeers::<T>::insert(peer_id, ());
				}
			} else {
				ensure!(
					!MappedPeers::<T>::contains_key(peer_id),
					Error::<T>::AccountPeerMappingOverlap
				);
				MappedPeers::<T>::insert(peer_id, ());
			}

			AccountPeerMapping::<T>::insert(&account_id, (peer_id, port, ip_address));

			let validator_id = ValidatorIdOf::<T>::from_ref(&account_id);

			T::CfePeerRegistration::peer_registered(
				validator_id.clone(),
				peer_id,
				port,
				ip_address,
			);

			Ok(())
		}

		/// Allow a validator to report their current cfe version. Update storage and emit event if
		/// version is different from storage.
		///
		/// The dispatch origin of this function must be signed.
		#[pallet::call_index(4)]
		#[pallet::weight((T::ValidatorWeightInfo::cfe_version(), DispatchClass::Operational))]
		pub fn cfe_version(origin: OriginFor<T>, new_version: Version) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			let validator_id = ValidatorIdOf::<T>::from_ref(&account_id);
			NodeCFEVersion::<T>::try_mutate(validator_id, |current_version| {
				if *current_version != new_version {
					Self::deposit_event(Event::CFEVersionUpdated {
						account_id: validator_id.clone(),
						old_version: *current_version,
						new_version,
					});
					*current_version = new_version;
				}
				Ok(())
			})
		}

		/// Removed: validators register by accepting an operator's claim. Kept so that upgraded
		/// engines can still decode blocks from the previous runtime, which may contain this call.
		#[pallet::call_index(6)]
		#[pallet::weight(Weight::zero())]
		pub fn register_as_validator(_origin: OriginFor<T>) -> DispatchResult {
			Err(Error::<T>::CallRemoved.into())
		}

		/// Executed by a validator to deregister itself, withdrawing from the auction if it is
		/// bidding. Refused while the validator holds keys or is bonded, or while a rotation is in
		/// progress.
		#[pallet::call_index(7)]
		#[pallet::weight(T::ValidatorWeightInfo::deregister_as_validator())]
		pub fn deregister_as_validator(origin: OriginFor<T>) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			Self::deregister_validator(&account_id)
		}

		/// Signals a non-bidding node's intent to start bidding, and participate in the
		/// next auction. Should only be called if the account is in a non-bidding state.
		#[pallet::call_index(8)]
		#[pallet::weight(T::ValidatorWeightInfo::start_bidding())]
		pub fn start_bidding(origin: OriginFor<T>) -> DispatchResult {
			ensure!(T::SafeMode::get().start_bidding_enabled, Error::<T>::StartBiddingDisabled);
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			Self::activate_bidding(&account_id)?;
			Self::deposit_event(Event::StartedBidding { account_id });
			Ok(())
		}

		/// Signals a node's intent to withdraw their funds after the next auction and desist
		/// from future auctions. Should only be called by accounts that are not already not
		/// bidding.
		#[pallet::call_index(9)]
		#[pallet::weight(T::ValidatorWeightInfo::stop_bidding())]
		pub fn stop_bidding(origin: OriginFor<T>) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			Self::deactivate_bidding(&account_id)
		}

		/// Sets the maximum bid used for this validator in the next auction.
		///
		/// Passing `None` removes the cap, causing the validator to bid its full funding balance.
		/// The cap need not be backed by the current balance; the bid is `min(max_bid, balance)`
		/// at auction resolution, so a cap above the balance simply has no effect until funded.
		/// It must, however, be at least the minimum validator stake — a lower cap could never
		/// produce a winning bid.
		#[pallet::call_index(23)]
		#[pallet::weight(T::ValidatorWeightInfo::set_validator_max_bid())]
		pub fn set_validator_max_bid(
			origin: OriginFor<T>,
			max_bid: Option<T::Amount>,
		) -> DispatchResult {
			let validator = T::AccountRoleRegistry::ensure_validator(origin)?;
			ensure!(!Self::is_auction_phase(), Error::<T>::AuctionPhase);
			if let Some(max_bid) = max_bid {
				ensure!(
					max_bid >= MinimumValidatorStake::<T>::get(),
					Error::<T>::MaxBidBelowMinimumValidatorStake
				);
			}

			ValidatorMaxBid::<T>::mutate_exists(&validator, |current_max_bid| {
				if *current_max_bid != max_bid {
					*current_max_bid = max_bid;
					Self::deposit_event(Event::ValidatorMaxBidUpdated {
						validator: validator.clone(),
						max_bid,
					});
				}
			});

			Ok(())
		}

		/// Executed by an operator to claim an unregistered account as a validator. The account
		/// has to accept by calling `accept_operator`, which registers it as a validator managed by
		/// this operator.
		///
		/// This is the only way to register a validator, so every validator is managed by an
		/// operator.
		#[pallet::call_index(10)]
		#[pallet::weight(T::ValidatorWeightInfo::claim_validator())]
		pub fn claim_validator(origin: OriginFor<T>, validator_id: T::AccountId) -> DispatchResult {
			let operator = T::AccountRoleRegistry::ensure_operator(origin)?;
			// `account_role` reports missing accounts as unregistered, and a claim on one would
			// never be cleaned up: no account lifecycle exists to remove it.
			ensure!(
				frame_system::Pallet::<T>::account_exists(&validator_id),
				Error::<T>::AccountDoesNotExist
			);
			ensure!(
				!OperatorChoice::<T>::contains_key(&validator_id),
				Error::<T>::AlreadyManagedByOperator
			);
			ensure!(
				matches!(
					T::AccountRoleRegistry::account_role(&validator_id),
					AccountRole::Unregistered
				),
				Error::<T>::AlreadyHasAnotherRole
			);
			ensure!(
				ManagedValidators::<T>::get(&operator).len() < MAX_VALIDATORS_PER_OPERATOR,
				Error::<T>::TooManyValidators
			);
			ClaimedValidators::<T>::try_mutate(&validator_id, |claimed| {
				if !claimed.insert(operator.clone()) {
					Err(Error::<T>::AlreadyClaimedByOperator)
				} else {
					Ok(())
				}
			})?;
			Self::deposit_event(Event::ValidatorClaimed { validator: validator_id, operator });
			Ok(())
		}

		/// Executed by a validator to accept an operator's invitation to manage it.
		#[pallet::call_index(11)]
		#[pallet::weight(T::ValidatorWeightInfo::accept_operator())]
		pub fn accept_operator(origin: OriginFor<T>, operator: T::AccountId) -> DispatchResult {
			let validator_id = ensure_signed(origin)?;
			ensure!(
				!OperatorChoice::<T>::contains_key(&validator_id),
				Error::<T>::AlreadyManagedByOperator
			);
			// Claims outlive the claimant's deregistration as operator.
			ensure!(
				T::AccountRoleRegistry::has_account_role(&operator, AccountRole::Operator),
				Error::<T>::NotOperator
			);
			ensure!(
				ManagedValidators::<T>::get(&operator).len() < MAX_VALIDATORS_PER_OPERATOR,
				Error::<T>::TooManyValidators
			);

			ClaimedValidators::<T>::try_mutate(&validator_id, |claimed_by| {
				if claimed_by.remove(&operator) {
					Ok(())
				} else {
					Err(Error::<T>::NotClaimedByOperator)
				}
			})?;

			OperatorChoice::<T>::insert(&validator_id, &operator);
			ManagedValidators::<T>::mutate(&operator, |validators| {
				validators.insert(validator_id.clone());
			});

			ensure!(
				T::FundingInfo::total_balance_of(&validator_id) >=
					MinimumValidatorStake::<T>::get(),
				Error::<T>::NotEnoughFunds
			);
			ensure!(!DelegationChoice::<T>::contains_key(&validator_id), Error::<T>::NotAuthorized);
			T::AccountRoleRegistry::register_as_validator(&validator_id)?;
			Self::deposit_event(Event::OperatorAcceptedByValidator {
				validator: validator_id.clone(),
				operator,
			});
			Ok(())
		}

		/// Executed by an operator or a validator to remove the validator from the operator's
		/// delegation association. Every validator must be managed by an operator, so this also
		/// deregisters the validator, withdrawing it from the auction if it is bidding. Refused
		/// while the validator holds keys or is bonded, or while a rotation is in progress.
		#[pallet::call_index(12)]
		#[pallet::weight(T::ValidatorWeightInfo::remove_validator())]
		pub fn remove_validator(origin: OriginFor<T>, validator: T::AccountId) -> DispatchResult {
			let account_id = ensure_signed(origin)?;
			let operator =
				OperatorChoice::<T>::get(&validator).ok_or(Error::<T>::ValidatorDoesNotExist)?;
			ensure!(account_id == operator || account_id == validator, Error::<T>::NotAuthorized);
			Self::deregister_validator(&validator)
		}

		/// Executed by an operator to update its operator settings.
		#[pallet::call_index(13)]
		#[pallet::weight(T::ValidatorWeightInfo::update_operator_settings())]
		pub fn update_operator_settings(
			origin: OriginFor<T>,
			settings: OperatorSettings,
		) -> DispatchResult {
			let operator = T::AccountRoleRegistry::ensure_operator(origin)?;
			Self::set_operator_settings(operator, settings)
		}

		/// Block a delegator.
		///
		/// If the operator is set to allow, the delegator will be added to the
		/// exceptions list, meaning they are not allowed to delegate to the operator.
		/// If the operator is set to deny, the delegator will be removed from the
		/// exceptions list, meaning they are allowed to delegate to the operator.
		///
		/// Additionally, if the delegator was previously delegating to the operator,
		/// it will be undelegated.
		#[pallet::call_index(14)]
		#[pallet::weight(T::ValidatorWeightInfo::block_delegator())]
		pub fn block_delegator(origin: OriginFor<T>, delegator: T::AccountId) -> DispatchResult {
			let operator = T::AccountRoleRegistry::ensure_operator(origin)?;
			ensure!(
				CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
				Error::<T>::RotationInProgress
			);

			// If the delegator is currently delegating to this operator, we need to
			// undelegate them first.
			if DelegatorsByOperator::<T>::contains_key(&operator, &delegator) {
				if let Some((_, max_bid)) = Self::take_delegation_choice(&delegator) {
					Self::deposit_event(Event::Undelegated {
						delegator: delegator.clone(),
						operator: operator.clone(),
						max_bid,
					});
				}
			}

			match OperatorSettingsLookup::<T>::get(&operator)
				.unwrap_or_default()
				.delegation_acceptance
			{
				DelegationAcceptance::Deny => {
					// If the operator is set to deny, exceptions are the delegators that are
					// allowed.
					Exceptions::<T>::mutate(&operator, |allowed| {
						allowed.remove(&delegator);
					});
				},
				DelegationAcceptance::Allow => {
					// If the operator is set to allow, exceptions are the delegators that are
					// blocked.
					ensure!(
						frame_system::Pallet::<T>::account_exists(&delegator),
						Error::<T>::AccountDoesNotExist
					);

					Exceptions::<T>::try_mutate(&operator, |blocked| {
						blocked.try_insert(delegator.clone())
					})
					.map_err(|_| Error::<T>::TooManyExceptions)?;
				},
			}

			Self::deposit_event(Event::DelegatorBlocked { operator, delegator });

			Ok(())
		}

		/// Allow a delegator.
		///
		/// If the operator is set to deny, the delegator will be added to the
		/// exceptions list, meaning they are allowed to delegate to the operator.
		/// If the operator is set to allow, the delegator will be removed from the
		/// exceptions list, meaning they are not allowed to delegate to the operator.
		#[pallet::call_index(15)]
		#[pallet::weight(T::ValidatorWeightInfo::allow_delegator())]
		pub fn allow_delegator(origin: OriginFor<T>, delegator: T::AccountId) -> DispatchResult {
			let operator = T::AccountRoleRegistry::ensure_operator(origin)?;

			match OperatorSettingsLookup::<T>::get(&operator)
				.unwrap_or_default()
				.delegation_acceptance
			{
				DelegationAcceptance::Deny => {
					// If the operator is set to deny, exceptions are the delegators that are
					// allowed.
					ensure!(
						frame_system::Pallet::<T>::account_exists(&delegator),
						Error::<T>::AccountDoesNotExist
					);
					Exceptions::<T>::try_mutate(&operator, |allowed| {
						allowed.try_insert(delegator.clone())
					})
					.map_err(|_| Error::<T>::TooManyExceptions)?;
				},
				DelegationAcceptance::Allow => {
					// If the operator is set to allow, exceptions are the delegators that are
					// blocked.
					Exceptions::<T>::mutate(&operator, |blocked| {
						blocked.remove(&delegator);
					});
				},
			}

			Self::deposit_event(Event::DelegatorAllowed { operator, delegator });

			Ok(())
		}

		/// Removed: only governance can register operators, via `register_operator`. Kept so that
		/// upgraded engines can still decode blocks from the previous runtime, which may contain
		/// this call.
		#[pallet::call_index(16)]
		#[pallet::weight(Weight::zero())]
		pub fn register_as_operator(
			_origin: OriginFor<T>,
			_settings: OperatorSettings,
			_vanity_name: VanityName,
		) -> DispatchResult {
			Err(Error::<T>::CallRemoved.into())
		}

		/// Registers an account as an operator. Operators vouch for the validators they onboard, so
		/// only governance can create them.
		#[pallet::call_index(24)]
		#[pallet::weight(T::ValidatorWeightInfo::register_operator())]
		pub fn register_operator(
			origin: OriginFor<T>,
			account_id: T::AccountId,
			settings: OperatorSettings,
			vanity_name: VanityName,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			ensure!(
				settings.fee_bps >= MinimumOperatorFee::<T>::get(),
				Error::<T>::OperatorFeeTooLow
			);
			ensure!(settings.fee_bps <= MAX_OPERATOR_FEE, Error::<T>::OperatorFeeTooHigh);
			ensure!(!DelegationChoice::<T>::contains_key(&account_id), Error::<T>::NotAuthorized);

			T::AccountRoleRegistry::register_as_operator(&account_id)?;
			T::AccountRoleRegistry::set_vanity_name(&account_id, vanity_name)?;
			Self::set_operator_settings(account_id, settings)
		}

		/// Executed by an operator to deregister as an operator.
		///
		/// Every validator the operator manages is deregistered along with it: bidding validators
		/// are withdrawn from the auction and their peer mappings are revoked. All of the
		/// operator's delegators are undelegated. Refused while any managed validator holds keys,
		/// or while a rotation is in progress. Accounts keep their funds.
		#[pallet::call_index(17)]
		#[pallet::weight(T::ValidatorWeightInfo::deregister_as_operator())]
		pub fn deregister_as_operator(origin: OriginFor<T>) -> DispatchResult {
			let operator = T::AccountRoleRegistry::ensure_operator(origin)?;
			Self::deregister_operator(&operator)
		}

		#[pallet::call_index(18)]
		#[pallet::weight(T::ValidatorWeightInfo::delegate())]
		pub fn delegate(
			origin: OriginFor<T>,
			operator: T::AccountId,
			increase: DelegationAmount<T::Amount>,
		) -> DispatchResult {
			let delegator = ensure_signed(origin)?;

			// Once required, delegation is only available to Liquidity Providers. Accounts that
			// haven't yet registered a role (e.g. freshly-funded accounts delegating via the SC
			// Utils EVM contract) are implicitly registered as Liquidity Providers on first
			// delegation.
			if T::LpRoleRequiredForDelegation::is_required() {
				match T::AccountRoleRegistry::account_role(&delegator) {
					AccountRole::Unregistered =>
						T::AccountRoleRegistry::register_as_liquidity_provider(&delegator)?,
					AccountRole::LiquidityProvider => {},
					_ => return Err(Error::<T>::NotLiquidityProvider.into()),
				}
			} else {
				ensure!(Self::is_delegation_eligible(&delegator), Error::<T>::DelegationNotAllowed);
			}

			ensure!(
				T::AccountRoleRegistry::has_account_role(&operator, AccountRole::Operator),
				Error::<T>::NotOperator
			);
			ensure!(
				CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
				Error::<T>::RotationInProgress
			);

			ensure!(
				match OperatorSettingsLookup::<T>::get(&operator)
					.unwrap_or_default()
					.delegation_acceptance
				{
					DelegationAcceptance::Allow =>
						!Exceptions::<T>::get(&operator).contains(&delegator),
					DelegationAcceptance::Deny =>
						Exceptions::<T>::get(&operator).contains(&delegator),
				},
				Error::<T>::DelegatorBlocked
			);

			let balance = T::FundingInfo::balance(&delegator);
			let (to_remove, to_add, old_max_bid) =
				if let Some((current_operator, current_max_bid)) =
					DelegationChoice::<T>::get(&delegator)
				{
					if current_operator != operator {
						(Some(current_operator), Some(operator.clone()), current_max_bid)
					} else {
						(None, None, current_max_bid)
					}
				} else {
					(None, Some(operator.clone()), T::Amount::zero())
				};

			let new_max_bid = match increase {
				DelegationAmount::Max => balance,
				DelegationAmount::Some(inc) =>
					core::cmp::min(old_max_bid.saturating_add(inc), balance),
			};

			if let Some(change) = match old_max_bid.cmp(&new_max_bid) {
				core::cmp::Ordering::Less => Some(Change::Increase(new_max_bid - old_max_bid)),
				core::cmp::Ordering::Greater => Some(Change::Decrease(old_max_bid - new_max_bid)),
				core::cmp::Ordering::Equal => None,
			} {
				Self::deposit_event(Event::MaxBidUpdated { delegator: delegator.clone(), change });
			}

			if let Some(old_operator) = to_remove {
				Self::deposit_event(Event::Undelegated {
					delegator: delegator.clone(),
					operator: old_operator,
					max_bid: old_max_bid,
				});
			}
			if let Some(new_operator) = to_add {
				Self::deposit_event(Event::Delegated {
					delegator: delegator.clone(),
					operator: new_operator,
					max_bid: new_max_bid,
				});
			}

			ensure!(
				new_max_bid.into() >= T::MinimumFunding::get_min_funding_amount(),
				Error::<T>::DelegationAmountBelowMinimum
			);

			Self::set_delegation_choice(&delegator, operator, new_max_bid);

			Ok(())
		}

		#[pallet::call_index(19)]
		#[pallet::weight(T::ValidatorWeightInfo::undelegate())]
		pub fn undelegate(
			origin: OriginFor<T>,
			decrease: DelegationAmount<T::Amount>,
		) -> DispatchResult {
			let delegator = ensure_signed(origin)?;

			let (current_operator, current_max_bid) =
				DelegationChoice::<T>::get(&delegator).ok_or(Error::<T>::AccountIsNotDelegating)?;

			ensure!(
				CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
				Error::<T>::RotationInProgress
			);

			let new_max_bid = match decrease {
				DelegationAmount::Some(decr) => {
					let max_bid = current_max_bid.saturating_sub(decr);

					// If new max_bid would fall below the minimum, reduce it all the way to zero:
					if max_bid.into() >= T::MinimumFunding::get_min_funding_amount() {
						max_bid
					} else {
						T::Amount::zero()
					}
				},
				DelegationAmount::Max => T::Amount::zero(),
			};

			if let Some(change) = match current_max_bid.cmp(&new_max_bid) {
				core::cmp::Ordering::Less => Some(Change::Increase(new_max_bid - current_max_bid)),
				core::cmp::Ordering::Greater =>
					Some(Change::Decrease(current_max_bid - new_max_bid)),
				core::cmp::Ordering::Equal => None,
			} {
				Self::deposit_event(Event::MaxBidUpdated { delegator: delegator.clone(), change });
			}

			if new_max_bid.is_zero() {
				Self::take_delegation_choice(&delegator);
				Self::deposit_event(Event::Undelegated {
					delegator: delegator.clone(),
					operator: current_operator,
					max_bid: current_max_bid,
				});
			} else {
				DelegationChoice::<T>::mutate(&delegator, |choice| {
					if let Some((_, ref mut max_bid)) = choice {
						*max_bid = new_max_bid;
					}
				});
			}

			Ok(())
		}

		#[pallet::call_index(20)]
		#[pallet::weight(T::ValidatorWeightInfo::report_witnessing_task_restart())]
		pub fn report_witnessing_task_restart(
			origin: OriginFor<T>,
			task: cf_primitives::WitnessingTaskName,
		) -> DispatchResult {
			let who = T::AccountRoleRegistry::ensure_validator(origin)?;
			Self::deposit_event(Event::<T>::WitnessingTaskRestarted { task, reporter: who.into() });
			Ok(())
		}

		/// Delegate this validator's GRANDPA vote to a delegate key.
		#[pallet::call_index(21)]
		#[pallet::weight(T::ValidatorWeightInfo::delegate_grandpa_vote())]
		pub fn delegate_grandpa_vote(
			origin: OriginFor<T>,
			caller_grandpa_key: GrandpaAuthorityId,
			delegate_key: GrandpaAuthorityId,
			proof: sp_consensus_grandpa::AuthoritySignature,
		) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			let validator_id = ValidatorIdOf::<T>::from_ref(&account_id);

			ensure!(
				matches!(CurrentRotationPhase::<T>::get(), RotationPhase::Idle),
				Error::<T>::RotationInProgress
			);

			let key_owner = pallet_session::Pallet::<T>::key_owner(
				sp_consensus_grandpa::KEY_TYPE,
				caller_grandpa_key.as_ref(),
			);
			ensure!(
				key_owner.as_ref() == Some(validator_id),
				Error::<T>::GrandpaKeyOwnershipMismatch
			);

			let session_index = pallet_session::Pallet::<T>::current_index();
			let payload = (account_id, session_index).encode();
			let delegate_pub = sp_core::ed25519::Public::from(delegate_key.clone());
			let delegate_sig = sp_core::ed25519::Signature::from(proof);
			ensure!(
				RuntimePublic::verify(&delegate_pub, &payload, &delegate_sig),
				Error::<T>::InvalidDelegateProof
			);

			T::GrandpaDelegation::add_vote_delegation(caller_grandpa_key, delegate_key)
		}

		/// Revoke this validator's GRANDPA vote delegation.
		#[pallet::call_index(22)]
		#[pallet::weight(T::ValidatorWeightInfo::revoke_grandpa_delegation())]
		pub fn revoke_grandpa_delegation(
			origin: OriginFor<T>,
			caller_grandpa_key: GrandpaAuthorityId,
		) -> DispatchResult {
			let account_id = T::AccountRoleRegistry::ensure_validator(origin)?;
			let validator_id = ValidatorIdOf::<T>::from_ref(&account_id);

			ensure!(
				matches!(CurrentRotationPhase::<T>::get(), RotationPhase::Idle),
				Error::<T>::RotationInProgress
			);

			let key_owner = pallet_session::Pallet::<T>::key_owner(
				sp_consensus_grandpa::KEY_TYPE,
				caller_grandpa_key.as_ref(),
			);
			ensure!(
				key_owner.as_ref() == Some(validator_id),
				Error::<T>::GrandpaKeyOwnershipMismatch
			);

			T::GrandpaDelegation::remove_vote_delegation(caller_grandpa_key)
		}
	}

	#[pallet::genesis_config]
	pub struct GenesisConfig<T: Config> {
		/// Genesis authorities, grouped by operator. Operators must already have the operator
		/// role, and their validators must be funded and unregistered: each validator is onboarded
		/// with `claim_validator` and `accept_operator`, subject to the same checks as at runtime.
		pub genesis_authority_operators:
			Vec<(T::AccountId, OperatorSettings, BTreeSet<T::AccountId>)>,
		pub epoch_duration: BlockNumberFor<T>,
		pub bond: T::Amount,
		pub redemption_period_as_percentage: Percent,
		pub authority_set_min_size: AuthorityCount,
		pub auction_parameters: SetSizeParameters,
		pub max_authority_set_contraction_percentage: Percent,
	}

	impl<T: Config> Default for GenesisConfig<T> {
		fn default() -> Self {
			Self {
				genesis_authority_operators: Default::default(),
				epoch_duration: Zero::zero(),
				bond: Default::default(),
				redemption_period_as_percentage: Zero::zero(),
				authority_set_min_size: Zero::zero(),
				auction_parameters: SetSizeParameters {
					min_size: 3,
					max_size: 15,
					max_expansion: 5,
				},
				max_authority_set_contraction_percentage: DEFAULT_MAX_AUTHORITY_SET_CONTRACTION,
			}
		}
	}

	#[pallet::genesis_build]
	impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
		fn build(&self) {
			use cf_primitives::GENESIS_EPOCH;
			LastExpiredEpoch::<T>::set(Default::default());
			EpochDuration::<T>::set(self.epoch_duration);
			CurrentRotationPhase::<T>::set(RotationPhase::Idle);
			RedemptionPeriodAsPercentage::<T>::set(self.redemption_period_as_percentage);
			AuthoritySetMinSize::<T>::set(self.authority_set_min_size);
			MaxAuthoritySetContractionPercentage::<T>::set(
				self.max_authority_set_contraction_percentage,
			);

			CurrentEpoch::<T>::set(GENESIS_EPOCH);

			Pallet::<T>::try_update_auction_parameters(self.auction_parameters)
				.expect("we should provide valid auction parameters at genesis");

			for (operator, settings, validators) in &self.genesis_authority_operators {
				// In the runtime, account-roles genesis registers the operators first. The mock
				// role registry has no genesis, so the pallet's own tests do it here.
				#[cfg(test)]
				{
					use frame_support::traits::HandleLifetime;
					for account_id in core::iter::once(operator).chain(validators) {
						frame_system::Provider::<T>::created(account_id).unwrap();
					}
					T::AccountRoleRegistry::register_as_operator(operator).unwrap();
				}
				Pallet::<T>::set_operator_settings(operator.clone(), settings.clone())
					.expect("Genesis operator settings must be valid.");
				// The genesis epoch has no auction to produce the snapshot that later epochs use
				// for reward and slash distribution. Each validator bids exactly the genesis bond.
				let mut snapshot = DelegationSnapshot::init(operator, settings.fee_bps);
				for validator in validators {
					Pallet::<T>::claim_validator(
						frame_system::RawOrigin::Signed(operator.clone()).into(),
						validator.clone(),
					)
					.expect("Genesis operators must be able to claim their validators.");
					Pallet::<T>::accept_operator(
						frame_system::RawOrigin::Signed(validator.clone()).into(),
						operator.clone(),
					)
					.expect("Genesis validators must be able to accept their operator.");
					Pallet::<T>::activate_bidding(validator)
						.expect("The account was just registered so this can't fail.");
					snapshot.validators.insert(validator.clone(), self.bond);
				}
				if !validators.is_empty() {
					snapshot.register_for_epoch::<T>(GENESIS_EPOCH);
				}
			}

			Pallet::<T>::initialise_new_epoch(
				GENESIS_EPOCH,
				&self
					.genesis_authority_operators
					.iter()
					.flat_map(|(_, _, validators)| validators)
					.map(|validator| ValidatorIdOf::<T>::from_ref(validator).clone())
					.collect::<BTreeSet<_>>()
					.into_iter()
					.collect(),
				self.bond,
			);
		}
	}
}

impl<T: Config> EpochInfo for Pallet<T> {
	type ValidatorId = ValidatorIdOf<T>;
	type Amount = T::Amount;

	fn last_expired_epoch() -> EpochIndex {
		LastExpiredEpoch::<T>::get()
	}

	fn current_authorities() -> Vec<Self::ValidatorId> {
		CurrentAuthorities::<T>::get()
	}

	fn authorities_at_epoch(epoch: u32) -> Vec<Self::ValidatorId> {
		HistoricalAuthorities::<T>::get(epoch)
	}

	fn current_authority_count() -> AuthorityCount {
		CurrentAuthorities::<T>::decode_non_dedup_len().unwrap_or_default() as AuthorityCount
	}

	fn authority_index(
		epoch_index: EpochIndex,
		account: &Self::ValidatorId,
	) -> Option<AuthorityCount> {
		AuthorityIndex::<T>::get(epoch_index, account)
	}

	fn bond() -> Self::Amount {
		Bond::<T>::get()
	}

	fn epoch_index() -> EpochIndex {
		CurrentEpoch::<T>::get()
	}

	fn authority_count_at_epoch(epoch_index: EpochIndex) -> Option<AuthorityCount> {
		HistoricalAuthorities::<T>::decode_non_dedup_len(epoch_index).map(|l| l as AuthorityCount)
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn add_authority_info_for_epoch(
		epoch_index: EpochIndex,
		bond: Self::Amount,
		new_authorities: Vec<Self::ValidatorId>,
	) {
		for (i, authority) in new_authorities.iter().enumerate() {
			AuthorityIndex::<T>::insert(epoch_index, authority, i as AuthorityCount);
			HistoricalActiveEpochs::<T>::append(authority, (epoch_index, bond));
		}
		HistoricalAuthorities::<T>::insert(epoch_index, new_authorities);
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn set_authorities(authorities: Vec<Self::ValidatorId>) {
		CurrentAuthorities::<T>::put(authorities);
	}
}

/// Indicates to the session module if the session should be rotated.
///
/// Note: We need to rotate the session pallet twice in order to rotate in the new set of
/// validators due to a limitation in the design of the session pallet. See the
/// substrate issue https://github.com/paritytech/substrate/issues/8650 for context.
///
/// Also see [SessionManager::new_session] impl below.
impl<T: Config> pallet_session::ShouldEndSession<BlockNumberFor<T>> for Pallet<T> {
	fn should_end_session(_now: BlockNumberFor<T>) -> bool {
		matches!(
			CurrentRotationPhase::<T>::get(),
			RotationPhase::NewKeysActivated(_) | RotationPhase::SessionRotating(..)
		)
	}
}

impl<T: Config> Pallet<T> {
	/// Look up a validator's GRANDPA key from their registered session keys.
	///
	/// Returns `None` if the validator has no session keys registered.
	/// Panics in tests (logs in production) if session keys are registered but
	/// the GRANDPA key cannot be decoded.
	fn grandpa_key_for(validator_id: &ValidatorIdOf<T>) -> Option<GrandpaAuthorityId> {
		use frame_support::sp_runtime::traits::OpaqueKeys;
		let keys = pallet_session::Pallet::<T>::load_keys(validator_id)?;
		let raw = keys.get_raw(sp_consensus_grandpa::KEY_TYPE);
		if raw.is_empty() {
			return None;
		}
		match GrandpaAuthorityId::decode(&mut &raw[..]) {
			Ok(key) => Some(key),
			Err(e) => {
				cf_runtime_utilities::log_or_panic!(
					"Failed to decode GRANDPA key for {:?}: {:?}",
					validator_id,
					e
				);
				None
			},
		}
	}

	/// Removes a validator from an operator's managed pool, cleaning up both storage items and
	/// emitting the `ValidatorRemovedFromOperator` event. This is the single source of truth for
	/// this operation, called from both `remove_validator` and validator deregistration.
	fn do_remove_from_operator(validator: T::AccountId) {
		if let Some(operator) = OperatorChoice::<T>::take(&validator) {
			ManagedValidators::<T>::mutate(&operator, |validators| {
				validators.remove(&validator);
			});
			Self::deposit_event(Event::ValidatorRemovedFromOperator { validator, operator });
		}
	}

	fn set_operator_settings(operator: T::AccountId, settings: OperatorSettings) -> DispatchResult {
		ensure!(settings.fee_bps >= MinimumOperatorFee::<T>::get(), Error::<T>::OperatorFeeTooLow);
		ensure!(settings.fee_bps <= MAX_OPERATOR_FEE, Error::<T>::OperatorFeeTooHigh);

		if let Some(current_settings) = OperatorSettingsLookup::<T>::get(&operator) {
			match (current_settings.delegation_acceptance, settings.delegation_acceptance) {
				(DelegationAcceptance::Allow, DelegationAcceptance::Deny) => {
					Exceptions::<T>::try_mutate(&operator, |allowed| {
						allowed.clear();
						// Any existing delegators need be added to the allowed list.
						for delegator in DelegatorsByOperator::<T>::iter_key_prefix(&operator) {
							allowed
								.try_insert(delegator)
								.map_err(|_| Error::<T>::TooManyExceptions)?;
						}
						Ok::<_, Error<T>>(())
					})?;
				},
				(DelegationAcceptance::Deny, DelegationAcceptance::Allow) => {
					Exceptions::<T>::remove(&operator);
				},
				_ => {},
			}
		}

		OperatorSettingsLookup::<T>::insert(&operator, settings.clone());

		Self::deposit_event(Event::OperatorSettingsUpdated { operator, settings });
		Ok(())
	}

	/// Removes the account's peer mapping and tells the engines to drop the peer. Returns whether
	/// a mapping existed.
	pub fn revoke_peer_mapping(account_id: &T::AccountId) -> bool {
		if let Some((peer_id, _, _)) = AccountPeerMapping::<T>::take(account_id) {
			MappedPeers::<T>::remove(peer_id);
			T::CfePeerRegistration::peer_deregistered(
				ValidatorIdOf::<T>::from_ref(account_id).clone(),
				peer_id,
			);
			true
		} else {
			false
		}
	}

	/// Withdraws a validator from future auctions. Refused during the auction phase, so that bids
	/// stay put until the auction resolves, and while safe mode disables it.
	fn deactivate_bidding(account_id: &T::AccountId) -> DispatchResult {
		ensure!(T::SafeMode::get().stop_bidding_enabled, Error::<T>::StopBiddingDisabled);
		ensure!(!Self::is_auction_phase(), Error::<T>::AuctionPhase);

		ActiveBidder::<T>::try_mutate(|bidders| {
			bidders.remove(account_id).then_some(()).ok_or(Error::<T>::AlreadyNotBidding)
		})?;
		Self::deposit_event(Event::StoppedBidding { account_id: account_id.clone() });
		Ok(())
	}

	/// Deregisters a validator, withdrawing it from the auction first under the same rules as
	/// `stop_bidding`. Key holders are refused, and so is any change mid-rotation, when the
	/// validator may be part of the incoming authority set. The usual deregistration checks still
	/// apply. The account keeps its funds.
	///
	/// Changes are not reverted on error: call from a transactional context.
	pub fn deregister_validator(account_id: &T::AccountId) -> DispatchResult {
		ensure!(
			CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
			Error::<T>::RotationInProgress
		);
		ensure!(
			!EpochHistory::<T>::is_keyholder(ValidatorIdOf::<T>::from_ref(account_id)),
			Error::<T>::StillKeyHolder
		);
		if Self::is_bidding(account_id) {
			Self::deactivate_bidding(account_id)?;
		}
		T::AccountRoleRegistry::deregister_as_validator(account_id)
	}

	/// An operator is active while any validator it manages holds keys: deregistering the
	/// operator deregisters its validators, which would break signing with those keys.
	pub fn is_active_operator(operator: &T::AccountId) -> bool {
		ManagedValidators::<T>::get(operator).iter().any(|validator| {
			EpochHistory::<T>::is_keyholder(ValidatorIdOf::<T>::from_ref(validator))
		})
	}

	/// Deregisters the operator along with every validator it manages, and undelegates all of its
	/// delegators. Bidding validators are withdrawn from the auction. Refused while any managed
	/// validator holds keys, or during a rotation, when they may be part of the incoming authority
	/// set. Accounts keep their funds.
	///
	/// Changes are not reverted on error: call from a transactional context.
	pub fn deregister_operator(operator: &T::AccountId) -> DispatchResult {
		ValidatorDeregistrationHooks::<T>::check(operator)?;
		for validator in ManagedValidators::<T>::get(operator) {
			Self::deregister_validator(&validator)?;
		}
		T::AccountRoleRegistry::deregister_as_operator(operator)
	}

	/// Makes the transition to the next epoch.
	///
	/// Among other things, updates the authority, historical and backup sets.
	///
	/// Also triggers [T::EpochTransitionHandler::on_epoch_ending] and
	/// [T::EpochTransitionHandler::on_new_epoch] which may call into other pallets.
	///
	/// Note this function is not benchmarked - it is only ever triggered via the session pallet,
	/// which at the time of writing uses `T::BlockWeights::get().max_block` ie. it implicitly fills
	/// the block.
	fn transition_to_next_epoch(
		new_authorities: Vec<ValidatorIdOf<T>>,
		bond: <T as Chainflip>::Amount,
	) {
		log::debug!(target: "cf-validator", "Starting new epoch");

		let old_epoch = CurrentEpoch::<T>::get();
		T::EpochTransitionHandler::on_epoch_ending(old_epoch);

		// Update epoch numbers.
		let new_epoch = old_epoch.saturating_add(One::one());
		CurrentEpoch::<T>::put(new_epoch);

		// Set the expiry block number for the old epoch.
		EpochExpiries::<T>::insert(
			frame_system::Pallet::<T>::current_block_number() + EpochDuration::<T>::get(),
			old_epoch,
		);

		Self::initialise_new_epoch(new_epoch, &new_authorities, bond);

		Self::deposit_event(Event::NewEpoch(new_epoch));
		T::EpochTransitionHandler::on_new_epoch(new_epoch);
	}

	fn expire_epoch(epoch: EpochIndex) {
		for authority in EpochHistory::<T>::epoch_authorities(epoch).iter() {
			EpochHistory::<T>::deactivate_epoch(authority, epoch);
			if EpochHistory::<T>::number_of_active_epochs_for_authority(authority) == 0 {
				T::ReputationResetter::reset_reputation(authority);
			}
		}
		T::EpochTransitionHandler::on_expired_epoch(epoch);

		let validators = HistoricalAuthorities::<T>::take(epoch);
		for validator in validators {
			AuthorityIndex::<T>::remove(epoch, validator);
		}

		HistoricalBonds::<T>::remove(epoch);

		// Clean up delegation snapshots and validator mappings for the expired epoch
		let _ = DelegationSnapshots::<T>::clear_prefix(epoch, u32::MAX, None);
		let _ = ValidatorToOperator::<T>::clear_prefix(epoch, u32::MAX, None);
	}

	fn expire_epochs_up_to(latest_epoch_to_expire: EpochIndex, remaining_weight: Weight) -> Weight {
		let mut weight_used = Weight::from_parts(0, 0);
		LastExpiredEpoch::<T>::mutate(|last_expired_epoch| {
			let first_unexpired_epoch = *last_expired_epoch + 1;
			for epoch in first_unexpired_epoch..=latest_epoch_to_expire {
				let required_weight = T::ValidatorWeightInfo::expire_epoch(
					HistoricalAuthorities::<T>::decode_len(epoch).unwrap_or_default() as u32,
				);
				if remaining_weight.all_gte(weight_used.saturating_add(required_weight)) {
					log::info!(target: "cf-validator", "🚮 Expiring epoch {}.", epoch);
					Self::expire_epoch(epoch);
					weight_used.saturating_accrue(required_weight);
					*last_expired_epoch = epoch;
				} else {
					log::info!(
						target: "cf-validator",
						"🚮 Postponing expiry of epoch {}. Required/Available weights: {}/{}.",
						epoch,
						required_weight.ref_time(),
						remaining_weight.ref_time(),
					);
				}
			}
		});
		weight_used
	}

	/// Does all state updates related to the *new* epoch. Is also called at genesis to initialise
	/// pallet state. Should not update any external state that is not managed by the validator
	/// pallet, ie. should not call `on_new_epoch`. Also does not need to concern itself with
	/// expiries etc. that relate to the state of previous epochs.
	fn initialise_new_epoch(
		new_epoch: EpochIndex,
		new_authorities: &Vec<ValidatorIdOf<T>>,
		new_bond: T::Amount,
	) {
		CurrentAuthorities::<T>::put(new_authorities);
		Bond::<T>::set(new_bond);

		HistoricalAuthorities::<T>::insert(new_epoch, new_authorities);
		HistoricalBonds::<T>::insert(new_epoch, new_bond);

		let mut new_delegator_bids = BTreeMap::new();
		let mut managed_validator_bonds = BTreeMap::new();
		for (_, snapshot) in DelegationSnapshots::<T>::iter_prefix(new_epoch) {
			managed_validator_bonds.extend(snapshot.validator_bond_distribution(new_bond));
			new_delegator_bids.extend(snapshot.delegators.clone());
		}
		let mut outgoing_delegators = BTreeSet::new();
		for (_, snapshot) in DelegationSnapshots::<T>::iter_prefix(new_epoch - 1) {
			outgoing_delegators.extend(snapshot.delegators.keys().cloned());
		}

		for outgoing_delegator in outgoing_delegators {
			if !new_delegator_bids.contains_key(&outgoing_delegator) &&
				!new_authorities.contains(ValidatorIdOf::<T>::from_ref(&outgoing_delegator))
			{
				T::Bonder::update_bond(&outgoing_delegator.clone().into(), T::Amount::from(0_u128));
				Self::deposit_event(Event::UnDelegationFinalized {
					delegator: outgoing_delegator.clone(),
					epoch: new_epoch,
				});
			}
		}

		for (index, account_id) in new_authorities.iter().enumerate() {
			AuthorityIndex::<T>::insert(new_epoch, account_id, index as AuthorityCount);
			EpochHistory::<T>::activate_epoch(
				account_id,
				new_epoch,
				managed_validator_bonds.get(account_id.into_ref()).copied().unwrap_or(new_bond),
			);
		}

		for (delegator, bid) in new_delegator_bids {
			T::Bonder::update_bond(&delegator.clone().into(), bid);
		}

		CurrentEpochStartedAt::<T>::set(frame_system::Pallet::<T>::current_block_number());
	}

	fn set_rotation_phase(new_phase: RotationPhase<T>) {
		log::debug!(target: "cf-validator", "Advancing rotation phase to: {new_phase:?}");
		CurrentRotationPhase::<T>::put(new_phase.clone());
		Self::deposit_event(Event::RotationPhaseUpdated { new_phase });
	}

	fn abort_rotation() {
		log::warn!(
			target: "cf-validator",
			"Aborting rotation at phase: {:?}.", CurrentRotationPhase::<T>::get()
		);
		T::KeyRotator::reset_key_rotation();
		Self::set_rotation_phase(RotationPhase::Idle);
		Self::deposit_event(Event::<T>::RotationAborted);
	}

	#[expect(clippy::type_complexity)]
	pub fn run_initial_auction(
		excluded: &BTreeSet<ValidatorIdOf<T>>,
	) -> Result<
		(
			AuctionOutcome<T::AccountId, T::Amount>,
			SetSizeMaximisingAuctionResolver,
			BTreeMap<T::AccountId, DelegationSnapshot<T::AccountId, T::Amount>>,
			impl Fn(
				&BTreeMap<T::AccountId, DelegationSnapshot<T::AccountId, T::Amount>>,
			) -> Vec<Bid<T::AccountId, T::Amount>>,
		),
		AuctionError,
	> {
		let (delegation_snapshots, independent_bids) =
			Self::build_delegation_snapshots::<T::KeygenQualification>(excluded);

		let minimum_auction_bid = MinimumAuctionBid::<T>::get();

		let auction_bids = move |delegation_snapshots: &BTreeMap<
			T::AccountId,
			DelegationSnapshot<_, _>,
		>|
		      -> Vec<Bid<_, _>> {
			delegation_snapshots
				.values()
				.flat_map(|snapshot| snapshot.effective_validator_bids())
				.chain(independent_bids.clone())
				.filter_map(|(bidder_id, amount)| {
					if amount >= minimum_auction_bid {
						Some(Bid { bidder_id, amount })
					} else {
						None
					}
				})
				.collect::<Vec<_>>()
		};

		SetSizeMaximisingAuctionResolver::try_new(
			T::EpochInfo::current_authority_count(),
			AuctionParameters::<T>::get(),
		)
		.and_then(|resolver| {
			resolver
				.resolve_auction(auction_bids(&delegation_snapshots))
				.map(|outcome| (outcome, resolver, delegation_snapshots, auction_bids))
		})
	}

	#[expect(clippy::type_complexity)]
	pub fn resolve_auction_iteratively(
		excluded: &BTreeSet<ValidatorIdOf<T>>,
	) -> Result<
		(
			AuctionOutcome<T::AccountId, T::Amount>,
			BTreeMap<T::AccountId, DelegationSnapshot<T::AccountId, T::Amount>>,
		),
		AuctionError,
	> {
		Self::run_initial_auction(excluded).map(
			|(initial_outcome, resolver, mut delegation_snapshots, auction_bids)| {
				let mut current_outcome = initial_outcome;
				loop {
					let old_snapshots = delegation_snapshots.clone();
					for snapshot in delegation_snapshots.values_mut() {
						snapshot.maybe_optimize_bid(&current_outcome);
					}
					if delegation_snapshots == old_snapshots {
						break;
					} else if let Ok(new_outcome) =
						resolver.resolve_auction(auction_bids(&delegation_snapshots))
					{
						current_outcome = new_outcome;
					} else {
						break;
					}
				}
				(current_outcome, delegation_snapshots)
			},
		)
	}

	fn start_authority_rotation() -> Weight {
		if !T::SafeMode::get().authority_rotation_enabled {
			log::info!(
				target: "cf-validator",
				"Failed to start Authority Rotation: Disabled due to Runtime Safe Mode."
			);
			return T::ValidatorWeightInfo::start_authority_rotation_while_disabled_by_safe_mode()
		}
		if !matches!(CurrentRotationPhase::<T>::get(), RotationPhase::Idle) {
			log::info!(
				target: "cf-validator",
				"Failed to start authority rotation: Authority rotation already in progress."
			);
			return T::ValidatorWeightInfo::start_authority_rotation_while_disabled_by_safe_mode()
		}
		log::info!(target: "cf-validator", "Starting rotation");

		match Self::resolve_auction_iteratively(&BTreeSet::new()) {
			Ok((auction_outcome, delegation_snapshots)) => {
				let auction_outcome =
					auction_outcome.map_ids(|id| ValidatorIdOf::<T>::from_ref(&id).clone());
				Self::deposit_event(Event::AuctionCompleted(
					auction_outcome.winners.clone(),
					auction_outcome.bond,
				));
				debug_assert!(!auction_outcome.winners.is_empty());
				log::info!(
					target: "cf-validator",
					"Auction resolved with {} winners. Bond will be {}FLIP.",
					auction_outcome.winners.len(),
					UniqueSaturatedInto::<u128>::unique_saturated_into(auction_outcome.bond) /
					FLIPPERINOS_PER_FLIP,
				);

				// Without reading the full list of bidders we can't know the real number.
				// Use the winners and losers as an approximation.
				let weight = T::ValidatorWeightInfo::start_authority_rotation(
					(auction_outcome.winners.len()) as u32,
				);

				// Register the delegation snapshots for the next epoch.
				let next_epoch_index = CurrentEpoch::<T>::get() + 1;
				DelegationSnapshot::clear_epoch_registrations::<T>(next_epoch_index);
				for snapshot in delegation_snapshots.into_values() {
					snapshot.register_for_epoch::<T>(next_epoch_index);
				}

				// This only errors if there are less than min_size candidates after the auction.
				let rotation_state = RotationState::from_auction_outcome::<T>(auction_outcome);
				if let Err(error) = Self::start_keygen_attempt(rotation_state) {
					Self::handle_rotation_error(error);
					Self::abort_rotation();
				}

				weight
			},
			Err(e) => {
				log::warn!(target: "cf-validator", "auction failed due to error: {:?}", e);
				Self::abort_rotation();

				// Use an approximation again - see comment above.
				T::ValidatorWeightInfo::start_authority_rotation({
					Self::current_authority_count()
				})
			},
		}
	}

	fn try_restart_keygen(
		mut rotation_state: RuntimeRotationState<T>,
		offenders: &BTreeSet<ValidatorIdOf<T>>,
		context: &'static str,
	) -> Result<(), RotationError> {
		rotation_state.ban(offenders.clone());

		let (new_outcome, new_snapshots) =
			Self::resolve_auction_iteratively(&rotation_state.banned)
				.map_err(|error| RotationError::AuctionFailed { context, error })?;

		let new_outcome = new_outcome.map_ids(|id| ValidatorIdOf::<T>::from_ref(&id).clone());

		log::info!(
			target: "cf-validator",
			"Re-resolved auction after {}. New bond: {:?}",
			context,
			new_outcome.bond
		);

		// Persist the new snapshots (clear old ones first)
		DelegationSnapshot::clear_epoch_registrations::<T>(rotation_state.new_epoch_index);
		for snapshot in new_snapshots.into_values() {
			snapshot.register_for_epoch::<T>(rotation_state.new_epoch_index);
		}

		Self::deposit_event(Event::AuctionCompleted(new_outcome.winners.clone(), new_outcome.bond));

		rotation_state.primary_candidates = new_outcome.winners;
		rotation_state.bond = new_outcome.bond;

		debug_assert!(rotation_state
			.banned
			.is_disjoint(&rotation_state.primary_candidates.iter().cloned().collect()));

		Self::start_keygen_attempt(rotation_state)
	}

	fn start_keygen_attempt(rotation_state: RuntimeRotationState<T>) -> Result<(), RotationError> {
		T::KeyRotator::reset_key_rotation();
		let candidates = rotation_state.authority_candidates();
		let SetSizeParameters { min_size, .. } = AuctionParameters::<T>::get();

		let min_size = sp_std::cmp::max(
			min_size,
			(Percent::one().saturating_sub(MaxAuthoritySetContractionPercentage::<T>::get())) *
				Self::current_authority_count(),
		);

		if (candidates.len() as u32) >= min_size {
			T::KeyRotator::keygen(candidates, rotation_state.new_epoch_index);
			Self::set_rotation_phase(RotationPhase::KeygensInProgress(rotation_state));
			log::info!(target: "cf-validator", "Vault rotation initiated.");
			Ok(())
		} else {
			Err(RotationError::NotEnoughCandidates {
				candidates: candidates.len() as u32,
				min_size,
			})
		}
	}

	fn handle_rotation_error(error: RotationError) {
		match error {
			RotationError::AuctionFailed { context, error } => {
				log::error!(
					target: "cf-validator",
					"Failed to re-resolve auction after {}: {:?}.",
					context,
					error
				);
			},
			RotationError::NotEnoughCandidates { candidates, min_size } => {
				log::error!(
					target: "cf-validator",
					"Only {:?} authority candidates available, not enough to satisfy the minimum set size of {:?}.",
					candidates,
					min_size
				);
			},
		}
	}

	fn try_start_key_handover(
		rotation_state: RuntimeRotationState<T>,
		block_number: BlockNumberFor<T>,
	) {
		if !T::SafeMode::get().authority_rotation_enabled {
			log::info!(
				target: "cf-validator",
				"Failed to start Key Handover: Disabled due to Runtime Safe Mode. Aborting Authority rotation."
			);
			Self::abort_rotation();
			return
		}

		let authority_candidates = rotation_state.authority_candidates();
		if let Some(sharing_participants) = helpers::select_sharing_participants(
			Self::current_consensus_success_threshold(),
			rotation_state.unbanned_current_authorities::<T>(),
			&authority_candidates,
			block_number.unique_saturated_into(),
		) {
			T::KeyRotator::key_handover(
				sharing_participants,
				authority_candidates,
				rotation_state.new_epoch_index,
			);
			Self::set_rotation_phase(RotationPhase::KeyHandoversInProgress(rotation_state));
		} else {
			log::error!(
				target: "cf-validator",
				"Too many authorities have been banned from keygen. Key handover would fail. Aborting rotation."
			);
			Self::abort_rotation();
		}
	}

	fn punish_missed_authorship_slots() -> Weight {
		let mut num_missed_slots = 0;
		let session_validators = <pallet_session::Pallet<T>>::validators();
		for slot in T::MissedAuthorshipSlots::missed_slots() {
			num_missed_slots += 1;
			// https://github.com/chainflip-io/substrate/blob/c172d0f683fab3792b90d876fd6ca27056af9fe9/frame/aura/src/lib.rs#L97
			let authority_index = slot % session_validators.len() as u64;
			if let Some(id) = session_validators.get(authority_index as usize) {
				T::OffenceReporter::report(PalletOffence::MissedAuthorshipSlot, id.clone());
			} else {
				log::error!(
					"Invalid slot index {:?} when processing missed authorship slots.",
					slot
				);
			}
		}

		T::ValidatorWeightInfo::missed_authorship_slots(num_missed_slots)
	}

	fn try_update_auction_parameters(new_parameters: SetSizeParameters) -> Result<(), Error<T>> {
		SetSizeMaximisingAuctionResolver::try_new(
			T::EpochInfo::current_authority_count(),
			new_parameters,
		)?;
		AuctionParameters::<T>::put(new_parameters);
		Ok(())
	}

	/// The smallest number of parties that can generate a signature.
	fn current_consensus_success_threshold() -> AuthorityCount {
		cf_utilities::success_threshold_from_share_count(Self::current_authority_count())
	}

	/// Sets the `active` flag associated with the account to true, signalling that the account
	/// wishes to participate in auctions, to become a network authority.
	///
	/// Returns an error if the account is already bidding.
	fn activate_bidding(account_id: &T::AccountId) -> Result<(), Error<T>> {
		ActiveBidder::<T>::try_mutate(|active_bidders| {
			active_bidders
				.insert(account_id.clone())
				.then_some(())
				.ok_or(Error::AlreadyBidding)
		})
	}

	/// The validator's own bid for the next auction: its balance, capped by its max bid if set.
	pub fn validator_bid(account_id: &T::AccountId) -> T::Amount {
		let balance = T::FundingInfo::balance(account_id);
		ValidatorMaxBid::<T>::get(account_id)
			.map_or(balance, |max_bid| core::cmp::min(max_bid, balance))
	}

	pub fn get_active_bids() -> Vec<Bid<ValidatorIdOf<T>, T::Amount>> {
		ActiveBidder::<T>::get()
			.into_iter()
			.map(|bidder_id| Bid {
				bidder_id: ValidatorIdOf::<T>::from_ref(&bidder_id).clone(),
				amount: Self::validator_bid(&bidder_id),
			})
			.collect()
	}

	pub fn get_qualified_bidders<Q: QualifyNode<ValidatorIdOf<T>>>(
	) -> Vec<Bid<ValidatorIdOf<T>, T::Amount>> {
		Q::filter_qualified_by_key(Self::get_active_bids(), |Bid { ref bidder_id, .. }| bidder_id)
	}

	pub fn is_bidding(account_id: &T::AccountId) -> bool {
		ActiveBidder::<T>::get().contains(account_id)
	}

	pub fn is_auction_phase() -> bool {
		if CurrentRotationPhase::<T>::get() != RotationPhase::Idle {
			return true
		}

		// current_block > start + ((epoch * epoch%_can_redeem))
		CurrentEpochStartedAt::<T>::get()
			.saturating_add(RedemptionPeriodAsPercentage::<T>::get() * EpochDuration::<T>::get()) <=
			frame_system::Pallet::<T>::current_block_number()
	}

	pub fn get_all_associations_by_operator<R>(
		operator: &T::AccountId,
		association: AssociationToOperator,
		f: impl Fn(&T::AccountId, Option<T::Amount>) -> R,
	) -> BTreeMap<T::AccountId, R> {
		let apply_f = |acct: T::AccountId| {
			let r = f(&acct, None);
			(acct, r)
		};
		match association {
			AssociationToOperator::Validator =>
				ManagedValidators::<T>::get(operator).into_iter().map(apply_f).collect(),
			AssociationToOperator::Delegator =>
				DelegatorsByOperator::<T>::iter_key_prefix(operator)
					.filter_map(|account_id| {
						let Some((_, max_bid)) = DelegationChoice::<T>::get(&account_id) else {
							cf_runtime_utilities::log_or_panic!(
								"DelegatorsByOperator entry without DelegationChoice: operator={:?}, delegator={:?}",
								operator,
								account_id
							);
							return None;
						};
						let r = f(&account_id, Some(max_bid));
						Some((account_id, r))
					})
					.collect(),
		}
	}

	pub(crate) fn set_delegation_choice(
		delegator: &T::AccountId,
		operator: T::AccountId,
		max_bid: T::Amount,
	) {
		match DelegationChoice::<T>::get(delegator) {
			// Only the max bid is changing, so the index entry is already correct.
			Some((previous_operator, _)) if previous_operator == operator => {},
			Some((previous_operator, _)) => {
				DelegatorsByOperator::<T>::remove(&previous_operator, delegator);
				DelegatorsByOperator::<T>::insert(&operator, delegator, ());
			},
			None => {
				DelegatorsByOperator::<T>::insert(&operator, delegator, ());
			},
		}
		DelegationChoice::<T>::insert(delegator, (operator, max_bid));
	}

	pub(crate) fn take_delegation_choice(
		delegator: &T::AccountId,
	) -> Option<(T::AccountId, T::Amount)> {
		let choice = DelegationChoice::<T>::take(delegator);
		if let Some((operator, _)) = &choice {
			DelegatorsByOperator::<T>::remove(operator, delegator);
		}
		choice
	}

	pub(crate) fn is_delegation_eligible(account_id: &T::AccountId) -> bool {
		if T::LpRoleRequiredForDelegation::is_required() {
			T::AccountRoleRegistry::has_account_role(account_id, AccountRole::LiquidityProvider)
		} else {
			!T::AccountRoleRegistry::has_account_role(account_id, AccountRole::Validator) &&
				!T::AccountRoleRegistry::has_account_role(account_id, AccountRole::Operator) &&
				!T::AccountRoleRegistry::has_account_role(account_id, AccountRole::Broker)
		}
	}

	/// Gives the Liquidity Provider role to every Unregistered delegator, so that existing
	/// delegations stay eligible once the role is required. Delegators with any other role are
	/// left as they are and become ineligible.
	pub fn assign_lp_role_to_delegators() {
		for delegator in DelegationChoice::<T>::iter_keys() {
			match T::AccountRoleRegistry::account_role(&delegator) {
				AccountRole::Unregistered =>
					if T::AccountRoleRegistry::register_as_liquidity_provider(&delegator).is_err() {
						cf_runtime_utilities::log_or_panic!(
							"Failed to register delegator {:?} as a Liquidity Provider",
							delegator
						);
					},
				AccountRole::LiquidityProvider => {},
				other => log::warn!(
					"Delegator {:?} has role {:?} and will no longer be eligible to delegate",
					delegator,
					other
				),
			}
		}
	}

	/// Builds the delegation snapshots for the next epoch.
	///
	/// Return a tuple of the delegation snapshots and the independent bidders (standalone
	/// validators).
	///
	/// Bidders in `excluded` are handled as follows:
	/// - managed validators become delegators
	/// - independent validators are dropped entirely.
	#[expect(clippy::type_complexity)]
	pub fn build_delegation_snapshots<Q: QualifyNode<ValidatorIdOf<T>>>(
		excluded: &BTreeSet<ValidatorIdOf<T>>,
	) -> (
		BTreeMap<T::AccountId, DelegationSnapshot<T::AccountId, T::Amount>>,
		BTreeMap<T::AccountId, T::Amount>,
	) {
		let mut independent_bidders = BTreeMap::new();
		let mut snapshots = BTreeMap::new();

		for Bid { bidder_id, amount } in Self::get_qualified_bidders::<Q>() {
			let is_excluded = excluded.contains(&bidder_id);
			// `into_ref` is used to cast between AccountId and ValidatorId.
			let bidder_id = bidder_id.into_ref();
			if let Some(operator) = OperatorChoice::<T>::get(bidder_id) {
				let snapshot = snapshots.entry(operator.clone()).or_insert_with(|| {
					DelegationSnapshot::init(
						&operator,
						OperatorSettingsLookup::<T>::get(&operator)
							.map(|settings| settings.fee_bps)
							.unwrap_or(MinimumOperatorFee::<T>::get()),
					)
				});
				if is_excluded {
					// Excluded managed validator: still appears as a delegator so their
					// stake contributes to the operator, but they cannot be selected.
					snapshot.delegators.insert(bidder_id.clone(), amount);
				} else {
					snapshot.validators.insert(bidder_id.clone(), amount);
				}
			} else if !is_excluded {
				// Independent validator (excluded independents are dropped entirely).
				let _ = independent_bidders.insert(bidder_id.clone(), amount);
			}
		}

		for (delegator, (operator, max_bid)) in DelegationChoice::<T>::iter() {
			if !Self::is_delegation_eligible(&delegator) {
				log::info!(
					target: "cf-validator",
					"ignoring ineligible DelegationChoice entry while building delegation snapshots: delegator={:?}, operator={:?}",
					delegator,
					operator,
				);
				continue;
			}
			if let Some(snapshot) = snapshots.get_mut(&operator) {
				let bid = core::cmp::min(max_bid, T::FundingInfo::balance(&delegator));
				if bid > Zero::zero() {
					snapshot.delegators.insert(delegator.clone(), bid);
				}
			}
		}

		(snapshots, independent_bidders)
	}
}

pub struct EpochHistory<T>(PhantomData<T>);

impl<T: Config> HistoricalEpoch for EpochHistory<T> {
	type ValidatorId = ValidatorIdOf<T>;
	type EpochIndex = EpochIndex;
	type Amount = T::Amount;

	fn epoch_authorities(epoch: Self::EpochIndex) -> Vec<Self::ValidatorId> {
		HistoricalAuthorities::<T>::get(epoch)
	}

	fn epoch_bond(epoch: Self::EpochIndex) -> Self::Amount {
		HistoricalBonds::<T>::get(epoch)
	}

	fn active_epochs_for_authority(
		authority: &Self::ValidatorId,
	) -> Vec<(Self::EpochIndex, Self::Amount)> {
		HistoricalActiveEpochs::<T>::get(authority)
	}

	fn number_of_active_epochs_for_authority(authority: &Self::ValidatorId) -> u32 {
		HistoricalActiveEpochs::<T>::decode_len(authority).unwrap_or_default() as u32
	}

	fn deactivate_epoch(authority: &Self::ValidatorId, epoch: EpochIndex) {
		let is_empty = HistoricalActiveEpochs::<T>::mutate(authority, |active_epochs| {
			active_epochs.retain(|(x, _)| *x != epoch);
			active_epochs.is_empty()
		});
		T::Bonder::update_bond(authority, EpochHistory::<T>::active_bond(authority));
		if is_empty {
			HistoricalActiveEpochs::<T>::remove(authority);
		}
	}

	fn activate_epoch(authority: &Self::ValidatorId, epoch: EpochIndex, bond: Self::Amount) {
		HistoricalActiveEpochs::<T>::append(authority, (epoch, bond));
		T::Bonder::update_bond(authority, EpochHistory::<T>::active_bond(authority));
	}

	fn active_bond(authority: &Self::ValidatorId) -> Self::Amount {
		Self::active_epochs_for_authority(authority)
			.iter()
			.map(|(_, bond)| bond)
			.max()
			.copied()
			.unwrap_or_else(|| Self::Amount::from(0_u32))
	}
}

/// Provides the new set of validators to the session module when session is being rotated.
impl<T: Config> pallet_session::SessionManager<ValidatorIdOf<T>> for Pallet<T> {
	/// If we have a set of confirmed validators we roll them in over two blocks. See the comment
	/// on `ShouldEndSession` for further context.
	///
	/// The first rotation queues the new validators, the next rotation queues `None`, and
	/// activates the queued validators.
	fn new_session(_new_index: SessionIndex) -> Option<Vec<ValidatorIdOf<T>>> {
		match CurrentRotationPhase::<T>::get() {
			RotationPhase::NewKeysActivated(rotation_state) => {
				let mut next_authorities: Vec<ValidatorIdOf<T>> =
					rotation_state.authority_candidates().into_iter().collect();

				let hash = frame_system::Pallet::<T>::parent_hash();
				let mut buf: [u8; 8] = [0; 8];
				buf.copy_from_slice(&hash.as_ref()[..8]);
				let seed_from_hash: u64 = u64::from_be_bytes(buf);
				WyRand::new_seed(seed_from_hash).shuffle(&mut next_authorities);

				Self::set_rotation_phase(RotationPhase::SessionRotating(
					next_authorities.clone(),
					rotation_state.bond,
				));

				Some(next_authorities)
			},
			RotationPhase::SessionRotating(..) => {
				Self::set_rotation_phase(RotationPhase::Idle);
				None
			},
			_ => None,
		}
	}

	/// These Validators' keys must be registered as part of the session pallet genesis.
	fn new_session_genesis(_new_index: SessionIndex) -> Option<Vec<ValidatorIdOf<T>>> {
		let genesis_authorities = Self::current_authorities();
		if !genesis_authorities.is_empty() {
			frame_support::print(
				"No genesis authorities found! Make sure the Validator pallet is initialised before the Session pallet.",
			);
		};
		Some(genesis_authorities.into_iter().collect())
	}

	/// The current session is ending
	fn end_session(_end_index: SessionIndex) {}

	/// The session is starting
	fn start_session(_start_index: SessionIndex) {
		if let RotationPhase::SessionRotating(authorities, bond) = CurrentRotationPhase::<T>::get()
		{
			Pallet::<T>::transition_to_next_epoch(authorities, bond)
		}
	}
}

impl<T: Config> EstimateNextSessionRotation<BlockNumberFor<T>> for Pallet<T> {
	fn average_session_length() -> BlockNumberFor<T> {
		Self::epoch_duration()
	}

	fn estimate_current_session_progress(now: BlockNumberFor<T>) -> (Option<Permill>, Weight) {
		(
			Some(Permill::from_rational(
				now.saturating_sub(CurrentEpochStartedAt::<T>::get()),
				EpochDuration::<T>::get(),
			)),
			T::DbWeight::get().reads(2),
		)
	}

	fn estimate_next_session_rotation(
		_now: BlockNumberFor<T>,
	) -> (Option<BlockNumberFor<T>>, Weight) {
		(
			Some(CurrentEpochStartedAt::<T>::get() + EpochDuration::<T>::get()),
			T::DbWeight::get().reads(2),
		)
	}
}

pub struct PeerMapping<T>(PhantomData<T>);

impl<T: Config> QualifyNode<<T as Chainflip>::ValidatorId> for PeerMapping<T> {
	fn is_qualified(validator_id: &<T as Chainflip>::ValidatorId) -> bool {
		AccountPeerMapping::<T>::contains_key(validator_id.into_ref())
	}
}

pub struct NotDuringRotation<T: Config>(PhantomData<T>);

impl<T: Config> ExecutionCondition for NotDuringRotation<T> {
	fn is_satisfied() -> bool {
		CurrentRotationPhase::<T>::get() == RotationPhase::Idle
	}
}

impl<T: Config> AuthoritiesCfeVersions for Pallet<T> {
	/// Returns the percentage of current authorities that are compatible with the provided version.
	fn percent_authorities_compatible_with_version(version: SemVer) -> Percent {
		let current_authorities = CurrentAuthorities::<T>::get();
		let authorities_count = current_authorities.len() as u32;

		Percent::from_rational(
			current_authorities
				.into_iter()
				.filter(|validator_id| {
					NodeCFEVersion::<T>::get(validator_id).compatibility_with_runtime(version) ==
						CfeCompatibility::Compatible
				})
				.count() as u32,
			authorities_count,
		)
	}
}

pub struct QualifyByCfeVersion<T>(PhantomData<T>);

impl<T: Config> QualifyNode<<T as Chainflip>::ValidatorId> for QualifyByCfeVersion<T> {
	fn is_qualified(validator_id: &<T as Chainflip>::ValidatorId) -> bool {
		NodeCFEVersion::<T>::get(validator_id) >= MinimumReportedCfeVersion::<T>::get()
	}

	fn filter_qualified(
		validators: BTreeSet<<T as Chainflip>::ValidatorId>,
	) -> BTreeSet<<T as Chainflip>::ValidatorId> {
		let min_version = MinimumReportedCfeVersion::<T>::get();
		validators
			.into_iter()
			.filter(|id| NodeCFEVersion::<T>::get(id) >= min_version)
			.collect()
	}
}

/// Qualifies validators on their auction bid (balance capped by max bid, if set), so that a
/// stale max bid below the current minimum stake disqualifies rather than entering the auction
/// with an under-minimum bid (which would drag the whole set's bond below the minimum).
pub struct QualifyByMinimumStake<T>(PhantomData<T>);

impl<T: Config> QualifyNode<<T as Chainflip>::ValidatorId> for QualifyByMinimumStake<T> {
	fn is_qualified(validator_id: &<T as Chainflip>::ValidatorId) -> bool {
		Pallet::<T>::validator_bid(validator_id.into_ref()) >= MinimumValidatorStake::<T>::get()
	}

	fn filter_qualified(
		validators: BTreeSet<<T as Chainflip>::ValidatorId>,
	) -> BTreeSet<<T as Chainflip>::ValidatorId> {
		let min_bid = MinimumValidatorStake::<T>::get();
		validators
			.into_iter()
			.filter(|id| Pallet::<T>::validator_bid(id.into_ref()) >= min_bid)
			.collect()
	}
}

impl<T: Config> Pallet<T> {
	fn ensure_not_active_bidder_during_auction(validator_id: &ValidatorIdOf<T>) -> DispatchResult {
		if Self::is_auction_phase() {
			ensure!(
				!ActiveBidder::<T>::get().contains(validator_id.into_ref()),
				Error::<T>::StillBidding
			);
		}
		Ok(())
	}
}

impl<T: Config> RedemptionCheck for Pallet<T> {
	type ValidatorId = ValidatorIdOf<T>;
	type Amount = T::Amount;

	fn ensure_can_redeem_amount(
		validator_id: &Self::ValidatorId,
		amount: Self::Amount,
	) -> DispatchResult {
		Self::ensure_not_active_bidder_during_auction(validator_id)?;
		// A delegator may redeem from the portion of their balance that is not
		// reserved by their stored max_bid — the amount visible to the auction
		// (capped at max_bid) cannot drop, but funds the user never pledged
		// remain freely redeemable.
		if let Some((_, max_bid)) = DelegationChoice::<T>::get(validator_id.into_ref()) {
			let balance = T::FundingInfo::balance(validator_id.into_ref());
			ensure!(balance.saturating_sub(amount) >= max_bid, Error::<T>::StillBidding);
		}
		Ok(())
	}

	fn ensure_can_transfer(source: &Self::ValidatorId, dest: &Self::ValidatorId) -> DispatchResult {
		// If the source can move funds out freely, the transfer is fine.
		// Otherwise the destination account must also be restricted according to this trait's
		// definition of "restricted". Additional checks (like balance checks) are
		// outside the scope of this implementation.
		ensure!(
			!DelegationChoice::<T>::contains_key(source.into_ref()),
			Error::<T>::DelegatorTransferRestricted
		);

		// Once the auction is resolved, bidders' funds must stay put until the new epoch bonds
		// them. This applies to all bidders since the auction may be re-resolved mid-rotation.
		ensure!(
			CurrentRotationPhase::<T>::get() == RotationPhase::Idle ||
				!Self::is_bidding(source.into_ref()),
			Error::<T>::StillBidding
		);

		if Self::ensure_not_active_bidder_during_auction(source).is_ok() ||
			Self::ensure_not_active_bidder_during_auction(dest).is_err()
		{
			Ok(())
		} else {
			Err(Error::<T>::StillBidding.into())
		}
	}

	fn required_stake(validator_id: &Self::ValidatorId) -> Self::Amount {
		if T::AccountRoleRegistry::has_account_role(validator_id.into_ref(), AccountRole::Validator)
		{
			MinimumValidatorStake::<T>::get()
		} else {
			Zero::zero()
		}
	}
}

/// This pallet's deregistration hooks, in run order.
pub type PalletDeregistrationHooks<T> =
	(ValidatorDeregistrationHooks<T>, DelegatorDeregistrationHooks<T>);

/// Deregistration checks and cleanup for the Validator and Operator roles, so that these roles can
/// be deregistered through [AccountRoleRegistry] without going through this pallet's extrinsics.
pub struct ValidatorDeregistrationHooks<T>(PhantomData<T>);

impl<T: Config> DeregistrationHooks for ValidatorDeregistrationHooks<T> {
	type AccountId = T::AccountId;
	type Error = Error<T>;

	fn check(account_id: &Self::AccountId) -> Result<(), Self::Error> {
		if T::AccountRoleRegistry::has_account_role(account_id, AccountRole::Validator) {
			ensure!(!Pallet::<T>::is_bidding(account_id), Error::<T>::StillBidding);

			let validator_id = ValidatorIdOf::<T>::from_ref(account_id);

			ensure!(!EpochHistory::<T>::is_keyholder(validator_id), Error::<T>::StillKeyHolder);
		} else if T::AccountRoleRegistry::has_account_role(account_id, AccountRole::Operator) {
			// Delegations can't be removed mid-rotation.
			ensure!(
				CurrentRotationPhase::<T>::get() == RotationPhase::Idle,
				Error::<T>::RotationInProgress
			);
			ensure!(!Pallet::<T>::is_active_operator(account_id), Error::<T>::OperatorStillActive);
		}

		Ok(())
	}

	fn on_deregistered(account_id: &Self::AccountId, account_role: AccountRole) {
		match account_role {
			AccountRole::Validator => Self::on_validator_deregistered(account_id),
			AccountRole::Operator => Self::on_operator_deregistered(account_id),
			_ => {},
		}
	}
}

impl<T: Config> DelegationInfo for Pallet<T> {
	type AccountId = T::AccountId;

	fn is_delegating(account_id: &Self::AccountId) -> bool {
		DelegationChoice::<T>::contains_key(account_id)
	}
}

impl<T: Config> ValidatorDeregistrationHooks<T> {
	fn on_validator_deregistered(account_id: &T::AccountId) {
		let validator_id = ValidatorIdOf::<T>::from_ref(account_id);

		// Revoke any active GRANDPA delegation before purging keys.
		if let Some(grandpa_key) = Pallet::<T>::grandpa_key_for(validator_id) {
			let _ = T::GrandpaDelegation::remove_vote_delegation(grandpa_key);
		}

		// This can only error if the validator didn't register any keys, in which case we want
		// to continue with the deregistration anyway.
		let _ = pallet_session::Pallet::<T>::purge_keys(
			frame_system::RawOrigin::Signed(account_id.clone()).into(),
		);

		Pallet::<T>::revoke_peer_mapping(account_id);
		Pallet::<T>::do_remove_from_operator(account_id.clone());

		ClaimedValidators::<T>::remove(account_id);
		ValidatorMaxBid::<T>::remove(account_id);
	}

	fn on_operator_deregistered(operator: &T::AccountId) {
		for (validator, ()) in Pallet::<T>::get_all_associations_by_operator(
			operator,
			AssociationToOperator::Validator,
			|_, _| (),
		) {
			OperatorChoice::<T>::remove(&validator);
			Pallet::<T>::deposit_event(Event::ValidatorRemovedFromOperator {
				validator,
				operator: operator.clone(),
			});
		}

		for (delegator, ()) in Pallet::<T>::get_all_associations_by_operator(
			operator,
			AssociationToOperator::Delegator,
			|_, _| (),
		) {
			if let Some((_, max_bid)) = Pallet::<T>::take_delegation_choice(&delegator) {
				Pallet::<T>::deposit_event(Event::Undelegated {
					delegator,
					operator: operator.clone(),
					max_bid,
				});
			}
		}

		// Defensive: the loop above should already have emptied this prefix.
		let _ = DelegatorsByOperator::<T>::clear_prefix(operator, u32::MAX, None);
		ManagedValidators::<T>::remove(operator);
		Exceptions::<T>::remove(operator);
		OperatorSettingsLookup::<T>::remove(operator);
	}
}

pub struct DelegatorDeregistrationHooks<T>(PhantomData<T>);

impl<T: Config> DeregistrationHooks for DelegatorDeregistrationHooks<T> {
	type AccountId = T::AccountId;
	type Error = Error<T>;

	fn check(account_id: &Self::AccountId) -> Result<(), Self::Error> {
		ensure!(!DelegationChoice::<T>::contains_key(account_id), Error::<T>::StillDelegating);

		Ok(())
	}
}

pub struct DelegatedAccountCleanup<T>(PhantomData<T>);

impl<T: Config> OnKilledAccount<T::AccountId> for DelegatedAccountCleanup<T> {
	fn on_killed_account(account_id: &T::AccountId) {
		// Unregistered accounts can be claimed, so the claim may outlive the account.
		ClaimedValidators::<T>::remove(account_id);
		if let Some((operator, max_bid)) = Pallet::<T>::take_delegation_choice(account_id) {
			Pallet::<T>::deposit_event(Event::Undelegated {
				delegator: account_id.clone(),
				operator,
				max_bid,
			});
		}
	}
}
