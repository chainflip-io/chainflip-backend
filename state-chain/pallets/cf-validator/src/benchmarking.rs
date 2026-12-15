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

#![cfg(feature = "runtime-benchmarks")]

use super::*;

use pallet_cf_funding::Config as FundingConfig;
use pallet_cf_reputation::Config as ReputationConfig;
use pallet_session::Config as SessionConfig;

use cf_primitives::{AccountRole, AssetAmount};
use cf_traits::{
	AccountRoleRegistry, FundAccount, FundingSource, KeyRotationStatusOuter,
	LpRoleRequiredForDelegation, SafeMode, SetSafeMode,
};
use cf_utilities::assert_matches;
use frame_benchmarking::v2::*;
use frame_support::{
	assert_ok,
	sp_runtime::{Digest, DigestItem},
	storage_alias,
	traits::{OnNewAccount, UnfilteredDispatchable},
};
use frame_system::{pallet_prelude::OriginFor, Pallet as SystemPallet, RawOrigin};
use sp_application_crypto::RuntimeAppPublic;
use sp_consensus_grandpa::AuthoritySignature;
use sp_std::vec;

use delegation::{DelegationAcceptance, OperatorSettings};

mod p2p_crypto {
	use sp_application_crypto::{app_crypto, ed25519, KeyTypeId};
	pub const PEER_ID_KEY: KeyTypeId = KeyTypeId(*b"peer");
	app_crypto!(ed25519, PEER_ID_KEY);
}

// For accessing missed aura slot tracking.
#[storage_alias]
type LastSeenSlot = StorageValue<AuraSlotExtraction, u64>;

pub trait RuntimeConfig: Config + FundingConfig + SessionConfig + ReputationConfig {}

impl<T: Config + FundingConfig + SessionConfig + ReputationConfig> RuntimeConfig for T {}

pub fn bidder_set<T: Chainflip, Id: From<<T as frame_system::Config>::AccountId>, I: Into<u32>>(
	size: I,
	set_id: I,
) -> impl Iterator<Item = Id> {
	let set_id = set_id.into();
	(0..size.into())
		.map(move |i| account::<<T as frame_system::Config>::AccountId>("bidder", i, set_id).into())
}

fn fund_account<T: RuntimeConfig>(account: &T::AccountId, amount: AssetAmount) {
	pallet_cf_funding::Pallet::<T>::fund_account(
		account.clone(),
		amount.unique_saturated_into(),
		FundingSource::EthTransaction { tx_hash: Default::default(), funder: Default::default() },
	);
}

/// Initialises bidders for the auction by funding each one, registering session keys and peer ids
/// and submitting heartbeats.
pub fn init_bidders<T: RuntimeConfig>(n: u32, set_id: u32, flip_funded: u128) {
	for bidder in bidder_set::<T, <T as frame_system::Config>::AccountId, _>(n, set_id) {
		let bidder_origin: OriginFor<T> = RawOrigin::Signed(bidder.clone()).into();
		pallet_cf_funding::Pallet::<T>::fund_account(
			bidder.clone(),
			(flip_funded * FLIPPERINOS_PER_FLIP).unique_saturated_into(),
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		<T as frame_system::Config>::OnNewAccount::on_new_account(&bidder);
		assert_ok!(<T as Chainflip>::AccountRoleRegistry::register_as_validator(&bidder));
		assert_ok!(Pallet::<T>::start_bidding(bidder_origin.clone(),));

		let public_key: p2p_crypto::Public = RuntimeAppPublic::generate_pair(None);
		let signature = public_key.sign(&bidder.encode()).unwrap();
		assert_ok!(Pallet::<T>::register_peer_id(
			bidder_origin.clone(),
			public_key.clone().into(),
			1337,
			1u128,
			signature.into(),
		));

		// Reuse the random peer id for the session keys, we don't need real ones.
		let fake_key = public_key.to_raw_vec().repeat(4);
		assert_ok!(pallet_session::Pallet::<T>::set_keys(
			bidder_origin.clone(),
			// Public key is 32 bytes, we need 128 bytes.
			T::Keys::decode(&mut &fake_key[..]).unwrap(),
			vec![],
		));

		assert_ok!(pallet_cf_reputation::Pallet::<T>::heartbeat(bidder_origin.clone(),));
	}
}

pub fn try_start_keygen<T: RuntimeConfig>(
	primary_candidates: u32,
	secondary_candidates: u32,
	epoch: u32,
) {
	// Use an offset to ensure the candidate sets don't clash.
	const LARGE_OFFSET: u32 = 100;
	init_bidders::<T>(primary_candidates, epoch, 100_000u128);
	init_bidders::<T>(secondary_candidates, epoch + LARGE_OFFSET, 90_000u128);

	Pallet::<T>::start_keygen_attempt(RotationState::from_auction_outcome::<T>(AuctionOutcome {
		winners: bidder_set::<T, ValidatorIdOf<T>, _>(primary_candidates, epoch).collect(),
		bond: 100u32.into(),
	}))
	.unwrap();

	assert_matches!(CurrentRotationPhase::<T>::get(), RotationPhase::KeygensInProgress(..));
}

/// Registers a set of session keys for `account` and returns the GRANDPA key that is now
/// owned by it. This is required to satisfy the `key_owner` ownership check in the GRANDPA
/// vote delegation extrinsics.
fn register_grandpa_key<T: RuntimeConfig>(account: &T::AccountId) -> GrandpaAuthorityId {
	use frame_support::sp_runtime::traits::OpaqueKeys;

	let session_key: p2p_crypto::Public = RuntimeAppPublic::generate_pair(None);
	// Session keys are 128 bytes (four 32-byte keys); reuse the same key for all of them.
	let keys = T::Keys::decode(&mut &session_key.to_raw_vec().repeat(4)[..]).unwrap();
	assert_ok!(pallet_session::Pallet::<T>::set_keys(
		RawOrigin::Signed(account.clone()).into(),
		keys.clone(),
		vec![],
	));

	GrandpaAuthorityId::decode(&mut keys.get_raw(sp_consensus_grandpa::KEY_TYPE))
		.expect("GRANDPA key was just registered.")
}

/// Leaves room for one more entry, so that benchmarked inserts succeed against a full-size list.
fn fill_exceptions<T: Config>(operator: &T::AccountId) {
	let exceptions = (1..MAX_EXCEPTIONS_PER_OPERATOR)
		.map(|i| account::<T::AccountId>("exception", i, 0))
		.collect::<BTreeSet<_>>();
	Exceptions::<T>::insert(operator, BoundedBTreeSet::try_from(exceptions).unwrap());
}

/// Onboards `validator` under `operator` with everything deregistration has to undo: a bid, session
/// keys, a GRANDPA vote delegation and a peer id.
fn onboard_validator<T: RuntimeConfig>(operator: &T::AccountId, validator: &T::AccountId) {
	let origin: OriginFor<T> = RawOrigin::Signed(validator.clone()).into();
	frame_system::Pallet::<T>::inc_providers(validator);
	<T as frame_system::Config>::OnNewAccount::on_new_account(validator);
	assert_ok!(<T as Chainflip>::AccountRoleRegistry::register_as_validator(validator));
	OperatorChoice::<T>::insert(validator, operator);
	ManagedValidators::<T>::mutate(operator, |validators| validators.insert(validator.clone()));
	ActiveBidder::<T>::mutate(|bidders| bidders.insert(validator.clone()));

	assert_ok!(T::GrandpaDelegation::add_vote_delegation(
		register_grandpa_key::<T>(validator),
		RuntimeAppPublic::generate_pair(None),
	));

	let peer_id: p2p_crypto::Public = RuntimeAppPublic::generate_pair(None);
	let signature = peer_id.sign(&validator.encode()).unwrap();
	assert_ok!(Pallet::<T>::register_peer_id(
		origin,
		peer_id.into(),
		1337,
		1u128,
		signature.into()
	));
}

const OPERATOR_SETTINGS: OperatorSettings =
	OperatorSettings { fee_bps: 2500, delegation_acceptance: DelegationAcceptance::Allow };

#[benchmarks(where T: RuntimeConfig)]
mod benchmarks {
	use super::*;

	#[benchmark]
	fn update_pallet_config() {
		let parameters = SetSizeParameters { min_size: 150, max_size: 150, max_expansion: 150 };
		let call = Call::<T>::update_pallet_config {
			update: PalletConfigUpdate::AuctionParameters { parameters },
		};
		let o = T::EnsureGovernance::try_successful_origin().unwrap();

		#[block]
		{
			assert_ok!(call.dispatch_bypass_filter(o));
		}

		assert_eq!(Pallet::<T>::auction_parameters(), parameters)
	}

	#[benchmark]
	fn cfe_version() {
		let caller = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Validator,
		)
		.unwrap();

		let version = SemVer { major: 1, minor: 2, patch: 3 };

		#[extrinsic_call]
		cfe_version(RawOrigin::Signed(caller.clone()), version);

		let validator_id: ValidatorIdOf<T> = caller.into();
		assert_eq!(Pallet::<T>::node_cfe_version(validator_id), version)
	}

	#[benchmark]
	fn register_peer_id() {
		let caller = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Validator,
		)
		.unwrap();

		let pair: p2p_crypto::Public = RuntimeAppPublic::generate_pair(None);
		let signature: Ed25519Signature = pair.sign(&caller.encode()).unwrap().into();
		let public_key: Ed25519PublicKey = pair.into();

		#[extrinsic_call]
		register_peer_id(RawOrigin::Signed(caller.clone()), public_key, 0, 0, signature);

		assert!(MappedPeers::<T>::contains_key(public_key));
		assert!(AccountPeerMapping::<T>::contains_key(&caller));
	}

	#[benchmark]
	fn expire_epoch(a: Linear<3, 150>) {
		// a: the number bidders for a successful auction.

		const OLD_EPOCH: EpochIndex = 1;
		const EPOCH_TO_EXPIRE: EpochIndex = OLD_EPOCH + 1;

		let bond = T::Amount::from(1000u32);

		HistoricalBonds::<T>::insert(OLD_EPOCH, bond);
		HistoricalBonds::<T>::insert(EPOCH_TO_EXPIRE, bond);

		let authorities: Vec<_> = (0..a).map(|id| account("hello", id, id)).collect();

		HistoricalAuthorities::<T>::insert(OLD_EPOCH, authorities.clone());
		HistoricalAuthorities::<T>::insert(EPOCH_TO_EXPIRE, authorities.clone());
		for a in authorities {
			EpochHistory::<T>::activate_epoch(&a, OLD_EPOCH, bond);
			EpochHistory::<T>::activate_epoch(&a, EPOCH_TO_EXPIRE, bond);
		}

		// Ensure that we are expiring the expected number of authorities.
		assert_eq!(EpochHistory::<T>::epoch_authorities(EPOCH_TO_EXPIRE).len(), a as usize,);

		#[block]
		{
			Pallet::<T>::expire_epoch(EPOCH_TO_EXPIRE);
		}
	}

	#[benchmark]
	fn missed_authorship_slots(m: Linear<1, 10>) {
		// m: successive blocks missed.

		let last_slot = 1_000u64;

		SystemPallet::<T>::initialize(
			&(frame_system::Pallet::<T>::current_block_number() + One::one()),
			&SystemPallet::<T>::parent_hash(),
			&Digest { logs: vec![DigestItem::PreRuntime(*b"aura", last_slot.encode())] },
		);
		Pallet::<T>::on_initialize(1u32.into());
		assert_eq!(LastSeenSlot::get(), Some(last_slot));

		let expected_slot = last_slot + 1;
		SystemPallet::<T>::initialize(
			&(frame_system::Pallet::<T>::current_block_number() + One::one()),
			&SystemPallet::<T>::parent_hash(),
			&Digest {
				logs: vec![DigestItem::PreRuntime(*b"aura", (expected_slot + m as u64).encode())],
			},
		);

		#[block]
		{
			Pallet::<T>::punish_missed_authorship_slots();
		}

		assert_eq!(LastSeenSlot::get(), Some(expected_slot + m as u64));
	}

	/**** Rotation Benchmarks *** */

	/**** 1. RotationPhase::Idle *** */
	#[benchmark]
	fn rotation_phase_idle() {
		assert!(T::MissedAuthorshipSlots::missed_slots().is_empty());

		#[block]
		{
			Pallet::<T>::on_initialize(1u32.into());
		}

		assert_eq!(CurrentRotationPhase::<T>::get(), RotationPhase::Idle);
	}

	#[benchmark]
	fn start_authority_rotation(a: Linear<3, 400>) {
		// a = number of bidders.

		init_bidders::<T>(a, 1, 100_000u128);

		#[block]
		{
			Pallet::<T>::start_authority_rotation();
		}

		assert_matches!(CurrentRotationPhase::<T>::get(), RotationPhase::KeygensInProgress(..));
	}

	#[benchmark]
	fn start_authority_rotation_while_disabled_by_safe_mode() {
		<T as Config>::SafeMode::set_code_red();

		#[block]
		{
			Pallet::<T>::start_authority_rotation();
		}

		assert_eq!(<T as Config>::SafeMode::get(), PalletSafeMode::code_red());
		assert_eq!(CurrentRotationPhase::<T>::get(), RotationPhase::Idle);
	}

	/**** 2. RotationPhase::KeygensInProgress *** */
	#[benchmark]
	fn rotation_phase_keygen(a: Linear<3, 150>) {
		// a = authority set target size

		// Set up a vault rotation with a primary candidates and 50 auction losers (the losers just
		// have to be enough to fill up available secondary slots).
		try_start_keygen::<T>(a, 50, 1);

		// Simulate success.
		T::KeyRotator::set_status(AsyncResult::Ready(KeyRotationStatusOuter::KeygenComplete));

		// This assertion ensures we are using the correct weight parameter.
		assert_eq!(
			match CurrentRotationPhase::<T>::get() {
				RotationPhase::KeygensInProgress(rotation_state) =>
					Some(rotation_state.num_primary_candidates()),
				_ => None,
			}
			.expect("phase should be KeygensInProgress"),
			a,
			"Incorrect weight parameters."
		);

		#[block]
		{
			Pallet::<T>::on_initialize(1u32.into());
		}

		assert_matches!(
			CurrentRotationPhase::<T>::get(),
			RotationPhase::KeyHandoversInProgress(..)
		);
	}

	#[benchmark]
	fn rotation_phase_activating_keys(a: Linear<3, 150>) {
		// a = authority set target size

		try_start_keygen::<T>(a, 50, 1);

		let block = frame_system::Pallet::<T>::current_block_number();

		assert_matches!(CurrentRotationPhase::<T>::get(), RotationPhase::KeygensInProgress(..));

		T::KeyRotator::set_status(AsyncResult::Ready(KeyRotationStatusOuter::KeygenComplete));

		Pallet::<T>::on_initialize(block);

		assert_matches!(
			CurrentRotationPhase::<T>::get(),
			RotationPhase::KeyHandoversInProgress(..)
		);

		T::KeyRotator::set_status(AsyncResult::Ready(KeyRotationStatusOuter::KeyHandoverComplete));

		Pallet::<T>::on_initialize(block);

		T::KeyRotator::set_status(AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete));

		#[block]
		{
			Pallet::<T>::on_initialize(1u32.into());
		}

		assert_matches!(CurrentRotationPhase::<T>::get(), RotationPhase::NewKeysActivated(..));
	}

	#[benchmark]
	fn deregister_as_validator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();
		let caller = account::<T::AccountId>("validator", 0, 0);
		onboard_validator::<T>(&operator, &caller);

		#[extrinsic_call]
		deregister_as_validator(RawOrigin::Signed(caller.clone()));

		assert!(<T as Chainflip>::AccountRoleRegistry::ensure_validator(
			RawOrigin::Signed(caller).into()
		)
		.is_err());
	}

	#[benchmark]
	fn stop_bidding() {
		let caller: T::AccountId = whitelisted_caller();
		<T as frame_system::Config>::OnNewAccount::on_new_account(&caller);
		frame_system::Pallet::<T>::inc_providers(&caller);
		assert_ok!(T::AccountRoleRegistry::register_as_validator(&caller));
		ActiveBidder::<T>::set(BTreeSet::from([caller.clone()]));

		#[extrinsic_call]
		stop_bidding(RawOrigin::Signed(caller.clone()));

		assert!(!Pallet::<T>::is_bidding(&caller));
	}

	#[benchmark]
	fn start_bidding() {
		let caller: T::AccountId = whitelisted_caller();
		<T as frame_system::Config>::OnNewAccount::on_new_account(&caller);
		frame_system::Pallet::<T>::inc_providers(&caller);
		assert_ok!(T::AccountRoleRegistry::register_as_validator(&caller));
		ActiveBidder::<T>::set(Default::default());

		#[extrinsic_call]
		start_bidding(RawOrigin::Signed(caller.clone()));

		assert!(Pallet::<T>::is_bidding(&caller));
	}

	#[benchmark]
	fn set_validator_max_bid() {
		let caller: T::AccountId = whitelisted_caller();
		<T as frame_system::Config>::OnNewAccount::on_new_account(&caller);
		frame_system::Pallet::<T>::inc_providers(&caller);
		assert_ok!(T::AccountRoleRegistry::register_as_validator(&caller));
		fund_account::<T>(&caller, 100_000u128);

		#[extrinsic_call]
		set_validator_max_bid(RawOrigin::Signed(caller.clone()), Some(50_000u128.into()));

		assert_eq!(ValidatorMaxBid::<T>::get(caller), Some(50_000u128.into()));
	}
	// NOTE: Test suite not included due to missing Funding and Reputation pallet in `mock::Test`.

	#[benchmark]
	fn claim_validator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();

		// Only unregistered accounts can be claimed. The operator's limit check reads its full
		// list of managed validators.
		let validator = frame_benchmarking::account::<T::AccountId>("whitelisted_caller", 1, 0);
		frame_system::Pallet::<T>::inc_providers(&validator);
		<T as frame_system::Config>::OnNewAccount::on_new_account(&validator);
		ManagedValidators::<T>::insert(
			&operator,
			(1..delegation::MAX_VALIDATORS_PER_OPERATOR as u32)
				.map(|i| account::<T::AccountId>("validator", i, 0))
				.collect::<BTreeSet<_>>(),
		);

		#[extrinsic_call]
		claim_validator(RawOrigin::Signed(operator.clone()), validator.clone());

		assert!(!ClaimedValidators::<T>::get(validator).is_empty());
	}

	#[benchmark]
	fn accept_operator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();

		// An unregistered account is registered as a validator on acceptance, which is the
		// heavier path.
		let validator = frame_benchmarking::account::<T::AccountId>("whitelisted_caller", 1, 0);
		frame_system::Pallet::<T>::inc_providers(&validator);
		<T as frame_system::Config>::OnNewAccount::on_new_account(&validator);
		fund_account::<T>(&validator, MinimumValidatorStake::<T>::get().unique_saturated_into());

		ClaimedValidators::<T>::insert(validator.clone(), BTreeSet::from([operator.clone()]));

		#[extrinsic_call]
		accept_operator(RawOrigin::Signed(validator.clone()), operator.clone());

		assert!(OperatorChoice::<T>::get(&validator).is_some());
		assert_ok!(<T as Chainflip>::AccountRoleRegistry::ensure_validator(
			RawOrigin::Signed(validator).into()
		));
	}

	#[benchmark]
	fn remove_validator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();
		let validator = account::<T::AccountId>("validator", 0, 0);
		onboard_validator::<T>(&operator, &validator);

		#[extrinsic_call]
		remove_validator(RawOrigin::Signed(validator.clone()), validator.clone());

		assert!(OperatorChoice::<T>::get(&validator).is_none());
		assert!(<T as Chainflip>::AccountRoleRegistry::ensure_validator(
			RawOrigin::Signed(validator).into()
		)
		.is_err());
	}

	#[benchmark]
	fn update_operator_settings() {
		let caller = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();

		// Switching from Allow to Deny is the costly path: the old list is replaced by one holding
		// every current delegator, which we make as large as the bound allows.
		OperatorSettingsLookup::<T>::insert(&caller, OPERATOR_SETTINGS);
		fill_exceptions::<T>(&caller);
		for i in 0..MAX_EXCEPTIONS_PER_OPERATOR {
			DelegationChoice::<T>::insert(
				account::<T::AccountId>("delegator", i, 0),
				(caller.clone(), T::Amount::default()),
			);
		}
		let new_settings = OperatorSettings {
			fee_bps: OPERATOR_SETTINGS.fee_bps,
			delegation_acceptance: DelegationAcceptance::Deny,
		};

		#[extrinsic_call]
		update_operator_settings(RawOrigin::Signed(caller.clone()), new_settings.clone());

		assert_eq!(OperatorSettingsLookup::<T>::get(&caller), Some(new_settings));
		assert_eq!(Exceptions::<T>::get(&caller).len() as u32, MAX_EXCEPTIONS_PER_OPERATOR);
	}

	#[benchmark]
	fn block_delegator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();

		let account_id = whitelisted_caller();

		// Allow mode is the costlier path: it also has to check that the delegator exists.
		OperatorSettingsLookup::<T>::insert(&operator, OPERATOR_SETTINGS);
		fill_exceptions::<T>(&operator);

		#[extrinsic_call]
		block_delegator(RawOrigin::Signed(operator.clone()), account_id);

		assert_eq!(Exceptions::<T>::get(&operator).len() as u32, MAX_EXCEPTIONS_PER_OPERATOR);
	}

	#[benchmark]
	fn allow_delegator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();

		let account_id = whitelisted_caller();

		// Deny mode is the costlier path: it also has to check that the delegator exists.
		OperatorSettingsLookup::<T>::insert(
			&operator,
			OperatorSettings { fee_bps: 2500, delegation_acceptance: DelegationAcceptance::Deny },
		);
		fill_exceptions::<T>(&operator);

		#[extrinsic_call]
		allow_delegator(RawOrigin::Signed(operator.clone()), account_id);

		assert_eq!(Exceptions::<T>::get(&operator).len() as u32, MAX_EXCEPTIONS_PER_OPERATOR);
	}

	#[benchmark]
	fn register_operator() {
		let account_id: T::AccountId = whitelisted_caller();
		frame_system::Pallet::<T>::inc_providers(&account_id);
		<T as frame_system::Config>::OnNewAccount::on_new_account(&account_id);
		let call = Call::<T>::register_operator {
			account_id: account_id.clone(),
			settings: OPERATOR_SETTINGS,
			vanity_name: b"OP".to_vec().try_into().unwrap(),
		};
		let origin = T::EnsureGovernance::try_successful_origin().unwrap();

		#[block]
		{
			assert_ok!(call.dispatch_bypass_filter(origin));
		}

		assert_ok!(<T as Chainflip>::AccountRoleRegistry::ensure_operator(
			RawOrigin::Signed(account_id).into()
		));
	}

	#[benchmark]
	fn deregister_as_operator() {
		let operator = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Operator,
		)
		.unwrap();
		// Every managed validator is deregistered along with the operator.
		for i in 0..delegation::MAX_VALIDATORS_PER_OPERATOR as u32 {
			onboard_validator::<T>(&operator, &account::<T::AccountId>("validator", i, 0));
		}

		#[extrinsic_call]
		deregister_as_operator(RawOrigin::Signed(operator.clone()));

		assert!(!OperatorChoice::<T>::contains_key(account::<T::AccountId>("validator", 0, 0)));
		assert!(<T as Chainflip>::AccountRoleRegistry::ensure_operator(
			RawOrigin::Signed(operator).into()
		)
		.is_err());
	}

	#[benchmark]
	fn delegate() {
		let accounts = <T as Chainflip>::AccountRoleRegistry::generate_whitelisted_callers(vec![
			AccountRole::Operator,
			AccountRole::Unregistered,
		])
		.unwrap();
		let (operator, delegator) = (accounts[0].clone(), accounts[1].clone());

		fund_account::<T>(&delegator, 1000 * FLIPPERINOS_PER_FLIP);

		assert_ok!(Pallet::<T>::update_operator_settings(
			RawOrigin::Signed(operator.clone()).into(),
			OperatorSettings { fee_bps: 2500, delegation_acceptance: DelegationAcceptance::Allow }
		));
		fill_exceptions::<T>(&operator);
		// Worst case: the delegator is implicitly registered as a Liquidity Provider.
		T::LpRoleRequiredForDelegation::require();

		#[extrinsic_call]
		delegate(RawOrigin::Signed(delegator.clone()), operator.clone(), DelegationAmount::Max);

		assert!(DelegationChoice::<T>::get(delegator).is_some());
	}

	#[benchmark]
	fn undelegate() {
		let accounts = <T as Chainflip>::AccountRoleRegistry::generate_whitelisted_callers(vec![
			AccountRole::Operator,
			AccountRole::LiquidityProvider,
		])
		.unwrap();
		let (operator, delegator) = (accounts[0].clone(), accounts[1].clone());
		assert_ok!(Pallet::<T>::update_operator_settings(
			RawOrigin::Signed(operator.clone()).into(),
			OperatorSettings { fee_bps: 2500, delegation_acceptance: DelegationAcceptance::Allow }
		));

		fund_account::<T>(&delegator, 1000 * FLIPPERINOS_PER_FLIP);

		assert_ok!(Pallet::<T>::delegate(
			RawOrigin::Signed(delegator.clone()).into(),
			operator,
			DelegationAmount::Max
		));

		#[extrinsic_call]
		undelegate(RawOrigin::Signed(delegator.clone()), DelegationAmount::Max);

		assert!(DelegationChoice::<T>::get(&delegator).is_none());
	}

	#[benchmark]
	fn report_witnessing_task_restart() {
		let caller =
			T::AccountRoleRegistry::whitelisted_caller_with_role(AccountRole::Validator).unwrap();

		#[extrinsic_call]
		report_witnessing_task_restart(
			RawOrigin::Signed(caller),
			cf_primitives::WitnessingTaskName::Ethereum,
		);
	}

	#[benchmark]
	fn delegate_grandpa_vote() {
		let caller = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Validator,
		)
		.unwrap();

		let caller_grandpa_key = register_grandpa_key::<T>(&caller);

		// Generate a delegate key and a valid signature over the expected payload so the
		// benchmark exercises the (expensive) ed25519 verification path.
		let session_index = pallet_session::Pallet::<T>::current_index();
		let payload = (caller.clone(), session_index).encode();
		let delegate_key: GrandpaAuthorityId = RuntimeAppPublic::generate_pair(None);
		let proof: AuthoritySignature =
			delegate_key.sign(&payload).expect("Should be able to sign with generated key.");

		#[extrinsic_call]
		delegate_grandpa_vote(
			RawOrigin::Signed(caller),
			caller_grandpa_key.clone(),
			delegate_key,
			proof,
		);

		assert!(T::GrandpaDelegation::get_delegate(&caller_grandpa_key).is_some());
	}

	#[benchmark]
	fn revoke_grandpa_delegation() {
		let caller = <T as Chainflip>::AccountRoleRegistry::whitelisted_caller_with_role(
			AccountRole::Validator,
		)
		.unwrap();

		let caller_grandpa_key = register_grandpa_key::<T>(&caller);

		// Seed an existing delegation so the extrinsic exercises the removal path.
		let delegate_key: GrandpaAuthorityId = RuntimeAppPublic::generate_pair(None);
		assert_ok!(T::GrandpaDelegation::add_vote_delegation(
			caller_grandpa_key.clone(),
			delegate_key,
		));

		#[extrinsic_call]
		revoke_grandpa_delegation(RawOrigin::Signed(caller), caller_grandpa_key.clone());

		assert!(T::GrandpaDelegation::get_delegate(&caller_grandpa_key).is_none());
	}
}
