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

use crate::{
	client::{
		ceremony_manager::{
			prepare_keygen_request, prepare_signing_request, KeygenCeremony, SigningCeremony,
		},
		common::SigningStageName,
		gen_keygen_data_hash_comm1, gen_keygen_data_verify_hash_comm2, get_key_data_for_test,
		helpers::{
			ACCOUNT_IDS, CEREMONY_TIMEOUT_DURATION, DEFAULT_KEYGEN_SEED, DEFAULT_SIGNING_SEED,
			KEYGEN_STAGE_TIMEOUT, SIGNING_STAGE_TIMEOUT,
		},
		signing::{
			gen_signing_data_stage1, gen_signing_data_stage2, gen_signing_data_stage3,
			gen_signing_data_stage4, SigningData,
		},
		SigningFailureReason,
	},
	crypto::CryptoScheme,
	eth::{EthSigning, EvmCryptoScheme, Point},
	p2p::OutgoingMultisigStageMessages,
	Rng,
};

use cf_utilities::assert_matches;
use rand::SeedableRng;
use sp_runtime::AccountId32;
use tokio::sync::mpsc;

use super::*;

type CeremonyRunnerChannels = (
	UnboundedSender<(AccountId32, SigningData<Point>)>,
	tokio::sync::oneshot::Sender<PreparedRequest<SigningCeremony<EvmCryptoScheme>>>,
	UnboundedReceiver<(CeremonyId, CeremonyOutcome<SigningCeremony<EvmCryptoScheme>>)>,
);

// For these tests the ceremony id does not matter
const DEFAULT_CEREMONY_ID: CeremonyId = 1;

/// Spawn a signing ceremony runner task in the an unauthorised state with some default parameters
fn spawn_signing_ceremony_runner(
) -> (tokio::task::JoinHandle<Result<(), anyhow::Error>>, CeremonyRunnerChannels) {
	let (message_sender, message_receiver) = mpsc::unbounded_channel();
	let (request_sender, request_receiver) = oneshot::channel();
	let (outcome_sender, outcome_receiver) = mpsc::unbounded_channel();

	let task_handle =
		tokio::spawn(CeremonyRunner::<SigningCeremony<EvmCryptoScheme>, EthSigning>::run(
			DEFAULT_CEREMONY_ID,
			message_receiver,
			request_receiver,
			outcome_sender,
		));

	(task_handle, (message_sender, request_sender, outcome_receiver))
}

#[tokio::test]
async fn should_ignore_stage_data_with_incorrect_size() {
	// Make an Ethereum signing ceremony that is authorised.
	// Note: a Bitcoin signing ceremony will not work for this test because they have no size limit
	// on stage 1 messages
	let (mut stage_1_state, _) = gen_stage_1_signing_state(
		ACCOUNT_IDS[0].clone(),
		BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned()),
	)
	.await;

	// Build a stage 1 message that has the incorrect number of elements (more than 1)
	let stage_1_data = gen_signing_data_stage1(2);

	// Process the bad message and it should get ignored
	assert_eq!(
		stage_1_state
			.process_or_delay_message(ACCOUNT_IDS[0].clone(), stage_1_data)
			.await,
		None
	);

	// Check that the stage is still awaiting all messages except our own.
	assert_eq!(stage_1_state.get_awaited_parties_count(), Some(ACCOUNT_IDS.len() as u32 - 1));
}

#[tokio::test]
async fn should_ignore_non_stage_1_messages_while_unauthorised() {
	let num_of_participants = ACCOUNT_IDS.len() as u32;

	// Create an unauthorised ceremony
	let mut unauthorised_ceremony_runner: CeremonyRunner<
		KeygenCeremony<EvmCryptoScheme>,
		EthSigning,
	> = CeremonyRunner::new_unauthorised(mpsc::unbounded_channel().0);

	// Process a stage 2 message
	assert_eq!(
		unauthorised_ceremony_runner
			.process_or_delay_message(
				ACCOUNT_IDS[0].clone(),
				gen_keygen_data_verify_hash_comm2(num_of_participants)
			)
			.await,
		None
	);

	// Check that the message was ignored and not delayed
	assert_eq!(unauthorised_ceremony_runner.delayed_messages.len(), 0);
}

#[tokio::test]
async fn should_delay_stage_1_message_while_unauthorised() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[2].clone();

	// Create an unauthorised ceremony
	let mut ceremony_runner: CeremonyRunner<SigningCeremony<EvmCryptoScheme>, EthSigning> =
		CeremonyRunner::new_unauthorised(mpsc::unbounded_channel().0);

	// Process a stage 1 message (It should get delayed)
	assert_eq!(
		ceremony_runner
			.process_or_delay_message(sender_account_id.clone(), gen_signing_data_stage1(1))
			.await,
		None
	);

	// Process a signing request with only 2 participants (us and one other)
	let participants = BTreeSet::from_iter([our_account_id.clone(), sender_account_id]);
	let (outgoing_p2p_sender, _outgoing_p2p_receiver) = tokio::sync::mpsc::unbounded_channel();
	let request = prepare_signing_request(
		DEFAULT_CEREMONY_ID,
		&our_account_id.clone(),
		participants.clone(),
		vec![(
			get_key_data_for_test::<EvmCryptoScheme>(participants),
			EvmCryptoScheme::signing_payload_for_test(),
		)],
		&outgoing_p2p_sender,
		Rng::from_seed(DEFAULT_SIGNING_SEED),
		SIGNING_STAGE_TIMEOUT,
	)
	.unwrap();
	ceremony_runner.on_ceremony_request(request).await;

	// Check that the ceremony processed the delayed message and caused it to progress to the next
	// stage.
	assert_eq!(
		ceremony_runner.stage.unwrap().get_stage_name(),
		SigningStageName::VerifyCommitmentsBroadcast2
	);
}

#[tokio::test]
async fn should_process_delayed_messages_after_finishing_a_stage() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	// This test must only have 2 participants, so a single message from the sender will cause the
	// stage to complete.
	let participants = BTreeSet::from_iter([our_account_id.clone(), sender_account_id.clone()]);

	// The relevant code path is the same for all stages,
	// so we just start at stage 1 for this test.
	let (mut ceremony_runner, _outgoing_p2p_receiver) =
		gen_stage_1_signing_state(our_account_id, participants.clone()).await;

	// Process a stage 2 message (It should get delayed)
	assert_eq!(
		ceremony_runner
			.process_or_delay_message(
				sender_account_id.clone(),
				gen_signing_data_stage2(participants.len() as AuthorityCount, 1)
			)
			.await,
		None
	);

	// Process a stage 1 message. This will cause the ceremony to progress to stage 2 and process
	// the delayed message. The processing of the delayed message will cause the completion of stage
	// 2 and therefore fail with BroadcastFailure because the data we used was invalid.
	assert_matches!(
		ceremony_runner
			.process_or_delay_message(sender_account_id.clone(), gen_signing_data_stage1(1))
			.await,
		Some(Err((
			_,
			SigningFailureReason::BroadcastFailure(
				_,
				SigningStageName::VerifyCommitmentsBroadcast2
			)
		)))
	);
}

/// Sends a message to the state and makes sure it was ignored (not delayed or accepted)
async fn ensure_message_is_ignored(
	state: &mut CeremonyRunner<SigningCeremony<EvmCryptoScheme>, EthSigning>,
	sender_id: AccountId,
	message: SigningData<Point>,
) {
	let awaited_parties_before_message = state.get_awaited_parties_count();

	assert_eq!(state.process_or_delay_message(sender_id, message).await, None);

	assert!(state.delayed_messages.is_empty());
	assert_eq!(state.get_awaited_parties_count(), awaited_parties_before_message);
}

/// Create an Ethereum ceremony runner and process a signing request
async fn gen_stage_1_signing_state(
	our_account_id: AccountId,
	participants: BTreeSet<AccountId>,
) -> (
	CeremonyRunner<SigningCeremony<EvmCryptoScheme>, EthSigning>,
	UnboundedReceiver<OutgoingMultisigStageMessages>,
) {
	let mut ceremony_runner =
		CeremonyRunner::new_unauthorised(tokio::sync::mpsc::unbounded_channel().0);

	let (outgoing_p2p_sender, outgoing_p2p_receiver) = tokio::sync::mpsc::unbounded_channel();
	let request = prepare_signing_request(
		DEFAULT_CEREMONY_ID,
		&our_account_id.clone(),
		BTreeSet::from_iter(participants.clone()),
		vec![(
			get_key_data_for_test::<EvmCryptoScheme>(BTreeSet::from_iter(participants)),
			EvmCryptoScheme::signing_payload_for_test(),
		)],
		&outgoing_p2p_sender,
		Rng::from_seed(DEFAULT_SIGNING_SEED),
		SIGNING_STAGE_TIMEOUT,
	)
	.unwrap();
	ceremony_runner.on_ceremony_request(request).await;

	(ceremony_runner, outgoing_p2p_receiver)
}

#[tokio::test]
async fn should_ignore_duplicate_message() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	// This test must have more then 2 participants to stop the stage advancing after a single
	// message
	let participants = BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned());

	// The relevant code path is the same for all stages,
	// so we just use a stage 1 state for this test.
	let (mut stage_1_state, _) = gen_stage_1_signing_state(our_account_id, participants).await;

	// Process a valid stage 1 message
	assert_eq!(
		stage_1_state
			.process_or_delay_message(sender_account_id.clone(), gen_signing_data_stage1(1))
			.await,
		None
	);

	// Process another stage 1 message from the same participant
	ensure_message_is_ignored(&mut stage_1_state, sender_account_id, gen_signing_data_stage1(1))
		.await;
}

#[tokio::test]
async fn should_ignore_duplicate_delayed_message() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	let participants = BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned());

	// The relevant code path is the same for all stages,
	// so we just use a stage 1 state for this test.
	let (mut stage_1_state, _) =
		gen_stage_1_signing_state(our_account_id, participants.clone()).await;

	// Delay a stage 2 message
	assert_eq!(
		stage_1_state
			.process_or_delay_message(
				sender_account_id.clone(),
				gen_signing_data_stage2(participants.len() as u32, 1)
			)
			.await,
		None
	);

	assert_eq!(stage_1_state.delayed_messages.len(), 1);

	// Give a stage 2 message from the same participant
	assert_eq!(
		stage_1_state
			.process_or_delay_message(
				sender_account_id.clone(),
				gen_signing_data_stage2(participants.len() as u32, 1)
			)
			.await,
		None
	);

	// The message should have been ignored and not added to the delayed messages
	assert_eq!(stage_1_state.delayed_messages.len(), 1);
}

/// Parties can be up to two stages ahead of us, so we must hold a message for each of those stages
/// from the same party.
#[tokio::test]
async fn should_delay_messages_for_two_stages_ahead() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	let participants = BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned());

	let (mut stage_1_state, _) =
		gen_stage_1_signing_state(our_account_id, participants.clone()).await;

	for message in
		[gen_signing_data_stage2(participants.len() as u32, 1), gen_signing_data_stage3(1)]
	{
		assert_eq!(
			stage_1_state.process_or_delay_message(sender_account_id.clone(), message).await,
			None
		);
	}

	assert_eq!(stage_1_state.delayed_messages.len(), 2);
}

/// A message for a stage we have already finalised is dropped without affecting the current stage.
#[tokio::test]
async fn should_ignore_message_for_finalised_stage() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	// With only 2 participants, the sender's stage 1 message completes stage 1.
	let participants = BTreeSet::from_iter([our_account_id.clone(), sender_account_id.clone()]);

	let (mut ceremony_runner, _outgoing_p2p_receiver) =
		gen_stage_1_signing_state(our_account_id, participants).await;

	assert_eq!(
		ceremony_runner
			.process_or_delay_message(sender_account_id.clone(), gen_signing_data_stage1(1))
			.await,
		None
	);
	assert_eq!(
		ceremony_runner.stage.as_ref().unwrap().get_stage_name(),
		SigningStageName::VerifyCommitmentsBroadcast2
	);

	ensure_message_is_ignored(&mut ceremony_runner, sender_account_id, gen_signing_data_stage1(1))
		.await;
}

#[tokio::test]
async fn should_ignore_message_from_non_participating_account() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let mut participants = BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned());
	let non_participant_id = ACCOUNT_IDS[2].clone();
	participants.remove(&non_participant_id);
	assert!(!participants.contains(&non_participant_id));

	// The relevant code path is the same for all stages,
	// so we just use a stage 1 state for this test.
	let (mut stage_1_state, _) = gen_stage_1_signing_state(our_account_id, participants).await;

	// Process a message from a node that is not in the signing ceremony
	ensure_message_is_ignored(&mut stage_1_state, non_participant_id, gen_signing_data_stage1(1))
		.await;
}

#[tokio::test]
async fn should_ignore_message_from_unknown_account_id() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let participants = BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned());
	let unknown_id = AccountId::new([0; 32]);
	assert!(!ACCOUNT_IDS.contains(&unknown_id));

	// The relevant code path is the same for all stages,
	// so we just use a stage 1 state for this test.
	let (mut stage_1_state, _) = gen_stage_1_signing_state(our_account_id, participants).await;

	// Process a message from an unknown AccountId
	ensure_message_is_ignored(&mut stage_1_state, unknown_id, gen_signing_data_stage1(1)).await;
}

#[tokio::test]
async fn should_ignore_message_from_unexpected_stage() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	let participants = BTreeSet::from_iter([our_account_id.clone(), sender_account_id.clone()]);

	// The relevant code path is the same for all stages,
	// so we just use a stage 1 state for this test.
	let (mut stage_1_state, _) =
		gen_stage_1_signing_state(our_account_id, participants.clone()).await;

	// Process a message from an unexpected stage
	ensure_message_is_ignored(
		&mut stage_1_state,
		sender_account_id,
		gen_signing_data_stage4(participants.len() as u32, 1),
	)
	.await;
}

#[tokio::test(start_paused = true)]
async fn should_not_timeout_unauthorised_ceremony() {
	let (task_handle, _channels) = spawn_signing_ceremony_runner();

	// Wait for long enough to timeout, then check that the task did not end
	tokio::time::advance(CEREMONY_TIMEOUT_DURATION).await;
	tokio::time::resume();
	assert!(!task_handle.is_finished());
}

/// Returns the outgoing p2p receiver, which must be kept alive for the ceremony to progress.
#[must_use]
fn send_signing_request_with_stage_timeout(
	request_sender: oneshot::Sender<PreparedRequest<SigningCeremony<EvmCryptoScheme>>>,
	stage_timeout: Duration,
) -> mpsc::UnboundedReceiver<OutgoingMultisigStageMessages> {
	let (outgoing_p2p_sender, outgoing_p2p_receiver) = tokio::sync::mpsc::unbounded_channel();
	let _res = request_sender.send(
		prepare_signing_request(
			DEFAULT_CEREMONY_ID,
			&ACCOUNT_IDS[0],
			BTreeSet::from_iter(ACCOUNT_IDS.iter().cloned()),
			vec![(
				get_key_data_for_test::<EvmCryptoScheme>(BTreeSet::from_iter(
					ACCOUNT_IDS.iter().cloned(),
				)),
				EvmCryptoScheme::signing_payload_for_test(),
			)],
			&outgoing_p2p_sender,
			Rng::from_seed(DEFAULT_SIGNING_SEED),
			stage_timeout,
		)
		.unwrap(),
	);
	outgoing_p2p_receiver
}

#[tokio::test(start_paused = true)]
async fn should_timeout_authorised_ceremony() {
	let (task_handle, (_message_sender, request_sender, _outcome_receiver)) =
		spawn_signing_ceremony_runner();

	let _outgoing_p2p_receiver =
		send_signing_request_with_stage_timeout(request_sender, SIGNING_STAGE_TIMEOUT);

	// Wait for timeout, then check that the task has ended
	assert!(!task_handle.is_finished());
	tokio::time::sleep(CEREMONY_TIMEOUT_DURATION).await;
	assert!(task_handle.is_finished());
}

#[tokio::test(start_paused = true)]
async fn should_use_stage_timeout_from_request() {
	const STAGE_TIMEOUT: Duration = Duration::from_secs(3);
	assert!(STAGE_TIMEOUT < SIGNING_STAGE_TIMEOUT);

	let (task_handle, (_message_sender, request_sender, _outcome_receiver)) =
		spawn_signing_ceremony_runner();

	let _outgoing_p2p_receiver =
		send_signing_request_with_stage_timeout(request_sender, STAGE_TIMEOUT);

	// Without any messages from other parties, the ceremony fails once the first two stages have
	// timed out.
	tokio::time::sleep(2 * STAGE_TIMEOUT - Duration::from_millis(50)).await;
	assert!(!task_handle.is_finished());
	tokio::time::sleep(Duration::from_millis(100)).await;
	assert!(task_handle.is_finished());
}

#[tokio::test(start_paused = true)]
async fn keygen_starts_after_delay_and_keeps_earlier_messages() {
	let our_account_id = ACCOUNT_IDS[0].clone();
	let sender_account_id = ACCOUNT_IDS[1].clone();
	// With 2 participants, the sender's message alone completes stage 1.
	let participants = BTreeSet::from_iter([our_account_id.clone(), sender_account_id.clone()]);

	let (message_sender, message_receiver) = mpsc::unbounded_channel();
	let (request_sender, request_receiver) = oneshot::channel();
	let (outcome_sender, _outcome_receiver) = mpsc::unbounded_channel();
	let _task_handle =
		tokio::spawn(CeremonyRunner::<KeygenCeremony<EvmCryptoScheme>, EthSigning>::run(
			DEFAULT_CEREMONY_ID,
			message_receiver,
			request_receiver,
			outcome_sender,
		));

	let (outgoing_p2p_sender, mut outgoing_p2p_receiver) = mpsc::unbounded_channel();
	let _res = request_sender.send(
		prepare_keygen_request(
			DEFAULT_CEREMONY_ID,
			&our_account_id,
			participants,
			&outgoing_p2p_sender,
			Rng::from_seed(DEFAULT_KEYGEN_SEED),
			KEYGEN_STAGE_TIMEOUT,
		)
		.unwrap(),
	);
	// A party that started before us.
	message_sender.send((sender_account_id, gen_keygen_data_hash_comm1())).unwrap();

	let start_delay = KeygenCeremony::<EvmCryptoScheme>::START_DELAY;
	assert!(!start_delay.is_zero());
	tokio::time::sleep(start_delay - Duration::from_millis(1)).await;
	assert!(outgoing_p2p_receiver.try_recv().is_err());

	// After the delay we send our stage 1 message, and the delayed message completes the stage.
	tokio::time::sleep(Duration::from_millis(2)).await;
	assert_eq!(
		std::iter::from_fn(|| outgoing_p2p_receiver.try_recv().ok()).count(),
		2,
		"expected broadcasts for stages 1 and 2"
	);
}
