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

use std::{collections::BTreeSet, pin::Pin, time::Duration};

use crate::{
	client::{
		self,
		ceremony_manager::{
			CeremonyHandle, CeremonyManager, CeremonyRequestState, SigningCeremony,
		},
		ceremony_runner::CeremonyRunner,
		common::{BroadcastFailureReason, SigningFailureReason, SigningStageName},
		gen_keygen_data_hash_comm1, get_key_data_for_test,
		helpers::{
			ACCOUNT_IDS, CEREMONY_TIMEOUT_DURATION, DEFAULT_KEYGEN_SEED, DEFAULT_SIGNING_SEED,
			INITIAL_LATEST_CEREMONY_ID, KEYGEN_STAGE_TIMEOUT, SIGNING_STAGE_TIMEOUT,
		},
		CeremonyRequest, CeremonyRequestDetails, KeygenRequestDetails, MultisigData,
		SigningRequestDetails,
	},
	crypto::{CryptoScheme, Rng},
	eth::{EthSigning, EvmCryptoScheme},
	p2p::{OutgoingMultisigStageMessages, VersionedCeremonyMessage, CURRENT_PROTOCOL_VERSION},
	ChainSigning,
};
use anyhow::Result;
use cf_primitives::{AccountId, CeremonyId};
use cf_utilities::{assert_matches, task_scope::task_scope, threshold_from_share_count};
use client::MultisigMessage;
use futures::{Future, FutureExt};
use rand::SeedableRng;
use sp_runtime::AccountId32;
use tokio::sync::{mpsc, oneshot};

/// Upper bound on how long the ceremony manager may take to react. Generous so that a loaded CI
/// runner doesn't fail the test; a passing test returns as soon as the event happens.
const PROCESSING_TIMEOUT: Duration = Duration::from_secs(5);

/// Run on_request_to_sign on a ceremony manager, using a dummy key and default ceremony id and
/// data.
async fn run_on_request_to_sign<Chain: ChainSigning>(
	ceremony_manager: &mut CeremonyManager<Chain>,
	participants: BTreeSet<sp_runtime::AccountId32>,
	ceremony_id: CeremonyId,
) -> oneshot::Receiver<
	Result<
		Vec<<Chain::CryptoScheme as CryptoScheme>::Signature>,
		(BTreeSet<AccountId32>, SigningFailureReason),
	>,
> {
	let (result_sender, result_receiver) = oneshot::channel();
	task_scope(|scope| {
		let future: Pin<Box<dyn Future<Output = Result<()>> + Send>> = async {
			ceremony_manager.on_request_to_sign(
				ceremony_id,
				participants,
				vec![(
					get_key_data_for_test::<Chain::CryptoScheme>(BTreeSet::from_iter(
						ACCOUNT_IDS.iter().cloned(),
					)),
					<Chain::CryptoScheme as CryptoScheme>::signing_payload_for_test(),
				)],
				Rng::from_seed(DEFAULT_SIGNING_SEED),
				SIGNING_STAGE_TIMEOUT,
				result_sender,
				scope,
			);
			anyhow::bail!("End the future so we can complete the test");
		}
		.boxed();
		future
	})
	.await
	.unwrap_err();
	result_receiver
}

/// Create an Eth ceremony manager with a dropped p2p receiver.
fn new_ceremony_manager_for_test(
	our_account_id: AccountId,
	latest_ceremony_id: CeremonyId,
) -> CeremonyManager<EthSigning> {
	CeremonyManager::<EthSigning>::new(
		our_account_id,
		tokio::sync::mpsc::unbounded_channel().0,
		latest_ceremony_id,
	)
}

/// Sends a signing request to the ceremony manager with a dummy key and some default values.
fn send_signing_request<C: CryptoScheme>(
	ceremony_request_sender: &tokio::sync::mpsc::UnboundedSender<CeremonyRequest<C>>,
	participants: BTreeSet<AccountId32>,
	ceremony_id: CeremonyId,
) -> tokio::sync::oneshot::Receiver<
	Result<Vec<C::Signature>, (BTreeSet<AccountId32>, SigningFailureReason)>,
> {
	let (result_sender, result_receiver) = oneshot::channel();

	let request = CeremonyRequest {
		ceremony_id,
		details: Some(CeremonyRequestDetails::Sign(SigningRequestDetails::<C> {
			participants,
			signing_info: vec![(
				get_key_data_for_test::<C>(BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned())),
				C::signing_payload_for_test(),
			)],
			rng: Rng::from_seed(DEFAULT_SIGNING_SEED),
			stage_timeout: SIGNING_STAGE_TIMEOUT,
			result_sender,
		})),
	};

	let _result = ceremony_request_sender.send(request);

	result_receiver
}

/// Buffer size for the incoming P2P channel in tests. Matches the production
/// `FORWARDER_BUFFER_SIZE` in `multisig_adapter.rs`.
const TEST_INCOMING_BUFFER_SIZE: usize = 4;

fn spawn_ceremony_manager<Chain: ChainSigning>(
	our_account_id: AccountId,
	latest_ceremony_id: CeremonyId,
) -> (
	mpsc::UnboundedSender<CeremonyRequest<Chain::CryptoScheme>>,
	mpsc::Sender<(AccountId32, VersionedCeremonyMessage)>,
	mpsc::UnboundedReceiver<OutgoingMultisigStageMessages>,
) {
	let (ceremony_request_sender, ceremony_request_receiver) = mpsc::unbounded_channel();
	let (incoming_p2p_sender, incoming_p2p_receiver) = mpsc::channel(TEST_INCOMING_BUFFER_SIZE);
	let (outgoing_p2p_sender, outgoing_p2p_receiver) = mpsc::unbounded_channel();
	let ceremony_manager =
		CeremonyManager::<Chain>::new(our_account_id, outgoing_p2p_sender, latest_ceremony_id);
	tokio::spawn(ceremony_manager.run(ceremony_request_receiver, incoming_p2p_receiver));

	(ceremony_request_sender, incoming_p2p_sender, outgoing_p2p_receiver)
}

#[tokio::test]
#[should_panic]
async fn should_panic_keygen_request_if_not_participating() {
	let non_participating_id = AccountId::new([0; 32]);
	assert!(!ACCOUNT_IDS.contains(&non_participating_id));

	// Create a new ceremony manager with the non_participating_id
	let mut ceremony_manager =
		new_ceremony_manager_for_test(non_participating_id, INITIAL_LATEST_CEREMONY_ID);

	// Send a keygen request where participants doesn't include non_participating_id
	let (result_sender, _result_receiver) = oneshot::channel();
	task_scope(|scope| {
		async {
			ceremony_manager.on_keygen_request(
				INITIAL_LATEST_CEREMONY_ID + 1,
				BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned()),
				Rng::from_seed(DEFAULT_KEYGEN_SEED),
				KEYGEN_STAGE_TIMEOUT,
				result_sender,
				scope,
			);
			Ok(())
		}
		.boxed()
	})
	.await
	.unwrap();
}

#[tokio::test]
#[should_panic]
async fn should_panic_rts_if_not_participating() {
	let non_participating_id = AccountId::new([0; 32]);
	assert!(!ACCOUNT_IDS.contains(&non_participating_id));

	// Create a new ceremony manager with the non_participating_id
	let mut ceremony_manager =
		new_ceremony_manager_for_test(non_participating_id, INITIAL_LATEST_CEREMONY_ID);

	// Send a signing request where participants doesn't include non_participating_id
	run_on_request_to_sign(
		&mut ceremony_manager,
		BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned()),
		INITIAL_LATEST_CEREMONY_ID + 1,
	)
	.await;
}

#[tokio::test]
async fn should_ignore_rts_with_insufficient_number_of_signers() {
	// Create a list of signers that is equal to the threshold (not enough to generate a signature)
	let threshold = threshold_from_share_count(ACCOUNT_IDS.len() as u32) as usize;
	let not_enough_participants = BTreeSet::from_iter(ACCOUNT_IDS[0..threshold].iter().cloned());

	let mut ceremony_manager =
		new_ceremony_manager_for_test(ACCOUNT_IDS[0].clone(), INITIAL_LATEST_CEREMONY_ID);

	// Send a signing request with not enough participants
	let mut result_receiver = run_on_request_to_sign(
		&mut ceremony_manager,
		not_enough_participants,
		INITIAL_LATEST_CEREMONY_ID + 1,
	)
	.await;

	// Receive the NotEnoughSigners error result
	assert_eq!(
		result_receiver.try_recv().expect("Failed to receive ceremony result"),
		Err((BTreeSet::default(), SigningFailureReason::NotEnoughSigners,))
	);
}

#[tokio::test]
async fn should_ignore_rts_with_unknown_signer_id() {
	let our_account_id_idx = 0;
	let unknown_signer_idx = 1;
	assert_ne!(
		our_account_id_idx, unknown_signer_idx,
		"The unknown id must not be our own id or the test is invalid"
	);

	// Create a new ceremony manager with an account id that is in ACCOUNT_IDS
	let mut ceremony_manager = new_ceremony_manager_for_test(
		ACCOUNT_IDS[our_account_id_idx].clone(),
		INITIAL_LATEST_CEREMONY_ID,
	);

	// Replace one of the signers with an unknown id
	let unknown_signer_id = AccountId::new([0; 32]);
	assert!(!ACCOUNT_IDS.contains(&unknown_signer_id));
	let mut participants = ACCOUNT_IDS.clone();
	participants[unknown_signer_idx] = unknown_signer_id;

	// Send a signing request with the modified participants
	let mut result_receiver = run_on_request_to_sign(
		&mut ceremony_manager,
		BTreeSet::from_iter(participants),
		INITIAL_LATEST_CEREMONY_ID + 1,
	)
	.await;

	// Receive the InvalidParticipants error result
	assert_eq!(
		result_receiver.try_recv().expect("Failed to receive ceremony result"),
		Err((BTreeSet::default(), SigningFailureReason::InvalidParticipants,))
	);
}

#[tokio::test]
async fn should_not_create_unauthorized_ceremony_with_invalid_ceremony_id() {
	let latest_ceremony_id = 1; // Invalid, because the CeremonyManager starts with this value as the latest
	let past_ceremony_id = latest_ceremony_id; // Invalid, because it was used already (<=latest_ceremony_id)
	let future_ceremony_id = latest_ceremony_id + <EthSigning as ChainSigning>::CEREMONY_ID_WINDOW; // Valid, because its within the window
	let future_ceremony_id_too_large =
		latest_ceremony_id + <EthSigning as ChainSigning>::CEREMONY_ID_WINDOW + 1; // Invalid, because its too far in the future

	// Dummy stage 1 data to use for the test
	let stage_1_data = MultisigData::Keygen(gen_keygen_data_hash_comm1());

	// Create a new ceremony manager and set the latest_ceremony_id
	let mut ceremony_manager = CeremonyManager::<EthSigning>::new(
		ACCOUNT_IDS[0].clone(),
		tokio::sync::mpsc::unbounded_channel().0,
		latest_ceremony_id,
	);

	task_scope(|scope| {
		let future: Pin<Box<dyn Future<Output = Result<()>> + Send>> = async {
			// Process a stage 1 message with a ceremony id that is in the past
			ceremony_manager.process_p2p_message(
				ACCOUNT_IDS[0].clone(),
				MultisigMessage { ceremony_id: past_ceremony_id, data: stage_1_data.clone() },
				scope,
			);

			// Process a stage 1 message with a ceremony id that is too far in the future
			ceremony_manager.process_p2p_message(
				ACCOUNT_IDS[0].clone(),
				MultisigMessage {
					ceremony_id: future_ceremony_id_too_large,
					data: stage_1_data.clone(),
				},
				scope,
			);

			// Check that the messages were ignored and no unauthorised ceremonies were created
			assert_eq!(ceremony_manager.keygen_states.ceremony_handles.len(), 0);

			// Process a stage 1 message with a ceremony id that in the future but still within the
			// window
			ceremony_manager.process_p2p_message(
				ACCOUNT_IDS[0].clone(),
				MultisigMessage { ceremony_id: future_ceremony_id, data: stage_1_data },
				scope,
			);

			// Check that the message was not ignored and an unauthorised ceremony was created
			assert_eq!(ceremony_manager.keygen_states.ceremony_handles.len(), 1);

			anyhow::bail!("End the future so we can complete the test");
		}
		.boxed();
		future
	})
	.await
	.unwrap_err();
}

#[tokio::test(start_paused = true)]
async fn should_send_outcome_of_authorised_ceremony() {
	let (ceremony_request_sender, _incoming_p2p_sender, _outgoing_p2p_receiver) =
		spawn_ceremony_manager::<EthSigning>(ACCOUNT_IDS[0].clone(), INITIAL_LATEST_CEREMONY_ID);

	// Send a signing request in order to create an authorised ceremony
	let mut result_receiver = send_signing_request(
		&ceremony_request_sender,
		BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned()),
		INITIAL_LATEST_CEREMONY_ID + 1,
	);

	// Cause a timeout, then check that the correct ceremony outcome was received
	tokio::time::sleep(CEREMONY_TIMEOUT_DURATION).await;
	assert_eq!(
		result_receiver.try_recv().unwrap(),
		Err((
			BTreeSet::default(),
			SigningFailureReason::BroadcastFailure(
				BroadcastFailureReason::InsufficientVerificationMessages,
				SigningStageName::VerifyCommitmentsBroadcast2
			),
		))
	);
}

#[tokio::test]
async fn should_cleanup_unauthorised_ceremony_if_not_participating() {
	task_scope(|scope| {
		async {
			let our_account_id = ACCOUNT_IDS[0].clone();

			// Create a ceremony manager but don't run it yet
			let (_incoming_p2p_sender, incoming_p2p_receiver) =
				tokio::sync::mpsc::channel(TEST_INCOMING_BUFFER_SIZE);
			let (ceremony_request_sender, ceremony_request_receiver) =
				tokio::sync::mpsc::unbounded_channel();
			let (outgoing_p2p_sender, _outgoing_p2p_receiver) =
				tokio::sync::mpsc::unbounded_channel();

			let mut ceremony_manager = CeremonyManager::<EthSigning>::new(
				our_account_id.clone(),
				outgoing_p2p_sender,
				INITIAL_LATEST_CEREMONY_ID,
			);

			// Manually spawn a ceremony runner in an unauthorised state
			let (ceremony_runner_p2p_sender, ceremony_runner_p2p_receiver) =
				mpsc::unbounded_channel();
			let (_ceremony_runner_request_sender, ceremony_runner_request_receiver) =
				oneshot::channel();
			const CEREMONY_ID: CeremonyId = INITIAL_LATEST_CEREMONY_ID + 1;

			let task_handle = scope.spawn_with_handle(CeremonyRunner::<
				SigningCeremony<EvmCryptoScheme>,
				EthSigning,
			>::run(
				CEREMONY_ID,
				ceremony_runner_p2p_receiver,
				ceremony_runner_request_receiver,
				mpsc::unbounded_channel().0,
			));

			// Turn the task handle into a ceremony handle and insert it into the ceremony manager
			let ceremony_handle = CeremonyHandle {
				message_sender: ceremony_runner_p2p_sender.clone(),
				request_state: CeremonyRequestState::Unauthorised(oneshot::channel().0),
				_task_handle: task_handle,
			};
			ceremony_manager
				.signing_states
				.ceremony_handles
				.insert(CEREMONY_ID, ceremony_handle);

			// Start the ceremony manager running
			let ceremony_manager_join_handle = tokio::spawn(
				ceremony_manager.run(ceremony_request_receiver, incoming_p2p_receiver),
			);

			// Sanity check that the channel to the ceremony runner task is open
			assert!(!ceremony_runner_p2p_sender.is_closed());

			// Send a signing request that we are not participating in
			// which has the same ceremony id as the unauthorised ceremony.
			// Non-participating ceremonies are send with `None` for the details.
			let _res = ceremony_request_sender
				.send(CeremonyRequest { details: None, ceremony_id: CEREMONY_ID });

			// The channel to the ceremony runner task closes once the task has been aborted.
			tokio::time::timeout(PROCESSING_TIMEOUT, ceremony_runner_p2p_sender.closed())
				.await
				.expect("ceremony runner task should have been aborted");

			// Make sure that the ceremony manager did not crash and cause a false positive on the
			// check above
			assert!(!ceremony_manager_join_handle.is_finished());

			Ok(())
		}
		.boxed()
	})
	.await
	.unwrap();
}

// Test that the ceremony manager will take an incoming p2p message and give it to the ceremony
// runner. Also checks that the ceremony runner processes incoming messages.
#[tokio::test]
async fn should_route_p2p_message() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();

	let (ceremony_request_sender, incoming_p2p_sender, mut outgoing_p2p_receiver) =
		spawn_ceremony_manager::<EthSigning>(our_account_id.clone(), INITIAL_LATEST_CEREMONY_ID);

	// Send a keygen request with only 2 participants, us and one other node.
	// So we will only need to receive one p2p message to complete the stage and advance.
	let ceremony_id = INITIAL_LATEST_CEREMONY_ID + 1;
	let participants = vec![our_account_id, sender_account_id.clone()].into_iter().collect();
	let (result_sender, _result_receiver) = oneshot::channel();
	let request = CeremonyRequest {
		ceremony_id,
		details: Some(CeremonyRequestDetails::Keygen(KeygenRequestDetails {
			rng: Rng::from_seed(DEFAULT_KEYGEN_SEED),
			participants,
			stage_timeout: KEYGEN_STAGE_TIMEOUT,
			result_sender,
			resharing_context: None,
		})),
	};

	let _result = ceremony_request_sender.send(request);

	// Receive the stage 1 broadcast
	let _stage_1_broadcast = tokio::time::timeout(PROCESSING_TIMEOUT, outgoing_p2p_receiver.recv())
		.await
		.unwrap()
		.unwrap();

	// Send a stage 1 p2p message
	let payload = bincode::serialize(&MultisigMessage {
		ceremony_id,
		data: MultisigData::Keygen(gen_keygen_data_hash_comm1()),
	})
	.unwrap();

	incoming_p2p_sender
		.send((
			sender_account_id,
			VersionedCeremonyMessage { version: CURRENT_PROTOCOL_VERSION, payload },
		))
		.await
		.unwrap();

	// Check that a broadcast was sent out. Meaning that the ceremony received the message and moved
	// to stage 2.
	assert_matches!(
		tokio::time::timeout(PROCESSING_TIMEOUT, outgoing_p2p_receiver.recv())
			.await
			.unwrap()
			.unwrap(),
		OutgoingMultisigStageMessages::Broadcast(..)
	);
}
