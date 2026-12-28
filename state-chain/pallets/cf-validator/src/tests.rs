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

#![cfg(test)]

use core::ops::Range;

use crate::{mock::*, Error, *};
use cf_test_utilities::{assert_event_sequence, last_event};
use cf_traits::{
	mocks::{
		bonding::MockBonderFor,
		cfe_interface_mock::{MockCfeEvent, MockCfeInterface},
		key_rotator::MockKeyRotatorA,
		minimum_funding::MockMinimumFundingProvider,
		reputation_resetter::MockReputationResetter,
	},
	AccountRoleRegistry, GetMinimumFunding, SafeMode, SetSafeMode,
};
use cf_utilities::{assert_matches, success_threshold_from_share_count};
use frame_support::{
	assert_noop, assert_ok,
	sp_runtime::traits::BadOrigin,
	traits::{HandleLifetime, OriginTrait},
};
use frame_system::RawOrigin;
use quickcheck::TestResult;
use quickcheck_macros::quickcheck;
use sp_runtime::testing::UintAuthorityId;
use sp_std::vec;

const NOBODY: u64 = 999; // Non-existent account for testing
const GENESIS_EPOCH: u32 = 1;

const OPERATOR_SETTINGS: OperatorSettings =
	OperatorSettings { fee_bps: 2500, delegation_acceptance: DelegationAcceptance::Allow };

fn vanity() -> VanityName {
	b"OPERATORS".to_vec().try_into().unwrap()
}

fn assert_epoch_index(n: EpochIndex) {
	assert_eq!(
		ValidatorPallet::epoch_index(),
		n,
		"we should be in epoch {n:?}. KeyRotator says {:?} / {:?}",
		CurrentRotationPhase::<Test>::get(),
		<Test as crate::Config>::KeyRotator::status()
	);
}

macro_rules! assert_rotation_phase_matches {
	($expected_phase: pat) => {
		assert!(
			matches!(CurrentRotationPhase::<Test>::get(), $expected_phase),
			"Expected {}, got {:?}",
			stringify!($expected_phase),
			CurrentRotationPhase::<Test>::get(),
		);
	};
}

macro_rules! assert_default_rotation_outcome {
	() => {
		assert_rotation_phase_matches!(RotationPhase::Idle);
		assert_epoch_index(GENESIS_EPOCH + 1);
		assert_eq!(Bond::<Test>::get(), EXPECTED_BOND, "bond should be updated");
		// Use BTreeSet to ignore ordering.
		assert_eq!(
			ValidatorPallet::current_authorities().into_iter().collect::<BTreeSet<u64>>(),
			WINNING_BIDS.into_iter().map(|bid| bid.bidder_id).collect::<BTreeSet<_>>()
		);
	};
}

#[track_caller]
fn assert_rotation_aborted() {
	assert_rotation_phase_matches!(RotationPhase::Idle);
	assert_eq!(<Test as Config>::KeyRotator::status(), AsyncResult::Void);
	assert_event_sequence!(
		Test,
		RuntimeEvent::ValidatorPallet(Event::RotationPhaseUpdated {
			new_phase: RotationPhase::Idle
		}),
		RuntimeEvent::ValidatorPallet(Event::RotationAborted)
	);
}

type Roles = <Test as Chainflip>::AccountRoleRegistry;

fn register_validator(account_id: ValidatorId) {
	assert_ok!(<Roles as AccountRoleRegistry<Test>>::register_as_validator(&account_id));
}

fn add_bids(bids: Vec<Bid<ValidatorId, Amount>>) {
	bids.into_iter().for_each(|bid| {
		MockFlip::credit_funds(&bid.bidder_id, bid.amount);
		// Some account might have already registered, so it's Ok if this fails.
		let _ = <Roles as AccountRoleRegistry<Test>>::register_as_validator(&bid.bidder_id);
		assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(bid.bidder_id)));
	})
}

/// Bidders managed by `operator`: claimed, accepted (which registers them) and then bidding.
/// Claims `validator` for `operator`, first creating the account as funding does in the runtime:
/// only existing accounts can be claimed.
fn claim_validator(operator: ValidatorId, validator: ValidatorId) -> DispatchResult {
	if !frame_system::Pallet::<Test>::account_exists(&validator) {
		frame_system::Pallet::<Test>::inc_providers(&validator);
	}
	ValidatorPallet::claim_validator(RuntimeOrigin::signed(operator), validator)
}

fn add_managed_bids(operator: ValidatorId, bids: Vec<Bid<ValidatorId, Amount>>) {
	for Bid { bidder_id, .. } in &bids {
		assert_ok!(claim_validator(operator, *bidder_id));
		assert_ok!(ValidatorPallet::accept_operator(RuntimeOrigin::signed(*bidder_id), operator));
	}
	add_bids(bids);
}

fn peer_key(seed: &str) -> sp_core::ed25519::Pair {
	sp_core::ed25519::Pair::from_legacy_string(seed, None)
}

fn register_peer(account_id: u64, key: &sp_core::ed25519::Pair, port: u16) -> DispatchResult {
	use sp_core::{Encode, Pair};
	ValidatorPallet::register_peer_id(
		RuntimeOrigin::signed(account_id),
		key.public(),
		port,
		10,
		key.sign(&account_id.encode()[..]),
	)
}

fn remove_bids(bidders: Vec<ValidatorId>) {
	bidders.into_iter().for_each(|bidder| {
		assert_ok!(ValidatorPallet::stop_bidding(RuntimeOrigin::signed(bidder)));
	})
}

fn set_default_test_bids() {
	add_bids([&WINNING_BIDS[..], &LOSING_BIDS[..], &[UNQUALIFIED_BID]].concat());
}

fn link_validators_to_operator(
	operator: ValidatorId,
	validators: impl IntoIterator<Item = ValidatorId>,
) {
	for validator in validators {
		// Genesis registers some of these as validators, but only unregistered accounts can be
		// claimed.
		if <Roles as AccountRoleRegistry<Test>>::has_account_role(
			&validator,
			AccountRole::Validator,
		) {
			assert_ok!(<Roles as AccountRoleRegistry<Test>>::deregister_as_validator(&validator));
		}
		assert_ok!(claim_validator(operator, validator));
		assert_ok!(ValidatorPallet::accept_operator(RuntimeOrigin::signed(validator), operator));
		assert_eq!(OperatorChoice::<Test>::get(validator), Some(operator));
	}
}

#[test]
fn changing_epoch_block_size() {
	new_test_ext().then_execute_with_checks(|| {
		assert_noop!(
			ValidatorPallet::update_pallet_config(
				RuntimeOrigin::root(),
				PalletConfigUpdate::EpochDuration { blocks: 0 }
			),
			Error::<Test>::InvalidEpochDuration
		);
		const UPDATE: PalletConfigUpdate = PalletConfigUpdate::EpochDuration { blocks: 100 };
		assert_ok!(ValidatorPallet::update_pallet_config(RuntimeOrigin::root(), UPDATE));
		assert_eq!(
			last_event::<Test>(),
			mock::RuntimeEvent::ValidatorPallet(Event::PalletConfigUpdated { update: UPDATE }),
		);
	});
}

#[test]
fn should_retry_rotation_until_success_with_failing_auctions() {
	new_test_ext()
		.execute_with(|| {
			// Stop all current bidders
			ValidatorPallet::get_active_bids().into_iter().for_each(|v| {
				assert_ok!(ValidatorPallet::stop_bidding(RuntimeOrigin::signed(v.bidder_id)));
			});
			assert_eq!(ValidatorPallet::get_active_bids().len(), 0);
		})
		// Move forward past the epoch boundary, the auction will be failing
		.then_advance_n_blocks_and_execute_with_checks(EPOCH_DURATION + 100, || {
			assert_epoch_index(GENESIS_EPOCH);
			assert_eq!(CurrentRotationPhase::<Test>::get(), RotationPhase::<Test>::Idle);

			set_default_test_bids();
		})
		// Now that we have bidders, we should succeed the auction, and complete the rotation
		.then_advance_n_blocks_and_execute_with_checks(1, || {
			assert_matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::<Test>::KeygensInProgress(..)
			);
			MockKeyRotatorA::keygen_success();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::<Test>::KeyHandoversInProgress(..)
			);
			MockKeyRotatorA::key_handover_success();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::<Test>::ActivatingKeys(..)
			);
			MockKeyRotatorA::keys_activated();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_default_rotation_outcome!();
		});
}

#[test]
fn should_be_unable_to_force_rotation_during_a_rotation() {
	new_test_ext().then_execute_with_checks(|| {
		set_default_test_bids();
		ValidatorPallet::start_authority_rotation();
		assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		assert_noop!(
			ValidatorPallet::force_rotation(RuntimeOrigin::root()),
			Error::<Test>::RotationInProgress
		);
	});
}

#[test]
fn should_rotate_when_forced() {
	new_test_ext().then_execute_with_checks(|| {
		set_default_test_bids();
		assert_noop!(
			ValidatorPallet::force_rotation(RuntimeOrigin::signed(ALICE)),
			sp_runtime::traits::BadOrigin
		);
		assert_ok!(ValidatorPallet::force_rotation(RuntimeOrigin::root()));
		assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		assert_noop!(
			ValidatorPallet::force_rotation(RuntimeOrigin::root()),
			Error::<Test>::RotationInProgress
		);
	});
}

#[test]
fn auction_winners_should_be_the_new_authorities_on_new_epoch() {
	let genesis_set = BTreeSet::from(GENESIS_AUTHORITIES);
	new_test_ext()
		.then_execute_with_checks(|| {
			assert_eq!(
				CurrentAuthorities::<Test>::get().into_iter().collect::<BTreeSet<u64>>(),
				genesis_set,
				"the current authorities should be the genesis authorities"
			);
			// Run to the epoch boundary.
			set_default_test_bids();
		})
		.then_advance_n_blocks_and_execute_with_checks(EPOCH_DURATION, || {
			assert_eq!(
				ValidatorPallet::current_authorities().into_iter().collect::<BTreeSet<u64>>(),
				genesis_set,
				"we should still be validating with the genesis authorities"
			);

			assert_rotation_phase_matches!(RotationPhase::<Test>::KeygensInProgress(..));
			MockKeyRotatorA::keygen_success();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_rotation_phase_matches!(RotationPhase::<Test>::KeyHandoversInProgress(..));
			MockKeyRotatorA::key_handover_success();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_rotation_phase_matches!(RotationPhase::<Test>::ActivatingKeys(..));

			MockKeyRotatorA::keys_activated();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_default_rotation_outcome!();
		});
}

#[test]
fn genesis() {
	new_test_ext().then_execute_with_checks(|| {
		assert_eq!(
			CurrentAuthorities::<Test>::get().into_iter().collect::<BTreeSet<u64>>(),
			BTreeSet::from(GENESIS_AUTHORITIES),
			"We should have a set of validators at genesis"
		);
		assert_eq!(Bond::<Test>::get(), GENESIS_BOND, "We should have a minimum bid at genesis");
		assert_epoch_index(GENESIS_EPOCH);

		// Genesis authorities are onboarded through their operator and have a snapshot for the
		// genesis epoch, as they would after an auction, so rewards and slashes are distributed
		// through their operator.
		for (operator, authority) in
			GENESIS_AUTHORITY_OPERATORS.into_iter().zip(GENESIS_AUTHORITIES)
		{
			assert_eq!(OperatorChoice::<Test>::get(authority), Some(operator));
			assert!(<Roles as AccountRoleRegistry<Test>>::has_account_role(
				&authority,
				AccountRole::Validator
			));
			assert_eq!(
				DelegationSnapshots::<Test>::get(GENESIS_EPOCH, operator),
				Some(DelegationSnapshot {
					operator,
					validators: BTreeMap::from([(authority, GENESIS_BOND)]),
					delegators: Default::default(),
					delegation_fee_bps: DEFAULT_MIN_OPERATOR_FEE,
				})
			);
			assert_eq!(ValidatorToOperator::<Test>::get(GENESIS_EPOCH, authority), Some(operator));
			assert_eq!(EpochHistory::<Test>::active_bond(&authority), GENESIS_BOND);
		}
	});
}

#[test]
fn send_cfe_version() {
	new_test_ext().then_execute_with_checks(|| {
		// We initially submit version
		let authority = GENESIS_AUTHORITIES[0];

		let version = SemVer { major: 4, ..Default::default() };
		assert_ok!(ValidatorPallet::cfe_version(RuntimeOrigin::signed(authority), version,));

		assert_eq!(
			last_event::<Test>(),
			mock::RuntimeEvent::ValidatorPallet(Event::CFEVersionUpdated {
				account_id: authority,
				old_version: SemVer::default(),
				new_version: version,
			}),
			"should emit event on updated version"
		);

		assert_eq!(
			version,
			ValidatorPallet::node_cfe_version(authority),
			"version should be stored"
		);

		// We submit a new version
		let new_version = SemVer { major: 5, ..Default::default() };
		assert_ok!(ValidatorPallet::cfe_version(RuntimeOrigin::signed(authority), new_version));

		assert_eq!(
			last_event::<Test>(),
			mock::RuntimeEvent::ValidatorPallet(Event::CFEVersionUpdated {
				account_id: authority,
				old_version: version,
				new_version,
			}),
			"should emit event on updated version"
		);

		assert_eq!(
			new_version,
			ValidatorPallet::node_cfe_version(authority),
			"new version should be stored"
		);

		// When we submit the same version we should see no `CFEVersionUpdated` event
		frame_system::Pallet::<Test>::reset_events();
		assert_ok!(ValidatorPallet::cfe_version(RuntimeOrigin::signed(authority), new_version));

		assert_eq!(
			0,
			frame_system::Pallet::<Test>::events().len(),
			"We should have no events of an update"
		);

		assert_eq!(
			new_version,
			ValidatorPallet::node_cfe_version(authority),
			"we should be still on the same new version"
		);
	});
}

#[test]
fn register_peer_id() {
	new_test_ext().then_execute_with_checks(|| {
		use sp_core::{Encode, Pair};

		register_validator(ALICE);
		register_validator(BOB);

		let alice_peer_keypair = sp_core::ed25519::Pair::from_legacy_string("alice", None);
		let alice_peer_public_key = alice_peer_keypair.public();

		// Don't allow invalid signatures
		assert_noop!(
			ValidatorPallet::register_peer_id(
				RuntimeOrigin::signed(ALICE),
				alice_peer_public_key,
				0,
				0,
				alice_peer_keypair.sign(&BOB.encode()[..]),
			),
			Error::<Test>::InvalidAccountPeerMappingSignature
		);

		// Non-overlapping peer ids and valid signatures
		assert_ok!(ValidatorPallet::register_peer_id(
			RuntimeOrigin::signed(ALICE),
			alice_peer_public_key,
			40044,
			10,
			alice_peer_keypair.sign(&ALICE.encode()[..]),
		));

		assert_eq!(
			MockCfeInterface::take_events(),
			vec![MockCfeEvent::PeerIdRegistered {
				account_id: ALICE,
				pubkey: alice_peer_public_key,
				port: 40044,
				ip: 10
			}],
			"should emit event on register peer id"
		);
		assert_eq!(ValidatorPallet::mapped_peer(&alice_peer_public_key), Some(()));
		assert_eq!(ValidatorPallet::node_peer_id(&ALICE), Some((alice_peer_public_key, 40044, 10)));

		// New mappings to overlapping peer id are disallowed
		assert_noop!(
			ValidatorPallet::register_peer_id(
				RuntimeOrigin::signed(BOB),
				alice_peer_public_key,
				0,
				0,
				alice_peer_keypair.sign(&BOB.encode()[..]),
			),
			Error::<Test>::AccountPeerMappingOverlap
		);

		// New authority mapping works
		let bob_peer_keypair = sp_core::ed25519::Pair::from_legacy_string("bob", None);
		let bob_peer_public_key = bob_peer_keypair.public();
		assert_ok!(ValidatorPallet::register_peer_id(
			RuntimeOrigin::signed(BOB),
			bob_peer_public_key,
			40043,
			11,
			bob_peer_keypair.sign(&BOB.encode()[..]),
		),);

		assert_eq!(
			MockCfeInterface::take_events(),
			vec![MockCfeEvent::PeerIdRegistered {
				account_id: BOB,
				pubkey: bob_peer_public_key,
				port: 40043,
				ip: 11
			}],
			"should emit event on register peer id"
		);
		assert_eq!(ValidatorPallet::mapped_peer(&bob_peer_public_key), Some(()));
		assert_eq!(ValidatorPallet::node_peer_id(&BOB), Some((bob_peer_public_key, 40043, 11)));

		// Changing existing mapping to overlapping peer id is disallowed
		assert_noop!(
			ValidatorPallet::register_peer_id(
				RuntimeOrigin::signed(BOB),
				alice_peer_public_key,
				0,
				0,
				alice_peer_keypair.sign(&BOB.encode()[..]),
			),
			Error::<Test>::AccountPeerMappingOverlap
		);

		let bob_peer_keypair = sp_core::ed25519::Pair::from_legacy_string("bob2", None);
		let bob_peer_public_key = bob_peer_keypair.public();

		// Changing to new peer id works
		assert_ok!(ValidatorPallet::register_peer_id(
			RuntimeOrigin::signed(BOB),
			bob_peer_public_key,
			40043,
			11,
			bob_peer_keypair.sign(&BOB.encode()[..]),
		));

		assert_eq!(
			MockCfeInterface::take_events(),
			vec![MockCfeEvent::PeerIdRegistered {
				account_id: BOB,
				pubkey: bob_peer_public_key,
				port: 40043,
				ip: 11
			}],
			"should emit event on register peer id"
		);
		assert_eq!(ValidatorPallet::mapped_peer(&bob_peer_public_key), Some(()));
		assert_eq!(ValidatorPallet::node_peer_id(&BOB), Some((bob_peer_public_key, 40043, 11)));

		// Updating only the ip address works
		assert_ok!(ValidatorPallet::register_peer_id(
			RuntimeOrigin::signed(BOB),
			bob_peer_public_key,
			40043,
			12,
			bob_peer_keypair.sign(&BOB.encode()[..]),
		));
		assert_eq!(ValidatorPallet::mapped_peer(&bob_peer_public_key), Some(()));
		assert_eq!(ValidatorPallet::node_peer_id(&BOB), Some((bob_peer_public_key, 40043, 12)));
	});
}

#[test]
fn rerun_auction_if_not_enough_participants() {
	new_test_ext()
		.execute_with(|| {
			// Un-qualify one of the auction winners
			// Change the auction parameters to simulate a shortage in available candidates
			set_default_test_bids();
			let num_bidders = ValidatorPallet::get_active_bids().len() as u32;

			assert_ok!(ValidatorPallet::update_pallet_config(
				RuntimeOrigin::root(),
				PalletConfigUpdate::AuctionParameters {
					parameters: SetSizeParameters {
						min_size: num_bidders + 1,
						max_size: 150,
						max_expansion: 150
					}
				}
			));
		})
		// Run to the epoch boundary
		.then_advance_n_blocks_and_execute_with_checks(EPOCH_DURATION, || {
			cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::RotationAborted,
			));
			// Assert that we still in the idle phase
			assert_rotation_phase_matches!(RotationPhase::<Test>::Idle);
			let num_bidders = ValidatorPallet::get_active_bids().len() as u32;
			assert_ok!(ValidatorPallet::update_pallet_config(
				RuntimeOrigin::root(),
				PalletConfigUpdate::AuctionParameters {
					parameters: SetSizeParameters {
						min_size: num_bidders - 1,
						max_size: 150,
						max_expansion: 150
					}
				}
			));
		})
		// Run to the next block - we expect and immediate retry
		.then_advance_n_blocks_and_execute_with_checks(1, || {
			// Expect a resolved auction and kicked-off keygen
			assert_rotation_phase_matches!(RotationPhase::<Test>::KeygensInProgress(..));
		});
}

#[test]
fn historical_epochs() {
	fn active_epochs(account: u64) -> Vec<EpochIndex> {
		HistoricalActiveEpochs::<Test>::get(account)
			.iter()
			.map(|(epoch, _)| *epoch)
			.collect()
	}
	new_test_ext().then_execute_with_checks(|| {
		// Activate an epoch for ALICE
		EpochHistory::<Test>::activate_epoch(&ALICE, 1, 10);
		// Expect the the epoch to be in the storage for ALICE
		assert!(active_epochs(ALICE).contains(&1));
		// Activate the next epoch
		EpochHistory::<Test>::activate_epoch(&ALICE, 2, 10);
		// Remove epoch 1 for ALICE
		EpochHistory::<Test>::deactivate_epoch(&ALICE, 1);
		// Expect the epoch to be removed
		assert!(!active_epochs(ALICE).contains(&1));
		// and epoch 2 still in storage
		assert!(active_epochs(ALICE).contains(&2));
		// Deactivate epoch 2
		EpochHistory::<Test>::deactivate_epoch(&ALICE, 2);
		// And expect the historical active epoch array for ALICE to be empty
		assert!(active_epochs(ALICE).is_empty());
	});
}

#[test]
fn expired_epoch_data_is_removed() {
	new_test_ext().then_execute_with_checks(|| {
		let delegator = 123u64;
		let operator = 456u64;
		let test_snapshot = DelegationSnapshot::<u64, u128> {
			operator,
			delegators: [(delegator, 50u128)].into_iter().collect(),
			validators: [(ALICE, 150u128)].into_iter().collect(),
			delegation_fee_bps: 250,
		};

		// Epoch 1
		EpochHistory::<Test>::activate_epoch(&ALICE, 1, 10);
		HistoricalAuthorities::<Test>::insert(1, Vec::from([ALICE]));
		HistoricalBonds::<Test>::insert(1, 10);
		test_snapshot.clone().register_for_epoch::<Test>(1);

		// Epoch 2
		EpochHistory::<Test>::activate_epoch(&ALICE, 2, 30);
		HistoricalAuthorities::<Test>::insert(2, Vec::from([ALICE]));
		HistoricalBonds::<Test>::insert(2, 30);
		test_snapshot.clone().register_for_epoch::<Test>(2);
		let authority_index = AuthorityIndex::<Test>::get(2, ALICE);

		// Expire
		ValidatorPallet::expire_epoch(1);

		// Epoch 3
		EpochHistory::<Test>::activate_epoch(&ALICE, 3, 20);
		HistoricalAuthorities::<Test>::insert(3, Vec::from([ALICE]));
		HistoricalBonds::<Test>::insert(3, 20);
		test_snapshot.clone().register_for_epoch::<Test>(3);

		// Expect epoch 1's data to be deleted
		assert!(AuthorityIndex::<Test>::try_get(1, ALICE).is_err());
		assert!(HistoricalAuthorities::<Test>::try_get(1).is_err());
		assert!(HistoricalBonds::<Test>::try_get(1).is_err());
		assert!(DelegationSnapshots::<Test>::get(1, operator).is_none());

		// Expect epoch 2's data to exist
		assert_eq!(AuthorityIndex::<Test>::get(2, ALICE), authority_index);
		assert_eq!(HistoricalAuthorities::<Test>::get(2), vec![ALICE]);
		assert_eq!(HistoricalBonds::<Test>::get(2), 30);
		assert!(DelegationSnapshots::<Test>::get(2, operator).is_some());

		// Expect epoch 3's data to exist
		assert!(DelegationSnapshots::<Test>::get(3, operator).is_some());
	});
}

#[test]
fn highest_bond() {
	new_test_ext().then_execute_with_checks(|| {
		// Epoch 1
		EpochHistory::<Test>::activate_epoch(&ALICE, 1, 10);
		HistoricalAuthorities::<Test>::insert(1, Vec::from([ALICE]));
		// Epoch 2
		EpochHistory::<Test>::activate_epoch(&ALICE, 2, 30);
		HistoricalAuthorities::<Test>::insert(2, Vec::from([ALICE]));
		// Epoch 3
		EpochHistory::<Test>::activate_epoch(&ALICE, 3, 20);
		HistoricalAuthorities::<Test>::insert(3, Vec::from([ALICE]));
		// Expect the bond of epoch 2
		assert_eq!(EpochHistory::<Test>::active_bond(&ALICE), 30);
		// Deactivate all epochs
		EpochHistory::<Test>::deactivate_epoch(&ALICE, 1);
		EpochHistory::<Test>::deactivate_epoch(&ALICE, 2);
		EpochHistory::<Test>::deactivate_epoch(&ALICE, 3);
		// Expect the bond to be zero if there is no epoch the node is active in
		assert_eq!(EpochHistory::<Test>::active_bond(&ALICE), 0);
	});
}

#[test]
fn test_missing_author_punishment() {
	let (expected_authority_index, authored_authority_index) = (1usize, 3usize);
	new_test_ext()
		.then_execute_with_checks(|| {
			// Use a large offset to ensure the modulo math selects the correct validators.
			let offset: u64 = GENESIS_AUTHORITIES.len() as u64 * 123456;
			MockMissedAuthorshipSlots::set(
				expected_authority_index as u64 + offset,
				authored_authority_index as u64 + offset,
			);
		})
		.then_advance_n_blocks_and_execute_with_checks(1, || {
			MockOffenceReporter::assert_reported(
				PalletOffence::MissedAuthorshipSlot,
				ValidatorPallet::current_authorities()
					.into_iter()
					.collect::<Vec<_>>()
					.get(expected_authority_index..authored_authority_index)
					.unwrap()
					.to_vec(),
			)
		});
}

#[test]
fn no_validator_rotation_when_disabled_by_safe_mode() {
	new_test_ext().then_execute_with_checks(|| {
		// Activate Safe Mode: CODE RED
		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		assert!(<MockRuntimeSafeMode as Get<PalletSafeMode>>::get() == PalletSafeMode::code_red());

		// Try to start a rotation.
		ValidatorPallet::start_authority_rotation();
		assert_rotation_phase_matches!(RotationPhase::Idle);
		assert_noop!(
			ValidatorPallet::force_rotation(RawOrigin::Root.into()),
			Error::<Test>::RotationsDisabled
		);
		assert_rotation_phase_matches!(RotationPhase::Idle);

		// Change safe mode to CODE GREEN
		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_green();
		assert!(
			<MockRuntimeSafeMode as Get<PalletSafeMode>>::get() == PalletSafeMode::code_green()
		);

		// Try to start a rotation.
		set_default_test_bids();
		ValidatorPallet::start_authority_rotation();
		assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
	});
}

#[test]
fn only_governance_can_force_rotation() {
	new_test_ext().then_execute_with_checks(|| {
		assert_noop!(
			ValidatorPallet::force_rotation(OriginTrait::none()),
			sp_runtime::traits::BadOrigin
		);
		assert_ok!(ValidatorPallet::force_rotation(RuntimeOrigin::root()));
	});
}

#[test]
fn test_reputation_is_reset_on_expired_epoch() {
	new_test_ext().execute_with(|| {
		assert!(!MockReputationResetter::<Test>::reputation_was_reset());

		ValidatorPallet::expire_epoch(ValidatorPallet::current_epoch());

		assert!(MockReputationResetter::<Test>::reputation_was_reset());
	});
}
#[test]
fn epoch_transition_hooks_straddle_the_epoch_increment() {
	new_test_ext().execute_with(|| {
		let old_epoch = ValidatorPallet::current_epoch();
		let _ = TestEpochTransitionHandler::take_hook_calls();

		ValidatorPallet::transition_to_next_epoch(vec![1, 2], 100);

		// `on_epoch_ending` must observe the ending epoch as current (reward distribution
		// relies on this), `on_new_epoch` the new one.
		assert_eq!(
			TestEpochTransitionHandler::take_hook_calls(),
			vec![
				(EpochTransitionHook::EpochEnding, old_epoch, old_epoch),
				(EpochTransitionHook::NewEpoch, old_epoch + 1, old_epoch + 1),
			]
		);
	});
}

#[cfg(test)]
mod bond_expiry {
	use super::*;

	#[test]
	fn increasing_bond() {
		new_test_ext().execute_with(|| {
			const BOND: u128 = 100;
			let initial_epoch = ValidatorPallet::current_epoch();
			ValidatorPallet::transition_to_next_epoch(vec![1, 2], BOND);
			assert_eq!(ValidatorPallet::bond(), BOND);

			// Ensure the new bond is set for each authority
			ValidatorPallet::current_authorities().iter().for_each(|account_id| {
				assert_eq!(MockBonderFor::<Test>::get_bond(account_id), BOND);
			});

			const NEXT_BOND: u128 = BOND + 1;
			ValidatorPallet::transition_to_next_epoch(vec![2, 3], NEXT_BOND);
			assert_eq!(ValidatorPallet::bond(), NEXT_BOND);

			ValidatorPallet::current_authorities().iter().for_each(|account_id| {
				assert_eq!(MockBonderFor::<Test>::get_bond(account_id), NEXT_BOND);
			});

			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&1)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 1]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&1), BOND);
			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&2)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 1, initial_epoch + 2]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&2), NEXT_BOND);
			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&3)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 2]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&3), NEXT_BOND);
		});
	}

	#[test]
	fn decreasing_bond() {
		new_test_ext().execute_with(|| {
			let initial_epoch = ValidatorPallet::current_epoch();
			const AUTHORITY_IN_BOTH_EPOCHS: u64 = 2;
			ValidatorPallet::transition_to_next_epoch(vec![1, AUTHORITY_IN_BOTH_EPOCHS], 100);
			assert_eq!(ValidatorPallet::bond(), 100);

			ValidatorPallet::current_authorities().iter().for_each(|account_id| {
				assert_eq!(MockBonderFor::<Test>::get_bond(account_id), 100);
			});

			ValidatorPallet::transition_to_next_epoch(vec![AUTHORITY_IN_BOTH_EPOCHS, 3], 99);
			assert_eq!(ValidatorPallet::bond(), 99);

			// Keeps the highest bond of all the epochs it's been active in
			assert_eq!(MockBonderFor::<Test>::get_bond(&AUTHORITY_IN_BOTH_EPOCHS), 100);
			// Uses the new bond
			assert_eq!(MockBonderFor::<Test>::get_bond(&3), 99);

			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&1)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 1]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&1), 100);
			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&2)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 1, initial_epoch + 2]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&2), 100);
			assert_eq!(
				EpochHistory::<Test>::active_epochs_for_authority(&3)
					.into_iter()
					.map(|(e, _)| e)
					.collect::<Vec<_>>(),
				[initial_epoch + 2]
			);
			assert_eq!(EpochHistory::<Test>::active_bond(&3), 99);
		});
	}

	#[test]
	fn every_managed_authority_is_bonded_at_least_the_epoch_bond() {
		// The operator's pool exceeds bond * n, so a greedy split would leave one authority
		// bonded at zero.
		const BOND: u128 = 50;
		const MANAGED: [u64; 3] = [100, 101, 102];
		const INDEPENDENT: u64 = 103;

		new_test_ext().execute_with(|| {
			DelegationSnapshot::<u64, u128> {
				operator: 1,
				validators: MANAGED.iter().map(|v| (*v, 100)).collect(),
				..Default::default()
			}
			.register_for_epoch::<Test>(ValidatorPallet::current_epoch() + 1);

			ValidatorPallet::transition_to_next_epoch(
				MANAGED.into_iter().chain([INDEPENDENT]).collect(),
				BOND,
			);

			for authority in MANAGED.into_iter().chain([INDEPENDENT]) {
				assert_eq!(EpochHistory::<Test>::active_bond(&authority), BOND);
			}
		});
	}
}

#[test]
fn auction_params_must_be_valid_when_set() {
	new_test_ext().then_execute_with_checks(|| {
		assert_noop!(
			ValidatorPallet::update_pallet_config(
				RuntimeOrigin::root(),
				PalletConfigUpdate::AuctionParameters { parameters: SetSizeParameters::default() }
			),
			Error::<Test>::InvalidAuctionParameters
		);

		assert_ok!(ValidatorPallet::update_pallet_config(
			RuntimeOrigin::root(),
			PalletConfigUpdate::AuctionParameters {
				parameters: SetSizeParameters { min_size: 3, max_size: 10, max_expansion: 10 }
			}
		));
		// Confirm we have an event
		assert_matches!(
			last_event::<Test>(),
			mock::RuntimeEvent::ValidatorPallet(Event::PalletConfigUpdated { .. }),
		);
	});
}

#[test]
fn registered_validators_must_retain_minimum_stake() {
	new_test_ext().then_execute_with_checks(|| {
		const ID: u64 = 42;
		assert_ok!(ValidatorPallet::update_pallet_config(
			RawOrigin::Root.into(),
			PalletConfigUpdate::MinimumValidatorStake { min_stake: 10_000 },
		));
		let min_stake = MinimumValidatorStake::<Test>::get();
		assert_eq!(min_stake, 10_000 * FLIPPERINOS_PER_FLIP);
		MockFlip::credit_funds(&ID, min_stake);

		assert_eq!(ValidatorPallet::required_stake(&ID), 0);
		register_validator(ID);
		assert_eq!(ValidatorPallet::required_stake(&ID), min_stake);
		assert_ok!(ValidatorPallet::deregister_as_validator(RuntimeOrigin::signed(ID)));
		assert_eq!(ValidatorPallet::required_stake(&ID), 0);
	});
}

const CANDIDATES: Range<u64> = 4..14;
const AUTHORITIES: Range<u64> = 0..10;

lazy_static::lazy_static! {
	/// How many candidates can fail without preventing us from re-trying keygen
	static ref MAX_ALLOWED_KEYGEN_OFFENDERS: usize = {

		let min_size = std::cmp::max(MIN_AUTHORITY_SIZE, (Percent::one() - DEFAULT_MAX_AUTHORITY_SET_CONTRACTION) * AUTHORITIES.count() as u32);

		CANDIDATES.count().checked_sub(min_size as usize).unwrap()
	};

	/// How many current authorities can fail to leave enough healthy ones to handover the key
	static ref MAX_ALLOWED_SHARING_OFFENDERS: usize = {
		let total = AUTHORITIES.count();
		let needed = success_threshold_from_share_count(total as u32);
		total.checked_sub(needed as usize).unwrap()
	};
}

fn failed_keygen_with_offenders(offenders: impl IntoIterator<Item = u64>) {
	AuctionParameters::<Test>::put(SetSizeParameters {
		min_size: MIN_AUTHORITY_SIZE,
		max_size: CANDIDATES.count() as u32,
		max_expansion: CANDIDATES.count() as u32,
	});
	ActiveBidder::<Test>::set(Default::default());

	for candidate in CANDIDATES {
		MockFlip::credit_funds(&candidate, 100);
		ActiveBidder::<Test>::mutate(|bidders| {
			bidders.insert(candidate);
		});
	}

	CurrentAuthorities::<Test>::set(AUTHORITIES.collect());
	CurrentRotationPhase::<Test>::put(RotationPhase::KeygensInProgress(
		RuntimeRotationState::<Test>::from_auction_outcome::<Test>(AuctionOutcome {
			winners: CANDIDATES.collect(),
			bond: Default::default(),
		}),
	));

	MockKeyRotatorA::failed(offenders);
	Pallet::<Test>::on_initialize(1);
}
#[cfg(test)]
mod keygen {

	use super::*;

	#[test]
	fn restarts_from_keygen_on_keygen_failure() {
		new_test_ext().execute_with(|| {
			// just one node failed
			failed_keygen_with_offenders(CANDIDATES.take(1));
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		});

		new_test_ext().execute_with(|| {
			// many nodes failed, but enough left to try to restart keygen
			failed_keygen_with_offenders(CANDIDATES.take(*MAX_ALLOWED_KEYGEN_OFFENDERS));
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		});
	}

	#[test]
	fn aborts_if_reauction_still_cannot_meet_min_size() {
		new_test_ext().execute_with(|| {
			// Re-auction runs, but with too many banned candidates we still abort.
			failed_keygen_with_offenders(CANDIDATES.take(*MAX_ALLOWED_KEYGEN_OFFENDERS + 1));
			assert_rotation_phase_matches!(RotationPhase::Idle);
			assert_eq!(<Test as Config>::KeyRotator::status(), AsyncResult::Void);
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			}));
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::RotationAborted))
			}));
		});
	}

	#[test]
	fn rotation_aborts_if_reauction_cannot_recover_after_large_failure() {
		new_test_ext().execute_with(|| {
			// Ban half of the candidates:
			let failing_count = CANDIDATES.count() / 2;
			let remaining_count = CANDIDATES.count() - failing_count;

			// We still have enough candidates according to auction resolver parameters:
			assert!(remaining_count > MIN_AUTHORITY_SIZE as usize);

			// Without a re-auction, authority count would drop too much compared to the previous
			// set:
			assert!(
				remaining_count <
					(Percent::one() - DEFAULT_MAX_AUTHORITY_SET_CONTRACTION) *
						AUTHORITIES.count()
			);

			failed_keygen_with_offenders(CANDIDATES.take(failing_count));
			assert_rotation_phase_matches!(RotationPhase::Idle);
			assert_eq!(<Test as Config>::KeyRotator::status(), AsyncResult::Void);
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			}));
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::RotationAborted))
			}));
		});
	}
}

#[cfg(test)]
mod key_handover {

	use super::*;

	fn failed_handover_with_offenders(offenders: impl IntoIterator<Item = u64>) {
		AuctionParameters::<Test>::put(SetSizeParameters {
			min_size: MIN_AUTHORITY_SIZE,
			max_size: CANDIDATES.count() as u32,
			max_expansion: CANDIDATES.count() as u32,
		});
		ActiveBidder::<Test>::set(Default::default());

		for candidate in CANDIDATES {
			MockFlip::credit_funds(&candidate, 100);
			ActiveBidder::<Test>::mutate(|bidders| {
				bidders.insert(candidate);
			});
		}

		CurrentAuthorities::<Test>::set(AUTHORITIES.collect());
		CurrentRotationPhase::<Test>::put(RotationPhase::KeygensInProgress(
			RuntimeRotationState::<Test>::from_auction_outcome::<Test>(AuctionOutcome {
				winners: CANDIDATES.collect(),
				bond: Default::default(),
			}),
		));
		MockKeyRotatorA::keygen_success();
		System::reset_events();
		Pallet::<Test>::on_initialize(1);

		assert_rotation_phase_matches!(RotationPhase::KeyHandoversInProgress(..));
		MockKeyRotatorA::failed(offenders);
		System::reset_events();
		Pallet::<Test>::on_initialize(2);
	}

	#[test]
	fn banned_nodes_persist() {
		let non_candidates = AUTHORITIES
			.collect::<BTreeSet<_>>()
			.difference(&CANDIDATES.collect())
			.copied()
			.collect::<Vec<_>>();

		let fails_keygen = non_candidates[0];
		let fails_handover = non_candidates[1];

		new_test_ext()
			.then_execute_at_next_block(|_| {
				// Failed keygen should restart (should have enough non-banned nodes)
				failed_keygen_with_offenders([fails_keygen]);
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
			})
			.then_execute_at_next_block(|_| {
				// Successful keygen should transition to handover
				MockKeyRotatorA::keygen_success();
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::KeyHandoversInProgress(..));
			})
			.then_execute_at_next_block(|_| {
				// Handover fails with a different non-candidate and will be retried
				MockKeyRotatorA::failed([fails_handover]);
			})
			.then_execute_at_next_block(|_| {
				// Ensure that banned nodes banned during either keygen or handover aren't selected
				if let RotationPhase::KeyHandoversInProgress(state) =
					CurrentRotationPhase::<Test>::get()
				{
					assert_eq!(
						state
							.authority_candidates()
							.intersection(&BTreeSet::from([fails_keygen, fails_handover]))
							.count(),
						0,
						"banned nodes should have been selected"
					)
				} else {
					panic!("unexpected rotation phase: {:?}", CurrentRotationPhase::<Test>::get());
				}
			});
	}

	#[test]
	fn restarts_if_non_candidates_fail() {
		new_test_ext().execute_with(|| {
			// Still enough current authorities available, we should try again.
			failed_handover_with_offenders(AUTHORITIES.take(*MAX_ALLOWED_SHARING_OFFENDERS));

			assert_rotation_phase_matches!(RotationPhase::KeyHandoversInProgress(..));
		});
	}

	#[test]
	fn abort_if_too_many_current_authorities_fail() {
		new_test_ext().execute_with(|| {
			// Too many current authorities banned, we abort.
			failed_handover_with_offenders(AUTHORITIES.take(*MAX_ALLOWED_SHARING_OFFENDERS + 1));
			assert_rotation_aborted();
		});
	}

	#[test]
	fn restart_from_keygen_if_many_authorities_including_candidates_fail() {
		new_test_ext().execute_with(|| {
			// What matters is that at least one of the candidate fails,
			// so any other offenders don't change the outcome: reverting
			// to keygen.
			let offenders =
				CANDIDATES.take(1).chain(AUTHORITIES.take(*MAX_ALLOWED_SHARING_OFFENDERS + 1));
			failed_handover_with_offenders(offenders);
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		});
	}

	#[test]
	fn restart_from_keygen_if_a_single_candidate_fails() {
		new_test_ext().execute_with(|| {
			// If even one new validator fails, but all old validators were well-behaved,
			// we revert to keygen.
			failed_handover_with_offenders(CANDIDATES.take(1));
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
		});
	}
}

#[test]
fn safe_mode_can_aborts_authority_rotation_before_key_handover() {
	new_test_ext().then_execute_with_checks(|| {
		set_default_test_bids();
		ValidatorPallet::start_authority_rotation();

		assert_rotation_phase_matches!(RotationPhase::<Test>::KeygensInProgress(..));

		MockKeyRotatorA::keygen_success();

		System::reset_events();
		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		ValidatorPallet::on_initialize(1);
		assert_rotation_aborted();
	});
}

#[test]
fn safe_mode_does_not_aborts_authority_rotation_after_key_handover() {
	new_test_ext().then_execute_with_checks(|| {
		set_default_test_bids();
		ValidatorPallet::start_authority_rotation();
		MockKeyRotatorA::keygen_success();
		ValidatorPallet::on_initialize(1);
		MockKeyRotatorA::key_handover_success();

		System::reset_events();
		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		ValidatorPallet::on_initialize(1);
		assert_event_sequence!(
			Test,
			RuntimeEvent::ValidatorPallet(Event::RotationPhaseUpdated {
				new_phase: RotationPhase::ActivatingKeys(..)
			}),
		);

		assert_rotation_phase_matches!(RotationPhase::ActivatingKeys(..));
	});
}

#[test]
fn safe_mode_does_not_aborts_authority_rotation_during_key_activation() {
	new_test_ext().then_execute_with_checks(|| {
		set_default_test_bids();
		ValidatorPallet::start_authority_rotation();
		MockKeyRotatorA::keygen_success();
		ValidatorPallet::on_initialize(1);
		MockKeyRotatorA::key_handover_success();
		ValidatorPallet::on_initialize(1);
		MockKeyRotatorA::keys_activated();

		System::reset_events();
		<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		ValidatorPallet::on_initialize(1);
		assert_event_sequence!(
			Test,
			RuntimeEvent::ValidatorPallet(Event::RotationPhaseUpdated {
				new_phase: RotationPhase::NewKeysActivated(..)
			}),
		);
		assert_rotation_phase_matches!(RotationPhase::NewKeysActivated(..));
	});
}

#[test]
fn authority_rotation_can_succeed_after_aborted_by_safe_mode() {
	new_test_ext()
		.then_execute_with_checks(|| {
			set_default_test_bids();
			// Abort authority rotation using Safe Mode.
			ValidatorPallet::start_authority_rotation();
			MockKeyRotatorA::keygen_success();
			<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_red();
		})
		.then_execute_at_next_block(|_| {
			assert_rotation_phase_matches!(RotationPhase::<Test>::Idle);

			// Restart the authority Rotation.
			<MockRuntimeSafeMode as SetSafeMode<MockRuntimeSafeMode>>::set_code_green();
			ValidatorPallet::start_authority_rotation();
		})
		.then_execute_at_next_block(|_| {
			assert_rotation_phase_matches!(RotationPhase::<Test>::KeygensInProgress(..));

			MockKeyRotatorA::keygen_success();
		})
		.then_execute_at_next_block(|_| {
			assert_rotation_phase_matches!(RotationPhase::<Test>::KeyHandoversInProgress(..));

			MockKeyRotatorA::key_handover_success();
		})
		.then_execute_at_next_block(|_| {
			assert_rotation_phase_matches!(RotationPhase::<Test>::ActivatingKeys(..));

			MockKeyRotatorA::keys_activated();
		})
		.then_advance_n_blocks_and_execute_with_checks(2, || {
			assert_default_rotation_outcome!();
		});
}

#[test]
fn can_calculate_percentage_cfe_at_target_version() {
	new_test_ext().execute_with(|| {
		let initial_version = SemVer { major: 5, minor: 0, patch: 0 };
		let next_version = SemVer { major: 6, minor: 0, patch: 0 };

		// We initially submit version
		let authorities = [0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64, 7u64, 8u64, 9u64];
		authorities.iter().for_each(|id| {
			let _ = <Roles as AccountRoleRegistry<Test>>::register_as_validator(id);
			assert_ok!(ValidatorPallet::cfe_version(RuntimeOrigin::signed(*id), initial_version,));
		});
		CurrentAuthorities::<Test>::set(Vec::from(authorities));

		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(initial_version),
			Percent::from_percent(100)
		);
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(next_version),
			Percent::from_percent(0)
		);

		// Update some authorities' version
		let authorities = [0u64, 1u64, 2u64, 3u64, 4u64, 5u64];
		authorities.iter().for_each(|id| {
			assert_ok!(ValidatorPallet::cfe_version(RuntimeOrigin::signed(*id), next_version,));
		});
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(initial_version),
			Percent::from_percent(40)
		);
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(next_version),
			Percent::from_percent(60)
		);

		// Change authorities
		CurrentAuthorities::<Test>::set(Vec::from(authorities));
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(initial_version),
			Percent::from_percent(0)
		);
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(next_version),
			Percent::from_percent(100)
		);

		// Version checking ignores `patch`.
		let compatible_version = SemVer { major: 6, minor: 0, patch: 6 };
		assert_eq!(
			ValidatorPallet::percent_authorities_compatible_with_version(compatible_version),
			Percent::from_percent(100)
		);
	});
}

#[test]
fn qualification_by_cfe_version() {
	new_test_ext().execute_with(|| {
		const VALIDATOR: u64 = GENESIS_AUTHORITIES[0];
		// No value reported, no value set:
		assert!(!NodeCFEVersion::<Test>::contains_key(VALIDATOR));
		assert!(!MinimumReportedCfeVersion::<Test>::exists());
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		assert_ok!(ValidatorPallet::update_pallet_config(
			OriginTrait::root(),
			PalletConfigUpdate::MinimumReportedCfeVersion {
				version: SemVer { major: 0, minor: 1, patch: 0 }
			}
		));
		assert!(!QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Report a version below the minimum:
		assert_ok!(ValidatorPallet::cfe_version(
			RuntimeOrigin::signed(VALIDATOR),
			SemVer { major: 0, minor: 0, patch: 1 }
		));
		assert!(!QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Report a version equal to the minimum:
		assert_ok!(ValidatorPallet::cfe_version(
			RuntimeOrigin::signed(VALIDATOR),
			SemVer { major: 0, minor: 1, patch: 0 }
		));
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Report a version greater than the minimum:
		assert_ok!(ValidatorPallet::cfe_version(
			RuntimeOrigin::signed(VALIDATOR),
			SemVer { major: 0, minor: 1, patch: 1 }
		));
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Report a version bumping the minor version:
		assert_ok!(ValidatorPallet::cfe_version(
			RuntimeOrigin::signed(VALIDATOR),
			SemVer { major: 0, minor: 2, patch: 0 }
		));
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Report a version bumping the major version:
		assert_ok!(ValidatorPallet::cfe_version(
			RuntimeOrigin::signed(VALIDATOR),
			SemVer { major: 1, minor: 0, patch: 0 }
		));
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Raise the minimum:

		assert_ok!(ValidatorPallet::update_pallet_config(
			OriginTrait::root(),
			PalletConfigUpdate::MinimumReportedCfeVersion {
				version: SemVer { major: 1, minor: 0, patch: 0 }
			}
		));
		assert!(QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Raise the minimum again:
		assert_ok!(ValidatorPallet::update_pallet_config(
			OriginTrait::root(),
			PalletConfigUpdate::MinimumReportedCfeVersion {
				version: SemVer { major: 1, minor: 0, patch: 1 }
			}
		));
		assert!(!QualifyByCfeVersion::<Test>::is_qualified(&VALIDATOR));

		// Make sure that only governance can update the config
		assert_noop!(
			ValidatorPallet::update_pallet_config(
				OriginTrait::signed(ALICE),
				PalletConfigUpdate::MinimumReportedCfeVersion {
					version: SemVer { major: 0, minor: 0, patch: 0 }
				}
			),
			sp_runtime::traits::BadOrigin
		);
	});
}

#[test]
fn validator_registration_and_deregistration() {
	new_test_ext().execute_with(|| {
		register_validator(ALICE);
		assert_ok!(frame_system::Provider::<Test>::created(&ALICE)); // session keys requires a provider ref.
		assert!(!pallet_session::NextKeys::<Test>::contains_key(ALICE));
		let keys = MockSessionKeys::from(UintAuthorityId(ALICE));
		assert_ok!(ValidatorPallet::set_keys(
			RuntimeOrigin::signed(ALICE),
			keys.clone(),
			create_set_keys_proof(ALICE, &keys),
		));

		assert!(pallet_session::NextKeys::<Test>::contains_key(ALICE));

		// Deregistration is blocked while the validator is a bidder.
		add_bids(vec![Bid { bidder_id: ALICE, amount: 100 }]);
		assert!(matches!(
			ValidatorDeregistrationHooks::<Test>::check(&ALICE),
			Err(Error::<Test>::StillBidding)
		));

		// Stop bidding, deregistration should be possible.
		remove_bids(vec![ALICE]);

		// Prior to deregistration, add max bid entry to check that it gets cleaned up:
		ValidatorMaxBid::<Test>::insert(ALICE, 100);
		assert_ok!(ValidatorPallet::deregister_as_validator(RuntimeOrigin::signed(ALICE),));

		// State should be cleaned up.
		assert!(!pallet_session::NextKeys::<Test>::contains_key(ALICE));
		assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), None);
	});
}

#[test]
fn deregistration_via_role_registry_runs_checks_and_cleanup() {
	type Registry = <Test as Chainflip>::AccountRoleRegistry;
	new_test_ext().execute_with(|| {
		const OPERATOR: u64 = 1001;
		const VALIDATOR: u64 = 2001;

		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			OPERATOR,
			OPERATOR_SETTINGS,
			vanity()
		));
		assert_ok!(claim_validator(OPERATOR, VALIDATOR));
		assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(VALIDATOR), OPERATOR));
		ValidatorMaxBid::<Test>::insert(VALIDATOR, 100);

		add_bids(vec![Bid { bidder_id: VALIDATOR, amount: 100 }]);
		assert_noop!(
			<Registry as AccountRoleRegistry<Test>>::deregister_as_validator(&VALIDATOR),
			Error::<Test>::StillBidding
		);
		remove_bids(vec![VALIDATOR]);

		assert_ok!(<Registry as AccountRoleRegistry<Test>>::deregister_as_validator(&VALIDATOR));
		assert_eq!(OperatorChoice::<Test>::get(VALIDATOR), None);
		assert!(!ManagedValidators::<Test>::get(OPERATOR).contains(&VALIDATOR));
		assert_eq!(ValidatorMaxBid::<Test>::get(VALIDATOR), None);

		CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));
		assert_noop!(
			<Registry as AccountRoleRegistry<Test>>::deregister_as_operator(&OPERATOR),
			Error::<Test>::RotationInProgress
		);
		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);

		assert_ok!(<Registry as AccountRoleRegistry<Test>>::deregister_as_operator(&OPERATOR));
		assert_eq!(OperatorSettingsLookup::<Test>::get(OPERATOR), None);
	});
}

#[test]
fn validator_deregistration_after_expired_epoch() {
	new_test_ext().execute_with(|| {
		const RETIRING_VALIDATOR: u64 = GENESIS_AUTHORITIES[0];
		const REMAINING_AUTHORITIES: [u64; 2] = [GENESIS_AUTHORITIES[1], GENESIS_AUTHORITIES[2]];
		const BOND: u128 = 100;

		ValidatorPallet::transition_to_next_epoch(REMAINING_AUTHORITIES.to_vec(), BOND);

		assert!(matches!(
			ValidatorDeregistrationHooks::<Test>::check(&RETIRING_VALIDATOR),
			Err(Error::<Test>::StillBidding)
		));

		assert_ok!(ValidatorPallet::stop_bidding(RuntimeOrigin::signed(RETIRING_VALIDATOR)));

		assert!(matches!(
			ValidatorDeregistrationHooks::<Test>::check(&RETIRING_VALIDATOR),
			Err(Error::<Test>::StillKeyHolder)
		));

		ValidatorPallet::transition_to_next_epoch(REMAINING_AUTHORITIES.to_vec(), BOND);
		ValidatorPallet::transition_to_next_epoch(REMAINING_AUTHORITIES.to_vec(), BOND);

		ValidatorPallet::expire_epochs_up_to(
			ValidatorPallet::current_epoch() - 1,
			Weight::from_all(u64::MAX),
		);

		// Now you can deregister
		assert_ok!(ValidatorPallet::deregister_as_validator(RuntimeOrigin::signed(
			RETIRING_VALIDATOR
		),));
	});
}

#[test]
fn validator_registration_operator_binding_and_deregistration() {
	new_test_ext().execute_with(|| {
		const OPERATOR: u64 = 1001;
		const VALIDATOR: u64 = 2001;

		// Step 1: Register as operator
		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			OPERATOR,
			OPERATOR_SETTINGS,
			vanity()
		));

		// Step 2: Operator claims the unregistered account
		assert_ok!(claim_validator(OPERATOR, VALIDATOR));

		// Step 3: Accepting the operator registers the account as a validator
		assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(VALIDATOR), OPERATOR));
		assert!(<Roles as AccountRoleRegistry<Test>>::has_account_role(
			&VALIDATOR,
			AccountRole::Validator
		));
		assert_eq!(OperatorChoice::<Test>::get(VALIDATOR), Some(OPERATOR));
		assert!(ManagedValidators::<Test>::get(OPERATOR).contains(&VALIDATOR));

		// Step 5: Verify the binding
		cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
			Event::OperatorAcceptedByValidator { validator: VALIDATOR, operator: OPERATOR },
		));

		// Step 7: Deregister as validator
		assert_ok!(ValidatorPallet::deregister_as_validator(RuntimeOrigin::signed(VALIDATOR),));

		// Operator binding should be cleared
		assert_eq!(OperatorChoice::<Test>::get(VALIDATOR), None);
		assert!(!ManagedValidators::<Test>::get(OPERATOR).contains(&VALIDATOR));
	});
}

#[test]
fn deregister_as_validator_emits_validator_removed_from_operator_event() {
	new_test_ext().execute_with(|| {
		const OPERATOR: u64 = 1001;
		const VALIDATOR: u64 = 2001;

		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			OPERATOR,
			OPERATOR_SETTINGS,
			vanity()
		));

		assert_ok!(claim_validator(OPERATOR, VALIDATOR));
		assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(VALIDATOR), OPERATOR));

		assert_eq!(OperatorChoice::<Test>::get(VALIDATOR), Some(OPERATOR));
		assert!(ManagedValidators::<Test>::get(OPERATOR).contains(&VALIDATOR));

		assert_ok!(ValidatorPallet::deregister_as_validator(RuntimeOrigin::signed(VALIDATOR)));

		// Storage should be cleaned up.
		assert_eq!(OperatorChoice::<Test>::get(VALIDATOR), None);
		assert!(!ManagedValidators::<Test>::get(OPERATOR).contains(&VALIDATOR));

		// ValidatorRemovedFromOperator must be emitted, same as remove_validator does.
		cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
			Event::ValidatorRemovedFromOperator { validator: VALIDATOR, operator: OPERATOR },
		));
	});
}

#[test]
fn test_start_and_stop_bidding() {
	new_test_ext().execute_with(|| {
		MockEpochInfo::add_authorities(ALICE);
		const AMOUNT: u128 = 100;

		MockFlip::credit_funds(&ALICE, AMOUNT);

		// Not yet registered as validator.
		assert_noop!(ValidatorPallet::stop_bidding(RuntimeOrigin::signed(ALICE)), BadOrigin);
		assert_noop!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)), BadOrigin);

		assert!(!ValidatorPallet::is_bidding(&ALICE));

		register_validator(ALICE);

		assert!(!ValidatorPallet::is_bidding(&ALICE));

		assert_noop!(
			ValidatorPallet::stop_bidding(RuntimeOrigin::signed(ALICE)),
			<Error<Test>>::AlreadyNotBidding
		);

		assert!(!ValidatorPallet::is_bidding(&ALICE));

		assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)));

		assert!(ValidatorPallet::is_bidding(&ALICE));

		assert_noop!(
			ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)),
			<Error<Test>>::AlreadyBidding
		);

		CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));

		assert_noop!(
			ValidatorPallet::stop_bidding(RuntimeOrigin::signed(ALICE)),
			<Error<Test>>::AuctionPhase
		);
		assert!(ValidatorPallet::is_bidding(&ALICE));

		// Can stop bidding if outside of auction phase
		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);

		assert_ok!(ValidatorPallet::stop_bidding(RuntimeOrigin::signed(ALICE)));
		assert!(!ValidatorPallet::is_bidding(&ALICE));

		assert_event_sequence!(
			Test,
			RuntimeEvent::ValidatorPallet(Event::StartedBidding { account_id: ALICE }),
			RuntimeEvent::ValidatorPallet(Event::StoppedBidding { account_id: ALICE })
		);
	});
}

mod validator_max_bid {

	use super::*;

	#[test]
	fn validator_max_bid_caps_and_resets_auction_bid() {
		new_test_ext().execute_with(|| {
			const BALANCE: u128 = 100;
			MockFlip::credit_funds(&ALICE, BALANCE);
			register_validator(ALICE);
			assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)));

			assert_eq!(ValidatorPallet::get_active_bids()[0].amount, BALANCE);

			// Setting max bid to a portion of the full balance updates the bid:
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(BALANCE / 2)
			));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(BALANCE / 2));
			assert_eq!(ValidatorPallet::get_active_bids()[0].amount, BALANCE / 2);
			System::assert_last_event(RuntimeEvent::ValidatorPallet(
				Event::ValidatorMaxBidUpdated { validator: ALICE, max_bid: Some(BALANCE / 2) },
			));

			// A cap above the balance is stored as-is, but the bid is still capped by the balance:
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(BALANCE * 2)
			));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(BALANCE * 2));
			assert_eq!(ValidatorPallet::get_active_bids()[0].amount, BALANCE);

			// Once funded, the previously ineffective cap takes effect:
			MockFlip::credit_funds(&ALICE, BALANCE * 2);
			assert_eq!(ValidatorPallet::get_active_bids()[0].amount, BALANCE * 2);

			// Setting max bid to None effectively removes it, restoring the full-balance bid:
			assert_ok!(ValidatorPallet::set_validator_max_bid(RuntimeOrigin::signed(ALICE), None));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), None);
			assert_eq!(ValidatorPallet::get_active_bids()[0].amount, BALANCE * 3);
			System::assert_last_event(RuntimeEvent::ValidatorPallet(
				Event::ValidatorMaxBidUpdated { validator: ALICE, max_bid: None },
			));
		});
	}

	#[test]
	fn validator_max_bid_requires_validator_and_is_allowed_outside_auction() {
		new_test_ext().execute_with(|| {
			assert_noop!(
				ValidatorPallet::set_validator_max_bid(RuntimeOrigin::signed(ALICE), Some(50)),
				BadOrigin
			);

			MockFlip::credit_funds(&ALICE, 100);
			register_validator(ALICE);

			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(50)
			));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(50));

			assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)));
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(60)
			));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(60));

			CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));
			assert_noop!(
				ValidatorPallet::set_validator_max_bid(RuntimeOrigin::signed(ALICE), Some(50)),
				Error::<Test>::AuctionPhase
			);
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(60));
		});
	}

	#[test]
	fn stale_max_bid_below_min_stake_disqualifies() {
		// The extrinsic rejects caps below the minimum stake, but governance can raise the
		// minimum after a cap is stored. Such a validator must be disqualified rather than
		// entering the auction with an under-minimum bid (as the lowest winning bid, it would
		// become the whole set's bond).
		const STALE_MAX_BID: u128 = 50;

		new_test_ext().execute_with(|| {
			MockFlip::credit_funds(&ALICE, 2 * FLIPPERINOS_PER_FLIP);
			register_validator(ALICE);
			assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(ALICE)));
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(STALE_MAX_BID)
			));

			let qualified_bidders = || {
				ValidatorPallet::get_qualified_bidders::<QualifyByMinimumStake<Test>>()
					.into_iter()
					.map(|bid| bid.bidder_id)
					.collect::<Vec<_>>()
			};
			assert!(qualified_bidders().contains(&ALICE));

			// Governance raises the minimum stake above ALICE's stored cap:
			assert_ok!(ValidatorPallet::update_pallet_config(
				RawOrigin::Root.into(),
				PalletConfigUpdate::MinimumValidatorStake { min_stake: 1 },
			));

			// The balance still exceeds the minimum, but the capped bid does not:
			assert!(!qualified_bidders().contains(&ALICE));

			// Removing the cap restores the full-balance bid and re-qualifies:
			assert_ok!(ValidatorPallet::set_validator_max_bid(RuntimeOrigin::signed(ALICE), None));
			assert!(qualified_bidders().contains(&ALICE));
		});
	}

	#[test]
	fn max_bid_cannot_be_set_below_minimum_validator_stake() {
		const MIN_STAKE_FLIP: u128 = 10_000;
		const MIN_STAKE: u128 = MIN_STAKE_FLIP * FLIPPERINOS_PER_FLIP;

		new_test_ext().execute_with(|| {
			MockFlip::credit_funds(&ALICE, MIN_STAKE * 2);
			register_validator(ALICE);
			assert_ok!(ValidatorPallet::update_pallet_config(
				RawOrigin::Root.into(),
				PalletConfigUpdate::MinimumValidatorStake { min_stake: MIN_STAKE_FLIP as u32 },
			));

			assert_noop!(
				ValidatorPallet::set_validator_max_bid(
					RuntimeOrigin::signed(ALICE),
					Some(MIN_STAKE - 1)
				),
				Error::<Test>::MaxBidBelowMinimumValidatorStake
			);
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), None);

			// Exactly the minimum is allowed, as is removing the cap entirely.
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(ALICE),
				Some(MIN_STAKE)
			));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), Some(MIN_STAKE));
			assert_ok!(ValidatorPallet::set_validator_max_bid(RuntimeOrigin::signed(ALICE), None));
			assert_eq!(ValidatorMaxBid::<Test>::get(ALICE), None);
		});
	}

	#[test]
	fn validator_is_bonded_up_to_max_bid_after_auction_resolution() {
		const VALIDATOR: u64 = WINNING_BIDS[0].bidder_id;
		const BALANCE: u128 = WINNING_BIDS[0].amount;
		const MAX_BID: u128 = EXPECTED_BOND;

		// Test requres that max bid is smaller than the validator's total balance:
		const _: () = assert!(BALANCE > MAX_BID);

		new_test_ext().execute_with(|| {
			add_bids([&WINNING_BIDS[..], &LOSING_BIDS[..]].concat());
			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(VALIDATOR),
				Some(MAX_BID)
			));

			let (auction_outcome, _) =
				ValidatorPallet::resolve_auction_iteratively(&Default::default())
					.expect("auction bids should resolve");
			assert!(auction_outcome.winners.contains(&VALIDATOR));
			assert_eq!(auction_outcome.bond, MAX_BID);

			ValidatorPallet::transition_to_next_epoch(
				auction_outcome.winners,
				auction_outcome.bond,
			);
			assert_eq!(MockBonderFor::<Test>::get_bond(&VALIDATOR), MAX_BID);
		});
	}
}

#[test]
fn can_determine_is_auction_phase() {
	new_test_ext().execute_with(|| {
		// is auction phase if not RotationPhases::Idle
		[
			RotationPhase::KeygensInProgress(Default::default()),
			RotationPhase::KeyHandoversInProgress(Default::default()),
			RotationPhase::ActivatingKeys(Default::default()),
			RotationPhase::NewKeysActivated(Default::default()),
			RotationPhase::SessionRotating(Default::default(), Default::default()),
		]
		.into_iter()
		.for_each(|phase| {
			CurrentRotationPhase::<Test>::set(phase);
			assert!(ValidatorPallet::is_auction_phase());
		});

		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);
		assert!(!ValidatorPallet::is_auction_phase());

		// In Idle phase, must be within certain % of epoch progress.
		CurrentEpochStartedAt::<Test>::set(1_000);
		EpochDuration::<Test>::set(100);
		RedemptionPeriodAsPercentage::<Test>::set(Percent::from_percent(85));

		// First block of auction phase = 1_000 + 100 * 85% = 1085
		System::set_block_number(1084);
		assert!(!ValidatorPallet::is_auction_phase());

		System::set_block_number(1085);
		assert!(ValidatorPallet::is_auction_phase());
	});
}

#[test]
fn transfer_check_works() {
	new_test_ext().execute_with(|| {
		let source = WINNING_BIDS[0].bidder_id;
		let dest = WINNING_BIDS[1].bidder_id;

		// Both unrestricted: transfer allowed.
		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);
		ActiveBidder::<Test>::set(Default::default());
		assert_ok!(ValidatorPallet::ensure_can_transfer(&source, &dest));

		// Source restricted (active bidder during auction), dest unrestricted:
		// blocked, since the funds would escape the lock.
		CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));
		ActiveBidder::<Test>::mutate(|bidders| bidders.insert(source));
		assert_noop!(
			ValidatorPallet::ensure_can_transfer(&source, &dest),
			Error::<Test>::StillBidding
		);

		// Source and dest both bidding during a rotation: blocked, since the auction has been
		// resolved and the source may be a winner that is not yet bonded.
		ActiveBidder::<Test>::mutate(|bidders| bidders.insert(dest));
		assert_noop!(
			ValidatorPallet::ensure_can_transfer(&source, &dest),
			Error::<Test>::StillBidding
		);

		// Source unrestricted, dest restricted: allowed (we don't gate based
		// on the recipient's state when the source is free to move funds).
		ActiveBidder::<Test>::mutate(|bidders| bidders.remove(&source));
		assert_ok!(ValidatorPallet::ensure_can_transfer(&source, &dest));

		// Source and dest both bidding during the auction phase, before the auction is
		// resolved: allowed (lock is preserved across the hop).
		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);
		CurrentEpochStartedAt::<Test>::set(1_000);
		EpochDuration::<Test>::set(100);
		RedemptionPeriodAsPercentage::<Test>::set(Percent::from_percent(85));
		System::set_block_number(1085);
		assert!(ValidatorPallet::is_auction_phase());
		ActiveBidder::<Test>::mutate(|bidders| bidders.insert(source));
		assert_ok!(ValidatorPallet::ensure_can_transfer(&source, &dest));
	});
}

#[test]
fn redemption_amount_check_respects_delegation_reservation() {
	const BALANCE: u128 = 1_000;
	const MAX_BID: u128 = 100;
	new_test_ext().execute_with(|| {
		// Idle phase so the auction-phase guard doesn't kick in.
		CurrentRotationPhase::<Test>::set(RotationPhase::Idle);
		ActiveBidder::<Test>::set(Default::default());

		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			ALICE,
			OperatorSettings {
				fee_bps: DEFAULT_MIN_OPERATOR_FEE,
				delegation_acceptance: DelegationAcceptance::Allow,
			},
			vanity()
		));
		MockFlip::credit_funds(&BOB, BALANCE);
		assert_ok!(ValidatorPallet::delegate(
			OriginTrait::signed(BOB),
			ALICE,
			DelegationAmount::Some(MAX_BID)
		));
		assert_eq!(DelegationChoice::<Test>::get(BOB), Some((ALICE, MAX_BID)));

		// Redeeming exactly the un-pledged portion is allowed.
		assert_ok!(ValidatorPallet::ensure_can_redeem_amount(&BOB, BALANCE - MAX_BID));

		// Redeeming one more than the un-pledged portion would dip into max_bid.
		assert_noop!(
			ValidatorPallet::ensure_can_redeem_amount(&BOB, BALANCE - MAX_BID + 1),
			Error::<Test>::StillBidding
		);

		// A non-delegator with the same balance is unrestricted (only auction-phase
		// rules apply, and we're idle).
		assert_ok!(ValidatorPallet::ensure_can_redeem_amount(&NOBODY, BALANCE));

		// Auction-phase + active-bidder still blocks regardless of amount.
		CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));
		ActiveBidder::<Test>::mutate(|bidders| bidders.insert(BOB));
		assert_noop!(
			ValidatorPallet::ensure_can_redeem_amount(&BOB, 0),
			Error::<Test>::StillBidding
		);
	});
}

#[test]
fn validator_set_change_propagates_to_session_pallet() {
	new_test_ext()
		// Set some new authorities different from the old ones.
		.then_execute_with_checks(|| {
			assert!(
				Pallet::<Test>::current_authorities() ==
					pallet_session::Pallet::<Test>::validators()
			);
			CurrentRotationPhase::put(RotationPhase::<Test>::NewKeysActivated(
				RuntimeRotationState::<Test>::from_auction_outcome::<Test>(AuctionOutcome {
					winners: WINNING_BIDS.map(|bidder| bidder.bidder_id).to_vec(),
					bond: EXPECTED_BOND,
				}),
			));
		})
		// Run until the new epoch.
		.then_process_blocks_until(|_| CurrentRotationPhase::<Test>::get() == RotationPhase::Idle)
		// Do the consistency checks.
		.then_execute_with_checks(|| {});
}

#[test]
fn can_update_all_config_items() {
	new_test_ext().execute_with(|| {
		const NEW_REDEMPTION_PERIOD_AS_PERCENTAGE: Percent = Percent::from_percent(10);
		const NEW_MINIMUM_VALIDATOR_STAKE: u32 = 20_000;
		const NEW_AUTHORITY_SET_MIN_SIZE: u32 = 0;
		const NEW_EPOCH_DURATION: u32 = 1;
		const NEW_AUCTION_PARAMETERS: SetSizeParameters =
			SetSizeParameters { min_size: 3, max_size: 10, max_expansion: 10 };
		const NEW_MINIMUM_REPORTED_CFE_VERSION: SemVer = SemVer { major: 1, minor: 0, patch: 0 };
		const NEW_MAX_AUTHORITY_SET_CONTRACTION_PERCENTAGE: Percent = Percent::from_percent(10);

		// Check that the default values are different from the new ones
		assert_ne!(
			RedemptionPeriodAsPercentage::<Test>::get(),
			NEW_REDEMPTION_PERIOD_AS_PERCENTAGE
		);
		assert_ne!(
			MinimumValidatorStake::<Test>::get(),
			FLIPPERINOS_PER_FLIP.saturating_mul(NEW_MINIMUM_VALIDATOR_STAKE.into())
		);
		assert_ne!(AuthoritySetMinSize::<Test>::get(), NEW_AUTHORITY_SET_MIN_SIZE);
		assert_ne!(EpochDuration::<Test>::get(), NEW_EPOCH_DURATION as u64);
		assert_ne!(AuctionParameters::<Test>::get(), NEW_AUCTION_PARAMETERS);
		assert_ne!(MinimumReportedCfeVersion::<Test>::get(), NEW_MINIMUM_REPORTED_CFE_VERSION);
		assert_ne!(
			MaxAuthoritySetContractionPercentage::<Test>::get(),
			NEW_MAX_AUTHORITY_SET_CONTRACTION_PERCENTAGE
		);

		// Update all config items
		let updates = vec![
			PalletConfigUpdate::RedemptionPeriodAsPercentage {
				percentage: NEW_REDEMPTION_PERIOD_AS_PERCENTAGE,
			},
			PalletConfigUpdate::MinimumValidatorStake { min_stake: NEW_MINIMUM_VALIDATOR_STAKE },
			PalletConfigUpdate::AuthoritySetMinSize { min_size: NEW_AUTHORITY_SET_MIN_SIZE },
			PalletConfigUpdate::EpochDuration { blocks: NEW_EPOCH_DURATION },
			PalletConfigUpdate::AuctionParameters { parameters: NEW_AUCTION_PARAMETERS },
			PalletConfigUpdate::MinimumReportedCfeVersion {
				version: NEW_MINIMUM_REPORTED_CFE_VERSION,
			},
			PalletConfigUpdate::MaxAuthoritySetContractionPercentage {
				percentage: NEW_MAX_AUTHORITY_SET_CONTRACTION_PERCENTAGE,
			},
		];
		for update in updates {
			assert_ok!(ValidatorPallet::update_pallet_config(OriginTrait::root(), update.clone()));
			// Check that the events were emitted
			System::assert_has_event(RuntimeEvent::ValidatorPallet(Event::PalletConfigUpdated {
				update,
			}));
		}

		// Check that the new values were set
		assert_eq!(
			RedemptionPeriodAsPercentage::<Test>::get(),
			NEW_REDEMPTION_PERIOD_AS_PERCENTAGE
		);
		assert_eq!(
			MinimumValidatorStake::<Test>::get(),
			FLIPPERINOS_PER_FLIP.saturating_mul(NEW_MINIMUM_VALIDATOR_STAKE.into())
		);
		assert_eq!(AuthoritySetMinSize::<Test>::get(), NEW_AUTHORITY_SET_MIN_SIZE);
		assert_eq!(EpochDuration::<Test>::get(), NEW_EPOCH_DURATION as u64);
		assert_eq!(AuctionParameters::<Test>::get(), NEW_AUCTION_PARAMETERS);
		assert_eq!(MinimumReportedCfeVersion::<Test>::get(), NEW_MINIMUM_REPORTED_CFE_VERSION);
		assert_eq!(
			MaxAuthoritySetContractionPercentage::<Test>::get(),
			NEW_MAX_AUTHORITY_SET_CONTRACTION_PERCENTAGE
		);
	});
}

#[test]
fn should_expire_all_previous_epochs() {
	new_test_ext().execute_with(|| {
		const ID: u64 = 1;
		const BOND: u128 = 100;
		ValidatorPallet::transition_to_next_epoch(vec![ID], BOND);
		let first_epoch = ValidatorPallet::current_epoch();
		ValidatorPallet::transition_to_next_epoch(vec![ID], BOND);
		let second_epoch = ValidatorPallet::current_epoch();
		ValidatorPallet::transition_to_next_epoch(vec![ID], BOND);
		let third_epoch = ValidatorPallet::current_epoch();

		assert_eq!(
			HistoricalActiveEpochs::<Test>::get(ID),
			vec![(first_epoch, BOND), (second_epoch, BOND), (third_epoch, BOND)]
		);

		ValidatorPallet::expire_epochs_up_to(second_epoch, Weight::from_all(u64::MAX));

		assert_eq!(HistoricalActiveEpochs::<Test>::get(ID), vec![(third_epoch, BOND)]);
	});
}

#[cfg(test)]
mod operator {
	use cf_test_utilities::assert_has_event;

	use super::*;

	#[test]
	fn can_add_and_block_delegator_list_with_allow_default() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Allow,
				},
				vanity()
			));
			MockFlip::credit_funds(&BOB, BID);
			System::reset_events();

			// Allow BOB (*not* an exception since allow is the default)
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(!Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(BOB), Some((ALICE, BID)));

			// Block BOB
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert!(DelegationChoice::<Test>::get(BOB).is_none());

			// Allow BOB again
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(!Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert_event_sequence!(
				Test,
				RuntimeEvent::ValidatorPallet(Event::DelegatorAllowed {
					operator: ALICE,
					delegator: BOB,
				}),
				RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
					delegator: BOB,
					change: Change::Increase(BID),
				}),
				RuntimeEvent::ValidatorPallet(Event::Delegated {
					operator: ALICE,
					delegator: BOB,
					max_bid: BID
				}),
				RuntimeEvent::ValidatorPallet(Event::Undelegated {
					operator: ALICE,
					delegator: BOB,
					max_bid: BID
				}),
				RuntimeEvent::ValidatorPallet(Event::DelegatorBlocked {
					operator: ALICE,
					delegator: BOB,
				}),
				RuntimeEvent::ValidatorPallet(Event::DelegatorAllowed {
					operator: ALICE,
					delegator: BOB,
				}),
			);
		});
	}

	#[test]
	fn can_allow_and_block_delegator_list_with_deny_default() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Deny,
				},
				vanity(),
			));
			MockFlip::credit_funds(&BOB, BID);
			System::reset_events();

			// BOB cannot delegate by default (not in exceptions list, deny is default)
			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(BOB), ALICE, DelegationAmount::Max),
				Error::<Test>::DelegatorBlocked
			);
			assert!(!Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert!(DelegationChoice::<Test>::get(BOB).is_none());

			// Allow BOB (add to exceptions list to override deny default)
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(BOB), Some((ALICE, BID)));

			// Block BOB again (remove from exceptions list, back to deny default)
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(!Exceptions::<Test>::get(ALICE).contains(&BOB));
			assert!(DelegationChoice::<Test>::get(BOB).is_none());

			assert_event_sequence!(
				Test,
				RuntimeEvent::ValidatorPallet(Event::DelegatorAllowed {
					operator: ALICE,
					delegator: BOB,
				}),
				RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
					delegator: BOB,
					change: Change::Increase(BID),
				}),
				RuntimeEvent::ValidatorPallet(Event::Delegated {
					operator: ALICE,
					delegator: BOB,
					max_bid: BID
				}),
				RuntimeEvent::ValidatorPallet(Event::Undelegated {
					operator: ALICE,
					delegator: BOB,
					max_bid: BID
				}),
				RuntimeEvent::ValidatorPallet(Event::DelegatorBlocked {
					operator: ALICE,
					delegator: BOB,
				}),
			);
		});
	}

	#[test]
	fn can_update_operator_settings() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(ValidatorPallet::update_operator_settings(
				OriginTrait::signed(ALICE),
				OPERATOR_SETTINGS,
			));
			assert_eq!(OperatorSettingsLookup::<Test>::get(ALICE), Some(OPERATOR_SETTINGS));
			assert_event_sequence!(
				Test,
				RuntimeEvent::ValidatorPallet(Event::OperatorSettingsUpdated {
					operator: ALICE,
					settings: OPERATOR_SETTINGS,
				}),
			);
			// Delegator delegates to ALICE
			const BID: u128 = 1_000;
			MockFlip::credit_funds(&BOB, BID);
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(BOB), Some((ALICE, BID)));
			// Update operator settings to DENY delegation acceptance.
			const NEW_OPERATOR_SETTINGS: OperatorSettings = OperatorSettings {
				fee_bps: DEFAULT_MIN_OPERATOR_FEE,
				delegation_acceptance: DelegationAcceptance::Deny,
			};
			assert!(Exceptions::<Test>::get(ALICE).is_empty());
			assert_ok!(ValidatorPallet::update_operator_settings(
				OriginTrait::signed(ALICE),
				NEW_OPERATOR_SETTINGS,
			));
			assert_eq!(OperatorSettingsLookup::<Test>::get(ALICE), Some(NEW_OPERATOR_SETTINGS));
			// BOB should be added to exceptions list because he was already a delegator.
			assert!(Exceptions::<Test>::get(ALICE).contains(&BOB));
		});
	}

	#[test]
	fn cannot_claim_an_account_that_does_not_exist() {
		const OP: u64 = 1001;
		const MISSING: u64 = 2001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OP,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert!(!frame_system::Pallet::<Test>::account_exists(&MISSING));

			// Nothing would ever clean up a claim on an account that doesn't exist.
			assert_noop!(
				ValidatorPallet::claim_validator(RuntimeOrigin::signed(OP), MISSING),
				Error::<Test>::AccountDoesNotExist
			);
		});
	}

	#[test]
	fn can_claim_by_operator_and_accept_by_validator() {
		const OP_1: u64 = 1001;
		const OP_2: u64 = 1002;
		const V_1: u64 = 2001;
		const V_2: u64 = 2002;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OP_1,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OP_2,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(OP_1, V_1));
			assert_eq!(ClaimedValidators::<Test>::get(V_1), [OP_1].into_iter().collect());

			assert_ok!(claim_validator(OP_1, V_2));
			assert_eq!(ClaimedValidators::<Test>::get(V_1), [OP_1].into_iter().collect());
			assert_eq!(ClaimedValidators::<Test>::get(V_2), [OP_1].into_iter().collect());

			assert_ok!(claim_validator(OP_2, V_1));
			assert_eq!(ClaimedValidators::<Test>::get(V_1), [OP_1, OP_2].into_iter().collect());
			assert_eq!(ClaimedValidators::<Test>::get(V_2), [OP_1].into_iter().collect());

			// Can't accept operator if validator is not claimed by it.
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(V_2), OP_2),
				Error::<Test>::NotClaimedByOperator
			);

			// Accept operator.
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(V_2), OP_1));
			assert!(ClaimedValidators::<Test>::get(V_2).is_empty());
			assert_eq!(ClaimedValidators::<Test>::get(V_1), [OP_1, OP_2].into_iter().collect());

			// Can't accept operator if validator is already managed by another operator.
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(V_2), OP_2),
				Error::<Test>::AlreadyManagedByOperator
			);
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(V_1), OP_2));
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(V_1), OP_1),
				Error::<Test>::AlreadyManagedByOperator
			);

			// Expected end state:
			assert_eq!(OperatorChoice::<Test>::get(V_1), Some(OP_2));
			assert_eq!(OperatorChoice::<Test>::get(V_2), Some(OP_1));

			assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::OperatorAcceptedByValidator { validator: V_1, operator: OP_2 },
			));
			assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::OperatorAcceptedByValidator { validator: V_2, operator: OP_1 },
			));
		});
	}

	#[test]
	fn cannot_accept_claim_of_deregistered_operator() {
		const OP: u64 = 1001;
		const V: u64 = 2001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OP,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(OP, V));
			assert_ok!(ValidatorPallet::deregister_as_operator(OriginTrait::signed(OP)));

			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(V), OP),
				Error::<Test>::NotOperator
			);
			assert!(OperatorChoice::<Test>::get(V).is_none());
			assert!(ManagedValidators::<Test>::get(OP).is_empty());
		});
	}

	#[test]
	fn max_validators_per_operator_cannot_be_bypassed_via_accept() {
		const OP: u64 = 1001;
		// One more than the cap, to prove the bound holds.
		let validators: Vec<u64> =
			(0..(MAX_VALIDATORS_PER_OPERATOR as u64 + 1)).map(|i| 2000 + i).collect();

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OP,
				OPERATOR_SETTINGS,
				vanity()
			));
			// Operator claims all validators before any of them accepts. The claim-time check
			// reads ManagedValidators, which is still empty, so every claim passes. This is the
			// pre-condition the bypass relies on.
			for v in &validators {
				assert_ok!(claim_validator(OP, *v));
			}

			// The first MAX_VALIDATORS_PER_OPERATOR accepts must succeed.
			for v in &validators[..MAX_VALIDATORS_PER_OPERATOR] {
				assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(*v), OP));
			}
			assert_eq!(ManagedValidators::<Test>::get(OP).len(), MAX_VALIDATORS_PER_OPERATOR);

			// The one past the cap must be rejected at accept time.
			assert_noop!(
				ValidatorPallet::accept_operator(
					OriginTrait::signed(*validators.last().unwrap()),
					OP
				),
				Error::<Test>::TooManyValidators
			);
			assert_eq!(ManagedValidators::<Test>::get(OP).len(), MAX_VALIDATORS_PER_OPERATOR);
		});
	}

	#[test]
	fn validator_and_operator_can_remove_validator() {
		const VALIDATOR: u64 = 3001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			let add_validator =
				|| add_managed_bids(ALICE, vec![Bid { bidder_id: VALIDATOR, amount: 100 }]);

			for remover in [ALICE, VALIDATOR] {
				add_validator();
				assert!(ActiveBidder::<Test>::get().contains(&VALIDATOR));
				assert_ok!(ValidatorPallet::remove_validator(
					OriginTrait::signed(remover),
					VALIDATOR
				));

				// Removal from the operator withdraws the validator from the auction and
				// deregisters it.
				assert!(!ActiveBidder::<Test>::get().contains(&VALIDATOR));
				assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&VALIDATOR));
				assert!(!ManagedValidators::<Test>::get(ALICE).contains(&VALIDATOR));
				assert_eq!(
					last_event::<Test>(),
					RuntimeEvent::ValidatorPallet(Event::ValidatorRemovedFromOperator {
						validator: VALIDATOR,
						operator: ALICE,
					}),
				);
			}

			add_validator();
			assert_noop!(
				ValidatorPallet::remove_validator(OriginTrait::signed(BOB), VALIDATOR),
				Error::<Test>::NotAuthorized
			);

			// Mid-rotation, the validator may be part of the incoming authority set.
			CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));
			assert_noop!(
				ValidatorPallet::remove_validator(OriginTrait::signed(ALICE), VALIDATOR),
				Error::<Test>::RotationInProgress
			);
			CurrentRotationPhase::<Test>::set(RotationPhase::Idle);

			EpochHistory::<Test>::activate_epoch(&VALIDATOR, ValidatorPallet::epoch_index(), 10);
			assert_noop!(
				ValidatorPallet::remove_validator(OriginTrait::signed(ALICE), VALIDATOR),
				Error::<Test>::StillKeyHolder
			);
			// The mock role registry skips the other deregistration checks, so the refusal of
			// bonded validators is covered by the runtime integration tests.
		});
	}
	#[test]
	fn deregistering_operator_deregisters_its_validators() {
		const VALIDATOR: u64 = 3001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));

			MockFlip::credit_funds(&BOB, MockMinimumFundingProvider::get_min_funding_amount());
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));

			add_managed_bids(ALICE, vec![Bid { bidder_id: VALIDATOR, amount: 100 }]);
			assert_ok!(register_peer(VALIDATOR, &peer_key("validator"), 8078));
			assert!(ActiveBidder::<Test>::get().contains(&VALIDATOR));

			assert_ok!(ValidatorPallet::deregister_as_operator(OriginTrait::signed(ALICE)));

			assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&ALICE));
			assert!(!DelegationChoice::<Test>::contains_key(BOB));

			assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&VALIDATOR));
			assert!(!OperatorChoice::<Test>::contains_key(VALIDATOR));
			assert!(!ActiveBidder::<Test>::get().contains(&VALIDATOR));
			assert_eq!(ValidatorPallet::node_peer_id(&VALIDATOR), None);
		});
	}

	#[test]
	fn bidding_validators_cannot_leave_during_the_auction_phase() {
		const VALIDATOR: u64 = 3001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			add_managed_bids(ALICE, vec![Bid { bidder_id: VALIDATOR, amount: 100 }]);

			CurrentEpochStartedAt::<Test>::set(1_000);
			EpochDuration::<Test>::set(100);
			RedemptionPeriodAsPercentage::<Test>::set(Percent::from_percent(85));
			System::set_block_number(1085);
			assert!(ValidatorPallet::is_auction_phase());

			// Otherwise deregistering would be a way around `stop_bidding`.
			for remover in [ALICE, VALIDATOR] {
				assert_noop!(
					ValidatorPallet::remove_validator(OriginTrait::signed(remover), VALIDATOR),
					Error::<Test>::AuctionPhase
				);
			}
			assert_noop!(
				ValidatorPallet::deregister_as_validator(OriginTrait::signed(VALIDATOR)),
				Error::<Test>::AuctionPhase
			);
			assert_noop!(
				ValidatorPallet::deregister_as_operator(OriginTrait::signed(ALICE)),
				Error::<Test>::AuctionPhase
			);

			System::set_block_number(1084);
			assert_ok!(ValidatorPallet::deregister_as_validator(OriginTrait::signed(VALIDATOR)));
			assert!(!ActiveBidder::<Test>::get().contains(&VALIDATOR));
			assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&VALIDATOR));
		});
	}

	#[test]
	fn cannot_deregister_while_managing_a_key_holder() {
		const VALIDATOR: u64 = 3001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(ALICE, VALIDATOR));
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(VALIDATOR), ALICE));

			// A snapshot with an authority the operator no longer manages doesn't keep it active.
			let current_epoch = ValidatorPallet::epoch_index();
			DelegationSnapshot::<u64, u128> {
				operator: ALICE,
				validators: [(GENESIS_AUTHORITIES[0], 100u128)].into_iter().collect(),
				delegators: [(BOB, 100u128)].into_iter().collect(),
				delegation_fee_bps: 250,
			}
			.register_for_epoch::<Test>(current_epoch);
			assert_ok!(ValidatorDeregistrationHooks::<Test>::check(&ALICE));

			EpochHistory::<Test>::activate_epoch(&VALIDATOR, current_epoch, 10);
			assert!(matches!(
				ValidatorDeregistrationHooks::<Test>::check(&ALICE),
				Err(Error::<Test>::OperatorStillActive)
			));

			EpochHistory::<Test>::deactivate_epoch(&VALIDATOR, current_epoch);
			assert_ok!(ValidatorPallet::deregister_as_operator(OriginTrait::signed(ALICE)));
		});
	}
	#[test]
	fn cannot_remove_delegations_during_rotation() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&BOB, MockMinimumFundingProvider::get_min_funding_amount());
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));

			// The delegation may be part of a pending snapshot, so it must stay in place until
			// the rotation completes and the delegator is bonded. Snapshots are registered for the
			// incoming epoch, so the unexpired-snapshot check alone doesn't cover this.
			for phase in [
				RotationPhase::KeygensInProgress(Default::default()),
				RotationPhase::KeyHandoversInProgress(Default::default()),
				RotationPhase::ActivatingKeys(Default::default()),
				RotationPhase::NewKeysActivated(Default::default()),
				RotationPhase::SessionRotating(Default::default(), Default::default()),
			] {
				CurrentRotationPhase::<Test>::set(phase);
				assert_noop!(
					ValidatorPallet::undelegate(OriginTrait::signed(BOB), DelegationAmount::Max),
					Error::<Test>::RotationInProgress
				);
				assert_noop!(
					ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB),
					Error::<Test>::RotationInProgress
				);
				assert_noop!(
					ValidatorPallet::deregister_as_operator(OriginTrait::signed(ALICE)),
					Error::<Test>::RotationInProgress
				);
			}

			CurrentRotationPhase::<Test>::set(RotationPhase::Idle);
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB));
			assert!(!DelegationChoice::<Test>::contains_key(BOB));
		});
	}

	fn fill_exceptions(operator: u64) -> BTreeSet<u64> {
		let exceptions: BTreeSet<u64> =
			(0..MAX_EXCEPTIONS_PER_OPERATOR as u64).map(|i| 10_000 + i).collect();
		Exceptions::<Test>::insert(
			operator,
			BoundedBTreeSet::try_from(exceptions.clone()).unwrap(),
		);
		exceptions
	}

	#[test]
	fn exceptions_list_is_bounded() {
		for (acceptance, add_exception, remove_exception) in [
			(
				DelegationAcceptance::Allow,
				ValidatorPallet::block_delegator as fn(_, _) -> _,
				ValidatorPallet::allow_delegator as fn(_, _) -> _,
			),
			(
				DelegationAcceptance::Deny,
				ValidatorPallet::allow_delegator as fn(_, _) -> _,
				ValidatorPallet::block_delegator as fn(_, _) -> _,
			),
		] {
			new_test_ext().execute_with(|| {
				assert_ok!(ValidatorPallet::register_operator(
					RuntimeOrigin::root(),
					ALICE,
					OperatorSettings { fee_bps: 2000, delegation_acceptance: acceptance },
					vanity()
				));
				let exceptions = fill_exceptions(ALICE);
				let existing = *exceptions.first().unwrap();
				frame_system::Pallet::<Test>::inc_providers(&BOB);
				frame_system::Pallet::<Test>::inc_providers(&existing);

				assert_noop!(
					add_exception(OriginTrait::signed(ALICE), BOB),
					Error::<Test>::TooManyExceptions
				);

				// Re-adding an existing exception doesn't grow the list.
				assert_ok!(add_exception(OriginTrait::signed(ALICE), existing));

				// A full list can still be shrunk, making room for new exceptions.
				assert_ok!(remove_exception(OriginTrait::signed(ALICE), existing));
				assert_ok!(add_exception(OriginTrait::signed(ALICE), BOB));
				assert_eq!(
					Exceptions::<Test>::get(ALICE).len() as u32,
					MAX_EXCEPTIONS_PER_OPERATOR
				);
			});
		}
	}

	#[test]
	fn cannot_switch_to_deny_with_more_delegators_than_exceptions_limit() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			for delegator in 0..=MAX_EXCEPTIONS_PER_OPERATOR as u64 {
				ValidatorPallet::set_delegation_choice(&(10_000 + delegator), ALICE, 100u128);
			}

			assert_noop!(
				ValidatorPallet::update_operator_settings(
					OriginTrait::signed(ALICE),
					OperatorSettings {
						fee_bps: OPERATOR_SETTINGS.fee_bps,
						delegation_acceptance: DelegationAcceptance::Deny,
					}
				),
				Error::<Test>::TooManyExceptions
			);
			assert_eq!(OperatorSettingsLookup::<Test>::get(ALICE), Some(OPERATOR_SETTINGS));
		});
	}

	#[test]
	fn exceptions_list_is_reset_when_operator_settings_are_updated() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));

			Exceptions::<Test>::insert(
				ALICE,
				BoundedBTreeSet::try_from(BTreeSet::from([BOB])).unwrap(),
			);
			assert_ok!(ValidatorPallet::update_operator_settings(
				OriginTrait::signed(ALICE),
				OperatorSettings {
					fee_bps: 3000,
					delegation_acceptance: DelegationAcceptance::Deny,
				}
			));
			assert!(Exceptions::<Test>::get(ALICE).is_empty());
		});
	}
}

#[cfg(test)]
mod delegation {
	use super::*;
	use cf_traits::mocks::lp_role_required_for_delegation::MockLpRoleRequiredForDelegation;

	fn is_liquidity_provider(account_id: &u64) -> bool {
		<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(
			account_id,
			AccountRole::LiquidityProvider,
		)
	}

	#[test]
	fn can_delegate() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(ValidatorPallet::update_operator_settings(
				OriginTrait::signed(BOB),
				OPERATOR_SETTINGS,
			));
			MockFlip::credit_funds(&ALICE, BID);
			// Clear events from setup
			System::reset_events();
			// Delegate with max amount (use full balance)
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(ALICE), Some((BOB, BID)));
			// Should emit MaxBidUpdated and Delegated events
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::Delegated {
				delegator: ALICE,
				operator: BOB,
				max_bid: BID,
			}));
		});
	}

	#[test]
	fn delegators_by_operator_index_tracks_delegation_choice() {
		const BID: u128 = 1_000;
		const OTHER_OPERATOR: u64 = 200;
		const CHARLIE: u64 = 201;

		let index = || DelegatorsByOperator::<Test>::iter_keys().collect::<BTreeSet<_>>();

		new_test_ext().execute_with(|| {
			for operator in [BOB, OTHER_OPERATOR] {
				assert_ok!(ValidatorPallet::register_operator(
					RuntimeOrigin::root(),
					operator,
					OPERATOR_SETTINGS,
					vanity()
				));
			}
			for delegator in [ALICE, CHARLIE] {
				MockFlip::credit_funds(&delegator, BID);
			}

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(CHARLIE),
				BOB,
				DelegationAmount::Max
			));
			assert_eq!(index(), BTreeSet::from([(BOB, ALICE), (BOB, CHARLIE)]));

			// Switching operator moves the entry.
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(CHARLIE),
				OTHER_OPERATOR,
				DelegationAmount::Max
			));
			assert_eq!(index(), BTreeSet::from([(BOB, ALICE), (OTHER_OPERATOR, CHARLIE)]));

			// Switching to Deny only allow-lists the operator's own delegators.
			assert_ok!(ValidatorPallet::update_operator_settings(
				OriginTrait::signed(BOB),
				OperatorSettings {
					fee_bps: OPERATOR_SETTINGS.fee_bps,
					delegation_acceptance: DelegationAcceptance::Deny,
				}
			));
			assert_eq!(Exceptions::<Test>::get(BOB).into_inner(), BTreeSet::from([ALICE]));
			assert_eq!(index(), BTreeSet::from([(BOB, ALICE), (OTHER_OPERATOR, CHARLIE)]));

			// Blocking a delegator of a different operator leaves its entry alone.
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(BOB), CHARLIE));
			assert_eq!(index(), BTreeSet::from([(BOB, ALICE), (OTHER_OPERATOR, CHARLIE)]));

			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(BOB), ALICE));
			assert_eq!(index(), BTreeSet::from([(OTHER_OPERATOR, CHARLIE)]));

			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(CHARLIE),
				DelegationAmount::Max
			));
			assert!(index().is_empty());
			assert_eq!(DelegationChoice::<Test>::iter().count(), 0);
		});
	}

	#[test]
	fn delegating_account_cannot_register_as_validator_or_operator() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, BID);
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Some(BID)
			));

			// Until the LP role is required, a delegator can be claimed but can't accept.
			assert_ok!(claim_validator(BOB, ALICE));
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(ALICE), BOB),
				Error::<Test>::NotAuthorized
			);
			assert_noop!(
				ValidatorPallet::register_operator(
					RuntimeOrigin::root(),
					ALICE,
					OPERATOR_SETTINGS,
					vanity()
				),
				Error::<Test>::NotAuthorized
			);

			// Afterwards, delegators have the LP role, so they can't be claimed.
			MockLpRoleRequiredForDelegation::set_required(true);
			ValidatorPallet::assign_lp_role_to_delegators();
			assert_noop!(claim_validator(BOB, ALICE), Error::<Test>::AlreadyHasAnotherRole);
		});
	}

	#[test]
	fn snapshot_ignores_stale_delegation_choice_for_validator() {
		const BID: u128 = 1_000;
		const INDEPENDENT_VALIDATOR: u64 = 102;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			add_managed_bids(BOB, vec![Bid { bidder_id: ALICE, amount: BID }]);
			MockFlip::credit_funds(&INDEPENDENT_VALIDATOR, BID);
			register_validator(INDEPENDENT_VALIDATOR);
			assert_ok!(ValidatorPallet::start_bidding(RuntimeOrigin::signed(
				INDEPENDENT_VALIDATOR
			)));

			ValidatorPallet::set_delegation_choice(&ALICE, BOB, BID);
			ValidatorPallet::set_delegation_choice(&INDEPENDENT_VALIDATOR, BOB, BID);

			let (snapshots, independent_bidders) = ValidatorPallet::build_delegation_snapshots::<
				<Test as crate::Config>::KeygenQualification,
			>(&Default::default());
			let snapshot = snapshots.get(&BOB).expect("operator snapshot should exist");

			assert!(!independent_bidders.contains_key(&ALICE));
			assert_eq!(independent_bidders.get(&INDEPENDENT_VALIDATOR), Some(&BID));
			assert_eq!(snapshot.validators.get(&ALICE), Some(&BID));
			assert!(!snapshot.delegators.contains_key(&ALICE));
			assert!(!snapshot.delegators.contains_key(&INDEPENDENT_VALIDATOR));
			assert_eq!(snapshot.total_available_bid(), BID);
		});
	}

	#[test]
	fn brokers_cannot_delegate() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);
			assert_ok!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_broker(&ALICE));

			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(ALICE), BOB, DelegationAmount::Max),
				Error::<Test>::DelegationNotAllowed
			);

			MockLpRoleRequiredForDelegation::set_required(true);
			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(ALICE), BOB, DelegationAmount::Max),
				Error::<Test>::NotLiquidityProvider
			);
		});
	}

	#[test]
	fn unregistered_accounts_delegate_without_a_role_until_lp_role_is_required() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, BID);

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));

			assert!(DelegationChoice::<Test>::contains_key(ALICE));
			assert!(!is_liquidity_provider(&ALICE));
		});
	}

	#[test]
	fn snapshot_eligibility_follows_lp_role_requirement() {
		const BID: u128 = 1_000;
		const MANAGED_VALIDATOR: u64 = 102;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			add_managed_bids(BOB, vec![Bid { bidder_id: MANAGED_VALIDATOR, amount: BID }]);
			MockFlip::credit_funds(&ALICE, BID);
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));

			let alice_in_snapshot = || {
				let (snapshots, _) = ValidatorPallet::build_delegation_snapshots::<
					<Test as crate::Config>::KeygenQualification,
				>(&Default::default());
				snapshots
					.get(&BOB)
					.expect("operator snapshot should exist")
					.delegators
					.contains_key(&ALICE)
			};

			assert!(alice_in_snapshot());

			MockLpRoleRequiredForDelegation::set_required(true);
			assert!(!alice_in_snapshot());

			ValidatorPallet::assign_lp_role_to_delegators();
			assert!(alice_in_snapshot());
		});
	}

	#[test]
	fn assign_lp_role_to_delegators_only_registers_unregistered_delegators() {
		const CHARLIE: u64 = 3_000;
		const DAVE: u64 = 3_001;
		new_test_ext().execute_with(|| {
			for account in [ALICE, CHARLIE, DAVE] {
				MockFlip::credit_funds(&account, 1_000);
			}
			assert_ok!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_broker(&CHARLIE));
			ValidatorPallet::set_delegation_choice(&ALICE, BOB, 1_000);
			ValidatorPallet::set_delegation_choice(&CHARLIE, BOB, 1_000);

			ValidatorPallet::assign_lp_role_to_delegators();

			assert!(is_liquidity_provider(&ALICE));
			assert!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&CHARLIE, AccountRole::Broker));
			assert!(!is_liquidity_provider(&DAVE));
		});
	}

	#[test]
	fn snapshot_ignores_delegation_choice_for_broker() {
		const BID: u128 = 1_000;
		const MANAGED_VALIDATOR: u64 = 102;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			add_managed_bids(BOB, vec![Bid { bidder_id: MANAGED_VALIDATOR, amount: BID }]);

			// A broker can no longer delegate, but a delegation choice may predate the LP role
			// requirement.
			MockFlip::credit_funds(&ALICE, BID);
			assert_ok!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_broker(&ALICE));
			ValidatorPallet::set_delegation_choice(&ALICE, BOB, BID);

			let (snapshots, _) = ValidatorPallet::build_delegation_snapshots::<
				<Test as crate::Config>::KeygenQualification,
			>(&Default::default());
			let snapshot = snapshots.get(&BOB).expect("operator snapshot should exist");

			assert!(!snapshot.delegators.contains_key(&ALICE));
		});
	}

	#[test]
	fn excluded_managed_validator_still_contributes_as_snapshot_delegator() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			add_managed_bids(BOB, vec![Bid { bidder_id: ALICE, amount: BID }]);

			let (snapshots, independent_bidders) = ValidatorPallet::build_delegation_snapshots::<
				<Test as crate::Config>::KeygenQualification,
			>(&BTreeSet::from([ALICE]));
			let snapshot = snapshots.get(&BOB).expect("operator snapshot should exist");

			assert!(!independent_bidders.contains_key(&ALICE));
			assert!(!snapshot.validators.contains_key(&ALICE));
			assert_eq!(snapshot.delegators.get(&ALICE), Some(&BID));
			assert_eq!(snapshot.total_available_bid(), BID);
		});
	}

	#[test]
	fn can_undelegate() {
		const BID: u128 = 1_000;
		new_test_ext().execute_with(|| {
			MockFlip::credit_funds(&ALICE, BID);
			assert_noop!(
				ValidatorPallet::undelegate(OriginTrait::signed(ALICE), DelegationAmount::Max),
				Error::<Test>::AccountIsNotDelegating
			);
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			System::reset_events();
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max,
			));
			// Undelegate with None (undelegate completely)
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(ALICE),
				DelegationAmount::Max,
			));
			assert_eq!(DelegationChoice::<Test>::get(ALICE), None);
			assert_event_sequence!(
				Test,
				RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
					delegator: ALICE,
					change: Change::Increase(BID),
				}),
				RuntimeEvent::ValidatorPallet(Event::Delegated {
					delegator: ALICE,
					operator: BOB,
					max_bid: BID
				}),
				RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
					delegator: ALICE,
					change: Change::Decrease(BID),
				}),
				RuntimeEvent::ValidatorPallet(Event::Undelegated {
					delegator: ALICE,
					operator: BOB,
					max_bid: BID
				}),
			);
		});
	}

	#[test]
	fn delegate_auto_registers_unregistered_account_as_liquidity_provider() {
		new_test_ext().execute_with(|| {
			MockLpRoleRequiredForDelegation::set_required(true);
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);

			assert!(!<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&ALICE, AccountRole::LiquidityProvider));

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));

			assert!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&ALICE, AccountRole::LiquidityProvider));
		});
	}

	#[test]
	fn delegate_fails_for_accounts_with_an_incompatible_role() {
		new_test_ext().execute_with(|| {
			MockLpRoleRequiredForDelegation::set_required(true);
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);

			assert_ok!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::register_as_validator(&ALICE));

			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(ALICE), BOB, DelegationAmount::Max),
				Error::<Test>::NotLiquidityProvider
			);
		});
	}

	#[test]
	fn undelegate_to_zero_keeps_liquidity_provider_role() {
		new_test_ext().execute_with(|| {
			MockLpRoleRequiredForDelegation::set_required(true);
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));
			assert!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&ALICE, AccountRole::LiquidityProvider));

			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(ALICE),
				DelegationAmount::Max
			));

			assert!(!DelegationChoice::<Test>::contains_key(ALICE));
			assert!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&ALICE, AccountRole::LiquidityProvider));
		});
	}

	#[test]
	fn undelegate_partial_decrease_keeps_liquidity_provider_role() {
		new_test_ext().execute_with(|| {
			MockLpRoleRequiredForDelegation::set_required(true);
			assert_ok!(ValidatorPallet::register_operator(RuntimeOrigin::root(), BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(ALICE),
				DelegationAmount::Some(1),
			));

			assert!(DelegationChoice::<Test>::contains_key(ALICE));
			assert!(<<Test as Chainflip>::AccountRoleRegistry as AccountRoleRegistry<Test>>::has_account_role(&ALICE, AccountRole::LiquidityProvider));
		});
	}

	#[test]
	fn delegator_deregistration_check_blocks_while_actively_delegating() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&ALICE, 1_000);

			assert_ok!(DelegatorDeregistrationHooks::<Test>::check(&ALICE));

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(ALICE),
				BOB,
				DelegationAmount::Max
			));

			assert_matches!(
				DelegatorDeregistrationHooks::<Test>::check(&ALICE),
				Err(Error::<Test>::StillDelegating)
			);

			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(ALICE),
				DelegationAmount::Max
			));

			assert_ok!(DelegatorDeregistrationHooks::<Test>::check(&ALICE));
		});
	}

	#[test]
	fn can_not_delegate_if_account_is_blocked() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Deny
				},
				vanity()
			));

			MockFlip::credit_funds(&BOB, MockMinimumFundingProvider::get_min_funding_amount());

			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(BOB), ALICE, DelegationAmount::Max),
				Error::<Test>::DelegatorBlocked
			);
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), BOB));
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));
		});
	}

	#[test]
	fn can_not_delegate_if_account_is_not_whitelisted() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Allow
				},
				vanity()
			));

			MockFlip::credit_funds(&BOB, MockMinimumFundingProvider::get_min_funding_amount());

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Max
			));
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB));

			assert_noop!(
				ValidatorPallet::delegate(OriginTrait::signed(BOB), ALICE, DelegationAmount::Max),
				Error::<Test>::DelegatorBlocked
			);
		});
	}

	// This is a general verification that should test the overall happy path of the auction
	// resolution and the rotation to the next epoch. This test accounts the following things:
	//
	// - The right calculation of the bond
	// - The respect of the MAX_BID if set
	// - The undelegation and unbond of a delegator that wants to leave
	// - The increase of the MAB through delegated capital
	//
	// In this test we run in total 2 auctions and 2 rotations.
	#[test]
	fn delegations_are_getting_used_in_auction_to_increase_mab() {
		const OPERATOR: u64 = 123;
		const AVAILABLE_BALANCE_OF_DELEGATOR: u128 = 2000;
		const MAX_BID_OF_DELEGATOR: u128 = 1000;
		const DELEGATORS: [u64; 4] = [21, 22, 23, 24];

		new_test_ext()
			.then_execute_with_checks(|| {
				assert_ok!(ValidatorPallet::register_operator(
					RuntimeOrigin::root(),
					OPERATOR,
					OperatorSettings {
						fee_bps: DEFAULT_MIN_OPERATOR_FEE,
						delegation_acceptance: DelegationAcceptance::Allow
					},
					vanity()
				));

				for delegator in DELEGATORS {
					MockFlip::credit_funds(&delegator, AVAILABLE_BALANCE_OF_DELEGATOR);
					// For even delegators, set max_bid during delegation - give them exact amount
					if delegator % 2 == 0 {
						assert_ok!(ValidatorPallet::delegate(
							OriginTrait::signed(delegator),
							OPERATOR,
							DelegationAmount::Some(MAX_BID_OF_DELEGATOR)
						));
					} else {
						assert_ok!(ValidatorPallet::delegate(
							OriginTrait::signed(delegator),
							OPERATOR,
							DelegationAmount::Max
						));
					}
				}

				link_validators_to_operator(OPERATOR, WINNING_BIDS.map(|bid| bid.bidder_id));

				set_default_test_bids();

				ValidatorPallet::start_authority_rotation();
				assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
			})
			.then_execute_at_next_block(|_| {
				// After authority rotation starts, delegation snapshots should be stored
				let next_epoch = ValidatorPallet::epoch_index() + 1;
				let snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR);
				assert!(snapshot.is_some());
				let snapshot = snapshot.unwrap();

				assert!(!snapshot.validators.contains_key(&OPERATOR));
				assert!(!snapshot.delegators.contains_key(&OPERATOR));

				// Verify all delegators are in the snapshot
				for &delegator in &DELEGATORS {
					assert!(snapshot.delegators.contains_key(&delegator));
					assert!(!snapshot.validators.contains_key(&delegator));
				}

				// Verify operator fee is correctly captured in snapshot
				assert_eq!(snapshot.delegation_fee_bps, DEFAULT_MIN_OPERATOR_FEE);
				MockKeyRotatorA::keygen_success();
			})
			.then_execute_at_next_block(|_| {
				// During key handover, snapshots should still be available
				let next_epoch = ValidatorPallet::epoch_index() + 1;
				assert!(DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).is_some());
				assert_rotation_phase_matches!(RotationPhase::KeyHandoversInProgress(..));
				MockKeyRotatorA::key_handover_success();
			})
			.then_execute_at_next_block(|_| {
				// During key activation, snapshots should still be available
				let next_epoch = ValidatorPallet::epoch_index() + 1;
				assert!(DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).is_some());
				assert_rotation_phase_matches!(RotationPhase::<Test>::ActivatingKeys(..));
				MockKeyRotatorA::keys_activated();
			})
			.then_execute_at_next_block(|_| {
				// During session rotation, snapshots should still be available
				let next_epoch = ValidatorPallet::epoch_index() + 1;
				assert!(DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).is_some());
				assert_rotation_phase_matches!(RotationPhase::SessionRotating(..));
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::Idle);
				// After rotation is complete, check snapshots are stored for current epoch
				let current_epoch = ValidatorPallet::epoch_index();
				let snapshot = DelegationSnapshots::<Test>::get(current_epoch, OPERATOR);
				assert!(snapshot.is_some());
				let snapshot = snapshot.unwrap();
				let active_delegators: BTreeSet<u64> =
					snapshot.delegators.keys().cloned().collect();
				assert_eq!(BTreeSet::from_iter(DELEGATORS), active_delegators);
				for delegator in active_delegators {
					if delegator % 2 == 0 {
						assert_eq!(
							MockBonderFor::<Test>::get_bond(&delegator),
							MAX_BID_OF_DELEGATOR
						);
					} else {
						assert_eq!(
							MockBonderFor::<Test>::get_bond(&delegator),
							AVAILABLE_BALANCE_OF_DELEGATOR
						);
					}
				}
				assert_eq!(
					Bond::<Test>::get(),
					(WINNING_BIDS.iter().map(|bid| bid.amount).sum::<u128>() +
						DELEGATORS
							.iter()
							.map(|delegator| {
								// 50% of validators have set a max bid
								if delegator % 2 == 0 {
									MAX_BID_OF_DELEGATOR
								} else {
									AVAILABLE_BALANCE_OF_DELEGATOR
								}
							})
							.sum::<u128>()) / WINNING_BIDS.len() as u128
				);
			})
			.then_execute_at_next_block(|_| {
				// Signal undelegating for 50% of delegators
				for delegator in &DELEGATORS {
					if delegator % 2 == 0 {
						assert_ok!(ValidatorPallet::undelegate(
							OriginTrait::signed(*delegator),
							DelegationAmount::Max
						));
						// Delegation choice should be removed after undelegation
						assert!(DelegationChoice::<Test>::get(delegator).is_none());
					}
				}
			})
			.then_execute_at_next_block(|_| {
				ValidatorPallet::start_authority_rotation();
				assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));
			})
			.then_execute_at_next_block(|_| {
				MockKeyRotatorA::keygen_success();
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::KeyHandoversInProgress(..));
				MockKeyRotatorA::key_handover_success();
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::<Test>::ActivatingKeys(..));
				MockKeyRotatorA::keys_activated();
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::SessionRotating(..));
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::Idle);
				assert_eq!(
					Bond::<Test>::get(),
					(WINNING_BIDS.iter().map(|bid| bid.amount).sum::<u128>() +
						DELEGATORS
							.iter()
							.map(|delegator| {
								// 50% has undelegated and are out
								if delegator % 2 == 0 {
									0
								} else {
									AVAILABLE_BALANCE_OF_DELEGATOR
								}
							})
							.sum::<u128>()) / WINNING_BIDS.len() as u128
				);
			})
			.then_execute_at_next_block(|_| {
				assert_rotation_phase_matches!(RotationPhase::Idle);
				// Only 2 delegators should remain (those that didn't undelegate)
				let current_epoch = ValidatorPallet::epoch_index();
				let snapshot = DelegationSnapshots::<Test>::get(current_epoch, OPERATOR);
				assert!(snapshot.is_some());
				let snapshot = snapshot.unwrap();
				assert!(snapshot.delegators.len() == 2);
				for delegator in &DELEGATORS {
					if delegator % 2 == 0 {
						assert_eq!(MockBonderFor::<Test>::get_bond(delegator), 0);
					} else {
						assert_eq!(
							MockBonderFor::<Test>::get_bond(delegator),
							AVAILABLE_BALANCE_OF_DELEGATOR
						);
					}
				}
			});
	}

	#[test]
	fn can_delegate_with_specific_amount() {
		new_test_ext().execute_with(|| {
			// Setup delegation with specific amount
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			MockFlip::credit_funds(&BOB, 200);
			// Delegate with specific amount instead of using set_max_bid
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(BOB),
				ALICE,
				DelegationAmount::Some(100)
			));
		});
	}

	#[test]
	fn delegate_only_with_registered_operator() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			MockFlip::credit_funds(&DELEGATOR, 200);

			// Delegating to non-operator should fail.
			assert_noop!(
				ValidatorPallet::delegate(
					OriginTrait::signed(DELEGATOR),
					BOB,
					DelegationAmount::Some(100)
				),
				Error::<Test>::NotOperator
			);

			// Register BOB as operator
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// Now delegation should succeed.
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(100)
			));
		});
	}

	#[test]
	fn min_bid_enforced_when_delegating() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			const DELEGATION_AMOUNT: u128 = 50;
			MockFlip::credit_funds(&DELEGATOR, 200);

			let min_bid = MockMinimumFundingProvider::get_min_funding_amount();

			assert!(DELEGATION_AMOUNT < min_bid);

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			assert_noop!(
				ValidatorPallet::delegate(
					OriginTrait::signed(DELEGATOR),
					BOB,
					DelegationAmount::Some(DELEGATION_AMOUNT)
				),
				Error::<Test>::DelegationAmountBelowMinimum
			);
		});
	}

	#[test]
	fn min_bid_enforced_when_undelegating() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			MockFlip::credit_funds(&DELEGATOR, 200);

			let min_bid = MockMinimumFundingProvider::get_min_funding_amount();

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// Initial delegation should succeed.
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(min_bid)
			));

			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, min_bid)));

			// If we are about to reduce out delegation so it is below the minimum,
			// the amount will be "rounded down" to 0 and we won't end up with a dust
			// delegation entry:
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(min_bid - 1)
			));

			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), None);
		});
	}

	#[test]
	fn delegate_with_max_bid() {
		const BALANCE: u128 = 300;
		const DELEGATION_AMOUNT: u128 = 125;
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			MockFlip::credit_funds(&DELEGATOR, BALANCE);

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));
			System::reset_events();

			// Delegate with a specific max_bid
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(DELEGATION_AMOUNT)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, DELEGATION_AMOUNT)));
			assert_event_sequence!(
				Test,
				RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
					delegator: DELEGATOR,
					change: Change::Increase(DELEGATION_AMOUNT)
				}),
				RuntimeEvent::ValidatorPallet(Event::Delegated {
					delegator: DELEGATOR,
					operator: BOB,
					max_bid: DELEGATION_AMOUNT
				}),
			);

			System::reset_events();

			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(DELEGATION_AMOUNT)
			));

			cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::MaxBidUpdated {
					delegator: DELEGATOR,
					change: Change::Increase(DELEGATION_AMOUNT),
				},
			));

			// Delegate to different operator with no increase in max_bid
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				ALICE,
				DelegationAmount::Some(0)
			));
			assert_eq!(
				DelegationChoice::<Test>::get(DELEGATOR),
				Some((ALICE, DELEGATION_AMOUNT * 2))
			);

			cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::Undelegated {
					delegator: DELEGATOR,
					operator: BOB,
					max_bid: DELEGATION_AMOUNT * 2,
				},
			));
			cf_test_utilities::assert_has_event::<Test>(RuntimeEvent::ValidatorPallet(
				Event::Delegated {
					delegator: DELEGATOR,
					operator: ALICE,
					max_bid: DELEGATION_AMOUNT * 2,
				},
			));
		});
	}

	#[test]
	fn undelegate_with_decrement() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			const BALANCE: u128 = 1000;
			MockFlip::credit_funds(&DELEGATOR, BALANCE);

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// First delegate with a max_bid
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Max
			));

			// Clear events from delegation
			System::reset_events();

			// Decrement max_bid but stay delegated
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(300)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 700))); // Still delegated
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
				delegator: DELEGATOR,
				change: Change::Decrease(300),
			}));

			// Decrement again
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(200)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 500))); // Still delegated
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
				delegator: DELEGATOR,
				change: Change::Decrease(200),
			}));

			// Decrement to exactly zero - should fully undelegate
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(500)
			));
			// Verify delegation is removed after decrementing to zero
			assert_eq!(
				DelegationChoice::<Test>::get(DELEGATOR),
				None,
				"DelegationChoice should be None after decrementing to zero"
			);
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::Undelegated {
				delegator: DELEGATOR,
				operator: BOB,
				max_bid: 500,
			}));
		});
	}

	#[test]
	fn undelegate_with_decrement_overflow() {
		const BALANCE: u128 = 100;
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;

			MockFlip::credit_funds(&DELEGATOR, BALANCE);
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// Delegate with a max_bid
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Max
			));

			// Clear events from delegation
			System::reset_events();

			// Try to decrement more than the max_bid - should fully undelegate
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(BALANCE * 2)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), None);
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::Undelegated {
				delegator: DELEGATOR,
				operator: BOB,
				max_bid: BALANCE,
			}));
		});
	}

	#[test]
	fn undelegate_without_max_bid() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// Fund the account first
			MockFlip::credit_funds(&DELEGATOR, 1000);

			// Delegate without max_bid (using full balance)
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Max
			));

			// Clear events from delegation
			System::reset_events();

			// Decrement from full balance
			assert_ok!(ValidatorPallet::undelegate(
				OriginTrait::signed(DELEGATOR),
				DelegationAmount::Some(300)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 700)));
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::MaxBidUpdated {
				delegator: DELEGATOR,
				change: Change::Decrease(300),
			}));
		});
	}

	#[test]
	fn delegate_updates_existing_max_bid() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			MockFlip::credit_funds(&DELEGATOR, 1000);

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// First delegate with max balance
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(500)
			));

			// Clear events from first delegation
			System::reset_events();

			// Re-delegate with specific amount - should add to existing (capped at balance)
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Some(200)
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 700)));

			// Re-delegate with Max - should set to full balance
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 1000)));
		});
	}

	#[test]
	fn delegation_cleanup_on_account_killed() {
		new_test_ext().execute_with(|| {
			const DELEGATOR: u64 = 5000;
			MockFlip::credit_funds(&DELEGATOR, 500);

			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				BOB,
				OPERATOR_SETTINGS,
				vanity()
			));

			// Delegate with max_bid
			assert_ok!(ValidatorPallet::delegate(
				OriginTrait::signed(DELEGATOR),
				BOB,
				DelegationAmount::Max
			));
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), Some((BOB, 500)));

			// Clear events before account cleanup
			System::reset_events();

			// Simulate account being killed
			DelegatedAccountCleanup::<Test>::on_killed_account(&DELEGATOR);

			// Check that delegation data is cleaned up
			assert_eq!(DelegationChoice::<Test>::get(DELEGATOR), None);
			System::assert_last_event(RuntimeEvent::ValidatorPallet(Event::Undelegated {
				delegator: DELEGATOR,
				operator: BOB,
				max_bid: 500,
			}));
		});
	}
}

#[cfg(test)]
pub mod auction_optimization {

	use cf_primitives::FlipBalance;

	use super::*;

	const OP_1: u64 = 1001;
	const OP_2: u64 = 1002;

	const FLIP_MAX_SUPPLY: FlipBalance = 90_000_000_000_000_000_000_000_000;

	fn setup_bids(
		op_1_bids: Vec<Bid<ValidatorId, Amount>>,
		op_2_bids: Vec<Bid<ValidatorId, Amount>>,
	) {
		set_default_test_bids();
		setup_operator(OP_1, op_1_bids);
		setup_operator(OP_2, op_2_bids);
	}

	/// Funds and registers `validators` as bidders managed by `operator`, with no other bidders
	/// and no other operators.
	fn setup_operator(operator: ValidatorId, validators: Vec<Bid<ValidatorId, Amount>>) {
		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			operator,
			OPERATOR_SETTINGS,
			vanity()
		));
		add_managed_bids(operator, validators);
	}

	#[test]
	fn operator_sacrifices_its_lowest_capped_bidder() {
		// The operator's pool averages its members' bids, so a pool averaging below the bond wins
		// no seats at all. The optimiser then demotes the lowest-bidding member to concentrate the
		// pool behind the survivor. `max_bid` is what makes LOW the lowest — on balance alone it
		// would be HIGH that got demoted — and the demoted member must carry over at its capped
		// bid, not its balance.
		const LOW: ValidatorId = 100;
		const HIGH: ValidatorId = 101;
		const LOW_BALANCE: Amount = 300;
		const LOW_MAX_BID: Amount = 10;
		const HIGH_BALANCE: Amount = 100;

		new_test_ext().execute_with(|| {
			// Competing bidders that fill the authority set and set the bond well above the
			// operator's pool average of (LOW_MAX_BID + HIGH_BALANCE) / 2 = 55.
			add_bids(WINNING_BIDS.to_vec());
			setup_operator(
				OP_1,
				vec![
					Bid { bidder_id: LOW, amount: LOW_BALANCE },
					Bid { bidder_id: HIGH, amount: HIGH_BALANCE },
				],
			);

			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(LOW),
				Some(LOW_MAX_BID)
			));

			let (outcome, snapshots) =
				ValidatorPallet::resolve_auction_iteratively(&Default::default())
					.expect("auction should resolve");
			let snapshot = snapshots.get(&OP_1).expect("operator should have a snapshot");

			assert!(
				outcome.bond > (LOW_MAX_BID + HIGH_BALANCE) / 2,
				"test only exercises the optimiser if the pool average is below the bond"
			);
			assert!(
				!snapshot.validators.contains_key(&LOW),
				"capped validator should have been demoted to a delegator"
			);
			assert_eq!(
				snapshot.delegators.get(&LOW),
				Some(&LOW_MAX_BID),
				"demoted validator must be delegated at its capped bid, not its balance of {LOW_BALANCE}"
			);
		});
	}

	#[test]
	fn excluded_validator_contributes_its_capped_bid() {
		// An excluded managed validator still contributes to its operator's pool as a delegator.
		// The contribution must be its capped bid, not its balance. No competing bidders are
		// needed: the snapshot is built directly, without resolving an auction.
		const EXCLUDED: ValidatorId = 100;
		const OTHER: ValidatorId = 101;
		const BALANCE: Amount = 300;
		const MAX_BID: Amount = 10;

		new_test_ext().execute_with(|| {
			setup_operator(
				OP_1,
				vec![
					Bid { bidder_id: EXCLUDED, amount: BALANCE },
					Bid { bidder_id: OTHER, amount: BALANCE },
				],
			);

			assert_ok!(ValidatorPallet::set_validator_max_bid(
				RuntimeOrigin::signed(EXCLUDED),
				Some(MAX_BID)
			));

			let (snapshots, _) = ValidatorPallet::build_delegation_snapshots::<
				<Test as Config>::KeygenQualification,
			>(&BTreeSet::from([EXCLUDED]));

			let snapshot = snapshots.get(&OP_1).expect("operator should have a snapshot");
			assert_eq!(
				snapshot.delegators.get(&EXCLUDED),
				Some(&MAX_BID),
				"excluded validator must contribute its capped bid, not its balance of {BALANCE}"
			);
		});
	}

	#[expect(clippy::type_complexity)]
	fn create_operator_bids_combinations<A>(
		bid_combos: Vec<(Vec<A>, Vec<A>, Vec<ValidatorId>, A)>,
	) -> Vec<(Vec<Bid<ValidatorId, A>>, Vec<Bid<ValidatorId, A>>, Vec<ValidatorId>, A)> {
		bid_combos
			.into_iter()
			.map(|(op_1_bids, op_2_bids, expected_primary_candidates, expected_bond)| {
				let mut validator_id_counter: ValidatorId = 99;
				(
					op_1_bids
						.into_iter()
						.map(|amount| {
							validator_id_counter += 1;
							Bid { bidder_id: validator_id_counter, amount }
						})
						.collect(),
					op_2_bids
						.into_iter()
						.map(|amount| {
							validator_id_counter += 1;
							Bid { bidder_id: validator_id_counter, amount }
						})
						.collect(),
					expected_primary_candidates,
					expected_bond,
				)
			})
			.collect()
	}

	#[test]
	fn test_auction_optimization() {
		// the validator_ids start from 100 onwards

		let operator_bids_combinations = create_operator_bids_combinations(vec![
			// both validators from op 1 make it, only one from op 2
			(vec![150, 140], vec![130, 100], vec![100, 101, 102, 0], 120),
			// both ops combine into 1 val to make it
			(vec![80, 90], vec![60, 70], vec![101, 103, 0, 1], 120),
			// op 1 converts bid to one val to make it, op 2 can't make it even if he combines into
			// 1
			(vec![90, 95], vec![50, 45], vec![101, 0, 1, 2], 110),
			// op 2 can now make it by combining 3 vals into 1 to make it and op 1 combines 2 into
			// 1.
			(vec![90, 95], vec![50, 45, 30], vec![101, 102, 0, 1], 120),
			// op 2 combines into 2
			(vec![90, 95], vec![80, 90, 95], vec![101, 103, 104, 0], 120),
			// both consolidate their vals when they have nodes at the boundary of cutoff such that
			// some vals make it and some dont. We still consolidate the bids to increase the
			// number of vals in the set
			(vec![220, 205, 200], vec![150, 140, 130], vec![100, 101, 103, 104], 210),
		]);

		for (mut op_1_bids, mut op_2_bids, expected_primary_candidates, expected_bond) in
			operator_bids_combinations
		{
			new_test_ext().then_execute_with_checks(|| {
				setup_bids(op_1_bids.clone(), op_2_bids.clone());

				ValidatorPallet::start_authority_rotation();

				if let RuntimeEvent::ValidatorPallet(Event::RotationPhaseUpdated {
					new_phase:
						RotationPhase::KeygensInProgress(RotationState {
							primary_candidates,
							banned: _,
							bond,
							new_epoch_index: _,
						}),
				}) = last_event::<Test>()
				{
					assert_eq!(
						primary_candidates.into_iter().collect::<BTreeSet<_>>(),
						expected_primary_candidates.clone().into_iter().collect::<BTreeSet<_>>()
					);
					assert_eq!(bond, expected_bond);

					let max_op1_bidder =
						op_1_bids.iter().max_by_key(|b| b.amount).unwrap().bidder_id;
					let max_op2_bidder =
						op_2_bids.iter().max_by_key(|b| b.amount).unwrap().bidder_id;

					assert_eq!(
						DelegationSnapshots::<Test>::get(CurrentEpoch::<Test>::get() + 1, OP_1)
							.unwrap(),
						DelegationSnapshot {
							operator: OP_1,
							validators: op_1_bids
								.extract_if(.., |Bid { bidder_id, amount: _ }| {
									expected_primary_candidates.contains(bidder_id) ||
										*bidder_id == max_op1_bidder
								})
								.map(|Bid { bidder_id, amount }| (bidder_id, amount))
								.collect(),
							delegators: op_1_bids
								.into_iter()
								.map(|Bid { bidder_id, amount }| (bidder_id, amount))
								.collect(),
							delegation_fee_bps: OPERATOR_SETTINGS.fee_bps,
						}
					);

					assert_eq!(
						DelegationSnapshots::<Test>::get(CurrentEpoch::<Test>::get() + 1, OP_2)
							.unwrap(),
						DelegationSnapshot {
							operator: OP_2,
							validators: op_2_bids
								.extract_if(.., |Bid { bidder_id, amount: _ }| {
									expected_primary_candidates.contains(bidder_id) ||
										*bidder_id == max_op2_bidder
								})
								.map(|Bid { bidder_id, amount }| (bidder_id, amount))
								.collect(),
							delegators: op_2_bids
								.into_iter()
								.map(|Bid { bidder_id, amount }| (bidder_id, amount))
								.collect(),
							delegation_fee_bps: OPERATOR_SETTINGS.fee_bps,
						}
					);
				} else {
					panic!("auction optimization test error: expected event not found ")
				}
			});
		}
	}

	#[quickcheck]
	fn test_auction_optimization_invariants(
		bid_combos: Vec<(Vec<FlipBalance>, Vec<FlipBalance>)>,
	) -> TestResult {
		if create_operator_bids_combinations(
			bid_combos
				.into_iter()
				.map(|(b1, b2)| {
					(
						b1.into_iter()
							.take(MAX_VALIDATORS_PER_OPERATOR)
							.map(|b| b % FLIP_MAX_SUPPLY)
							.collect(),
						b2.into_iter()
							.take(MAX_VALIDATORS_PER_OPERATOR)
							.map(|b| b % FLIP_MAX_SUPPLY)
							.collect(),
						Default::default(),
						Default::default(),
					)
				})
				.collect::<Vec<_>>(),
		)
		.into_iter()
		.any(|(op_1_bids, op_2_bids, _, _)| {
			new_test_ext()
				.then_execute_with_checks(|| -> bool {
					setup_bids(op_1_bids, op_2_bids);

					let single_auction_outcome =
						ValidatorPallet::run_initial_auction(&Default::default()).unwrap().0;

					ValidatorPallet::start_authority_rotation();

					if let RuntimeEvent::ValidatorPallet(Event::RotationPhaseUpdated {
						new_phase:
							RotationPhase::KeygensInProgress(RotationState {
								primary_candidates: _,
								banned: _,
								bond,
								new_epoch_index: _,
							}),
					}) = last_event::<Test>()
					{
						let future_epoch = CurrentEpoch::<Test>::get() + 1;
						for snapshot in
							DelegationSnapshots::<Test>::iter_prefix_values(future_epoch)
						{
							snapshot.validators.iter().for_each(|(val, _)| {
								assert_eq!(
									ValidatorToOperator::<Test>::get(future_epoch, val).unwrap(),
									snapshot.operator
								);
								assert_eq!(
									OperatorChoice::<Test>::get(val).unwrap(),
									snapshot.operator
								)
							})
						}
						bond < single_auction_outcome.bond
					} else {
						true
					}
				})
				.into_context()
		}) {
			TestResult::failed()
		} else {
			TestResult::passed()
		}
	}
}

#[cfg(test)]
mod delegation_splitting {
	use super::*;
	use crate::delegation::DelegationSnapshot;

	/*
	 * Test conventions:
	 * - Operator has id 0
	 * - Validator has id 1
	 * - Delegators have ids 2, 3, ...
	 */

	const BID: u128 = 1_000_000_000;
	const REWARD: u128 = 100_000_000;

	fn split_amount(
		total: u128,
		delegator_bids: Vec<u128>,
		delegation_fee_bps: u32,
		bond: Option<u128>,
	) -> BTreeMap<u64, u128> {
		let snapshot = DelegationSnapshot::<u64, u128> {
			operator: 0,
			validators: BTreeMap::from_iter([(1, BID)]),
			delegators: delegator_bids
				.into_iter()
				.enumerate()
				.map(|(i, b)| ((i + 2) as u64, b))
				.collect(),
			delegation_fee_bps,
		};

		// If not specified, assume optimal bond.
		let bond = bond.unwrap_or_else(|| snapshot.avg_bid());
		assert!(
			bond <= snapshot.avg_bid(),
			"The test requires a bond less than or equal to the average bid. Bond: {bond}, avg_bid: {}",
			snapshot.avg_bid()
		);

		snapshot.distribute(total, bond).map(|(k, v)| (*k, v)).collect()
	}

	#[test]
	fn no_operator_fee() {
		new_test_ext().execute_with(|| {
			assert_eq!(
				split_amount(REWARD * 7, vec![BID, 2 * BID, 3 * BID], 0, None),
				BTreeMap::from_iter([
					(0, 0),
					(1, REWARD),
					(2, REWARD),
					(3, 2 * REWARD),
					(4, 3 * REWARD),
				])
			);
		});
	}

	#[test]
	fn with_operator_fee() {
		new_test_ext().execute_with(|| {
			// 20% operator fee
			assert_eq!(
				split_amount(REWARD * 7, vec![BID, 2 * BID, 3 * BID], 2000, None),
				BTreeMap::from_iter(
					[
						// Operator gets 20 % of delegator total
						(0, (REWARD * 6 / 5)),
						(1, REWARD),
						(2, REWARD),
						(3, 2 * REWARD),
						(4, 3 * REWARD),
					]
					.into_iter()
					// Delegator reward is reduced by 20%.
					.map(|(k, v)| if k > 1 { (k, v * 4 / 5) } else { (k, v) })
					.collect::<BTreeMap<_, _>>()
				)
			);
		});
	}

	#[test]
	fn with_delegation_limit_no_fee() {
		new_test_ext().execute_with(|| {
			// TOTAL DELEGATOR BID: 6 * BID
			// VALIDATOR BID: BID
			// BOND: 4 * BID
			// VALIDATOR GETS 1/4 OF TOTAL REWARD = REWARD
			const VALIDATOR_REWARD: u128 = REWARD;
			// DELEGATORS GET 3/4 OF TOTAL REWARD = REWARD * 3
			const DELEGATOR_REWARD: u128 = REWARD * 3;
			assert_eq!(
				split_amount(REWARD * 4, vec![BID, 2 * BID, 3 * BID], 0, Some(4 * BID)),
				BTreeMap::from_iter([
					(0, 0),
					(1, VALIDATOR_REWARD),
					(2, DELEGATOR_REWARD / 6),
					(3, DELEGATOR_REWARD * 2 / 6),
					(4, DELEGATOR_REWARD * 3 / 6),
				])
			);
		});
	}

	#[test]
	fn with_delegation_limit_and_fee() {
		// TOTAL BID: 6 * BID
		// VALIDATOR BID: BID
		// BOND: 4 * BID
		// VALIDATOR GETS 1/4 OF TOTAL REWARD = REWARD
		const VALIDATOR_REWARD: u128 = REWARD;
		// DELEGATORS GET 3/4 OF TOTAL REWARD = REWARD * 3
		// BUT OPERATOR TAKES 20% OF THAT
		const DELEGATOR_REWARD: u128 = REWARD * 3;
		const OPERATOR_FEE: u128 = DELEGATOR_REWARD / 5;
		const NET_DELEGATOR_REWARD: u128 = DELEGATOR_REWARD - OPERATOR_FEE;
		new_test_ext().execute_with(|| {
			// 20% operator fee
			assert_eq!(
				split_amount(REWARD * 4, vec![BID, 2 * BID, 3 * BID], 2000, Some(4 * BID)),
				BTreeMap::from_iter([
					// Operator gets 20 % of *capped* delegator total
					(0, OPERATOR_FEE),
					(1, VALIDATOR_REWARD),
					(2, NET_DELEGATOR_REWARD / 6),
					(3, NET_DELEGATOR_REWARD * 2 / 6),
					(4, NET_DELEGATOR_REWARD * 3 / 6),
				])
			);
		});
	}

	#[test]
	fn block_delegator_requires_account_exists_with_allow_default() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Allow
				},
				vanity()
			));

			// Try to block a non-existent account (adds to exceptions list)
			assert_noop!(
				ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), NOBODY),
				Error::<Test>::AccountDoesNotExist
			);

			// Verify that blocking an existing account still works
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), BOB));
		});
	}

	#[test]
	fn allow_delegator_requires_account_exists_with_deny_default() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Deny
				},
				vanity()
			));

			// Try to allow a non-existent account (adds to exceptions list)
			assert_noop!(
				ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), NOBODY),
				Error::<Test>::AccountDoesNotExist
			);

			// Verify that allowing an existing account still works
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), BOB));
		});
	}

	#[test]
	fn block_delegator_succeeds_for_nonexistent_account_with_deny_default() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Deny
				},
				vanity()
			));

			// Blocking a non-existent account should succeed (removes from exceptions list - no-op)
			assert_ok!(ValidatorPallet::block_delegator(OriginTrait::signed(ALICE), NOBODY));
		});
	}

	#[test]
	fn allow_delegator_succeeds_for_nonexistent_account_with_allow_default() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				ALICE,
				OperatorSettings {
					fee_bps: DEFAULT_MIN_OPERATOR_FEE,
					delegation_acceptance: DelegationAcceptance::Allow
				},
				vanity()
			));

			// Allowing a non-existent account should succeed (removes from exceptions list - no-op)
			assert_ok!(ValidatorPallet::allow_delegator(OriginTrait::signed(ALICE), NOBODY));
		});
	}
}

#[test]
fn test_delegated_rewards_distribution_correctly_distributes_to_snapshot() {
	use crate::delegation::DelegatedRewardsDistribution;
	use cf_traits::RewardsDistribution;

	new_test_ext().execute_with(|| {
		const VALIDATOR: u64 = 100;
		const OPERATOR: u64 = 200;
		const DELEGATOR1: u64 = 300;
		const DELEGATOR2: u64 = 400;

		// Mock issuance that tracks minted amounts
		#[derive(Default)]
		struct TestMintTracker;

		impl TestMintTracker {
			fn get_minted() -> BTreeMap<u64, u128> {
				frame_support::storage::unhashed::get(b"test_minted").unwrap_or_default()
			}

			fn add_minted(account: &u64, amount: u128) {
				let mut minted = Self::get_minted();
				*minted.entry(*account).or_insert(0) += amount;
				frame_support::storage::unhashed::put(b"test_minted", &minted);
			}
		}

		const EPOCH: u32 = 10;
		const BOND: u128 = 1_000_000u128; // Validator + delegators
		const VALIDATOR_BID: u128 = 200_000u128;
		const DELEGATOR1_BID: u128 = 500_000u128;
		const DELEGATOR2_BID: u128 = 1_500_000u128;
		const REWARD_AMOUNT: u128 = 100_000u128;

		crate::CurrentEpoch::<Test>::put(EPOCH);
		crate::HistoricalBonds::<Test>::insert(EPOCH, BOND);

		DelegationSnapshot::<u64, u128> {
			operator: OPERATOR,
			validators: [(VALIDATOR, VALIDATOR_BID)].into_iter().collect(),
			delegators: [(DELEGATOR1, DELEGATOR1_BID), (DELEGATOR2, DELEGATOR2_BID)]
				.into_iter()
				.collect(),
			delegation_fee_bps: 2000, // 20% fee
		}
		.register_for_epoch::<Test>(EPOCH);

		// Distribute rewards to the validator.
		DelegatedRewardsDistribution::<Test>::distribute(
			EPOCH,
			REWARD_AMOUNT,
			&VALIDATOR,
			TestMintTracker::add_minted,
		);

		// Check minted amounts
		let minted = TestMintTracker::get_minted();

		// With stakes: validator 1M, delegator1 2M, delegator2 3M = 6M total
		const EXPECTED_VALIDATOR_REWARD: u128 = REWARD_AMOUNT * VALIDATOR_BID / BOND;
		assert_eq!(minted.get(&VALIDATOR), Some(&EXPECTED_VALIDATOR_REWARD));

		const REMAINING_REWARD: u128 = REWARD_AMOUNT - EXPECTED_VALIDATOR_REWARD;
		assert_eq!(minted.get(&OPERATOR), Some(&(REMAINING_REWARD / 5))); // 20%

		const DELEGATOR_PORTION: u128 = REMAINING_REWARD * 4 / 5; // 80%
		assert_eq!(minted.get(&DELEGATOR1), Some(&(DELEGATOR_PORTION / 4)));

		// Delegator2 has 3M out of 5M total delegator stake = 3/5
		assert_eq!(minted.get(&DELEGATOR2), Some(&(DELEGATOR_PORTION * 3 / 4)));

		// Verify total
		let total_minted: u128 = minted.values().sum();
		assert_eq!(total_minted, REWARD_AMOUNT);
	});
}

#[test]
fn distribute_all_matches_looped_distribute() {
	use crate::delegation::DelegatedRewardsDistribution;
	use cf_traits::RewardsDistribution;

	new_test_ext().execute_with(|| {
		const VALIDATOR_A: u64 = 100;
		const VALIDATOR_B: u64 = 101;
		const OPERATOR: u64 = 200;
		const DELEGATOR1: u64 = 300;
		const DELEGATOR2: u64 = 400;
		const SOLO_VALIDATOR: u64 = 500;
		const LOSING_OPERATOR: u64 = 600;
		const LOSING_VALIDATOR: u64 = 601;
		const LOSING_DELEGATOR: u64 = 602;

		const EPOCH: u32 = 10;
		const BOND: u128 = 1_000_000u128;
		const PER_BENEFICIARY_AMOUNT: u128 = 100_000u128;

		crate::CurrentEpoch::<Test>::put(EPOCH);
		crate::HistoricalBonds::<Test>::insert(EPOCH, BOND);
		crate::HistoricalAuthorities::<Test>::insert(
			EPOCH,
			vec![VALIDATOR_A, VALIDATOR_B, SOLO_VALIDATOR],
		);

		DelegationSnapshot::<u64, u128> {
			operator: OPERATOR,
			validators: [(VALIDATOR_A, 200_000u128), (VALIDATOR_B, 300_000u128)]
				.into_iter()
				.collect(),
			delegators: [(DELEGATOR1, 500_000u128), (DELEGATOR2, 1_500_000u128)]
				.into_iter()
				.collect(),
			delegation_fee_bps: 2000, // 20% fee
		}
		.register_for_epoch::<Test>(EPOCH);

		// An operator whose pooled stake didn't clear the bond: its snapshot is registered for
		// the epoch, but its sole validator is not an authority and must not earn anything.
		DelegationSnapshot::<u64, u128> {
			operator: LOSING_OPERATOR,
			validators: [(LOSING_VALIDATOR, 100_000u128)].into_iter().collect(),
			delegators: [(LOSING_DELEGATOR, 400_000u128)].into_iter().collect(),
			delegation_fee_bps: 2000,
		}
		.register_for_epoch::<Test>(EPOCH);

		let beneficiaries = [VALIDATOR_A, VALIDATOR_B, SOLO_VALIDATOR];

		// Ground truth: loop `distribute` once per authority with an even share, accumulating
		// into a single map.
		let mut looped = BTreeMap::new();
		for beneficiary in &beneficiaries {
			DelegatedRewardsDistribution::<Test>::distribute(
				EPOCH,
				PER_BENEFICIARY_AMOUNT,
				beneficiary,
				|account, amount| {
					looped
						.entry(*account)
						.and_modify(|a: &mut u128| *a += amount)
						.or_insert(amount);
				},
			);
		}

		let mut batched = BTreeMap::new();
		DelegatedRewardsDistribution::<Test>::distribute_all(
			EPOCH,
			PER_BENEFICIARY_AMOUNT * beneficiaries.len() as u128,
			|account, amount| {
				batched
					.entry(*account)
					.and_modify(|a: &mut u128| *a += amount)
					.or_insert(amount);
			},
		);

		assert_eq!(batched, looped);

		// The solo authority (no operator) is settled with its full share directly.
		assert_eq!(batched.get(&SOLO_VALIDATOR), Some(&PER_BENEFICIARY_AMOUNT));

		// The losing operator's snapshot earns nothing.
		assert_eq!(batched.get(&LOSING_OPERATOR), None);
		assert_eq!(batched.get(&LOSING_VALIDATOR), None);
		assert_eq!(batched.get(&LOSING_DELEGATOR), None);

		// Total settled equals beneficiaries.len() * per_beneficiary_amount.
		let total: u128 = batched.values().sum();
		assert_eq!(total, PER_BENEFICIARY_AMOUNT * beneficiaries.len() as u128);
	});
}

mod zero_bond {
	use super::*;
	use crate::delegation::{distribute, DelegatedRewardsDistribution};
	use cf_traits::RewardsDistribution;

	const EPOCH: u32 = 10;
	const VALIDATOR: u64 = 100;
	const OPERATOR: u64 = 200;
	const DELEGATOR: u64 = 300;

	/// Registers a delegated snapshot for `EPOCH` without recording a bond for it.
	fn setup() {
		crate::CurrentEpoch::<Test>::put(EPOCH);
		crate::HistoricalAuthorities::<Test>::insert(EPOCH, vec![VALIDATOR]);
		DelegationSnapshot::<u64, u128> {
			operator: OPERATOR,
			validators: [(VALIDATOR, 200_000u128)].into_iter().collect(),
			delegators: [(DELEGATOR, 800_000u128)].into_iter().collect(),
			delegation_fee_bps: 2000,
		}
		.register_for_epoch::<Test>(EPOCH);
		assert!(crate::HistoricalBonds::<Test>::try_get(EPOCH).is_err());
	}

	#[test]
	#[cfg_attr(
		debug_assertions,
		should_panic(expected = "No bond recorded for epoch 10; skipping reward distribution.")
	)]
	fn distribute_all_skips_epoch_without_bond() {
		new_test_ext().execute_with(|| {
			setup();
			DelegatedRewardsDistribution::<Test>::distribute_all(EPOCH, 100_000, |_, _| {
				panic!("nothing should be settled without a bond")
			});
		});
	}

	#[test]
	#[cfg_attr(
		debug_assertions,
		should_panic(expected = "No bond recorded for epoch 10. Settling directly with validator")
	)]
	fn distribute_settles_with_validator_without_bond() {
		new_test_ext().execute_with(|| {
			setup();
			let mut settled = vec![];
			distribute::<Test>(EPOCH, &VALIDATOR, 100_000, |account, amount| {
				settled.push((*account, amount));
			});
			assert_eq!(settled, vec![(VALIDATOR, 100_000)]);
		});
	}
}

#[cfg(test)]
mod keygen_failure_with_delegation {
	use super::*;
	use crate::delegation::DelegationSnapshot;
	use cf_traits::KeyRotationStatusOuter;

	const OPERATOR: u64 = 1000;
	const VALIDATOR_1: u64 = 100;
	const VALIDATOR_2: u64 = 101;
	const VALIDATOR_3: u64 = 102;
	const OPERATOR_2: u64 = 1001;
	const VALIDATOR_4: u64 = 103;
	const VALIDATOR_5: u64 = 104;
	const VALIDATOR_6: u64 = 105;
	const DELEGATOR: u64 = 200;

	fn setup_operator_with_validators() {
		// Synchronize MockEpochInfo with the pallet's CurrentEpoch
		// This is necessary because from_auction_outcome uses T::EpochInfo::epoch_index()
		// which in tests returns MockEpochInfo's value, not CurrentEpoch storage
		MockEpochInfo::set_epoch(GENESIS_EPOCH);

		// Add default test bids first to ensure auction will succeed
		set_default_test_bids();

		// Register operator
		MockFlip::credit_funds(&OPERATOR, 1000);
		assert_ok!(ValidatorPallet::register_operator(
			RuntimeOrigin::root(),
			OPERATOR,
			OPERATOR_SETTINGS,
			vanity()
		));

		// Setup validators with high bids so they win the auction
		// Default WINNING_BIDS are 120, 120, 110, 105 so we need higher amounts
		add_managed_bids(
			OPERATOR,
			vec![
				Bid { bidder_id: VALIDATOR_1, amount: 500 },
				Bid { bidder_id: VALIDATOR_2, amount: 400 },
				Bid { bidder_id: VALIDATOR_3, amount: 300 },
			],
		);

		// Setup a delegator
		MockFlip::credit_funds(&DELEGATOR, 500);
		assert_ok!(ValidatorPallet::delegate(
			OriginTrait::signed(DELEGATOR),
			OPERATOR,
			DelegationAmount::Max
		));
	}

	fn setup_two_operators_with_validators() {
		MockEpochInfo::set_epoch(GENESIS_EPOCH);
		set_default_test_bids();

		for (operator, validators) in [
			(OPERATOR, [VALIDATOR_1, VALIDATOR_2, VALIDATOR_3]),
			(OPERATOR_2, [VALIDATOR_4, VALIDATOR_5, VALIDATOR_6]),
		] {
			MockFlip::credit_funds(&operator, 1000);
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				operator,
				OPERATOR_SETTINGS,
				vanity()
			));

			add_managed_bids(
				operator,
				validators
					.iter()
					.enumerate()
					.map(|(idx, validator)| Bid {
						bidder_id: *validator,
						amount: 600 - (idx as u128 * 50),
					})
					.collect(),
			);
		}
	}

	#[test]
	fn maybe_optimize_bid_moves_lowest_validator_to_delegator() {
		new_test_ext().execute_with(|| {
			let mut snapshot = DelegationSnapshot::<u64, u128> {
				operator: OPERATOR,
				validators: BTreeMap::from_iter([(VALIDATOR_1, 150), (VALIDATOR_2, 120)]),
				delegators: BTreeMap::new(),
				delegation_fee_bps: 2000,
			};

			// avg_bid = (150 + 120) / 2 = 135 which is below bond of 200,
			// so maybe_optimize_bid should move the lowest (VALIDATOR_2) to delegators.
			let outcome = AuctionOutcome { winners: vec![], bond: 200 };
			snapshot.maybe_optimize_bid(&outcome);

			assert!(!snapshot.validators.contains_key(&VALIDATOR_2));
			assert_eq!(snapshot.delegators.get(&VALIDATOR_2), Some(&120));
			assert_eq!(snapshot.validators.len(), 1);
			assert_eq!(snapshot.delegators.len(), 1);
		});
	}

	#[test]
	fn fresh_rotation_clears_pending_delegation_registrations() {
		const STALE_OPERATOR: u64 = 2000;
		const STALE_VALIDATOR: u64 = 201;
		const STALE_MAPPING_VALIDATOR: u64 = 202;

		new_test_ext().execute_with(|| {
			setup_operator_with_validators();
			let next_epoch = CurrentEpoch::<Test>::get() + 1;

			// Model state left by an aborted attempt: one operator will be overwritten by the
			// fresh auction, while the other will not be present in its result.
			DelegationSnapshot::<u64, u128> {
				operator: OPERATOR,
				validators: [(STALE_MAPPING_VALIDATOR, 100)].into_iter().collect(),
				delegators: Default::default(),
				delegation_fee_bps: DEFAULT_MIN_OPERATOR_FEE,
			}
			.register_for_epoch::<Test>(next_epoch);
			DelegationSnapshot::<u64, u128> {
				operator: STALE_OPERATOR,
				validators: [(STALE_VALIDATOR, 100)].into_iter().collect(),
				delegators: Default::default(),
				delegation_fee_bps: DEFAULT_MIN_OPERATOR_FEE,
			}
			.register_for_epoch::<Test>(next_epoch);

			ValidatorPallet::start_authority_rotation();

			let snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(snapshot.validators.contains_key(&VALIDATOR_1));
			assert_eq!(ValidatorToOperator::<Test>::get(next_epoch, VALIDATOR_1), Some(OPERATOR));

			assert!(!snapshot.validators.contains_key(&STALE_MAPPING_VALIDATOR));
			assert_eq!(ValidatorToOperator::<Test>::get(next_epoch, STALE_MAPPING_VALIDATOR), None);
			assert!(!DelegationSnapshots::<Test>::contains_key(next_epoch, STALE_OPERATOR));
			assert_eq!(ValidatorToOperator::<Test>::get(next_epoch, STALE_VALIDATOR), None);
		});
	}

	#[test]
	fn keygen_failure_updates_delegation_snapshot() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			// Start rotation - this will create delegation snapshots
			ValidatorPallet::start_authority_rotation();

			let next_epoch = CurrentEpoch::<Test>::get() + 1;

			// Verify initial snapshot has all 3 validators
			let initial_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert_eq!(initial_snapshot.validators.len(), 3);
			assert!(initial_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(initial_snapshot.validators.contains_key(&VALIDATOR_2));
			assert!(initial_snapshot.validators.contains_key(&VALIDATOR_3));

			// Verify ValidatorToOperator mapping exists
			assert_eq!(
				ValidatorToOperator::<Test>::get(next_epoch, VALIDATOR_1),
				Some(OPERATOR),
				"VALIDATOR_1 should be mapped to OPERATOR"
			);

			// Simulate keygen failure with VALIDATOR_1 as offender
			MockKeyRotatorA::failed([VALIDATOR_1]);
			System::reset_events();

			// Check key rotator status before on_initialize
			let status = <Test as crate::Config>::KeyRotator::status();
			assert!(
				matches!(status, AsyncResult::Ready(KeyRotationStatusOuter::Failed(ref offenders)) if offenders.contains(&VALIDATOR_1)),
				"Expected Failed status with VALIDATOR_1 as offender, got: {:?}",
				status
			);

			// Check rotation phase
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			Pallet::<Test>::on_initialize(1);

			// Verify snapshot was updated - VALIDATOR_1 moved to delegators
			let updated_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert_eq!(
				updated_snapshot.validators.len(),
				2,
				"Snapshot validators: {:?}, delegators: {:?}",
				updated_snapshot.validators,
				updated_snapshot.delegators
			);
			assert!(!updated_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(updated_snapshot.validators.contains_key(&VALIDATOR_2));
			assert!(updated_snapshot.validators.contains_key(&VALIDATOR_3));

			// VALIDATOR_1 should now be a delegator
			assert!(updated_snapshot.delegators.contains_key(&VALIDATOR_1));
			assert_eq!(updated_snapshot.delegators.get(&VALIDATOR_1), Some(&500));
		});
	}

	#[test]
	fn keygen_failure_emits_auction_completed_when_snapshot_updated() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			// Start rotation
			ValidatorPallet::start_authority_rotation();

			// Verify we're in KeygensInProgress
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			// Simulate keygen failure
			MockKeyRotatorA::failed([VALIDATOR_1]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			// Should emit AuctionCompleted event (re-auction happened)
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			}));
		});
	}

	#[test]
	fn keygen_failure_excludes_banned_managed_from_primary_candidates() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			ValidatorPallet::start_authority_rotation();
			MockKeyRotatorA::failed([VALIDATOR_1]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			if let RotationPhase::KeygensInProgress(state) = CurrentRotationPhase::<Test>::get() {
				assert!(
					!state.primary_candidates.contains(&VALIDATOR_1),
					"banned managed validator should be excluded from primary candidates"
				);
			} else {
				panic!("unexpected rotation phase: {:?}", CurrentRotationPhase::<Test>::get());
			}
		});
	}

	#[test]
	fn reauction_failure_aborts_rotation_without_persisting_snapshots() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			ValidatorPallet::start_authority_rotation();
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			let initial_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(initial_snapshot.validators.contains_key(&VALIDATOR_1));

			// Force re-auction failure by invalidating parameters after rotation started.
			AuctionParameters::<Test>::put(SetSizeParameters {
				min_size: 0,
				max_size: 0,
				max_expansion: 0,
			});

			MockKeyRotatorA::failed([VALIDATOR_1]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			assert_rotation_aborted();

			let post_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(post_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(!post_snapshot.delegators.contains_key(&VALIDATOR_1));
		});
	}

	#[test]
	fn handover_failure_with_candidate_updates_snapshots_and_restarts_keygen() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			ValidatorPallet::start_authority_rotation();
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			MockKeyRotatorA::keygen_success();
			System::reset_events();
			Pallet::<Test>::on_initialize(1);
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeyHandoversInProgress(..)
			));

			MockKeyRotatorA::failed([VALIDATOR_1]);
			System::reset_events();
			Pallet::<Test>::on_initialize(2);

			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			let updated_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(!updated_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(updated_snapshot.delegators.contains_key(&VALIDATOR_1));

			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			}));
		});
	}

	#[test]
	fn handover_failure_with_non_candidate_does_not_reauction_or_update_snapshots() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			ValidatorPallet::start_authority_rotation();
			MockKeyRotatorA::keygen_success();
			System::reset_events();
			Pallet::<Test>::on_initialize(1);
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeyHandoversInProgress(..)
			));

			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			let initial_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(initial_snapshot.validators.contains_key(&VALIDATOR_1));

			MockKeyRotatorA::failed([DELEGATOR]);
			System::reset_events();
			Pallet::<Test>::on_initialize(2);

			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeyHandoversInProgress(..)
			));

			let updated_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(updated_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(!updated_snapshot.delegators.contains_key(&VALIDATOR_1));

			let auction_completed_emitted = System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			});
			assert!(
				!auction_completed_emitted,
				"AuctionCompleted should not be emitted for non-candidate handover failure"
			);
		});
	}

	#[test]
	fn independent_validator_failure_triggers_reauction() {
		new_test_ext().execute_with(|| {
			// Setup independent validators (no operator) using add_bids
			set_default_test_bids();
			let independent_validator = 500u64;
			add_bids(vec![Bid { bidder_id: independent_validator, amount: 200 }]);

			// Start rotation
			ValidatorPallet::start_authority_rotation();

			// Get current phase to verify keygen started
			let phase = CurrentRotationPhase::<Test>::get();
			assert!(matches!(phase, RotationPhase::KeygensInProgress(..)));
			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			// Only the genesis authorities' operators have snapshots.
			assert!(DelegationSnapshots::<Test>::iter_prefix(next_epoch)
				.all(|(operator, _)| GENESIS_AUTHORITY_OPERATORS.contains(&operator)));
			assert_eq!(ValidatorToOperator::<Test>::get(next_epoch, independent_validator), None);

			// Simulate keygen failure with independent validator
			MockKeyRotatorA::failed([independent_validator]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			// Should emit AuctionCompleted (re-auction happened)
			let auction_completed_emitted = System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			});

			assert!(
				auction_completed_emitted,
				"AuctionCompleted should be emitted for independent validator failure"
			);
			assert!(DelegationSnapshots::<Test>::iter_prefix(next_epoch)
				.all(|(operator, _)| GENESIS_AUTHORITY_OPERATORS.contains(&operator)));

			if let RotationPhase::KeygensInProgress(state) = CurrentRotationPhase::<Test>::get() {
				assert!(
					!state.primary_candidates.contains(&independent_validator),
					"banned independent validator should be excluded from primary candidates"
				);
			} else {
				panic!("unexpected rotation phase: {:?}", CurrentRotationPhase::<Test>::get());
			}
		});
	}

	#[test]
	fn keygen_aborts_when_candidates_below_min_size() {
		new_test_ext().execute_with(|| {
			set_default_test_bids();

			ValidatorPallet::start_authority_rotation();
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			// Make the minimum size unattainable to force NotEnoughCandidates.
			AuctionParameters::<Test>::put(SetSizeParameters {
				min_size: 100,
				max_size: 100,
				max_expansion: 0,
			});

			MockKeyRotatorA::failed([ALICE]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			assert_rotation_aborted();
		});
	}

	#[test]
	fn mixed_offenders_trigger_reauction_and_exclude_independent() {
		new_test_ext().execute_with(|| {
			setup_operator_with_validators();

			// Add an independent validator (no operator).
			let independent_validator = 555u64;
			add_bids(vec![Bid { bidder_id: independent_validator, amount: 250 }]);

			ValidatorPallet::start_authority_rotation();
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			MockKeyRotatorA::failed([VALIDATOR_1, independent_validator]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			// Managed validator should be moved into delegators.
			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			let updated_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			assert!(!updated_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(updated_snapshot.delegators.contains_key(&VALIDATOR_1));

			// Re-auction should be triggered.
			assert!(System::events().iter().any(|record| {
				matches!(record.event, RuntimeEvent::ValidatorPallet(Event::AuctionCompleted(..)))
			}));

			// Independent offender should not be selected as a primary candidate.
			if let RotationPhase::KeygensInProgress(state) = CurrentRotationPhase::<Test>::get() {
				assert!(
					!state.primary_candidates.contains(&independent_validator),
					"independent offender should be excluded from primary candidates"
				);
			} else {
				panic!("unexpected rotation phase: {:?}", CurrentRotationPhase::<Test>::get());
			}
		});
	}

	#[test]
	fn multi_operator_ban_updates_all_snapshots() {
		new_test_ext().execute_with(|| {
			setup_two_operators_with_validators();

			ValidatorPallet::start_authority_rotation();
			assert!(matches!(
				CurrentRotationPhase::<Test>::get(),
				RotationPhase::KeygensInProgress(..)
			));

			let next_epoch = CurrentEpoch::<Test>::get() + 1;
			let op1_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			let op2_snapshot = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR_2).unwrap();
			assert!(op1_snapshot.validators.contains_key(&VALIDATOR_1));
			assert!(op2_snapshot.validators.contains_key(&VALIDATOR_4));

			MockKeyRotatorA::failed([VALIDATOR_1, VALIDATOR_4]);
			System::reset_events();
			Pallet::<Test>::on_initialize(1);

			let updated_op1 = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR).unwrap();
			let updated_op2 = DelegationSnapshots::<Test>::get(next_epoch, OPERATOR_2).unwrap();

			assert!(!updated_op1.validators.contains_key(&VALIDATOR_1));
			assert!(updated_op1.delegators.contains_key(&VALIDATOR_1));
			assert!(!updated_op2.validators.contains_key(&VALIDATOR_4));
			assert!(updated_op2.delegators.contains_key(&VALIDATOR_4));
		});
	}
}

mod grandpa_delegation {
	use super::*;
	use sp_consensus_grandpa::{AuthorityId as GrandpaAuthorityId, AuthoritySignature};
	use sp_core::ed25519;

	fn dummy_grandpa_args() -> (GrandpaAuthorityId, GrandpaAuthorityId, AuthoritySignature) {
		let caller_key = GrandpaAuthorityId::from(ed25519::Public::from_raw([1u8; 32]));
		let delegate_key = GrandpaAuthorityId::from(ed25519::Public::from_raw([2u8; 32]));
		let sig = AuthoritySignature::from(ed25519::Signature::from_raw([0u8; 64]));
		(caller_key, delegate_key, sig)
	}

	#[test]
	fn delegate_grandpa_vote_fails_for_non_validator() {
		new_test_ext().then_execute_with_checks(|| {
			let (caller_key, delegate_key, sig) = dummy_grandpa_args();
			// Account 42 is not a registered validator.
			assert_noop!(
				ValidatorPallet::delegate_grandpa_vote(
					RuntimeOrigin::signed(42u64),
					caller_key,
					delegate_key,
					sig,
				),
				BadOrigin,
			);
		});
	}

	#[test]
	fn delegate_grandpa_vote_blocked_during_rotation() {
		new_test_ext().then_execute_with_checks(|| {
			set_default_test_bids();
			// Start a rotation so the phase is KeygensInProgress.
			ValidatorPallet::start_authority_rotation();
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));

			let authority = GENESIS_AUTHORITIES[0];
			let (caller_key, delegate_key, sig) = dummy_grandpa_args();
			assert_noop!(
				ValidatorPallet::delegate_grandpa_vote(
					RuntimeOrigin::signed(authority),
					caller_key,
					delegate_key,
					sig,
				),
				Error::<Test>::RotationInProgress,
			);
		});
	}

	#[test]
	fn revoke_grandpa_delegation_blocked_during_rotation() {
		new_test_ext().then_execute_with_checks(|| {
			set_default_test_bids();
			ValidatorPallet::start_authority_rotation();
			assert_rotation_phase_matches!(RotationPhase::KeygensInProgress(..));

			let authority = GENESIS_AUTHORITIES[0];
			let (caller_key, _, _) = dummy_grandpa_args();
			assert_noop!(
				ValidatorPallet::revoke_grandpa_delegation(
					RuntimeOrigin::signed(authority),
					caller_key,
				),
				Error::<Test>::RotationInProgress,
			);
		});
	}

	#[test]
	fn set_keys_succeeds_without_delegation() {
		// Regression test: the delegation gate in set_keys must not break normal key rotation
		// for a validator that has no active GRANDPA delegation.
		new_test_ext().then_execute_with_checks(|| {
			// Use a WINNING_BID account — small id so arithmetic is safe.
			let authority = WINNING_BIDS[0].bidder_id;
			let new_keys: MockSessionKeys = UintAuthorityId(authority + 100).into();
			let proof = create_set_keys_proof(authority, &new_keys);
			assert_ok!(ValidatorPallet::set_keys(
				RuntimeOrigin::signed(authority),
				new_keys,
				proof
			));
		});
	}
}

mod network_lockdown {
	use super::*;
	use sp_core::Pair;

	const OPERATOR: u64 = 1001;

	#[test]
	fn only_governance_can_register_operators() {
		new_test_ext().execute_with(|| {
			assert_noop!(
				ValidatorPallet::register_operator(
					RuntimeOrigin::signed(OPERATOR),
					OPERATOR,
					OPERATOR_SETTINGS,
					vanity()
				),
				DispatchError::BadOrigin
			);
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert!(<Roles as AccountRoleRegistry<Test>>::has_account_role(
				&OPERATOR,
				AccountRole::Operator
			));
		});
	}

	#[test]
	fn removed_self_registration_calls_always_fail() {
		new_test_ext().execute_with(|| {
			assert_noop!(
				ValidatorPallet::register_as_validator(RuntimeOrigin::signed(OPERATOR)),
				Error::<Test>::CallRemoved
			);
			assert_noop!(
				ValidatorPallet::register_as_operator(
					RuntimeOrigin::signed(OPERATOR),
					OPERATOR_SETTINGS,
					vanity()
				),
				Error::<Test>::CallRemoved
			);
		});
	}

	#[test]
	fn validators_register_by_accepting_an_operator_claim() {
		const NEW_VALIDATOR: u64 = 3001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(ValidatorPallet::update_pallet_config(
				RuntimeOrigin::root(),
				PalletConfigUpdate::MinimumValidatorStake { min_stake: 10_000 }
			));

			MockFlip::credit_funds(&NEW_VALIDATOR, MinimumValidatorStake::<Test>::get() - 1);
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(NEW_VALIDATOR), OPERATOR),
				Error::<Test>::NotClaimedByOperator
			);

			assert_ok!(claim_validator(OPERATOR, NEW_VALIDATOR));
			// The usual registration checks still apply.
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(NEW_VALIDATOR), OPERATOR),
				Error::<Test>::NotEnoughFunds
			);

			MockFlip::credit_funds(&NEW_VALIDATOR, 1);
			assert_ok!(ValidatorPallet::accept_operator(
				OriginTrait::signed(NEW_VALIDATOR),
				OPERATOR
			));
			assert!(<Roles as AccountRoleRegistry<Test>>::has_account_role(
				&NEW_VALIDATOR,
				AccountRole::Validator
			));
			assert_eq!(OperatorChoice::<Test>::get(NEW_VALIDATOR), Some(OPERATOR));
			assert!(ManagedValidators::<Test>::get(OPERATOR).contains(&NEW_VALIDATOR));
			assert_ok!(register_peer(NEW_VALIDATOR, &peer_key("new"), 8078));
		});
	}

	#[test]
	fn accounts_with_other_roles_cannot_be_claimed_or_accept() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(<Roles as AccountRoleRegistry<Test>>::register_as_broker(&BOB));

			assert_noop!(claim_validator(OPERATOR, BOB), Error::<Test>::AlreadyHasAnotherRole);
			ClaimedValidators::<Test>::insert(BOB, BTreeSet::from([OPERATOR]));
			// Rejected when registering the validator role.
			assert_noop!(
				ValidatorPallet::accept_operator(OriginTrait::signed(BOB), OPERATOR),
				DispatchError::Other("Account already registered")
			);
		});
	}

	#[test]
	fn deregister_inactive_operator() {
		const DELEGATOR: u64 = 4001;

		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(OPERATOR, ALICE));
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(ALICE), OPERATOR));
			add_bids(vec![Bid { bidder_id: ALICE, amount: 100 }]);
			let alice_key = peer_key("alice");
			assert_ok!(register_peer(ALICE, &alice_key, 8078));
			ValidatorPallet::set_delegation_choice(&DELEGATOR, OPERATOR, 100);
			// The operator bid in the last auction but none of its validators won.
			DelegationSnapshot::<u64, u128> {
				operator: OPERATOR,
				validators: [(ALICE, 100u128)].into_iter().collect(),
				delegators: [(DELEGATOR, 100u128)].into_iter().collect(),
				delegation_fee_bps: 250,
			}
			.register_for_epoch::<Test>(ValidatorPallet::epoch_index());

			assert_ok!(ValidatorPallet::deregister_operator(&OPERATOR));

			assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&OPERATOR));
			assert!(ManagedValidators::<Test>::get(OPERATOR).is_empty());
			assert!(OperatorSettingsLookup::<Test>::get(OPERATOR).is_none());
			assert!(!DelegationChoice::<Test>::contains_key(DELEGATOR));

			assert!(<Roles as AccountRoleRegistry<Test>>::is_unregistered(&ALICE));
			assert!(!ActiveBidder::<Test>::get().contains(&ALICE));
			assert_eq!(ValidatorPallet::node_peer_id(&ALICE), None);
			assert_eq!(OperatorChoice::<Test>::get(ALICE), None);
		});
	}

	#[test]
	fn deregister_operator_refuses_active_operators() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(OPERATOR, ALICE));
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(ALICE), OPERATOR));
			EpochHistory::<Test>::activate_epoch(&ALICE, ValidatorPallet::epoch_index(), 10);

			assert_noop!(
				ValidatorPallet::deregister_operator(&OPERATOR),
				Error::<Test>::OperatorStillActive
			);
		});
	}
	#[test]
	fn deregister_operator_refuses_during_rotation() {
		new_test_ext().execute_with(|| {
			assert_ok!(ValidatorPallet::register_operator(
				RuntimeOrigin::root(),
				OPERATOR,
				OPERATOR_SETTINGS,
				vanity()
			));
			assert_ok!(claim_validator(OPERATOR, ALICE));
			assert_ok!(ValidatorPallet::accept_operator(OriginTrait::signed(ALICE), OPERATOR));
			CurrentRotationPhase::<Test>::set(RotationPhase::KeygensInProgress(Default::default()));

			assert_noop!(
				ValidatorPallet::deregister_operator(&OPERATOR),
				Error::<Test>::RotationInProgress
			);
			assert!(<Roles as AccountRoleRegistry<Test>>::has_account_role(
				&ALICE,
				AccountRole::Validator
			));
		});
	}

	#[test]
	fn deregister_validator() {
		new_test_ext().execute_with(|| {
			let alice_key = peer_key("alice");
			add_bids(vec![Bid { bidder_id: ALICE, amount: 100 }]);
			assert_ok!(register_peer(ALICE, &alice_key, 8078));
			MockCfeInterface::take_events::<ValidatorId>();

			assert_ok!(ValidatorPallet::deregister_validator(&ALICE));

			assert!(!ActiveBidder::<Test>::get().contains(&ALICE));
			assert!(!<Roles as AccountRoleRegistry<Test>>::has_account_role(
				&ALICE,
				AccountRole::Validator
			));
			assert_eq!(ValidatorPallet::node_peer_id(&ALICE), None);
			assert_eq!(ValidatorPallet::mapped_peer(&alice_key.public()), None);
			assert_eq!(
				MockCfeInterface::take_events(),
				vec![MockCfeEvent::PeerIdDeregistered {
					account_id: ALICE,
					pubkey: alice_key.public()
				}]
			);
		});
	}

	#[test]
	fn deregister_validator_reverts_for_key_holders() {
		new_test_ext().execute_with(|| {
			let alice_key = peer_key("alice");
			add_bids(vec![Bid { bidder_id: ALICE, amount: 100 }]);
			assert_ok!(register_peer(ALICE, &alice_key, 8078));
			EpochHistory::<Test>::activate_epoch(&ALICE, 1, 10);

			assert_noop!(
				ValidatorPallet::deregister_validator(&ALICE),
				Error::<Test>::StillKeyHolder
			);
			assert!(ActiveBidder::<Test>::get().contains(&ALICE));
		});
	}
}
