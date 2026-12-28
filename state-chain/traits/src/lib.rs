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

#![allow(incomplete_features)]
#![feature(unsized_const_params)]
#![feature(generic_const_items)]
#![feature(adt_const_params)]
#![cfg_attr(not(feature = "std"), no_std)]

mod async_result;
mod liquidity;
use cf_amm::math::Price;
use cfe_events::{KeyHandoverRequest, KeygenRequest, TxBroadcastRequest};
pub use liquidity::*;
pub mod safe_mode;
pub use safe_mode::*;
mod hook;
pub mod lending;
mod swapping;
pub use hook::*;
mod validate;
pub use validate::*;

pub use swapping::{
	ExpiryBehaviour, LendingSwapType, NetworkFeeApi, PriceLimitsAndExpiry, SwapExecutionProgress,
	SwapOutputAction, SwapOutputActionEncoded, SwapRequestHandler, SwapRequestType,
	SwapRequestTypeEncoded, SwapType,
};

pub mod elections;
pub mod mocks;
pub mod offence_reporting;

pub use async_result::AsyncResult;
use core::fmt::Debug;

use cf_chains::{
	address::ForeignChainAddress,
	assets::any::AssetMap,
	ccm_checker::DecodedCcmAdditionalData,
	sol::{SolAddress, SolHash},
	ApiCall, CcmChannelMetadataChecked, CcmDepositMetadataChecked, Chain, ChainCrypto,
	ChannelRefundParametersForChain, Ethereum, SetGovKeyWithAggKeyError,
};
use cf_primitives::{
	AccountRole, AffiliateShortId, Asset, AssetAmount, AuthorityCount, BasisPoints, Beneficiaries,
	BlockNumber, BroadcastId, ChainflipNetwork, ChannelId, DcaParameters, Ed25519PublicKey,
	EgressCounter, EgressId, EpochIndex, ForeignChain, IngressOrEgress, Ipv6Addr,
	NetworkEnvironment, SemVer, SwapRequestId, ThresholdSignatureRequestId, FLIPPERINOS_PER_FLIP,
};
use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use frame_support::{
	pallet_prelude::{DispatchResultWithPostInfo, Member},
	sp_runtime::{
		traits::{AtLeast32BitUnsigned, BadOrigin, Bounded, MaybeSerializeDeserialize},
		BoundedVec, DispatchError, DispatchResult, FixedPointNumber, FixedPointOperand, FixedU128,
		Percent,
	},
	traits::{ConstU32, EnsureOrigin, Get, IsType, UnfilteredDispatchable},
	CloneNoBound, EqNoBound, Hashable, Parameter, PartialEqNoBound,
};
use scale_info::TypeInfo;
use sp_std::{
	collections::{btree_map::BTreeMap, btree_set::BTreeSet},
	iter::Sum,
	marker::PhantomData,
	prelude::*,
};

/// Common base config for Chainflip pallets.
pub trait Chainflip: frame_system::Config {
	/// The type used for Flip balances and auction bids.
	type Amount: Member
		+ Parameter
		+ MaxEncodedLen
		+ Default
		+ Eq
		+ Ord
		+ Copy
		+ AtLeast32BitUnsigned
		+ FixedPointOperand
		+ MaybeSerializeDeserialize
		+ Bounded
		+ From<u128>
		+ Into<u128>
		+ From<u64>
		+ Sum<Self::Amount>;

	/// An identity for a node
	type ValidatorId: Member
		+ Parameter
		+ MaxEncodedLen
		+ Ord
		+ core::fmt::Debug
		+ IsType<<Self as frame_system::Config>::AccountId>
		+ MaybeSerializeDeserialize;

	/// The overarching call type, with some added constraints.
	type RuntimeCall: Member
		+ Parameter
		+ UnfilteredDispatchable<RuntimeOrigin = Self::RuntimeOrigin>
		+ IsType<<Self as frame_system::Config>::RuntimeCall>;

	/// A type that allows us to check if a call was a result of witness consensus.
	type EnsurePrewitnessed: EnsureOrigin<Self::RuntimeOrigin>;
	/// A type that allows us to check if a call was a result of witness consensus.
	type EnsureWitnessed: EnsureOrigin<Self::RuntimeOrigin>;
	/// A type that allows us to check if a call was a result of witness consensus by the current
	/// epoch.
	type EnsureWitnessedAtCurrentEpoch: EnsureOrigin<Self::RuntimeOrigin>;
	/// Allows us to check for the governance origin.
	type EnsureGovernance: EnsureOrigin<Self::RuntimeOrigin>;
	/// Information about the current Epoch.
	type EpochInfo: EpochInfo<ValidatorId = Self::ValidatorId, Amount = Self::Amount>;
	/// For registering and checking account roles.
	type AccountRoleRegistry: AccountRoleRegistry<Self>;
	/// For checking nodes' current balances.
	type FundingInfo: FundingInfo<AccountId = Self::AccountId, Balance = Self::Amount>
		+ AccountInfo<AccountId = Self::AccountId, Amount = Self::Amount>;
}

pub trait ChainflipWithTargetChain<I: 'static>: Chainflip {
	type TargetChain: Chain + Get<ForeignChain>;
}
pub type TargetChainOf<T, I> = <T as ChainflipWithTargetChain<I>>::TargetChain;

pub trait EpochInfo {
	/// The id type used for the validators.
	type ValidatorId;
	/// An amount
	type Amount;

	/// The last expired epoch
	fn last_expired_epoch() -> EpochIndex;

	/// The current authority set's validator ids
	fn current_authorities() -> Vec<Self::ValidatorId>;

	/// The authority set for a given epoch
	fn authorities_at_epoch(epoch: EpochIndex) -> Vec<Self::ValidatorId>;

	/// Get the current number of authorities
	fn current_authority_count() -> AuthorityCount;

	/// Gets authority index of a particular authority for a given epoch
	fn authority_index(
		epoch_index: EpochIndex,
		account: &Self::ValidatorId,
	) -> Option<AuthorityCount>;

	/// Authority count at a particular epoch.
	fn authority_count_at_epoch(epoch: EpochIndex) -> Option<AuthorityCount>;

	/// The bond amount for this epoch. Authorities can only redeem funds above this minimum
	/// balance.
	fn bond() -> Self::Amount;

	/// The current epoch we are in
	fn epoch_index() -> EpochIndex;

	#[cfg(feature = "runtime-benchmarks")]
	fn add_authority_info_for_epoch(
		epoch_index: EpochIndex,
		bond: Self::Amount,
		new_authorities: Vec<Self::ValidatorId>,
	);

	#[cfg(feature = "runtime-benchmarks")]
	fn set_authorities(authorities: Vec<Self::ValidatorId>);
}

pub struct CurrentEpochIndex<T>(PhantomData<T>);

impl<T: Chainflip> Get<EpochIndex> for CurrentEpochIndex<T> {
	fn get() -> u32 {
		T::EpochInfo::epoch_index()
	}
}

#[derive(
	PartialEq, Eq, Clone, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen, Debug,
)]
pub struct Bid<Id, Amount> {
	pub bidder_id: Id,
	pub amount: Amount,
}

impl<Id, Amount> From<(Id, Amount)> for Bid<Id, Amount> {
	fn from(bid: (Id, Amount)) -> Self {
		Self { bidder_id: bid.0, amount: bid.1 }
	}
}

#[derive(PartialEq, Eq, Clone, Debug, Decode, Encode)]
pub enum KeyRotationStatusOuter<ValidatorId> {
	KeygenComplete,
	KeyHandoverComplete,
	RotationComplete,
	Failed(BTreeSet<ValidatorId>),
}

pub trait KeyRotator {
	type ValidatorId: Ord + Clone;

	/// Start the rotation by kicking off keygen with provided candidates.
	fn keygen(candidates: BTreeSet<Self::ValidatorId>, new_epoch_index: EpochIndex);

	/// Start the key handover with the participating candidates.
	fn key_handover(
		// Authorities of the last epoch selected to share their key in the key handover
		sharing_participants: BTreeSet<Self::ValidatorId>,
		// These are any authorities for the new epoch who are not sharing participants
		receiving_participants: BTreeSet<Self::ValidatorId>,
		epoch_index: EpochIndex,
	);

	/// Get the current rotation status.
	fn status() -> AsyncResult<KeyRotationStatusOuter<Self::ValidatorId>>;

	/// Activate key on for vaults on all chains that use this Key.
	fn activate_keys();

	/// Reset the state associated with the current key rotation
	/// in preparation for a new one.
	fn reset_key_rotation();

	#[cfg(feature = "runtime-benchmarks")]
	fn set_status(_outcome: AsyncResult<KeyRotationStatusOuter<Self::ValidatorId>>);
}

pub trait VaultActivator<C: ChainCrypto> {
	type ValidatorId: Ord + Clone;

	/// Get the current rotation status.
	fn status() -> AsyncResult<()>;

	/// Activate key/s on particular chain/s. For example, setting the new key
	/// on the contract for a smart contract chain.
	/// Can also complete the activation if we don't require a signing ceremony
	fn start_key_activation(
		new_key: C::AggKey,
		maybe_old_key: Option<C::AggKey>,
	) -> Vec<StartKeyActivationResult>;

	/// Final step of key activation which result in the vault activation (in case we need to wait
	/// for the signing ceremony to complete)
	fn activate_key();

	#[cfg(feature = "runtime-benchmarks")]
	fn set_status(_outcome: AsyncResult<()>);
}

#[derive(Clone, Eq, PartialEq)]
pub enum StartKeyActivationResult {
	FirstVault,
	Normal(ThresholdSignatureRequestId),
	ActivationTxNotRequired,
	ActivationTxFailed,
	ChainNotInitialized,
}

/// Handler for Epoch life cycle events.
pub trait EpochTransitionHandler {
	/// When an epoch has been expired.
	fn on_expired_epoch(_expired: EpochIndex) {}
	/// When an epoch is ending. Called in the same block as [Self::on_new_epoch], but *before*
	/// the epoch index is incremented, so `EpochInfo::epoch_index()` still returns the ending
	/// epoch.
	fn on_epoch_ending(_ending: EpochIndex) {}
	/// When a new epoch has started.
	fn on_new_epoch(_new: EpochIndex) {}
}

pub trait ReputationResetter {
	type ValidatorId;

	/// Reset the reputation of a validator
	fn reset_reputation(validator: &Self::ValidatorId);
}

pub trait RedemptionCheck {
	type ValidatorId;
	type Amount;

	/// Amount-aware redemption gate, used by `redeem`. Enforces auction-phase /
	/// active-bidder restrictions, and (for delegators) ensures the requested
	/// amount does not eat into the balance reserved by their stored max_bid.
	fn ensure_can_redeem_amount(
		validator_id: &Self::ValidatorId,
		amount: Self::Amount,
	) -> DispatchResult;

	/// Transfer gate, used by `rebalance` and sub-account spawning. Allows the
	/// transfer if the source has no redemption restrictions, or if the
	/// recipient is subject to the same restrictions (so funds cannot escape a
	/// lock by hopping to an unrestricted account).
	fn ensure_can_transfer(source: &Self::ValidatorId, dest: &Self::ValidatorId) -> DispatchResult;

	fn can_transfer(source: &Self::ValidatorId, dest: &Self::ValidatorId) -> bool {
		Self::ensure_can_transfer(source, dest).is_ok()
	}

	/// The stake an account must keep while its current role requires one (e.g. the minimum
	/// stake of a registered validator). Withdrawals and transfers may not take the account below
	/// it; deregistering is the way out.
	fn required_stake(validator_id: &Self::ValidatorId) -> Self::Amount;
}

pub trait Funding {
	type AccountId;
	type Balance;

	/// Credit an account with funds from off-chain. Returns the total balance in the account after
	/// the funds are credited.
	fn credit_funds(account_id: &Self::AccountId, amount: Self::Balance) -> Self::Balance;

	/// Reserves funds for a redemption, if enough redeemable funds are available.
	///
	/// Note this function makes no assumptions about how many redemptions may be pending
	/// simultaneously: if enough funds are available, it succeeds. Otherwise, it fails.
	fn try_initiate_redemption(
		account_id: &Self::AccountId,
		amount: Self::Balance,
	) -> Result<(), DispatchError>;

	/// Performs necessary settlement once a redemption has been confirmed off-chain.
	fn finalize_redemption(account_id: &Self::AccountId) -> Result<(), DispatchError>;

	/// Reverts a pending redemption in the case of an expiry or cancellation.
	fn revert_redemption(account_id: &Self::AccountId) -> Result<(), DispatchError>;

	/// Directly transfers funds from an account A to an account B.
	fn try_transfer(
		amount: Self::Balance,
		from: &Self::AccountId,
		to: &Self::AccountId,
	) -> Result<(), DispatchError>;
}

pub trait AccountInfo {
	type AccountId;
	type Amount;
	/// Returns the account's total Flip balance.
	fn balance(account_id: &Self::AccountId) -> Self::Amount;

	/// Returns the bond on the account.
	fn bond(account_id: &Self::AccountId) -> Self::Amount;

	/// Returns the account's liquid funds, net of the bond.
	fn liquid_funds(account_id: &Self::AccountId) -> Self::Amount;
}

/// Trait for managing token issuance.
pub trait Issuance {
	type AccountId;
	type Balance;

	/// Mint new funds.
	fn mint(beneficiary: &Self::AccountId, amount: Self::Balance);

	/// Returns the total issuance.
	fn total_issuance() -> Self::Balance;

	/// Burn some funds that are off-chain (eg. in the StateChainGateway contract).
	///
	/// Use with care.
	fn burn_offchain(amount: Self::Balance);

	/// Whether FLIP 2.1 is active: fee rewards are accumulated for distribution to authorities
	/// rather than burned.
	fn is_flip_2_1_activated() -> bool;
}

/// Distribute rewards somehow.
pub trait RewardsDistribution {
	type Balance;
	type AccountId;

	/// Distribute some rewards accrued during `epoch_index`.
	fn distribute(
		epoch_index: EpochIndex,
		amount: Self::Balance,
		beneficiary: &Self::AccountId,
		settle: impl FnMut(&Self::AccountId, Self::Balance),
	);

	/// Splits `total_amount` evenly across `epoch_index`'s complete set of reward recipients
	/// (e.g. that epoch's full authority set), as determined by the implementation.
	/// To settle a partial
	/// set, call [Self::distribute] per beneficiary instead.
	fn distribute_all(
		epoch_index: EpochIndex,
		total_amount: Self::Balance,
		settle: impl FnMut(&Self::AccountId, Self::Balance),
	);
}

/// A representation of the current network state for this heartbeat interval.
///
/// A node is regarded online if we have received a heartbeat during the last heartbeat interval
/// otherwise they are considered offline.
#[derive(Encode, Decode, DecodeWithMemTracking, TypeInfo, Clone, Debug, PartialEq, Eq, Default)]
pub struct NetworkState<ValidatorId> {
	/// Those nodes that are considered offline
	pub offline: Vec<ValidatorId>,
	/// Online nodes
	pub online: Vec<ValidatorId>,
}

impl<ValidatorId> NetworkState<ValidatorId> {
	/// Returns the total number of nodes in the network.
	pub fn number_of_nodes(&self) -> u32 {
		(self.online.len() + self.offline.len()) as u32
	}

	/// Return the percentage of nodes online rounded down
	pub fn percentage_online(&self) -> u32 {
		let number_online = self.online.len() as u32;

		number_online
			.saturating_mul(100)
			.checked_div(self.number_of_nodes())
			.unwrap_or(0)
	}
}

pub trait Slashing {
	type AccountId;
	type BlockNumber;
	type Balance;

	/// Slashes a validator for the equivalent of some number of blocks offline.
	fn slash(account_id: &Self::AccountId, blocks_offline: Self::BlockNumber) {
		Self::slash_balance(account_id, Self::calculate_slash_amount(account_id, blocks_offline));
	}

	/// Slashes a validator by some fixed amount.
	fn slash_balance(account_id: &Self::AccountId, slash_amount: Self::Balance);

	fn calculate_slash_amount(
		account_id: &Self::AccountId,
		blocks_offline: Self::BlockNumber,
	) -> Self::Balance;
}

/// Nominate a single account for transaction broadcasting.
pub trait BroadcastNomination {
	/// The id type of the broadcaster.
	type BroadcasterId;

	/// Returns a random broadcaster id, excluding particular provided ids. The seed value is used
	/// as a source of randomness. Returns None if no signers are live.
	fn nominate_broadcaster<C: Get<ForeignChain>, H: Hashable>(
		seed: H,
		exclude_ids: impl IntoIterator<Item = Self::BroadcasterId>,
	) -> Option<Self::BroadcasterId>;
}

pub trait ThresholdSignerNomination {
	/// The id type of signers
	type SignerId;

	fn threshold_nomination_with_seed_from_candidates<H: Hashable>(
		seed: H,
		candidates: BTreeSet<Self::SignerId>,
		nominees_to_select: u32,
	) -> Option<BTreeSet<Self::SignerId>>;

	/// Returns a list of live signers where the number of signers is sufficient to author a
	/// threshold signature. The seed value is used as a source of randomness.
	fn threshold_nomination_with_seed<H: Hashable>(
		seed: H,
		epoch_index: EpochIndex,
	) -> Option<BTreeSet<Self::SignerId>>;
}

#[derive(Debug, TypeInfo, Decode, Encode, Clone, Copy, PartialEq, Eq)]
pub struct EpochKey<Key> {
	pub key: Key,
	pub epoch_index: EpochIndex,
}

/// Provides the currently valid key for multisig ceremonies.
pub trait KeyProvider<C: ChainCrypto> {
	/// Get the chain's active agg key, key state and associated epoch index. If no key is active,
	/// returns None.
	///
	/// Note that the epoch may not be the current epoch: a key can be activated before the start of
	/// the epoch.
	fn active_epoch_key() -> Option<EpochKey<C::AggKey>>;

	#[cfg(feature = "runtime-benchmarks")]
	fn set_key(_key: C::AggKey, _epoch: EpochIndex) {
		unimplemented!()
	}
}

/// Api trait for pallets that need to sign things.
pub trait ThresholdSigner<C>
where
	C: ChainCrypto,
{
	type Error: Into<DispatchError>;
	type Callback: UnfilteredDispatchable;
	type ValidatorId: Debug;

	/// Initiate a signing request and return the request id and, if the request was successful, the
	/// ceremony id.
	fn request_signature(payload: C::Payload) -> ThresholdSignatureRequestId;

	/// Register a callback to be dispatched when the signature is available. Can fail if the
	/// provided request_id does not exist.
	fn register_callback(
		request_id: ThresholdSignatureRequestId,
		on_signature_ready: Self::Callback,
	) -> Result<(), Self::Error>;

	/// Attempt to retrieve a requested signature.
	#[expect(clippy::type_complexity)]
	fn signature_result(
		request_id: ThresholdSignatureRequestId,
	) -> (C::AggKey, AsyncResult<Result<C::ThresholdSignature, Vec<Self::ValidatorId>>>);

	/// Request a signature and register a callback for when the signature is available.
	///
	/// Since the callback is registered immediately, it should never fail.
	///
	/// Note that the `callback_generator` closure is *not* the callback. It is what *generates*
	/// the callback based on the request id.
	fn request_signature_with_callback(
		payload: C::Payload,
		callback_generator: impl FnOnce(ThresholdSignatureRequestId) -> Self::Callback,
	) -> ThresholdSignatureRequestId {
		let request_id = Self::request_signature(payload);
		Self::register_callback(request_id, callback_generator(request_id)).unwrap_or_else(|e| {
			log::error!(
				"Unable to register threshold signature callback. This should not be possible. Error: '{:?}'",
				e.into()
			);
		});
		request_id
	}

	/// Request a signature using a historical (expired) key with specific participants, and
	/// register a callback.
	///
	/// This is a governance-controlled recovery mechanism for signing with old keys.
	/// The implementation should validate that the key exists and that participants are provided,
	/// but governance takes responsibility for ensuring participants have the key shares.
	///
	/// Returns Err if the request cannot be initiated (e.g., key doesn't exist for epoch).
	fn request_historical_signature_with_callback(
		payload: C::Payload,
		epoch_index: EpochIndex,
		participants: sp_std::collections::btree_set::BTreeSet<Self::ValidatorId>,
		signers_required: u32,
		max_retries: u32,
		callback_generator: impl FnOnce(ThresholdSignatureRequestId) -> Self::Callback,
	) -> Result<ThresholdSignatureRequestId, Self::Error>;

	/// Helper function to enable benchmarking of the broadcast pallet
	#[cfg(feature = "runtime-benchmarks")]
	fn insert_signature(
		_request_id: ThresholdSignatureRequestId,
		_signature: C::ThresholdSignature,
		_signer: C::AggKey,
	) {
		unimplemented!();
	}
}

pub trait CfeMultisigRequest<T: Chainflip, C: ChainCrypto> {
	fn keygen_request(req: KeygenRequest<T::ValidatorId>);

	fn signature_request(req: cfe_events::ThresholdSignatureRequest<T::ValidatorId, C>);

	fn key_handover_request(_req: KeyHandoverRequest<T::ValidatorId, C>) {
		assert!(!C::key_handover_is_required());
	}
}

pub trait CfePeerRegistration<T: Chainflip> {
	fn peer_registered(
		account_id: T::ValidatorId,
		pubkey: Ed25519PublicKey,
		port: u16,
		ip: Ipv6Addr,
	);

	fn peer_deregistered(account_id: T::ValidatorId, pubkey: Ed25519PublicKey);
}

pub trait CfeBroadcastRequest<T: Chainflip, C: Chain> {
	fn tx_broadcast_request(req: TxBroadcastRequest<T::ValidatorId, C>);
}

/// Something that is capable of encoding and broadcasting native blockchain api calls to external
/// chains.
pub trait Broadcaster<C: Chain> {
	/// Supported api calls for this chain.
	type ApiCall: ApiCall<C::ChainCrypto>;

	/// Request a threshold signature and then build and broadcast the outbound api call.
	fn threshold_sign_and_broadcast(
		api_call: Self::ApiCall,
	) -> (BroadcastId, ThresholdSignatureRequestId);

	/// Request a threshold signature and then build and broadcast the outbound api call
	/// specifically for a rotation tx..
	fn threshold_sign_and_broadcast_rotation_tx(
		api_call: Self::ApiCall,
		new_key: <<C as Chain>::ChainCrypto as ChainCrypto>::AggKey,
	) -> (BroadcastId, ThresholdSignatureRequestId);

	/// Request a new threshold signature for a previously aborted broadcast's payload, optionally
	/// also requesting the validators to send the transaction.
	fn re_sign_broadcast(
		broadcast_id: BroadcastId,
		request_broadcast: bool,
		refresh_replay_protection: bool,
	) -> Result<ThresholdSignatureRequestId, DispatchError>;

	/// Request a call to be threshold signed, but do not broadcast.
	/// The caller must manage storage cleanup, so signatures are not stored indefinitely.
	fn threshold_sign(api_call: Self::ApiCall) -> (BroadcastId, ThresholdSignatureRequestId);

	/// Removes all data associated with a broadcast.
	fn expire_broadcast(broadcast_id: BroadcastId);
}

/// Checks if the caller can execute free transactions
pub trait WaivedFees {
	type AccountId;
	type RuntimeCall;
	fn should_waive_fees(call: &Self::RuntimeCall, caller: &Self::AccountId) -> bool;
}

/// Qualify what is considered as a potential authority for the network
///
/// Note that when implementing this, it is sufficient to implement is_qualified. However, if
/// there is a high fixed cost to check if a single node is qualified (for example if we need to
/// compute some precondition or criterion), it is recommended to implement take_qualified as well.
pub trait QualifyNode<Id: Ord + Clone> {
	/// Is the node qualified to be an authority and meet our expectations of one
	fn is_qualified(validator_id: &Id) -> bool;

	/// Filter out the unqualified nodes from a list of potential nodes.
	fn filter_qualified(validators: BTreeSet<Id>) -> BTreeSet<Id> {
		validators.into_iter().filter(|v| Self::is_qualified(v)).collect()
	}

	/// Takes a vector of items and a id-selector function, and returns another vector containing
	/// only the items whose id is qualified.
	fn filter_qualified_by_key<T>(items: Vec<T>, f: impl Fn(&T) -> &Id) -> Vec<T> {
		let qualified = Self::filter_qualified(items.iter().map(&f).cloned().collect());
		items.into_iter().filter(|i| qualified.contains(f(i))).collect()
	}
}

/// Qualify if the node has registered
pub struct SessionKeysRegistered<T, R>((PhantomData<T>, PhantomData<R>));

impl<T: Chainflip, R: frame_support::traits::ValidatorRegistration<T::ValidatorId>>
	QualifyNode<T::ValidatorId> for SessionKeysRegistered<T, R>
{
	fn is_qualified(validator_id: &T::ValidatorId) -> bool {
		R::is_registered(validator_id)
	}
}

impl<Id: Ord + Clone, A, B> QualifyNode<Id> for (A, B)
where
	A: QualifyNode<Id>,
	B: QualifyNode<Id>,
{
	fn is_qualified(validator_id: &Id) -> bool {
		A::is_qualified(validator_id) && B::is_qualified(validator_id)
	}

	fn filter_qualified(validators: BTreeSet<Id>) -> BTreeSet<Id> {
		B::filter_qualified(A::filter_qualified(validators))
	}
}

/// Handles the check of execution conditions
pub trait ExecutionCondition {
	/// Returns true/false if the condition is satisfied
	fn is_satisfied() -> bool;
}

impl<A, B> ExecutionCondition for (A, B)
where
	A: ExecutionCondition,
	B: ExecutionCondition,
{
	fn is_satisfied() -> bool {
		A::is_satisfied() && B::is_satisfied()
	}
}

/// Performs a runtime upgrade
pub trait RuntimeUpgrade {
	/// Applies the wasm code of a runtime upgrade and returns the
	/// information about the execution
	fn do_upgrade(code: Vec<u8>) -> DispatchResultWithPostInfo;
}

/// Provides an interface to all passed epochs
pub trait HistoricalEpoch {
	type ValidatorId;
	type EpochIndex;
	type Amount;
	/// All validators which were in an epoch's authority set.
	fn epoch_authorities(epoch: Self::EpochIndex) -> Vec<Self::ValidatorId>;
	/// The bond for an epoch
	fn epoch_bond(epoch: Self::EpochIndex) -> Self::Amount;
	/// The unexpired epochs for which a node was in the authority set.
	fn active_epochs_for_authority(id: &Self::ValidatorId)
		-> Vec<(Self::EpochIndex, Self::Amount)>;
	/// Removes an epoch from an authority's list of active epochs.
	fn deactivate_epoch(authority: &Self::ValidatorId, epoch: Self::EpochIndex);
	/// Add an epoch to an authority's list of active epochs.
	fn activate_epoch(authority: &Self::ValidatorId, epoch: Self::EpochIndex, bond: Self::Amount);
	/// Returns the amount of a authority's funds that are currently bonded.
	fn active_bond(authority: &Self::ValidatorId) -> Self::Amount;
	/// Returns the number of active epochs a authority is still active in
	fn number_of_active_epochs_for_authority(id: &Self::ValidatorId) -> u32;
	/// Is the validator a keyholder for an active epoch?
	fn is_keyholder(id: &Self::ValidatorId) -> bool {
		Self::number_of_active_epochs_for_authority(id) > 0
	}
}

/// Handles the bonding logic
pub trait Bonding {
	type AccountId;
	type Amount;
	/// Update the bond of an authority
	fn update_bond(authority: &Self::AccountId, bond: Self::Amount);

	/// The current bond of an account.
	fn bond(account_id: &Self::AccountId) -> Self::Amount;
}

pub trait DelegationInfo {
	type AccountId;
	/// Whether the account has chosen an operator to delegate to.
	fn is_delegating(account_id: &Self::AccountId) -> bool;
}

/// Whether delegation is restricted to Liquidity Providers. Governance switches this on together
/// with scheduling FLIP 2.1, ahead of the activation epoch itself.
pub trait LpRoleRequiredForDelegation {
	fn is_required() -> bool;

	#[cfg(feature = "runtime-benchmarks")]
	fn require();
}

/// Called when governance schedules the FLIP 2.1 activation epoch.
pub trait OnFeeRewardsActivationScheduled {
	fn on_fee_rewards_activation_scheduled();
}

impl OnFeeRewardsActivationScheduled for () {
	fn on_fee_rewards_activation_scheduled() {}
}

/// Something that is able to provide block authorship slots that were missed.
pub trait MissedAuthorshipSlots {
	/// Get a list of slots that were missed.
	fn missed_slots() -> sp_std::ops::Range<u64>;
}

/// Allows accounts to pay for things by burning fees.
pub trait FeePayment {
	type Amount;
	type AccountId;
	/// Helper function to mint FLIP to an account.
	#[cfg(feature = "runtime-benchmarks")]
	fn mint_to_account(_account_id: &Self::AccountId, _amount: Self::Amount) {
		unimplemented!()
	}

	/// Helper function to activate FLIP 2.1 from the current epoch.
	#[cfg(feature = "runtime-benchmarks")]
	fn activate_flip_2_1() {
		unimplemented!()
	}

	/// Burns an amount of tokens, if the account has enough. Otherwise fails.
	fn try_take_fee(account_id: &Self::AccountId, amount: Self::Amount) -> DispatchResult;

	/// Accumulate FLIP to be distributed off-chain (e.g. via the StateChainGateway).
	fn add_to_offchain_flip_to_be_distributed(amount: i128);

	/// Burns `amount` of off-chain funds (eg. in the StateChainGateway contract), unless FLIP 2.1
	/// is active, in which case the funds are bridged in and reserved for distribution to
	/// authorities instead.
	fn burn_or_reserve_offchain(amount: Self::Amount);

	/// Whether FLIP 2.1 is active: fee rewards are accumulated for distribution to authorities
	/// rather than burned.
	fn is_flip_2_1_activated() -> bool;
}

/// Provides information about on-chain funds.
pub trait FundingInfo {
	type AccountId;
	type Balance;
	/// Returns the funding balance of an account.
	fn total_balance_of(account_id: &Self::AccountId) -> Self::Balance;
	/// Returns the total amount of funds held on-chain.
	fn total_onchain_funds() -> Self::Balance;
}

#[derive(
	Debug, Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub enum AdditionalDepositAction {
	FundFlip { flip_amount_to_credit: cf_primitives::AssetAmount },
}

// Initial amount of FLIP to fund an account with. 0.01 FLIP
pub const INITIAL_FLIP_FUNDING: u128 = FLIPPERINOS_PER_FLIP / 100;

/// Allow pallets to open and expire deposit addresses.
pub trait DepositApi<C: Chain> {
	type AccountId;
	type Amount;

	/// Issues a channel id and deposit address for a new liquidity deposit.
	fn request_liquidity_deposit_address(
		requester_account: Self::AccountId,
		lp_account: Self::AccountId,
		source_asset: C::ChainAsset,
		boost_fee: BasisPoints,
		refund_address: ForeignChainAddress,
		additional_action: Option<AdditionalDepositAction>,
	) -> Result<(ChannelId, ForeignChainAddress, C::ChainBlockNumber, Self::Amount), DispatchError>;

	/// Issues a channel id and deposit address for a new swap.
	fn request_swap_deposit_address(
		source_asset: C::ChainAsset,
		destination_asset: Asset,
		destination_address: ForeignChainAddress,
		broker_commission: Beneficiaries<Self::AccountId>,
		broker_id: Self::AccountId,
		channel_metadata: Option<CcmChannelMetadataChecked>,
		boost_fee: BasisPoints,
		refund_params: ChannelRefundParametersForChain<C>,
		dca_params: Option<DcaParameters>,
	) -> Result<(ChannelId, ForeignChainAddress, C::ChainBlockNumber, Self::Amount), DispatchError>;
}

pub const MAX_LENGTH_FOR_VANITY_NAME: u32 = 64;
pub type VanityName = BoundedVec<u8, ConstU32<MAX_LENGTH_FOR_VANITY_NAME>>;

pub trait AccountRoleRegistry<T: frame_system::Config> {
	fn register_account_role(who: &T::AccountId, role: AccountRole) -> DispatchResult;

	fn deregister_account_role(who: &T::AccountId, role: AccountRole) -> DispatchResult;

	fn set_vanity_name(who: &T::AccountId, name: VanityName) -> DispatchResult;

	fn has_account_role(who: &T::AccountId, role: AccountRole) -> bool;

	fn account_role(who: &T::AccountId) -> AccountRole;

	fn is_unregistered(who: &T::AccountId) -> bool {
		Self::has_account_role(who, AccountRole::Unregistered)
	}

	fn register_as_broker(account_id: &T::AccountId) -> DispatchResult {
		Self::register_account_role(account_id, AccountRole::Broker)
	}

	fn register_as_liquidity_provider(account_id: &T::AccountId) -> DispatchResult {
		Self::register_account_role(account_id, AccountRole::LiquidityProvider)
	}

	fn register_as_validator(account_id: &T::AccountId) -> DispatchResult {
		Self::register_account_role(account_id, AccountRole::Validator)
	}

	fn register_as_operator(account_id: &T::AccountId) -> DispatchResult {
		Self::register_account_role(account_id, AccountRole::Operator)
	}

	fn deregister_as_broker(account_id: &T::AccountId) -> DispatchResult {
		Self::deregister_account_role(account_id, AccountRole::Broker)
	}

	fn deregister_as_liquidity_provider(account_id: &T::AccountId) -> DispatchResult {
		Self::deregister_account_role(account_id, AccountRole::LiquidityProvider)
	}

	fn deregister_as_validator(account_id: &T::AccountId) -> DispatchResult {
		Self::deregister_account_role(account_id, AccountRole::Validator)
	}

	fn deregister_as_operator(account_id: &T::AccountId) -> DispatchResult {
		Self::deregister_account_role(account_id, AccountRole::Operator)
	}

	fn ensure_account_role(
		origin: T::RuntimeOrigin,
		role: AccountRole,
	) -> Result<T::AccountId, BadOrigin>;

	fn ensure_broker(origin: T::RuntimeOrigin) -> Result<T::AccountId, BadOrigin> {
		Self::ensure_account_role(origin, AccountRole::Broker)
	}

	fn ensure_liquidity_provider(origin: T::RuntimeOrigin) -> Result<T::AccountId, BadOrigin> {
		Self::ensure_account_role(origin, AccountRole::LiquidityProvider)
	}

	fn ensure_validator(origin: T::RuntimeOrigin) -> Result<T::AccountId, BadOrigin> {
		Self::ensure_account_role(origin, AccountRole::Validator)
	}

	fn ensure_operator(origin: T::RuntimeOrigin) -> Result<T::AccountId, BadOrigin> {
		Self::ensure_account_role(origin, AccountRole::Operator)
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn whitelisted_caller_with_role(role: AccountRole) -> Result<T::AccountId, DispatchError> {
		Self::generate_whitelisted_callers_with_role(role, 1u32).map(|r|
			// Guaranteed to return a vec with length of 1
			r[0].clone())
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn generate_whitelisted_callers(
		roles: Vec<AccountRole>,
	) -> Result<Vec<T::AccountId>, DispatchError> {
		use frame_support::traits::OnNewAccount;
		roles
			.into_iter()
			.enumerate()
			.map(|(n, role)| {
				let caller =
					frame_benchmarking::account::<T::AccountId>("whitelisted_caller", n as u32, 0);
				if frame_system::Pallet::<T>::providers(&caller) == 0u32 {
					frame_system::Pallet::<T>::inc_providers(&caller);
				}
				<T as frame_system::Config>::OnNewAccount::on_new_account(&caller);
				Self::register_account_role(&caller, role)?;
				Ok(caller)
			})
			.collect::<Result<Vec<_>, DispatchError>>()
	}

	#[cfg(feature = "runtime-benchmarks")]
	fn generate_whitelisted_callers_with_role(
		role: AccountRole,
		num: u32,
	) -> Result<Vec<T::AccountId>, DispatchError> {
		use frame_support::traits::OnNewAccount;
		(0..num)
			.map(|n| {
				let caller =
					frame_benchmarking::account::<T::AccountId>("whitelisted_caller", n, 0);
				if frame_system::Pallet::<T>::providers(&caller) == 0u32 {
					frame_system::Pallet::<T>::inc_providers(&caller);
				}
				<T as frame_system::Config>::OnNewAccount::on_new_account(&caller);
				Self::register_account_role(&caller, role)?;
				Ok(caller)
			})
			.collect::<Result<Vec<_>, DispatchError>>()
	}
}

pub trait DeregistrationHooks {
	type AccountId;
	type Error: Into<DispatchError>;

	/// Rejects the deregistration if the account still holds state that would be lost or
	/// orphaned. Runs before the role is removed, regardless of which role is being deregistered.
	fn check(account_id: &Self::AccountId) -> Result<(), Self::Error>;

	/// Cleans up state associated with the account once the role has been removed. Must not fail:
	/// `check` is the place to reject a deregistration.
	fn on_deregistered(_account_id: &Self::AccountId, _account_role: AccountRole) {}
}

/// Implements [DeregistrationHooks] for tuples, so that every hook is listed once and both `check`
/// and `on_deregistered` are forwarded to it. Checks run in tuple order and stop at the first
/// error.
macro_rules! impl_deregistration_hooks_for_tuples {
	() => {};
	($first:ident $(, $rest:ident)*) => {
		impl<
			$first: DeregistrationHooks,
			$($rest: DeregistrationHooks<AccountId = $first::AccountId>,)*
		> DeregistrationHooks for ($first, $($rest,)*)
		{
			type AccountId = $first::AccountId;
			type Error = DispatchError;

			fn check(account_id: &Self::AccountId) -> Result<(), DispatchError> {
				$first::check(account_id).map_err(Into::into)?;
				$($rest::check(account_id).map_err(Into::into)?;)*
				Ok(())
			}

			fn on_deregistered(account_id: &Self::AccountId, account_role: AccountRole) {
				$first::on_deregistered(account_id, account_role);
				$($rest::on_deregistered(account_id, account_role);)*
			}
		}

		impl_deregistration_hooks_for_tuples!($($rest),*);
	};
}

impl_deregistration_hooks_for_tuples!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P);

#[derive(
	PartialEqNoBound,
	EqNoBound,
	CloneNoBound,
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
	MaxEncodedLen,
	Debug,
)]
pub struct ScheduledEgressDetails<C: Chain> {
	pub egress_id: EgressId,
	pub egress_amount: C::ChainAmount,
	pub fee_withheld: C::ChainAmount,
}

impl<C: Chain + Get<ForeignChain>> Default for ScheduledEgressDetails<C> {
	fn default() -> Self {
		Self::new(Default::default(), Default::default(), Default::default())
	}
}

impl<C: Chain + Get<ForeignChain>> ScheduledEgressDetails<C> {
	pub fn new(
		id_counter: EgressCounter,
		egress_amount: C::ChainAmount,
		fee_withheld: C::ChainAmount,
	) -> Self {
		Self {
			egress_id: (<C as Get<ForeignChain>>::get(), id_counter),
			egress_amount,
			fee_withheld,
		}
	}
}

/// API that allows other pallets to Egress assets out of the State Chain.
pub trait EgressApi<C: Chain> {
	type EgressError: Into<DispatchError>;

	/// Schedule the egress of an asset to a destination address.
	///
	/// May take a fee and will return an error if egress cannot be scheduled.
	fn schedule_egress(
		asset: C::ChainAsset,
		amount: C::ChainAmount,
		destination_address: C::ChainAccount,
		maybe_ccm_deposit_metadata: Option<CcmDepositMetadataChecked<ForeignChainAddress>>,
	) -> Result<ScheduledEgressDetails<C>, Self::EgressError>;
}

pub trait VaultKeyWitnessedHandler<C: Chain> {
	fn on_first_key_activated(block_number: C::ChainBlockNumber) -> DispatchResult;

	#[cfg(feature = "runtime-benchmarks")]
	/// Setup states for a successful key activation - used for benchmarking only.
	fn setup_key_activation() {}
}

pub trait BroadcastAnyChainGovKey {
	fn broadcast_gov_key(
		chain: ForeignChain,
		old_key: Option<Vec<u8>>,
		new_key: Vec<u8>,
	) -> Result<(), SetGovKeyWithAggKeyError>;

	fn is_govkey_compatible(chain: ForeignChain, key: &[u8]) -> bool;
}

pub trait CommKeyBroadcaster {
	fn broadcast(new_key: <<Ethereum as Chain>::ChainCrypto as ChainCrypto>::GovKey);
}

/// Provides an interface to access the amount of Flip that is ready to be burned,
/// moved to the state-chain-gateway or to be offsetted against the burn
pub trait FlipBurnOrMoveInfo {
	/// Takes the available Flip and returns it.
	fn take_flip_to_burn() -> i128;

	fn take_flip_to_be_sent_to_gateway() -> AssetAmount;
}

/// Allows Flip held in the Vault to be earmarked for transfer to the State Chain Gateway.
///
/// Whenever Flip is credited to an on-chain balance without a corresponding Gateway deposit, the
/// same amount must be earmarked here so that the Gateway remains fully backed.
pub trait MoveFlipToGateway {
	fn add_flip_to_be_sent_to_gateway(amount: AssetAmount);
}

/// The trait implementation is intentionally no-op by default
pub trait OnDeposit<C: Chain> {
	fn on_deposit_made(_deposit_details: C::DepositDetails) {}
}

pub trait NetworkEnvironmentProvider {
	fn get_network_environment() -> NetworkEnvironment;
}

pub trait OnBroadcastReady<C: Chain> {
	type ApiCall: ApiCall<C::ChainCrypto>;

	fn on_broadcast_ready(_api_call: &Self::ApiCall) {}
}

/// Hook called by the broadcast pallet when a broadcast succeeds or is aborted.
/// Replaces the callback-based mechanism with direct trait calls.
pub trait BroadcastOutcomeHandler<C: Chain> {
	/// Called when a broadcast has been successfully witnessed on the external chain.
	fn on_broadcast_success(broadcast_id: BroadcastId, witness_block: C::ChainBlockNumber);

	/// Called when a broadcast has been aborted (all validators failed to broadcast).
	fn on_broadcast_aborted(broadcast_id: BroadcastId);
}

impl<C: Chain> BroadcastOutcomeHandler<C> for () {
	fn on_broadcast_success(_broadcast_id: BroadcastId, _witness_block: C::ChainBlockNumber) {}
	fn on_broadcast_aborted(_broadcast_id: BroadcastId) {}
}

pub trait GetBitcoinFeeInfo {
	fn bitcoin_fee_info() -> cf_chains::btc::BitcoinFeeInfo;
}

pub trait GetBlockHeight<C: Chain> {
	fn get_block_height() -> C::ChainBlockNumber;
}

pub trait CompatibleCfeVersions {
	fn current_release_version() -> SemVer;
}

pub trait ChainflipNetworkInfo {
	fn chainflip_network() -> ChainflipNetwork;
}

pub trait AuthoritiesCfeVersions {
	/// Returns the percentage of current authorities with their CFEs at the given version.
	fn percent_authorities_compatible_with_version(version: SemVer) -> Percent;
}

pub trait AdjustedFeeEstimationApi<C: Chain> {
	fn estimate_fee(asset: C::ChainAsset, ingress_or_egress: IngressOrEgress) -> C::ChainAmount;
}

/// Trait for adjusting the fee estimate with the fee multiplier.
/// Different chains can provide different implementations to customize fee adjustment behavior.
pub trait FeeMultiplierProvider<C: Chain> {
	fn adjust_fee(
		estimated_fee: C::ChainAmount,
		fee_multiplier: FixedU128,
		ingress_or_egress: &IngressOrEgress,
	) -> C::ChainAmount;
}

/// Default implementation: always applies the fee multiplier.
pub struct DefaultFeeMultiplier;

impl<C: Chain> FeeMultiplierProvider<C> for DefaultFeeMultiplier {
	fn adjust_fee(
		estimated_fee: C::ChainAmount,
		fee_multiplier: FixedU128,
		_ingress_or_egress: &IngressOrEgress,
	) -> C::ChainAmount {
		fee_multiplier.saturating_mul_int(estimated_fee)
	}
}

pub trait CallDispatchFilter<RuntimeCall> {
	fn should_dispatch(&self, call: &RuntimeCall) -> bool;
}

impl<RuntimeCall> CallDispatchFilter<RuntimeCall> for () {
	fn should_dispatch(&self, _call: &RuntimeCall) -> bool {
		true
	}
}

pub trait AssetConverter {
	/// Calculate the amount of an asset that is required to pay for a given amount of gas.
	///
	/// Use this for transaction fees only.
	fn calculate_input_for_gas_output<C: Chain>(
		input_asset: C::ChainAsset,
		required_gas: C::ChainAmount,
	) -> C::ChainAmount {
		let input_asset_generic: Asset = input_asset.into();
		C::ChainAmount::try_from(Self::calculate_input_for_desired_output_or_default_to_zero(
			input_asset_generic,
			C::GAS_ASSET.into(),
			required_gas.into(),
			true,
			false,
		))
		.unwrap_or_default()
	}

	/// Calculate the amount that is required to receive the given amount of a different asset after
	/// a swap.
	///
	/// Use this for transaction fees only.
	fn calculate_input_for_desired_output_or_default_to_zero(
		input_asset: Asset,
		output_asset: Asset,
		desired_output_amount: AssetAmount,
		with_network_fee: bool,
		is_internal_swap: bool,
	) -> AssetAmount;
}

pub trait IngressEgressFeeApi<C: Chain> {
	fn accrue_withheld_fee(asset: C::ChainAsset, amount: C::ChainAmount);
}

pub trait LiabilityTracker {
	fn record_liability(account_id: ForeignChainAddress, asset: Asset, amount: AssetAmount);
}

pub trait AssetWithholding {
	fn withhold_assets(asset: Asset, amount: AssetAmount);
}

pub trait FetchesTransfersLimitProvider {
	fn maybe_transfers_limit() -> Option<usize> {
		None
	}

	fn maybe_ccm_limit() -> Option<usize> {
		None
	}

	fn maybe_fetches_limit() -> Option<usize> {
		None
	}
}

pub struct NoLimit;
impl FetchesTransfersLimitProvider for NoLimit {}

#[derive(Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub struct SwapLimits {
	pub max_swap_retry_duration_blocks: BlockNumber,
	pub max_swap_request_duration_blocks: BlockNumber,
}
pub trait SwapParameterValidation {
	type AccountId;

	fn get_swap_limits() -> SwapLimits;
	fn validate_dca_params(dca_params: &DcaParameters) -> Result<(), DispatchError>;
	fn validate_refund_params(
		input_asset: Asset,
		output_asset: Asset,
		retry_duration: BlockNumber,
		max_oracle_price_slippage: Option<BasisPoints>,
	) -> Result<(), DispatchError>;
	fn validate_broker_fees(
		broker_fees: &Beneficiaries<Self::AccountId>,
	) -> Result<(), DispatchError>;
	fn get_minimum_vault_swap_fee_for_broker(broker_id: &Self::AccountId) -> BasisPoints;
}

/// API for interacting with the asset-balance pallet.
pub trait BalanceApi {
	type AccountId;

	fn credit_account(who: &Self::AccountId, asset: Asset, amount: AssetAmount);

	/// Attempt to credit the account with the given asset and amount.
	fn try_credit_account(
		who: &Self::AccountId,
		asset: Asset,
		amount: AssetAmount,
	) -> DispatchResult;

	/// Attempt to debit the account with the given asset and amount.
	fn try_debit_account(
		who: &Self::AccountId,
		asset: Asset,
		amount: AssetAmount,
	) -> DispatchResult;

	/// Returns the asset free balances of the given account.
	fn free_balances(who: &Self::AccountId) -> AssetMap<AssetAmount>;

	/// Returns the asset free balances of the given account, but **without sweeping**.
	/// This function exists for performance reasons (for the cf_all_account_infos rpc call),
	/// because sweeping is an expensive operation.
	///
	/// Only use this if you can guarantee that the `who` account has been swept already.
	fn free_balances_dont_sweep(who: &Self::AccountId) -> AssetMap<AssetAmount>;

	/// Returns the balance of the given account for the given asset.
	fn get_balance(who: &Self::AccountId, asset: Asset) -> AssetAmount;

	/// Transfers asset from one account to another. This function assumes that
	/// the target account credited has a refund address registered for the asset.
	fn transfer(
		from: &Self::AccountId,
		to: &Self::AccountId,
		asset: Asset,
		amount: AssetAmount,
	) -> DispatchResult {
		if amount > 0 {
			Self::try_debit_account(from, asset, amount)?;
			Self::credit_account(to, asset, amount);
		}

		Ok(())
	}
}

/// Restricts which destinations an account may withdraw or transfer funds to, based on a
/// per-account whitelist by the asset-balances pallet.
///
/// Invoking this is the *caller's* responsibility: the user-initiated withdrawal/transfer
/// extrinsics call it, while protocol-level egresses (refunds, order fills, etc.) deliberately
/// bypass it.
pub trait WithdrawalAddressRestriction {
	type AccountId;

	/// `Ok` if `owner` is allowed to send funds to `dest`. When the account has no active
	/// restriction this is always `Ok`; when restricted, only active whitelisted destinations are
	/// permitted.
	fn ensure_withdrawal_allowed_to(
		owner: &Self::AccountId,
		dest: cf_chains::AccountOrAddress<&Self::AccountId, &cf_chains::ForeignChainAddress>,
	) -> DispatchResult;

	/// Whether `owner` has a withdrawal whitelist, limiting it to whitelisted destinations. Other
	/// restrictions, such as a bound broker withdrawal address, aren't reflected here.
	fn has_whitelist(owner: &Self::AccountId) -> bool;

	/// Restrict `owner` to a whitelist of the maximum size that includes `allowed`.
	#[cfg(feature = "runtime-benchmarks")]
	fn set_worst_case_whitelist(owner: &Self::AccountId, allowed: cf_chains::ForeignChainAddress);

	/// Permanently bind `owner` to `address`: from here on, Ethereum withdrawals are allowed only
	/// to it, overriding the whitelist. Bindings are immutable, so this fails with
	/// [`AlreadyBound`] rather than repointing an existing one.
	fn bind_broker_withdrawal_address(
		owner: &Self::AccountId,
		address: cf_chains::evm::Address,
	) -> Result<(), WithdrawalAddressAlreadyBound>;

	/// Discard delayed withdrawal-configuration changes after successful deregistration.
	fn clear_pending_withdrawal_changes(owner: &Self::AccountId);
}

/// Error returned when trying to set a bound withdrawal address when the binding already exists.
#[derive(Debug, PartialEq, Eq)]
pub struct WithdrawalAddressAlreadyBound;

/// Read access to the funding pallet's permanent redeem address binding.
pub trait RedeemAddressBinding {
	type AccountId;

	/// The account's bound redeem address, if any. A bound on-chain balance can only be redeemed
	/// to that address (restricted funds excepted) or rebalanced to accounts bound to the same one.
	fn bound_redeem_address(account_id: &Self::AccountId) -> Option<cf_chains::evm::Address>;

	#[cfg(feature = "runtime-benchmarks")]
	fn bind_redeem_address(account_id: &Self::AccountId, address: cf_chains::evm::Address);
}

pub trait DerivedIngressSink<Account, DepositDetails> {
	fn derive_deposit_details(account: Account) -> DepositDetails;
}

pub trait IngressSink {
	type Account: Member + Parameter;
	type Asset: Member + Parameter + Copy;
	type Amount: Member + Parameter + Copy + AtLeast32BitUnsigned;
	type BlockNumber: Member + Parameter + Copy + AtLeast32BitUnsigned;
	type DepositDetails;

	fn on_ingress(
		channel: Self::Account,
		asset: Self::Asset,
		amount: Self::Amount,
		block_number: Self::BlockNumber,
		deposit_details: Self::DepositDetails,
	);
	fn on_channel_closed(channel: Self::Account);
}

pub trait IngressSource {
	type Chain: Chain;
	type StateChainBlockNumber;

	fn open_channel(
		channel: <Self::Chain as Chain>::ChainAccount,
		asset: <Self::Chain as Chain>::ChainAsset,
		close_block: <Self::Chain as Chain>::ChainBlockNumber,
		current_state_chain_block_number: Self::StateChainBlockNumber,
	) -> DispatchResult;
}
pub struct DummyIngressSource<TargetChain: Chain, StateChainBlockNumber> {
	_phantom: core::marker::PhantomData<(TargetChain, StateChainBlockNumber)>,
}

impl<TargetChain: Chain, StateChainBlockNumber> IngressSource
	for DummyIngressSource<TargetChain, StateChainBlockNumber>
{
	type Chain = TargetChain;
	type StateChainBlockNumber = StateChainBlockNumber;

	fn open_channel(
		_channel: <Self::Chain as Chain>::ChainAccount,
		_asset: <Self::Chain as Chain>::ChainAsset,
		_close_block: <Self::Chain as Chain>::ChainBlockNumber,
		_current_state_chain_block_number: Self::StateChainBlockNumber,
	) -> DispatchResult {
		Ok(())
	}
}

pub trait SolanaNonceWatch {
	fn watch_for_nonce_change(
		nonce_account: SolAddress,
		previous_nonce_value: SolHash,
	) -> DispatchResult;
}

impl SolanaNonceWatch for () {
	fn watch_for_nonce_change(
		_nonce_account: SolAddress,
		_previous_nonce_value: SolHash,
	) -> DispatchResult {
		Ok(())
	}
}

pub trait ElectionEgressWitnesser {
	type Chain: ChainCrypto;

	fn watch_for_egress_success(
		tx_out_id: <Self::Chain as ChainCrypto>::TransactionOutId,
	) -> DispatchResult;
}

pub struct DummyEgressSuccessWitnesser<C> {
	_phantom: core::marker::PhantomData<C>,
}

impl<C: ChainCrypto> ElectionEgressWitnesser for DummyEgressSuccessWitnesser<C> {
	type Chain = C;

	fn watch_for_egress_success(
		_tx_out_id: <Self::Chain as ChainCrypto>::TransactionOutId,
	) -> DispatchResult {
		Ok(())
	}
}

/// This trait is used by the validator pallet to check if a rotation tx is still pending for any of
/// the chains. This is needed by the validator pallet to decide whether to start a new rotation.
pub trait RotationBroadcastsPending {
	fn rotation_broadcasts_pending() -> bool;
}

pub trait ChannelIdAllocator {
	fn allocate_private_channel_id() -> Result<ChannelId, DispatchError>;
}

pub trait AffiliateRegistry {
	type AccountId;

	fn get_account_id(
		broker_id: &Self::AccountId,
		affiliate_idx: AffiliateShortId,
	) -> Option<Self::AccountId>;

	fn get_short_id(
		broker_id: &Self::AccountId,
		affiliate_id: &Self::AccountId,
	) -> Option<AffiliateShortId>;

	/// Return the reverse mapping from account id to affiliate short id.
	fn reverse_mapping(broker_id: &Self::AccountId) -> BTreeMap<Self::AccountId, AffiliateShortId>;
}

/// Looks up the LP account a broker has linked to receive its failed deposits.
pub trait BrokerRecoveryApi {
	type AccountId;

	/// The broker's recovery account, if it has linked one that still has the LP role.
	fn recovery_account(broker: &Self::AccountId) -> Option<Self::AccountId>;
}

/// Opaque reference to a failed deposit, e.g. its transaction id or hash.
pub type FailedDepositReference = BoundedVec<u8, ConstU32<64>>;

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub enum FailedDepositRecoveryOutcome {
	/// Egressed to the recovery account's refund address for the asset's chain.
	Egressed {
		egress_id: EgressId,
		destination: ForeignChainAddress,
		egress_amount: AssetAmount,
		fee_withheld: AssetAmount,
	},
	/// Credited to the recovery account's free balance.
	Credited,
}

/// Pays out a failed deposit to the recovery account of the broker it is attributed to.
pub trait FailedDepositRecovery {
	type AccountId;

	/// Egresses the funds to the recovery account's refund address, if it has one for the asset's
	/// chain and the amount covers the egress fee. Otherwise credits the recovery account.
	///
	/// Fails if the broker has no recovery account, leaving storage unchanged.
	fn route_failed_deposit(
		broker: &Self::AccountId,
		asset: Asset,
		amount: AssetAmount,
	) -> Result<(Self::AccountId, FailedDepositRecoveryOutcome), DispatchError>;

	/// Links a recovery account to the broker, with an Ethereum refund address.
	#[cfg(feature = "runtime-benchmarks")]
	fn setup_benchmark(_broker: &Self::AccountId) {}
}

pub trait MinimumDeposit {
	fn get(asset: Asset) -> AssetAmount;
}

#[derive(
	Clone,
	Debug,
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
	PartialEq,
	Eq,
	serde::Serialize,
	serde::Deserialize,
)]
pub struct PoolPrice {
	pub sell: Price,
	pub buy: Price,
}

// Used to get price of a given pool
pub trait PoolPriceProvider {
	fn pool_price(base_asset: Asset, quote_asset: Asset) -> Result<PoolPrice, DispatchError>;
}

pub trait CcmAdditionalDataHandler {
	fn handle_ccm_additional_data(ccm_data: DecodedCcmAdditionalData);
}

pub trait SpawnAccount {
	type AccountId;
	type Amount;
	type Index;

	fn spawn_sub_account(
		parent_account_id: &Self::AccountId,
		index: Self::Index,
		initial_balance: Self::Amount,
	) -> Result<Self::AccountId, DispatchError>;
	fn derive_sub_account_id(
		parent_account_id: &Self::AccountId,
		index: Self::Index,
	) -> Result<Self::AccountId, DispatchError>;
}

#[derive(Encode, Decode, DecodeWithMemTracking, PartialEq, Debug, TypeInfo, Clone)]
pub enum FundingSource {
	EthTransaction { tx_hash: [u8; 32], funder: cf_chains::evm::Address },
	Swap { swap_request_id: SwapRequestId },
	InitialFunding { channel_id: Option<u64>, asset: Asset },
	FreeBalance,
}

pub trait FundAccount {
	type AccountId;
	type Amount;

	fn fund_account(account_id: Self::AccountId, amount: Self::Amount, source: FundingSource);
}

pub trait PoolOrdersManager {
	fn cancel_all_pool_orders(base_asset: Asset, quote_asset: Asset) -> DispatchResult;
}

pub struct OraclePrice {
	/// Statechain encoded price, fixed-point value with 128 bits for fractional part, ie.
	/// denominator is 2^128.
	pub price: Price,

	/// Whether the price is stale according to the oracle price ES settings.
	pub stale: bool,
}

pub trait PriceFeedApi {
	/// Whether the given asset is supported by the oracle price ES.
	fn is_oracle_supported(asset: Asset) -> bool;

	/// The price of the given asset.
	///
	/// Price is the amount of USD obtained for 1 unit of the asset.
	///
	/// In buy/sell terms, this is the USD-denominated sell price of the asset.
	fn get_price(asset: Asset) -> Option<OraclePrice>;

	/// Get the relative price of asset1 in terms of asset2.
	///
	/// If asset1 price rises or asset2 price drops, the relative price increases.
	/// If asset1 price drops or asset2 price rises, the relative price decreases.
	fn get_relative_price(asset1: Asset, asset2: Asset) -> Option<OraclePrice> {
		if let (Some(price_1), Some(price_2)) = (Self::get_price(asset1), Self::get_price(asset2)) {
			Some(OraclePrice {
				price: price_1.price.divide_by(price_2.price)?,
				stale: price_1.stale || price_2.stale,
			})
		} else {
			None
		}
	}

	/// Get a fresh (non-stale) buy price of input_asset in terms of output_asset.
	///
	/// If the input price drops or output price rises, the buy price increases, meaning more
	/// input_asset is required to buy 1 unit of output_asset.
	///
	/// Returns None if the price is stale or not available.
	fn fresh_buy_price(input_asset: Asset, output_asset: Asset) -> Option<Price> {
		Self::get_relative_price(output_asset, input_asset).and_then(|oracle_price| {
			if !oracle_price.stale {
				Some(oracle_price.price)
			} else {
				None
			}
		})
	}

	/// Get a fresh (non-stale) sell price of input_asset in terms of output_asset.
	///
	/// If the input price rises or output price drops, the sell price increases, meaning more
	/// output_asset is obtained for 1 unit of input_asset.
	///
	/// Returns None if the price is stale or not available.
	fn fresh_sell_price(input_asset: Asset, output_asset: Asset) -> Option<Price> {
		Self::get_relative_price(input_asset, output_asset).and_then(|oracle_price| {
			if !oracle_price.stale {
				Some(oracle_price.price)
			} else {
				None
			}
		})
	}

	#[cfg(any(feature = "runtime-benchmarks", feature = "runtime-integration-tests"))]
	fn set_price(asset: Asset, price: Price);
}

pub trait GetMinimumFunding {
	fn get_min_funding_amount() -> AssetAmount;
}
