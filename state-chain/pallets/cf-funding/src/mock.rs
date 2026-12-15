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

use crate as pallet_cf_funding;
use crate::PalletSafeMode;
use cf_chains::{evm::EvmCrypto, ApiCall, Chain, ChainCrypto, Ethereum};
use cf_primitives::FlipBalance;
use cf_traits::{
	impl_mock_chainflip, impl_mock_runtime_safe_mode,
	mocks::{
		broadcaster::MockBroadcaster, flip_burn_info::MockFlipBurnOrMoveInfo,
		rewards_distribution::MockRewardsDistribution, time_source, waived_fees::WaivedFeesMock,
	},
	AccountRoleRegistry, RedemptionCheck,
};
use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use frame_support::{
	derive_impl,
	dispatch::{DispatchInfo, GetDispatchInfo},
	parameter_types,
	traits::UnfilteredDispatchable,
};
use scale_info::TypeInfo;
use sp_runtime::{traits::IdentityLookup, AccountId32, DispatchError, DispatchResult, Permill};
use std::{collections::HashMap, time::Duration};

// Use a realistic account id for compatibility with `RegisterRedemption`.
type AccountId = AccountId32;
type Block = frame_system::mocking::MockBlock<Test>;

// Configure a mock runtime to test the pallet.
frame_support::construct_runtime!(
	pub enum Test {
		System: frame_system,
		Flip: pallet_cf_flip,
		Funding: pallet_cf_funding,
	}
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig as frame_system::DefaultConfig)]
impl frame_system::Config for Test {
	type Block = Block;
	type AccountId = AccountId;
	type Lookup = IdentityLookup<Self::AccountId>;
}

impl_mock_chainflip!(Test);

parameter_types! {
	pub const BlocksPerDay: u64 = 14400;
}

impl pallet_cf_flip::Config for Test {
	type Balance = FlipBalance;
	type BlocksPerDay = BlocksPerDay;
	type WeightInfo = ();
	type WaivedFees = WaivedFeesMock<Self>;
	type RewardsDistribution = MockRewardsDistribution<Self>;
	type CallIndexer = ();
	type RuntimeHoldReason = ();
	type OnFeeRewardsActivationScheduled = ();
}

#[derive(
	Copy,
	Clone,
	Debug,
	Default,
	PartialEq,
	Eq,
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
	MaxEncodedLen,
)]
pub struct MockRegisterRedemption {
	pub amount: <Ethereum as Chain>::ChainAmount,
}

impl cf_chains::RegisterRedemption for MockRegisterRedemption {
	fn new_unsigned(
		_node_id: &[u8; 32],
		amount: u128,
		_address: &[u8; 20],
		_expiry: u64,
		_executor: Option<cf_chains::evm::Address>,
	) -> Self {
		Self { amount }
	}
}

impl ApiCall<EvmCrypto> for MockRegisterRedemption {
	fn threshold_signature_payload(
		&self,
	) -> <<Ethereum as Chain>::ChainCrypto as ChainCrypto>::Payload {
		unimplemented!()
	}

	fn signed(
		self,
		_threshold_signature: &<<Ethereum as Chain>::ChainCrypto as ChainCrypto>::ThresholdSignature,
		_signer: <<Ethereum as Chain>::ChainCrypto as ChainCrypto>::AggKey,
	) -> Self {
		unimplemented!()
	}

	fn chain_encoded(&self) -> Vec<u8> {
		unimplemented!()
	}

	fn is_signed(&self) -> bool {
		unimplemented!()
	}

	fn transaction_out_id(
		&self,
	) -> <<Ethereum as Chain>::ChainCrypto as ChainCrypto>::TransactionOutId {
		unimplemented!()
	}

	fn refresh_replay_protection(&mut self) {
		unimplemented!()
	}

	fn signer(&self) -> Option<<EvmCrypto as ChainCrypto>::AggKey> {
		unimplemented!()
	}
}

parameter_types! {
	pub static CanRedeem: HashMap<AccountId, bool> = HashMap::new();
	pub static RequiredStake: HashMap<AccountId, u128> = HashMap::new();
	pub static IsBiddingInCurrentAuction: bool = false;
}

pub const BIDDING_ERR: DispatchError =
	DispatchError::Other("The given validator is an active bidder");
pub struct MockRedemptionChecker;

impl RedemptionCheck for MockRedemptionChecker {
	type ValidatorId = AccountId;
	type Amount = u128;

	fn ensure_can_redeem_amount(
		validator_id: &Self::ValidatorId,
		_amount: Self::Amount,
	) -> DispatchResult {
		frame_support::ensure!(MockRedemptionChecker::is_unrestricted(validator_id), BIDDING_ERR);
		Ok(())
	}

	fn ensure_can_transfer(source: &Self::ValidatorId, dest: &Self::ValidatorId) -> DispatchResult {
		// Mirrors the validator-pallet impl: source's lock applies unless the
		// recipient shares it (so funds can't escape the lock by hopping).
		if MockRedemptionChecker::is_unrestricted(source) ||
			!MockRedemptionChecker::is_unrestricted(dest)
		{
			Ok(())
		} else {
			Err(BIDDING_ERR)
		}
	}

	fn required_stake(validator_id: &Self::ValidatorId) -> Self::Amount {
		RequiredStake::get().get(validator_id).copied().unwrap_or_default()
	}
}

impl MockRedemptionChecker {
	pub fn set_can_redeem(validator_id: AccountId, can_redeem: bool) {
		let mut can_redeem_map = CanRedeem::get();
		can_redeem_map.insert(validator_id, can_redeem);
		CanRedeem::set(can_redeem_map);
	}

	pub fn set_required_stake(validator_id: AccountId, amount: u128) {
		let mut map = RequiredStake::get();
		map.insert(validator_id, amount);
		RequiredStake::set(map);
	}

	fn is_unrestricted(validator_id: &AccountId) -> bool {
		*CanRedeem::get().get(validator_id).unwrap_or(&true)
	}
}

impl_mock_runtime_safe_mode! { funding: PalletSafeMode }

pub type MockFundingBroadcaster = MockBroadcaster<MockRegisterRedemption>;

//we define a variant here so that decoding can also fail. Empty type always successfully decodes.
#[derive(
	Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, Debug, Ord, PartialOrd,
)]
pub enum EmptyCall {
	Empty,
}
impl UnfilteredDispatchable for EmptyCall {
	type RuntimeOrigin = RuntimeOrigin;
	fn dispatch_bypass_filter(
		self,
		_origin: Self::RuntimeOrigin,
	) -> frame_support::dispatch::DispatchResultWithPostInfo {
		Ok(().into())
	}
}

impl GetDispatchInfo for EmptyCall {
	fn get_dispatch_info(&self) -> frame_support::dispatch::DispatchInfo {
		DispatchInfo::default()
	}
}

impl pallet_cf_funding::Config for Test {
	type TimeSource = time_source::Mock;
	type Flip = Flip;
	type WeightInfo = ();
	type FunderId = AccountId;
	type Broadcaster = MockFundingBroadcaster;
	type ThresholdCallable = RuntimeCall;
	type EnsureThresholdSigned = FailOnNoneOrigin<Self>;
	type RedemptionChecker = MockRedemptionChecker;
	type EthereumSCApi = EmptyCall;
	type SafeMode = MockRuntimeSafeMode;
	type RegisterRedemption = MockRegisterRedemption;
	type MoveFlipToGateway = MockFlipBurnOrMoveInfo;
}

pub const REDEMPTION_TTL_SECS: u64 = 10;

pub const ALICE: AccountId = AccountId32::new([0xa1; 32]);
pub const BOB: AccountId = AccountId32::new([0xb0; 32]);
// Used as genesis node for testing.
pub const CHARLIE: AccountId = AccountId32::new([0xc1; 32]);

pub const MIN_FUNDING: u128 = 10;
pub const REDEMPTION_TAX: u128 = MIN_FUNDING / 2;

cf_test_utilities::impl_test_helpers! {
	Test,
	RuntimeGenesisConfig {
		system: Default::default(),
		flip: FlipConfig { total_issuance: 1_000_000, daily_slashing_rate: Permill::from_perthousand(1)},
		funding: FundingConfig {
			genesis_accounts: vec![(CHARLIE, MIN_FUNDING)],
			redemption_tax: REDEMPTION_TAX,
			minimum_funding: MIN_FUNDING,
			redemption_ttl: Duration::from_secs(REDEMPTION_TTL_SECS),
		},
	},
	|| {
		<MockAccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_validator(&CHARLIE)
			.unwrap();
	}
}
