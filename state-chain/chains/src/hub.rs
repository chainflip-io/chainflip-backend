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

use crate::*;

pub mod api;
pub mod benchmarking;
pub mod xcm_types;

#[cfg(feature = "std")]
pub use crate::dot::serializable_address::*;
use cf_runtime_utilities::log_or_panic;
use cf_utilities::SliceToArray;
use dot::{
	fee_constants, polkadot_sdk_types, EncodedPolkadotPayload, GenericUncheckedExtrinsic,
	PolkadotAccountId, PolkadotAccountIdLookup, PolkadotBalance, PolkadotCallHash,
	PolkadotChannelId, PolkadotChannelState, PolkadotCheckMortality, PolkadotCheckNonce,
	PolkadotHash, PolkadotIndex, PolkadotProxyType, PolkadotPublicKey, PolkadotReplayProtection,
	PolkadotSignature, PolkadotSpecVersion, PolkadotTransactionData, PolkadotTransactionId,
	PolkadotTransactionVersion, ResetProxyAccountNonce, RuntimeVersion,
};

pub use cf_primitives::chains::Assethub;
use cf_primitives::PolkadotBlockNumber;
use codec::{Decode, DecodeWithMemTracking, Encode};
use frame_support::{
	pallet_prelude::{TransactionSource, TransactionValidityError, UnknownTransaction},
	sp_runtime::generic::Era,
};
use scale_info::TypeInfo;
use sp_runtime::{
	generic::SignedPayload,
	traits::{
		BlakeTwo256, DispatchInfoOf, DispatchOriginOf, Dispatchable, Hash, Implication,
		TransactionExtension, ValidateResult,
	},
};

pub const REFERENCE_HUBDOT_PRICE_IN_USD: PolkadotBalance = 4_000_000u128; //4 usd
pub const ONE_DOT: PolkadotBalance = 10_000_000_000u128;

pub const ASSETHUB_WITNESS_PERIOD: u32 = 3;

impl ChainWitnessConfig for Assethub {
	type ChainBlockNumber = PolkadotBlockNumber;
	const WITNESS_PERIOD: Self::ChainBlockNumber = ASSETHUB_WITNESS_PERIOD;
}

impl Chain for Assethub {
	const NAME: &'static str = "Assethub";
	const GAS_ASSET: Self::ChainAsset = assets::hub::Asset::HubDot;
	const WITNESS_PERIOD: Self::ChainBlockNumber = ASSETHUB_WITNESS_PERIOD;
	const FINE_AMOUNT_PER_UNIT: Self::ChainAmount = ONE_DOT;
	const BURN_ADDRESS: Self::ChainAccount = PolkadotAccountId([0; 32]);
	const IS_EVM_CHAIN: bool = false;

	type ChainCrypto = PolkadotCrypto;
	type ChainBlockNumber = PolkadotBlockNumber;
	type ChainAmount = PolkadotBalance;
	type TransactionFee = Self::ChainAmount;
	type TrackedData = AssethubTrackedData;
	type ChainAsset = assets::hub::Asset;
	type ChainAssetMap<
		T: Member + Parameter + MaxEncodedLen + Copy + BenchmarkValue + FullCodec + Unpin,
	> = assets::hub::AssetMap<T>;
	type ChainAccount = PolkadotAccountId;
	type DepositFetchId = PolkadotChannelId;
	type DepositChannelState = PolkadotChannelState;
	type DepositDetails = TxId;
	type Transaction = PolkadotTransactionData;
	type TransactionMetadata = ();
	type TransactionRef = PolkadotTransactionId;
	type ReplayProtectionParams = ResetProxyAccountNonce;
	type ReplayProtection = PolkadotReplayProtection;
}

/// The payload being signed in transactions.
pub type AssethubPayload = SignedPayload<AssethubRuntimeCall, AssethubSignedExtra>;

/// Use this for authoring V4 extrinsics.
pub type AssethubUncheckedExtrinsic =
	GenericUncheckedExtrinsic<AssethubRuntimeCall, AssethubSignedExtra>;

pub type OutputAccountId = u64;

/// Sub-account ids are split into two ranges: deposit channels are below this value, CCM accounts
/// are from here up to `u32::MAX`.
///
/// Every CCM id therefore derives through exactly two layers, and every deposit channel through at
/// most two, so a CCM account is never an ancestor of another account in use.
pub const FIRST_CCM_ACCOUNT_ID: OutputAccountId = 1 << 31;

/// The id of the `n`th CCM account, or `None` if the range is exhausted.
pub fn ccm_account_id(n: u64) -> Option<OutputAccountId> {
	FIRST_CCM_ACCOUNT_ID.checked_add(n).filter(|id| *id <= u32::MAX.into())
}

/// The builder for creating and signing assethub extrinsics, and creating signature payload
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, TypeInfo, Eq, PartialEq, Clone)]
pub struct AssethubExtrinsicBuilder {
	pub extrinsic_call: AssethubRuntimeCall,
	pub replay_protection: PolkadotReplayProtection,
	pub signer_and_signature: Option<(PolkadotPublicKey, PolkadotSignature)>,
}

fn channel_id_to_layers(channel_id: u64) -> Vec<u16> {
	// Defensive: if the id is zero we still want to wrap one layer.
	if channel_id == 0 {
		vec![0]
	} else {
		channel_id
			.to_be_bytes()
			.chunks(2)
			.map(|chunk| u16::from_be_bytes(chunk.copy_to_array::<2>()))
			.skip_while(|layer| *layer == 0u16)
			.collect::<Vec<u16>>()
	}
}

fn as_derivative_u64(channel_id: u64, call: AssethubRuntimeCall) -> AssethubRuntimeCall {
	let layers = channel_id_to_layers(channel_id);

	layers.into_iter().fold(call, |call, index| {
		AssethubRuntimeCall::Utility(UtilityCall::as_derivative { index, call: Box::new(call) })
	})
}

// This replicates the as_derivative subaddress generation from the FRAME utility pallet.
fn calculate_derived_address_utility(parent: [u8; 32], index: u16) -> [u8; 32] {
	const PREFIX: &[u8; 16] = b"modlpy/utilisuba";
	let mut payload = Vec::with_capacity(PREFIX.len() + 32 + 2);
	payload.extend(PREFIX);
	payload.extend(parent);
	payload.extend(&index.to_le_bytes());
	BlakeTwo256::hash(&payload).to_fixed_bytes()
}

pub fn calculate_derived_address(
	master_account: PolkadotAccountId,
	channel_id: u64,
) -> PolkadotAccountId {
	let payload_hash = channel_id_to_layers(channel_id)
		.into_iter()
		// Reverse the layers because execution order of the address derivation is inside-out.
		.rev()
		.fold(*master_account.aliased_ref(), calculate_derived_address_utility);

	PolkadotAccountId::from_aliased(payload_hash)
}

#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Copy, Clone, Eq, PartialEq, TypeInfo)]
pub struct AssethubChargeAssetTxPayment {
	#[codec(compact)]
	tip: u128,
	asset_id: Option<u32>,
}

#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Copy, Clone, Eq, PartialEq, TypeInfo)]
pub struct AssethubSignedExtra(
	pub  (
		(),
		(),
		(),
		(),
		PolkadotCheckMortality,
		PolkadotCheckNonce,
		(),
		AssethubChargeAssetTxPayment,
		polkadot_sdk_types::CheckMetadataHash,
		(), // EthSetOrigin
		(), // StorageWeightReclaim
	),
);

/// Dummy implementation of TransactionExtension for PolkadotSignedExtra.
///
/// The dummy implementation is required to satisfy trait bounds on [SignedPayload].
impl TransactionExtension<AssethubRuntimeCall> for AssethubSignedExtra {
	const IDENTIFIER: &'static str = "AssethubSignedExtra";

	type Pre = ();
	type Val = ();
	type Implicit = (
		(),
		PolkadotSpecVersion,
		PolkadotTransactionVersion,
		PolkadotHash,
		PolkadotHash,
		(),
		(),
		(),
		polkadot_sdk_types::MetadataHash,
	);

	fn implicit(&self) -> Result<Self::Implicit, TransactionValidityError> {
		Ok((
			(),
			0,
			0,
			H256([0; 32]),
			H256([0; 32]),
			(),
			(),
			(),
			polkadot_sdk_types::MetadataHash::None,
		))
	}
	fn validate(
		&self,
		_origin: DispatchOriginOf<AssethubRuntimeCall>,
		_call: &AssethubRuntimeCall,
		_info: &DispatchInfoOf<AssethubRuntimeCall>,
		_len: usize,
		_self_implicit: Self::Implicit,
		_inherited_implication: &impl Implication,
		_source: TransactionSource,
	) -> ValidateResult<Self::Val, AssethubRuntimeCall> {
		Err(TransactionValidityError::Unknown(UnknownTransaction::Custom(0xcf)))
	}
	fn weight(&self, _call: &AssethubRuntimeCall) -> sp_runtime::Weight {
		Default::default()
	}
	fn prepare(
		self,
		_val: Self::Val,
		_origin: &sp_runtime::traits::DispatchOriginOf<AssethubRuntimeCall>,
		_call: &AssethubRuntimeCall,
		_info: &DispatchInfoOf<AssethubRuntimeCall>,
		_len: usize,
	) -> Result<Self::Pre, TransactionValidityError> {
		Err(TransactionValidityError::Unknown(UnknownTransaction::Custom(0xcf)))
	}
}

impl AssethubExtrinsicBuilder {
	pub fn new(
		replay_protection: PolkadotReplayProtection,
		extrinsic_call: AssethubRuntimeCall,
	) -> Self {
		Self { extrinsic_call, replay_protection, signer_and_signature: None }
	}

	pub fn signature(&self) -> Option<PolkadotSignature> {
		self.signer_and_signature.as_ref().map(|(_, signature)| signature.clone())
	}

	fn extra(&self) -> AssethubSignedExtra {
		// TODO: use chain data to estimate fees
		const TIP: PolkadotBalance = 0;
		AssethubSignedExtra((
			(),
			(),
			(),
			(),
			PolkadotCheckMortality(Era::Immortal),
			PolkadotCheckNonce(self.replay_protection.nonce),
			(),
			AssethubChargeAssetTxPayment { tip: TIP, asset_id: None },
			polkadot_sdk_types::CheckMetadataHash::default(),
			(),
			(),
		))
	}

	pub fn get_signature_payload(
		&self,
		spec_version: u32,
		transaction_version: u32,
	) -> <<Assethub as Chain>::ChainCrypto as ChainCrypto>::Payload {
		EncodedPolkadotPayload(
			AssethubPayload::from_raw(
				self.extrinsic_call.clone(),
				self.extra(),
				(
					(),
					spec_version,
					transaction_version,
					self.replay_protection.genesis_hash,
					self.replay_protection.genesis_hash,
					(),
					(),
					(),
					None,
				),
			)
			.encode(),
		)
	}

	pub fn insert_signer_and_signature(
		&mut self,
		signer: PolkadotAccountId,
		signature: PolkadotSignature,
	) {
		self.signer_and_signature.replace((signer, signature));
	}

	pub fn get_signed_unchecked_extrinsic(&self) -> Option<AssethubUncheckedExtrinsic> {
		self.signer_and_signature.as_ref().map(|(signer, signature)| {
			AssethubUncheckedExtrinsic::new_signed(
				self.extrinsic_call.clone(),
				*signer,
				signature.clone(),
				self.extra(),
			)
		})
	}

	pub fn is_signed(&self) -> bool {
		self.signer_and_signature.is_some()
	}

	pub fn refresh_replay_protection(&mut self, replay_protection: PolkadotReplayProtection) {
		self.signer_and_signature = None;
		self.replay_protection = replay_protection;
	}
}

#[derive(
	Clone,
	Encode,
	Decode,
	DecodeWithMemTracking,
	MaxEncodedLen,
	TypeInfo,
	Debug,
	PartialEq,
	Eq,
	PartialOrd,
	Ord,
	Serialize,
	Deserialize,
)]
pub struct AssethubTrackedData {
	pub median_tip: PolkadotBalance,
	pub runtime_version: RuntimeVersion,
}

impl Default for AssethubTrackedData {
	#[track_caller]
	fn default() -> Self {
		frame_support::print("You should not use the default chain tracking, as it's meaningless.");

		AssethubTrackedData { median_tip: Default::default(), runtime_version: Default::default() }
	}
}

impl FeeEstimationApi<Assethub> for AssethubTrackedData {
	fn estimate_fee(
		&self,
		_asset: <Assethub as Chain>::ChainAsset,
		ingress_or_egress: IngressOrEgress,
	) -> <Assethub as Chain>::ChainAmount {
		match ingress_or_egress {
			IngressOrEgress::IngressDepositChannel => {
				use fee_constants::fetch::*;
				self.median_tip + fetch::EXTRINSIC_FEE
			},
			IngressOrEgress::IngressVaultSwap => {
				log_or_panic!("Tried to get IngressVaultSwap fees for Assethub, but vault swaps are not supported.");
				0
			},
			IngressOrEgress::Egress => {
				use fee_constants::transfer::*;
				self.median_tip + transfer::EXTRINSIC_FEE
			},
			IngressOrEgress::EgressCcm { gas_budget: _, message_length } => {
				// Estimated on Assethub
				const ESTIMATED_FEE_PER_BYTE: u128 = 200 * fee_constants::MICRO_DOT;
				let payload_len_fee: u128 =
					ESTIMATED_FEE_PER_BYTE.saturating_mul(message_length as u128);
				const CCM_CORE_FEE: u128 = 10 * fee_constants::MILLI_DOT;
				self.median_tip + CCM_CORE_FEE + payload_len_fee
			},
		}
	}
}

impl FeeRefundCalculator<Assethub> for PolkadotTransactionData {
	fn return_fee_refund(
		&self,
		fee_paid: <Assethub as Chain>::TransactionFee,
	) -> <Assethub as Chain>::ChainAmount {
		fee_paid
	}
}

/// The Assethub Runtime type that is expected by the assethub runtime.
///
/// NOTE: Never decode this directly from untrusted input, it contains nested calls.
#[expect(clippy::large_enum_variant)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum AssethubRuntimeCall {
	#[codec(index = 0u8)]
	System(SystemCall),
	#[codec(index = 10u8)]
	Balances(BalancesCall),
	#[codec(index = 31u8)]
	PolkadotXcm(XcmCall),
	#[codec(index = 40u8)]
	Utility(UtilityCall),
	#[codec(index = 42u8)]
	Proxy(ProxyCall),
	#[codec(index = 50u8)]
	Assets(AssetsCall),
}

/// Dummy implementation of the Dispatchable trait for AssethubRuntimeCall.
///
/// We never actually dispatch these calls, but we need to implement the trait
/// to satify trait requirements on TransactionExtension and SignedPayload.
impl Dispatchable for AssethubRuntimeCall {
	type RuntimeOrigin = ();
	type Config = ();
	type Info = ();
	type PostInfo = ();

	fn dispatch(
		self,
		_origin: Self::RuntimeOrigin,
	) -> sp_runtime::DispatchResultWithInfo<Self::PostInfo> {
		Ok(())
	}
}

#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum SystemCall {}

#[expect(non_camel_case_types)]
#[expect(clippy::large_enum_variant)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum XcmCall {
	#[codec(index = 1u8)]
	teleport_assets {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		beneficiary: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		fee_asset_item: u32,
	},
	#[codec(index = 2u8)]
	reserve_transfer_assets {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		beneficiary: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		fee_asset_item: u32,
	},
	#[codec(index = 8u8)]
	limited_reserve_transfer_assets {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		beneficiary: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		fee_asset_item: u32,
		#[expect(missing_docs)]
		weight_limit: xcm_types::hub_runtime_types::xcm::v3::WeightLimit,
	},
	#[codec(index = 9u8)]
	limited_teleport_assets {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		beneficiary: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		fee_asset_item: u32,
		#[expect(missing_docs)]
		weight_limit: xcm_types::hub_runtime_types::xcm::v3::WeightLimit,
	},
	#[codec(index = 11u8)]
	transfer_assets {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		beneficiary: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		fee_asset_item: u32,
		#[expect(missing_docs)]
		weight_limit: xcm_types::hub_runtime_types::xcm::v3::WeightLimit,
	},
	#[codec(index = 13u8)]
	transfer_assets_using_type_and_then {
		#[expect(missing_docs)]
		dest: xcm_types::hub_runtime_types::xcm::VersionedLocation,
		#[expect(missing_docs)]
		assets: xcm_types::hub_runtime_types::xcm::VersionedAssets,
		#[expect(missing_docs)]
		assets_transfer_type: api::TransferType,
		#[expect(missing_docs)]
		remote_fees_id: xcm_types::hub_runtime_types::xcm::VersionedAssetId,
		#[expect(missing_docs)]
		fees_transfer_type: api::TransferType,
		#[expect(missing_docs)]
		custom_xcm_on_dest: xcm_types::hub_runtime_types::xcm::VersionedXcm,
		#[expect(missing_docs)]
		weight_limit: xcm_types::hub_runtime_types::xcm::v3::WeightLimit,
	},
}

#[expect(non_camel_case_types)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum BalancesCall {
	/// Transfer some liquid free balance to another account.
	///
	/// `transfer_allow_death` will set the `FreeBalance` of the sender and receiver.
	/// If the sender's account is below the existential deposit as a result
	/// of the transfer, the account will be reaped.
	///
	/// The dispatch origin for this call must be `Signed` by the transactor.
	#[codec(index = 0u8)]
	transfer_allow_death {
		#[expect(missing_docs)]
		dest: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		#[codec(compact)]
		value: PolkadotBalance,
	},
	/// Transfer the entire transferable balance from the caller account.
	///
	/// NOTE: This function only attempts to transfer _transferable_ balances. This means that
	/// any locked, reserved, or existential deposits (when `keep_alive` is `true`), will not be
	/// transferred by this function. To ensure that this function results in a killed account,
	/// you might need to prepare the account by removing any reference counters, storage
	/// deposits, etc...
	///
	/// The dispatch origin of this call must be Signed.
	///
	/// - `dest`: The recipient of the transfer.
	/// - `keep_alive`: A boolean to determine if the `transfer_all` operation should send all of
	///   the funds the account has, causing the sender account to be killed (false), or transfer
	///   everything except at least the existential deposit, which will guarantee to keep the
	///   sender account alive (true). # <weight>
	/// - O(1). Just like transfer, but reading the user's transferable balance first. #</weight>
	#[codec(index = 4u8)]
	transfer_all {
		#[expect(missing_docs)]
		dest: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		keep_alive: bool,
	},
}

#[expect(non_camel_case_types)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum UtilityCall {
	/// Send a batch of dispatch calls.
	///
	/// May be called from any origin.
	///
	/// - `calls`: The calls to be dispatched from the same origin. The number of call must not
	///   exceed the constant: `batched_calls_limit` (available in constant metadata).
	///
	/// If origin is root then call are dispatch without checking origin filter. (This includes
	/// bypassing `frame_system::Config::BaseCallFilter`).
	///
	/// # <weight>
	/// - Complexity: O(C) where C is the number of calls to be batched.
	/// # </weight>
	///
	/// This will return `Ok` in all circumstances. To determine the success of the batch, an
	/// event is deposited. If a call failed and the batch was interrupted, then the
	/// `BatchInterrupted` event is deposited, along with the number of successful calls made
	/// and the error of the failed call. If all were successful, then the `BatchCompleted`
	/// event is deposited.
	#[codec(index = 0u8)]
	batch {
		#[expect(missing_docs)]
		calls: Vec<AssethubRuntimeCall>,
	},
	/// Send a call through an indexed pseudonym of the sender.
	///
	/// Filter from origin are passed along. The call will be dispatched with an origin which
	/// use the same filter as the origin of this call.
	///
	/// NOTE: If you need to ensure that any account-based filtering is not honored (i.e.
	/// because you expect `proxy` to have been used prior in the call stack and you do not want
	/// the call restrictions to apply to any sub-accounts), then use `as_multi_threshold_1`
	/// in the Multisig pallet instead.
	///
	/// NOTE: Prior to version *12, this was called `as_limited_sub`.
	///
	/// The dispatch origin for this call must be _Signed_.
	#[codec(index = 1u8)]
	as_derivative {
		#[expect(missing_docs)]
		index: u16,
		#[expect(missing_docs)]
		call: Box<AssethubRuntimeCall>,
	},
	/// Send a batch of dispatch calls and atomically execute them.
	/// The whole transaction will rollback and fail if any of the calls failed.
	///
	/// May be called from any origin.
	///
	/// - `calls`: The calls to be dispatched from the same origin. The number of call must not
	///   exceed the constant: `batched_calls_limit` (available in constant metadata).
	///
	/// If origin is root then call are dispatch without checking origin filter. (This includes
	/// bypassing `frame_system::Config::BaseCallFilter`).
	///
	/// # <weight>
	/// - Complexity: O(C) where C is the number of calls to be batched.
	/// # </weight>
	#[codec(index = 2u8)]
	batch_all {
		#[expect(missing_docs)]
		calls: Vec<AssethubRuntimeCall>,
	},
	/// Send a batch of dispatch calls.
	/// Unlike `batch`, it allows errors and won't interrupt.
	///
	/// May be called from any origin.
	///
	/// - `calls`: The calls to be dispatched from the same origin. The number of call must not
	///   exceed the constant: `batched_calls_limit` (available in constant metadata).
	///
	/// If origin is root then call are dispatch without checking origin filter. (This includes
	/// bypassing `frame_system::Config::BaseCallFilter`).
	///
	/// # <weight>
	/// - Complexity: O(C) where C is the number of calls to be batched.
	/// # </weight>
	#[codec(index = 4u8)]
	force_batch {
		#[expect(missing_docs)]
		calls: Vec<AssethubRuntimeCall>,
	},
}

#[expect(non_camel_case_types)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum ProxyCall {
	/// Dispatch the given `call` from an account that the sender is authorised for through
	/// `add_proxy`.
	///
	/// Removes any corresponding announcement(s).
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `real`: The account that the proxy will make a call on behalf of.
	/// - `force_proxy_type`: Specify the exact proxy type to be used and checked for this call.
	/// - `call`: The call to be made by the `real` account.
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	#[codec(index = 0u8)]
	proxy {
		#[expect(missing_docs)]
		real: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		force_proxy_type: Option<PolkadotProxyType>,
		#[expect(missing_docs)]
		call: Box<AssethubRuntimeCall>,
	},
	/// Register a proxy account for the sender that is able to make calls on its behalf.
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `proxy`: The account that the `caller` would like to make a proxy.
	/// - `proxy_type`: The permissions allowed for this proxy account.
	/// - `delay`: The announcement period required of the initial proxy. This will generally be
	///   set to zero.
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	#[codec(index = 1u8)]
	add_proxy {
		#[expect(missing_docs)]
		delegate: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		proxy_type: PolkadotProxyType,
		#[expect(missing_docs)]
		delay: PolkadotBlockNumber,
	},
	/// Unregister a proxy account for the sender.
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `proxy`: The account that the `caller` would like to remove as a proxy.
	/// - `proxy_type`: The permissions currently enabled for the removed proxy account.
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	#[codec(index = 2u8)]
	remove_proxy {
		#[expect(missing_docs)]
		delegate: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		proxy_type: PolkadotProxyType,
		#[expect(missing_docs)]
		delay: PolkadotBlockNumber,
	},
	/// Unregister all proxy accounts for the sender.
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// WARNING: This may be called on accounts created by `anonymous`, however if done, then
	/// the unreserved fees will be inaccessible. **All access to this account will be lost.**
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	#[codec(index = 3u8)]
	remove_proxies {},
	/// Spawn a fresh new account that is guaranteed to be otherwise inaccessible, and
	/// initialize it with a proxy of `proxy_type` for `origin` sender.
	///
	/// Requires a `Signed` origin.
	///
	/// - `proxy_type`: The type of the proxy that the sender will be registered as over the new
	///   account. This will almost always be the most permissive `ProxyType` possible to allow for
	///   maximum flexibility.
	/// - `index`: A disambiguation index, in case this is called multiple times in the same
	///   transaction (e.g. with `utility::batch`). Unless you're using `batch` you probably just
	///   want to use `0`.
	/// - `delay`: The announcement period required of the initial proxy. Will generally be zero.
	///
	/// Fails with `Duplicate` if this has already been called in this transaction, from the same
	/// sender, with the same parameters.
	///
	/// Fails if there are insufficient funds to pay for deposit.
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	/// TODO: Might be over counting 1 read
	#[codec(index = 4u8)]
	create_pure {
		#[expect(missing_docs)]
		proxy_type: PolkadotProxyType,
		#[expect(missing_docs)]
		delay: PolkadotBlockNumber,
		#[expect(missing_docs)]
		index: u16,
	},
	/// Removes a previously spawned anonymous proxy.
	///
	/// WARNING: **All access to this account will be lost.** Any funds held in it will be
	/// inaccessible.
	///
	/// Requires a `Signed` origin, and the sender account must have been created by a call to
	/// `anonymous` with corresponding parameters.
	///
	/// - `spawner`: The account that originally called `anonymous` to create this account.
	/// - `index`: The disambiguation index originally passed to `anonymous`. Probably `0`.
	/// - `proxy_type`: The proxy type originally passed to `anonymous`.
	/// - `height`: The height of the chain when the call to `anonymous` was processed.
	/// - `ext_index`: The extrinsic index in which the call to `anonymous` was processed.
	///
	/// Fails with `NoPermission` in case the caller is not a previously created anonymous
	/// account whose `anonymous` call has corresponding parameters.
	///
	/// # <weight>
	/// Weight is a function of the number of proxies the user has (P).
	/// # </weight>
	#[codec(index = 5u8)]
	kill_pure {
		#[expect(missing_docs)]
		spawner: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		proxy_type: PolkadotProxyType,
		#[expect(missing_docs)]
		index: u16,
		#[expect(missing_docs)]
		#[codec(compact)]
		height: PolkadotBlockNumber,
		#[expect(missing_docs)]
		#[codec(compact)]
		ext_index: u32,
	},
	/// Publish the hash of a proxy-call that will be made in the future.
	///
	/// This must be called some number of blocks before the corresponding `proxy` is attempted
	/// if the delay associated with the proxy relationship is greater than zero.
	///
	/// No more than `MaxPending` announcements may be made at any one time.
	///
	/// This will take a deposit of `AnnouncementDepositFactor` as well as
	/// `AnnouncementDepositBase` if there are no other pending announcements.
	///
	/// The dispatch origin for this call must be _Signed_ and a proxy of `real`.
	///
	/// Parameters:
	/// - `real`: The account that the proxy will make a call on behalf of.
	/// - `call_hash`: The hash of the call to be made by the `real` account.
	///
	/// # <weight>
	/// Weight is a function of:
	/// - A: the number of announcements made.
	/// - P: the number of proxies the user has.
	/// # </weight>
	#[codec(index = 6u8)]
	announce {
		#[expect(missing_docs)]
		real: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		call_hash: PolkadotCallHash,
	},
	/// Remove a given announcement.
	///
	/// May be called by a proxy account to remove a call they previously announced and return
	/// the deposit.
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `real`: The account that the proxy will make a call on behalf of.
	/// - `call_hash`: The hash of the call to be made by the `real` account.
	///
	/// # <weight>
	/// Weight is a function of:
	/// - A: the number of announcements made.
	/// - P: the number of proxies the user has.
	/// # </weight>
	#[codec(index = 7u8)]
	remove_announcement {
		#[expect(missing_docs)]
		real: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		call_hash: PolkadotCallHash,
	},
	/// Remove the given announcement of a delegate.
	///
	/// May be called by a target (proxied) account to remove a call that one of their delegates
	/// (`delegate`) has announced they want to execute. The deposit is returned.
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `delegate`: The account that previously announced the call.
	/// - `call_hash`: The hash of the call to be made.
	///
	/// # <weight>
	/// Weight is a function of:
	/// - A: the number of announcements made.
	/// - P: the number of proxies the user has.
	/// # </weight>
	#[codec(index = 8u8)]
	reject_announcement {
		#[expect(missing_docs)]
		delegate: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		call_hash: PolkadotCallHash,
	},
	/// Dispatch the given `call` from an account that the sender is authorized for through
	/// `add_proxy`.
	///
	/// Removes any corresponding announcement(s).
	///
	/// The dispatch origin for this call must be _Signed_.
	///
	/// Parameters:
	/// - `real`: The account that the proxy will make a call on behalf of.
	/// - `force_proxy_type`: Specify the exact proxy type to be used and checked for this call.
	/// - `call`: The call to be made by the `real` account.
	///
	/// # <weight>
	/// Weight is a function of:
	/// - A: the number of announcements made.
	/// - P: the number of proxies the user has.
	/// # </weight>
	#[codec(index = 9u8)]
	proxy_announced {
		#[expect(missing_docs)]
		delegate: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		real: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		force_proxy_type: Option<PolkadotProxyType>,
		#[expect(missing_docs)]
		call: Box<AssethubRuntimeCall>,
	},
}

#[expect(non_camel_case_types)]
#[derive(Debug, Encode, Decode, DecodeWithMemTracking, Clone, Eq, PartialEq, TypeInfo)]
pub enum AssetsCall {
	#[codec(index = 8u8)]
	transfer {
		#[expect(missing_docs)]
		#[codec(compact)]
		id: PolkadotIndex,
		#[expect(missing_docs)]
		dest: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		#[codec(compact)]
		value: PolkadotBalance,
	},
	#[codec(index = 32u8)]
	transfer_all {
		#[expect(missing_docs)]
		#[codec(compact)]
		id: PolkadotIndex,
		#[expect(missing_docs)]
		dest: PolkadotAccountIdLookup,
		#[expect(missing_docs)]
		keep_alive: bool,
	},
}

#[cfg(test)]
mod test {
	use crate::{
		dot::{PolkadotAccountId, RuntimeVersion},
		hub::{
			calculate_derived_address, ccm_account_id, channel_id_to_layers, FIRST_CCM_ACCOUNT_ID,
		},
	};
	use codec::{Decode, Encode};
	use proptest::prelude::*;
	use sp_io::hashing::blake2_256;
	use sp_runtime::{traits::TrailingZeroInput, AccountId32};

	pub(crate) const TEST_RUNTIME_VERSION: RuntimeVersion =
		RuntimeVersion { spec_version: 1003004, transaction_version: 15 };

	#[test]
	fn derive_address() {
		let address = calculate_derived_address(
			PolkadotAccountId(sp_core::hex2array!(
				"690dc0d83d5c7d19cda8299412279fc519ad1872fdb0bf733b64d16333fb5463"
			)),
			1,
		);
		assert_eq!(
			address,
			PolkadotAccountId(sp_core::hex2array!(
				"19d0f04b6dd7a4d2f9338d99d9ddeb137275b4bdad8bacacc381a15769ace183"
			))
		);
	}

	// Used to simulate the assethub Utility::as_derivative call.
	enum Utility {
		AsDerivative { index: u16, call: Box<Self> },
		Return,
	}

	// Copied verbatim from FRAME utility pallet.
	fn derivative_account_id(who: AccountId32, index: u16) -> AccountId32 {
		let entropy = (b"modlpy/utilisuba", who, index).using_encoded(blake2_256);
		Decode::decode(&mut TrailingZeroInput::new(entropy.as_ref()))
			.expect("infinite length input; no invalid inputs for type; qed")
	}

	// Copied from implementation of as_derivative, with weight calculations and origin stripped
	// out.
	impl Utility {
		pub fn dispatch(self, account: AccountId32) -> AccountId32 {
			match self {
				Utility::AsDerivative { index, call } =>
					call.dispatch(derivative_account_id(account, index)),
				Utility::Return => account,
			}
		}
	}

	#[test]
	fn test_call_origin_equivalence() {
		let assethub_derived = Utility::AsDerivative {
			index: 0x0001,
			call: Box::new(Utility::AsDerivative {
				index: 0x0002,
				call: Box::new(Utility::AsDerivative {
					index: 0x0003,
					call: Box::new(Utility::AsDerivative {
						index: 0x0004,
						call: Box::new(Utility::Return),
					}),
				}),
			}),
		}
		.dispatch(AccountId32::new([1u8; 32]));
		let chainflip_derived = calculate_derived_address(
			PolkadotAccountId::from_aliased([1u8; 32]),
			0x0004_0003_0002_0001,
		);
		assert_eq!(assethub_derived, AccountId32::new(chainflip_derived.0));
	}

	/// Derivation indices from the vault down to the account.
	fn derivation_path(id: u64) -> Vec<u16> {
		channel_id_to_layers(id).into_iter().rev().collect()
	}

	const CCM_ACCOUNTS: u64 = u32::MAX as u64 + 1 - FIRST_CCM_ACCOUNT_ID;

	fn ccm_index() -> impl Strategy<Value = u64> {
		prop_oneof![0..=0x1_0001u64, CCM_ACCOUNTS - 0x1_0001..CCM_ACCOUNTS, 0..CCM_ACCOUNTS,]
	}

	fn deposit_channel_id() -> impl Strategy<Value = u64> {
		prop_oneof![
			0..=0x2_0001u64,
			FIRST_CCM_ACCOUNT_ID - 0x1_0001..FIRST_CCM_ACCOUNT_ID,
			0..FIRST_CCM_ACCOUNT_ID,
		]
	}

	proptest! {
		#[test]
		fn ccm_account_is_never_an_ancestor(
			ccm in ccm_index(),
			other_ccm in ccm_index(),
			channel_id in deposit_channel_id(),
			// Channels that share the low layer with the CCM account.
			high_layer in 0..FIRST_CCM_ACCOUNT_ID >> 16,
		) {
			let ccm_id = ccm_account_id(ccm).unwrap();
			let ccm_path = derivation_path(ccm_id);
			prop_assert_eq!(ccm_path.len(), 2);

			for id in [channel_id, high_layer << 16 | ccm_id & 0xffff] {
				prop_assert!(!derivation_path(id).starts_with(&ccm_path));
			}
			if other_ccm != ccm {
				let other_path = derivation_path(ccm_account_id(other_ccm).unwrap());
				prop_assert!(!other_path.starts_with(&ccm_path));
			}
		}
	}

	#[test]
	fn ccm_account_ids_are_bounded() {
		assert_eq!(ccm_account_id(0), Some(FIRST_CCM_ACCOUNT_ID));
		assert_eq!(ccm_account_id(CCM_ACCOUNTS - 1), Some(u32::MAX.into()));
		assert_eq!(ccm_account_id(CCM_ACCOUNTS), None);
		assert_eq!(ccm_account_id(u64::MAX), None);
	}
}
