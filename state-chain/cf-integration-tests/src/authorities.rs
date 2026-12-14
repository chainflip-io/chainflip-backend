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

use crate::{genesis, network, AllVaults, NodeId, VAULT_ROTATION_BLOCKS};

use frame_support::{assert_err, assert_ok};
use pallet_cf_vaults::{PendingVaultActivation, VaultActivationStatus};
use sp_runtime::AccountId32;
use std::collections::BTreeSet;

use cf_primitives::{AuthorityCount, FlipBalance, GENESIS_EPOCH};
use cf_traits::{AsyncResult, EpochInfo, KeyRotationStatusOuter, KeyRotator};
use cf_utilities::assert_matches;

use pallet_cf_environment::{AssethubVaultAccountId, SafeModeUpdate};
use pallet_cf_threshold_signature::{
	CeremonyContext, KeyRotationStatus, PendingCeremonies, PendingKeyRotation, RequestContext,
	ThresholdCeremonyType, MAX_BLAMELESS_KEY_VERIFICATION_RETRIES,
};
use pallet_cf_validator::{CurrentRotationPhase, RotationPhase};
use state_chain_runtime::{
	AssethubInstance, BitcoinInstance, BitcoinThresholdSigner, Environment, EvmInstance,
	EvmThresholdSigner, Flip, PolkadotCryptoInstance, PolkadotThresholdSigner, Runtime,
	RuntimeOrigin, SolanaInstance, SolanaThresholdSigner, Validator,
};

// Helper function that creates a network, funds backup nodes, and have them join the auction.
pub fn fund_authorities_and_join_auction(
	num_extra_nodes: AuthorityCount,
) -> (network::Network, Vec<NodeId>, Vec<NodeId>) {
	// Create MAX_AUTHORITIES backup nodes and fund them above our genesis
	// authorities The result will be our newly created nodes will be authorities
	// and the genesis authorities will become backup nodes
	let genesis_authorities: Vec<AccountId32> = Validator::current_authorities();
	let (mut testnet, init_backup_nodes) =
		network::Network::create(num_extra_nodes as u8, &genesis_authorities);

	// An initial balance which is greater than the genesis balances
	// We intend for these initially backup nodes to win the auction
	const INITIAL_FUNDING: FlipBalance = genesis::GENESIS_BALANCE * 2;
	// Fund these backup nodes so that they are included in the next epoch
	for node in &init_backup_nodes {
		testnet.state_chain_gateway_contract.fund_account(node.clone(), INITIAL_FUNDING);
	}

	// Allow the funds to be registered, initialise the account keys and peer
	// ids, register as a validator, then start bidding.
	testnet.move_forward_blocks(2);

	for node in &init_backup_nodes {
		network::Cli::register_as_validator(node, &network::register_operator_for(node));
		network::setup_account_and_peer_mapping(node);
		network::Cli::start_bidding(node);
	}

	(testnet, genesis_authorities, init_backup_nodes)
}

/// The nodes taking part in the ongoing rotation's ceremonies. Not necessarily the backup nodes
/// created by [fund_authorities_and_join_auction]: the genesis operator pools the stake of its
/// validators, so one of them can keep its seat.
fn rotation_candidates() -> BTreeSet<AccountId32> {
	match Validator::current_rotation_phase() {
		RotationPhase::KeygensInProgress(state) | RotationPhase::KeyHandoversInProgress(state) =>
			state.authority_candidates(),
		phase => panic!("No key ceremonies in progress, rotation phase: {phase:?}"),
	}
}

/// Tests that Validator and Vaults work together to complete a Authority Rotation
/// by going through the correct sequence in sync.
#[test]
fn authority_rotates_with_correct_sequence() {
	const EPOCH_DURATION_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_DURATION_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			assert_eq!(GENESIS_EPOCH, Validator::epoch_index());

			// Skip the first authority rotation, as key handover is guaranteed to succeed
			// when rotating for the first time.
			testnet.move_to_the_next_epoch();

			assert_matches!(Validator::current_rotation_phase(), RotationPhase::Idle);
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete)
			);
			assert_eq!(GENESIS_EPOCH + 1, Validator::epoch_index());

			testnet.move_to_the_end_of_epoch();

			// Start the Authority and Vault rotation
			// idle -> Keygen
			testnet.move_forward_blocks(4);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeygensInProgress(..)
			);
			// NOTE: This happens due to a bug in `move_forward_blocks`: keygen completes in the
			// same block in which is was requested.
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::KeygenComplete)
			);

			// Key Handover complete.
			testnet.move_forward_blocks(4);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeyHandoversInProgress(..)
			);
			// NOTE: See above, we skip the pending state.
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::KeyHandoverComplete)
			);

			// Activate new key.
			// The key is immediately activated in the next block
			testnet.move_forward_blocks(1);
			assert_matches!(Validator::current_rotation_phase(), RotationPhase::ActivatingKeys(..));

			// Wait for an extra block to allow TSS to complete, we switch to RotationComplete once
			// that's done
			testnet.move_forward_blocks(1);
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete),
				"Rotation should be complete but vault status is {:?}",
				AllVaults::status()
			);

			// Rotating session
			testnet.move_forward_blocks(1);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::SessionRotating(..)
			);
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete)
			);

			// Rotation Completed.
			testnet.move_forward_blocks(1);
			assert_matches!(Validator::current_rotation_phase(), RotationPhase::Idle);
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete)
			);

			assert_eq!(
				GENESIS_EPOCH + 2,
				Validator::epoch_index(),
				"We should be in the next epoch."
			);
		});
}

#[test]
fn authorities_earn_rewards_for_authoring_blocks() {
	// We want to have at least one heartbeat within our reduced epoch
	const EPOCH_BLOCKS: u32 = 1000;
	// Reduce our validating set and hence the number of nodes we need to have a backup
	// set
	const MAX_AUTHORITIES: AuthorityCount = 3;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let genesis_authorities = Validator::current_authorities();
			let (mut testnet, _) = network::Network::create(0, &genesis_authorities);

			let funded_amounts = || {
				genesis_authorities
					.iter()
					.map(|id| (id.clone(), Flip::total_balance_of(id)))
					.collect()
			};

			let funded_amounts_before: Vec<(AccountId32, u128)> = funded_amounts();

			// each authority should author a block and mint FLIP to themselves
			testnet.move_forward_blocks(MAX_AUTHORITIES);

			// Each node should have more rewards now than before, since they've each authored a
			// block
			let funded_amounts_after = funded_amounts();

			// Ensure all nodes have increased the same amount
			let first_amount = funded_amounts_after.first().unwrap().1;
			funded_amounts_after.iter().all(|(_node, amount)| amount == &first_amount);

			// Ensure all nodes have a higher balance than before
			funded_amounts_before.into_iter().zip(funded_amounts_after).for_each(
				|((_node, amount_before), (_node2, amount_after))| {
					assert!(amount_before < amount_after)
				},
			);
		});
}

#[test]
fn authority_rotation_can_succeed_after_aborted_by_safe_mode() {
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);

			// Resolve Auction
			testnet.move_to_the_end_of_epoch();

			// Run until key gen is completed.
			testnet.move_forward_blocks(4);
			assert!(
				matches!(
					AllVaults::status(),
					AsyncResult::Ready(KeyRotationStatusOuter::KeygenComplete)
				),
				"Keygen should be complete but is {:?}",
				AllVaults::status()
			);

			// This is the last chance to abort validator rotation. Activate code red here.
			assert_ok!(Environment::update_safe_mode(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				SafeModeUpdate::CodeRed
			));
			testnet.move_forward_blocks(1);

			// Ensure Validator and Vault rotation have been aborted.
			assert_eq!(CurrentRotationPhase::<Runtime>::get(), RotationPhase::Idle);
			assert_eq!(AllVaults::status(), AsyncResult::Void);

			// Authority rotation does not start while in Safe Mode.
			testnet.move_forward_blocks(EPOCH_BLOCKS);

			assert_eq!(CurrentRotationPhase::<Runtime>::get(), RotationPhase::Idle);
			assert_eq!(AllVaults::status(), AsyncResult::Void);

			// Changing to code green should restart the Authority rotation
			assert_ok!(Environment::update_safe_mode(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				SafeModeUpdate::CodeGreen
			));

			// Authority rotation should be successful.
			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);
			assert_eq!(GENESIS_EPOCH + 1, Validator::epoch_index(), "We should be in a new epoch");
		});
}

#[test]
fn authority_rotation_cannot_be_aborted_after_key_handover_and_completes_even_on_safe_mode_enabled()
{
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);

			// Resolve Auction
			testnet.move_to_the_end_of_epoch();

			// Run until key handover starts
			testnet.move_forward_blocks(5);
			assert!(
				matches!(
					AllVaults::status(),
					AsyncResult::Ready(KeyRotationStatusOuter::KeyHandoverComplete)
				),
				"Key handover should be complete but is {:?}",
				AllVaults::status()
			);

			assert_ok!(Environment::update_safe_mode(
				pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
				SafeModeUpdate::CodeRed
			));

			testnet.move_forward_blocks(3);

			// Authority rotation is stalled while in Code Red because of disabling dispatching
			// witness extrinsics and so witnessing vault rotation will be stalled.
			assert_matches!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::RotationComplete)
			);
			testnet.move_forward_blocks(3);
			assert_eq!(GENESIS_EPOCH + 1, Validator::epoch_index(), "We should be in a new epoch");
		});
}

#[test]
fn authority_rotation_can_recover_after_keygen_fails() {
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);

			testnet.set_active_all_nodes(false);

			// Begin the rotation, but make Keygen fail.
			testnet.move_to_the_end_of_epoch();

			testnet.move_forward_blocks(1);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeygensInProgress(..)
			);
			assert_eq!(AllVaults::status(), AsyncResult::Pending);
			rotation_candidates().iter().for_each(|validator| {
				assert_ok!(EvmThresholdSigner::report_keygen_outcome(
					RuntimeOrigin::signed(validator.clone()),
					EvmThresholdSigner::ceremony_id_counter(),
					Err(BTreeSet::default()),
				));
				assert_ok!(PolkadotThresholdSigner::report_keygen_outcome(
					RuntimeOrigin::signed(validator.clone()),
					PolkadotThresholdSigner::ceremony_id_counter(),
					Err(BTreeSet::default()),
				));
				assert_ok!(BitcoinThresholdSigner::report_keygen_outcome(
					RuntimeOrigin::signed(validator.clone()),
					BitcoinThresholdSigner::ceremony_id_counter(),
					Err(BTreeSet::default()),
				));
				assert_ok!(SolanaThresholdSigner::report_keygen_outcome(
					RuntimeOrigin::signed(validator.clone()),
					SolanaThresholdSigner::ceremony_id_counter(),
					Err(BTreeSet::default()),
				));
			});

			// Authority rotation can recover and succeed.
			testnet.set_active_all_nodes(true);

			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS + 1);
			assert_eq!(GENESIS_EPOCH + 1, Validator::epoch_index(), "We should be in a new epoch");
		});
}

#[test]
fn authority_rotation_can_recover_after_key_handover_fails() {
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			// Rotate authority at least once to ensure epoch keys are set.
			testnet.move_to_the_next_epoch();
			assert_eq!(GENESIS_EPOCH + 1, Validator::epoch_index(), "We should be in a new epoch");

			// Begin the second rotation.
			testnet.move_to_the_end_of_epoch();
			testnet.move_forward_blocks(4);

			// Make Key Handover fail. Only Bitcoin vault can fail during Key Handover.
			// Ethereum and Polkadot do not need to wait for Key Handover.
			testnet.set_active_all_nodes(false);

			testnet.move_forward_blocks(1);
			rotation_candidates().iter().for_each(|validator| {
				assert_ok!(BitcoinThresholdSigner::report_key_handover_outcome(
					RuntimeOrigin::signed(validator.clone()),
					BitcoinThresholdSigner::ceremony_id_counter(),
					Err(BTreeSet::default()),
				));
				assert_err!(
					EvmThresholdSigner::report_key_handover_outcome(
						RuntimeOrigin::signed(validator.clone()),
						EvmThresholdSigner::ceremony_id_counter(),
						Err(BTreeSet::default()),
					),
					pallet_cf_threshold_signature::Error::<Runtime, EvmInstance>::InvalidRotationStatus
				);
				assert_err!(
					PolkadotThresholdSigner::report_key_handover_outcome(
						RuntimeOrigin::signed(validator.clone()),
						EvmThresholdSigner::ceremony_id_counter(),
						Err(BTreeSet::default()),
					),
					pallet_cf_threshold_signature::Error::<Runtime, PolkadotCryptoInstance>::InvalidRotationStatus
				);
				assert_err!(
					SolanaThresholdSigner::report_key_handover_outcome(
						RuntimeOrigin::signed(validator.clone()),
						SolanaThresholdSigner::ceremony_id_counter(),
						Err(BTreeSet::default()),
					),
					pallet_cf_threshold_signature::Error::<Runtime, SolanaInstance>::InvalidRotationStatus
				);
			});

			testnet.move_forward_blocks(1);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeyHandoversInProgress(..)
			);
			assert_eq!(
				AllVaults::status(),
				AsyncResult::Ready(KeyRotationStatusOuter::Failed(BTreeSet::default()))
			);

			// Nobody was blamed, so the rotation restarts from keygen and succeeds.
			testnet.set_active_all_nodes(true);

			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);
			assert_eq!(GENESIS_EPOCH + 2, Validator::epoch_index(), "We should be in a new epoch");
		});
}

/// Runs the second rotation up to the Bitcoin key handover verification request, with every engine
/// offline so that nobody signs it. Returns the signing timeout in blocks.
fn send_btc_handover_verification_to_offline_engines(testnet: &mut network::Network) -> u32 {
	// The first rotation has no key to hand over.
	testnet.move_to_the_next_epoch();
	testnet.move_to_the_end_of_epoch();

	// Engines respond at the end of a block and the handover outcome is resolved at the start of
	// the next one, which is also when the verification request goes out. Going offline in between
	// means nobody signs it.
	let all_handover_outcomes_reported = || {
		matches!(
			PendingKeyRotation::<Runtime, BitcoinInstance>::get(),
			Some(KeyRotationStatus::AwaitingKeyHandover { ref response_status, .. })
				if response_status.remaining_candidate_count() == 0
		)
	};
	for _ in 0..VAULT_ROTATION_BLOCKS {
		if all_handover_outcomes_reported() {
			break;
		}
		testnet.move_forward_blocks(1);
	}
	assert!(all_handover_outcomes_reported());
	testnet.set_active_all_nodes(false);

	testnet.move_forward_blocks(1);
	assert_matches!(
		PendingKeyRotation::<Runtime, BitcoinInstance>::get(),
		Some(KeyRotationStatus::AwaitingKeyHandoverVerification { .. })
	);

	BitcoinThresholdSigner::threshold_signature_response_timeout()
}

/// Regression test for PRO-3126: a handover verification that fails with nobody to blame used to
/// park the Bitcoin signer in `Failed`, which `key_handover` cannot resume from.
#[test]
fn authority_rotation_recovers_after_blameless_key_handover_verification_failure() {
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			let signing_timeout = send_btc_handover_verification_to_offline_engines(&mut testnet);
			let first_ceremony_id = BitcoinThresholdSigner::ceremony_id_counter();

			// Every signer is unresponsive: too many to blame, so the ceremony fails blamelessly.
			testnet.move_forward_blocks(signing_timeout);

			let retry_ceremony_id = BitcoinThresholdSigner::ceremony_id_counter();
			assert!(retry_ceremony_id > first_ceremony_id);
			assert_matches!(
				PendingCeremonies::<Runtime, BitcoinInstance>::get(retry_ceremony_id),
				Some(CeremonyContext {
					threshold_ceremony_type: ThresholdCeremonyType::KeygenVerification,
					request_context: RequestContext { attempt_count: 1, .. },
					..
				})
			);
			assert_matches!(
				PendingKeyRotation::<Runtime, BitcoinInstance>::get(),
				Some(KeyRotationStatus::AwaitingKeyHandoverVerification { .. })
			);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeyHandoversInProgress(..)
			);
			assert_eq!(AllVaults::status(), AsyncResult::Pending);

			// The engines missed the retry request while offline, so the next attempt is the one
			// that succeeds.
			testnet.set_active_all_nodes(true);
			testnet.move_forward_blocks(signing_timeout + VAULT_ROTATION_BLOCKS);
			assert_eq!(GENESIS_EPOCH + 2, Validator::epoch_index(), "We should be in a new epoch");
		});
}

#[test]
fn authority_rotation_restarts_keygen_once_blameless_verification_retries_run_out() {
	const EPOCH_BLOCKS: u32 = 1000;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			let signing_timeout = send_btc_handover_verification_to_offline_engines(&mut testnet);

			// The first attempt and every retry time out.
			testnet.move_forward_blocks(
				(MAX_BLAMELESS_KEY_VERIFICATION_RETRIES + 1) * signing_timeout,
			);
			assert_eq!(
				PendingKeyRotation::<Runtime, BitcoinInstance>::get(),
				Some(KeyRotationStatus::Failed { offenders: Default::default() })
			);

			// Back online in time for the new keygen request.
			testnet.set_active_all_nodes(true);
			testnet.move_forward_blocks(1);
			assert_matches!(
				Validator::current_rotation_phase(),
				RotationPhase::KeygensInProgress(..)
			);

			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);
			assert_eq!(GENESIS_EPOCH + 2, Validator::epoch_index(), "We should be in a new epoch");
		});
}

/// Tests that Validator and Vaults work together to complete a Authority Rotation
/// by going through the correct sequence in sync.
#[test]
fn can_move_through_multiple_epochs() {
	const EPOCH_BLOCKS: u32 = 50;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			assert_eq!(GENESIS_EPOCH, Validator::epoch_index());
			testnet.move_to_the_next_epoch();

			let current_epoch = Validator::current_epoch();
			let epochs_to_move = 20;
			(0..epochs_to_move).for_each(|_| testnet.move_to_the_next_epoch());
			assert_eq!(Validator::epoch_index(), current_epoch + epochs_to_move);
		});
}

#[test]
fn cant_rotate_if_previous_rotation_is_pending() {
	const EPOCH_BLOCKS: u32 = 100;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			assert_eq!(GENESIS_EPOCH, Validator::epoch_index());
			testnet.move_to_the_next_epoch();

			// Disable witnessing of Rotation tx broadcast.
			testnet.set_auto_witness_broadcasts(false);

			testnet.move_to_the_next_epoch();
			let epoch_index = Validator::epoch_index();

			// we try to rotate again but cant since the rotation broadcast txs of the last epoch
			// are still pending.
			testnet.move_to_the_end_of_epoch();
			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);
			cf_test_utilities::assert_has_event::<Runtime>(
				state_chain_runtime::RuntimeEvent::Validator(
					pallet_cf_validator::Event::<Runtime>::PreviousRotationStillPending,
				),
			);
			// we are still in the older epoch
			assert_eq!(epoch_index, Validator::epoch_index());

			testnet.set_auto_witness_broadcasts(true);
			crate::network::witness_all_outstanding_broadcasts();

			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);
			assert_eq!(epoch_index + 1, Validator::epoch_index());
		});
}

#[test]
fn waits_for_governance_when_apicall_fails() {
	const EPOCH_BLOCKS: u32 = 100;
	const MAX_AUTHORITIES: AuthorityCount = 10;
	super::genesis::with_test_defaults()
		.epoch_duration(EPOCH_BLOCKS)
		.max_authorities(MAX_AUTHORITIES)
		.build()
		.execute_with(|| {
			let (mut testnet, _, _) = fund_authorities_and_join_auction(MAX_AUTHORITIES);
			assert_eq!(GENESIS_EPOCH, Validator::epoch_index());
			testnet.move_to_the_next_epoch();

			let epoch_index = Validator::epoch_index();

			AssethubVaultAccountId::<Runtime>::set(None);
			testnet.move_to_the_end_of_epoch();
			testnet.move_forward_blocks(VAULT_ROTATION_BLOCKS);

			// we are still in old epoch
			assert_eq!(Validator::epoch_index(), epoch_index);
			// rotation has not completed
			assert_matches!(
				CurrentRotationPhase::<Runtime>::get(),
				RotationPhase::ActivatingKeys(..)
			);

			assert_matches!(
				PendingVaultActivation::<Runtime, AssethubInstance>::get().unwrap(),
				VaultActivationStatus::ActivationFailedAwaitingGovernance { .. }
			);

			// move forward a few blocks
			testnet.move_forward_blocks(10);

			assert_matches!(
				PendingVaultActivation::<Runtime, AssethubInstance>::get().unwrap(),
				VaultActivationStatus::ActivationFailedAwaitingGovernance { .. }
			);

			// we are still in old epoch
			assert_eq!(Validator::epoch_index(), epoch_index);
			// rotation is still stalled
			assert_matches!(
				CurrentRotationPhase::<Runtime>::get(),
				RotationPhase::ActivatingKeys(..)
			);

			// manually setting the activation status to complete completes the rotation.
			PendingVaultActivation::<Runtime, AssethubInstance>::put(
				VaultActivationStatus::Complete,
			);
			testnet.move_forward_blocks(5);

			// we have moved to the new epoch
			assert_eq!(Validator::epoch_index(), epoch_index + 1);
			assert_matches!(CurrentRotationPhase::<Runtime>::get(), RotationPhase::Idle);
		});
}
