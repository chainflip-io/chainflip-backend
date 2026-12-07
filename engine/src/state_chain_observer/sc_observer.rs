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

mod crypto_compat;
#[cfg(test)]
mod tests;

use anyhow::{anyhow, Context};
use cf_chains::{
	btc::{self, BitcoinCrypto, PreviousOrCurrent},
	ChainCrypto,
};
use cf_primitives::{BlockNumber, CeremonyId, EpochIndex};
use crypto_compat::CryptoCompat;
use futures::{FutureExt, StreamExt};
use itertools::Itertools;
use pallet_cf_cfe_interface::{ThresholdSignatureRequest, TxBroadcastRequest};

type CfeEvent = pallet_cf_cfe_interface::CfeEvent<Runtime>;

use sp_runtime::AccountId32;
use state_chain_runtime::{
	AccountId, AssethubInstance, BitcoinInstance, EvmInstance, PolkadotCryptoInstance, Runtime,
	RuntimeCall, SolanaInstance,
};
use std::{
	collections::BTreeSet,
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc,
	},
	time::Duration,
};
use tokio::sync::mpsc;
use tracing::{debug, error, info, info_span, warn, Instrument};

use crate::{
	btc::rpc::BtcRpcApi,
	dot::retry_rpc::DotRetrySigningRpcApi,
	engine_signer_connection::engine_signer_protocol_v1::{
		self, CeremonyStatusNotification, CeremonyStatusNotificationFor,
		IntoCeremonyStatusNotification,
	},
	evm::retry_rpc::EvmRetrySigningRpcApi,
	sol::retry_rpc::SolRetryRpcApi,
	tron::retry_rpc::TronRetrySigningRpcApi,
};
use cf_utilities::task_scope::{task_scope, Scope};
use engine_sc_client::{
	chain_api::ChainApi,
	extrinsic_api::{
		signed::{SignedExtrinsicApi, UntilFinalized},
		unsigned::UnsignedExtrinsicApi,
	},
	storage_api::StorageApi,
	stream_api::{StreamApi, FINALIZED},
};
use multisig::{
	bitcoin::BtcCryptoScheme, client::MultisigClientApi, ed25519::SolCryptoScheme,
	eth::EvmCryptoScheme, polkadot::PolkadotCryptoScheme, ChainSigning, CryptoScheme, KeyId,
	SignatureToThresholdSignature,
};

// ------------------------------------------------------ //
// Ceremony extrinsics in the engine
// ------------------------------------------------------ //

async fn handle_keygen_request<'a, StateChainClient, MultisigClient, C, I>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	state_chain_client: Arc<StateChainClient>,
	ceremony_id: CeremonyId,
	epoch_index: EpochIndex,
	keygen_participants: BTreeSet<AccountId32>,
) where
	MultisigClient: MultisigClientApi<C::CryptoScheme>,
	StateChainClient: SignedExtrinsicApi + 'static + Send + Sync,
	Runtime: pallet_cf_threshold_signature::Config<I>,
	C: ChainSigning<
			ChainCrypto = <Runtime as pallet_cf_threshold_signature::Config<I>>::TargetChainCrypto,
		> + 'static,
	I: CryptoCompat<C, C::ChainCrypto> + 'static + Sync + Send,
	RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, I>>,
{
	if keygen_participants.contains(&state_chain_client.account_id()) {
		// We initiate keygen outside of the spawn to avoid requesting ceremonies out of order
		let keygen_result_future =
			multisig_client.initiate_keygen(ceremony_id, epoch_index, keygen_participants);
		scope.spawn(async move {
			state_chain_client
				.finalize_signed_extrinsic(
					pallet_cf_threshold_signature::Call::<Runtime, I>::report_keygen_outcome {
						ceremony_id,
						reported_outcome: keygen_result_future
							.await
							.map(I::pubkey_to_aggkey)
							.map_err(|(bad_account_ids, _reason)| bad_account_ids),
					},
				)
				.await;
			Ok(())
		});
	} else {
		// If we are not participating, just send an empty ceremony request (needed for ceremony id
		// tracking)
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

async fn handle_key_handover_request<'a, StateChainClient, MultisigClient>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	state_chain_client: Arc<StateChainClient>,
	ceremony_id: CeremonyId,
	from_epoch: EpochIndex,
	to_epoch: EpochIndex,
	sharing_participants: BTreeSet<AccountId32>,
	receiving_participants: BTreeSet<AccountId32>,
	key_to_share: btc::AggKey,
	mut new_key: btc::AggKey,
) where
	MultisigClient: MultisigClientApi<BtcCryptoScheme>,
	StateChainClient: SignedExtrinsicApi + 'static + Send + Sync,
	Runtime: pallet_cf_threshold_signature::Config<BitcoinInstance>,
	RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, BitcoinInstance>>,
{
	let account_id = &state_chain_client.account_id();
	if sharing_participants.contains(account_id) || receiving_participants.contains(account_id) {
		let key_handover_result_future = multisig_client.initiate_key_handover(
			ceremony_id,
			KeyId::new(from_epoch, key_to_share.current),
			to_epoch,
			sharing_participants,
			receiving_participants,
		);
		scope.spawn(async move {
			let _result = state_chain_client
				.finalize_signed_extrinsic(pallet_cf_threshold_signature::Call::<
					Runtime,
					BitcoinInstance,
				>::report_key_handover_outcome {
					ceremony_id,
					reported_outcome: key_handover_result_future
						.await
						.map(move |handover_key| {
							assert!(new_key.previous.replace(handover_key.serialize()).is_none());
							new_key
						})
						.map_err(|(bad_account_ids, _reason)| bad_account_ids),
				})
				.await;
			Ok(())
		});
	} else {
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

async fn handle_signing_request<'a, StateChainClient, MultisigClient, C, I>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	state_chain_client: Arc<StateChainClient>,
	ceremony_id: CeremonyId,
	signers: BTreeSet<AccountId>,
	signing_info: Vec<(KeyId, C::SigningPayload)>,
) where
	MultisigClient: MultisigClientApi<C>,
	StateChainClient: SignedExtrinsicApi + UnsignedExtrinsicApi + 'static + Send + Sync,
	C: CryptoScheme,
	I: 'static + Sync + Send,
	Runtime: pallet_cf_threshold_signature::Config<I>,
	RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, I>>,
	Vec<C::Signature>: SignatureToThresholdSignature<
		<Runtime as pallet_cf_threshold_signature::Config<I>>::TargetChainCrypto,
	>,
{
	if signers.contains(&state_chain_client.account_id()) {
		// We initiate signing outside of the spawn to avoid requesting ceremonies out of order
		let signing_result_future =
			multisig_client.initiate_signing(ceremony_id, signers, signing_info);

		scope.spawn(async move {
			match signing_result_future.await {
				Ok(signatures) => {
					let _result = state_chain_client
						.submit_unsigned_extrinsic(pallet_cf_threshold_signature::Call::<
							Runtime,
							I,
						>::signature_success {
							ceremony_id,
							signature: signatures.to_threshold_signature(),
						})
						.await;
				},
				Err((bad_account_ids, _reason)) => {
					state_chain_client
						.finalize_signed_extrinsic(pallet_cf_threshold_signature::Call::<
							Runtime,
							I,
						>::report_signature_failed {
							ceremony_id,
							offenders: BTreeSet::from_iter(bad_account_ids),
						})
						.await;
				},
			}
			Ok(())
		});
	} else {
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

// ------------------------------------------------------ //
// Ceremony extrinsics in the signer
// ------------------------------------------------------ //

async fn handle_keygen_request_in_signer<'a, MultisigClient, C, I>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	validator_account_id: &AccountId32,
	ceremony_id: CeremonyId,
	epoch_index: EpochIndex,
	keygen_participants: BTreeSet<AccountId32>,
	ceremony_status_notification_sender: mpsc::UnboundedSender<engine_signer_protocol_v1::ToEngine>,
) where
	MultisigClient: MultisigClientApi<C::CryptoScheme>,
	// StateChainClient: SignedExtrinsicApi + 'static + Send + Sync,
	Runtime: pallet_cf_threshold_signature::Config<I>,
	C: ChainSigning<
			ChainCrypto = <Runtime as pallet_cf_threshold_signature::Config<I>>::TargetChainCrypto,
		> + 'static,
	I: CryptoCompat<C, C::ChainCrypto> + 'static + Sync + Send,
	// RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, I>>,
	CeremonyStatusNotificationFor<C::ChainCrypto>: IntoCeremonyStatusNotification,
{
	if keygen_participants.contains(validator_account_id) {
		// We initiate keygen outside of the spawn to avoid requesting ceremonies out of order
		let keygen_result_future =
			multisig_client.initiate_keygen(ceremony_id, epoch_index, keygen_participants);
		scope.spawn(async move {
			ceremony_status_notification_sender
				.send(engine_signer_protocol_v1::ToEngine::CeremonyStatusNotification(
					CeremonyStatusNotificationFor::<C::ChainCrypto>::KeygenOutcome {
						ceremony_id,
						reported_outcome: keygen_result_future
							.await
							.map(I::pubkey_to_aggkey)
							.map_err(|(bad_account_ids, _reason)| bad_account_ids),
					}
					.into_ceremony_status_notification(),
				))
				.map_err(|err| anyhow!("Could not send keygen outcome notification {err}"))
		});
	} else {
		// If we are not participating, just send an empty ceremony request (needed for ceremony id
		// tracking)
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

async fn handle_key_handover_request_in_signer<'a, MultisigClient>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	// state_chain_client: Arc<StateChainClient>,
	validator_account_id: &AccountId32,
	ceremony_id: CeremonyId,
	from_epoch: EpochIndex,
	to_epoch: EpochIndex,
	sharing_participants: BTreeSet<AccountId32>,
	receiving_participants: BTreeSet<AccountId32>,
	key_to_share: btc::AggKey,
	mut new_key: btc::AggKey,
	ceremony_status_notification_sender: mpsc::UnboundedSender<engine_signer_protocol_v1::ToEngine>,
) where
	MultisigClient: MultisigClientApi<BtcCryptoScheme>,
	// StateChainClient: SignedExtrinsicApi + 'static + Send + Sync,
	Runtime: pallet_cf_threshold_signature::Config<BitcoinInstance>,
	// RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, BitcoinInstance>>,
	// CeremonyStatusNotificationFor<C::ChainCrypto>: IntoCeremonyStatusNotification,
{
	let account_id = validator_account_id;
	if sharing_participants.contains(account_id) || receiving_participants.contains(account_id) {
		let key_handover_result_future = multisig_client.initiate_key_handover(
			ceremony_id,
			KeyId::new(from_epoch, key_to_share.current),
			to_epoch,
			sharing_participants,
			receiving_participants,
		);
		scope.spawn(async move {
			ceremony_status_notification_sender
				.send(engine_signer_protocol_v1::ToEngine::CeremonyStatusNotification(
					CeremonyStatusNotificationFor::<BitcoinCrypto>::KeyHandoverOutcome {
						ceremony_id,
						reported_outcome: key_handover_result_future
							.await
							.map(move |handover_key| {
								// review this properly (and the whole function in fact),
								// it's taken over literaly but worth making sure that it makes
								// sense, this line in particular is quite confusing:
								assert!(new_key
									.previous
									.replace(handover_key.serialize())
									.is_none());
								new_key
							})
							.map_err(|(bad_account_ids, _reason)| bad_account_ids),
					}
					.into_ceremony_status_notification(),
				))
				.map_err(|err| anyhow!("Could not send key handover outcome notification {err}"))
		});
	} else {
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

async fn handle_signing_request_in_signer<'a, MultisigClient, C, I, Crypto>(
	scope: &Scope<'a, anyhow::Error>,
	multisig_client: &'a MultisigClient,
	// state_chain_client: Arc<StateChainClient>,
	validator_account_id: &AccountId32,
	ceremony_id: CeremonyId,
	signers: BTreeSet<AccountId>,
	signing_info: Vec<(KeyId, C::SigningPayload)>,
	ceremony_status_notification_sender: mpsc::UnboundedSender<engine_signer_protocol_v1::ToEngine>,
) where
	MultisigClient: MultisigClientApi<C>,
	// StateChainClient: SignedExtrinsicApi + UnsignedExtrinsicApi + 'static + Send + Sync,
	C: CryptoScheme,
	I: 'static + Sync + Send,
	Runtime: pallet_cf_threshold_signature::Config<I, TargetChainCrypto = Crypto>,
	// RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, I>>,
	Vec<C::Signature>: SignatureToThresholdSignature<
		<Runtime as pallet_cf_threshold_signature::Config<I>>::TargetChainCrypto,
	>,
	Crypto: ChainCrypto,
	CeremonyStatusNotificationFor<Crypto>: IntoCeremonyStatusNotification,
{
	if signers.contains(validator_account_id) {
		// We initiate signing outside of the spawn to avoid requesting ceremonies out of order
		let signing_result_future =
			multisig_client.initiate_signing(ceremony_id, signers, signing_info);

		scope.spawn(async move {
			ceremony_status_notification_sender
				.send(engine_signer_protocol_v1::ToEngine::CeremonyStatusNotification(
					CeremonyStatusNotificationFor::<Crypto>::SigningRequestOutcome {
						ceremony_id,
						reported_outcome: signing_result_future
							.await
							.map(|signatures| signatures.to_threshold_signature())
							.map_err(|(bad_account_ids, _reason)| bad_account_ids),
					}
					.into_ceremony_status_notification(),
				))
				.map_err(|err| anyhow!("Could not send signing outcome notification {err}"))
		});

		// scope.spawn(async move {
		// 	match signing_result_future.await {
		// 		Ok(signatures) => {
		// 			let _result = state_chain_client
		// 				.submit_unsigned_extrinsic(pallet_cf_threshold_signature::Call::<
		// 					Runtime,
		// 					I,
		// 				>::signature_success {
		// 					ceremony_id,
		// 					signature: signatures.to_threshold_signature(),
		// 				})
		// 				.await;
		// 		},
		// 		Err((bad_account_ids, _reason)) => {
		// 			state_chain_client
		// 				.finalize_signed_extrinsic(pallet_cf_threshold_signature::Call::<
		// 					Runtime,
		// 					I,
		// 				>::report_signature_failed {
		// 					ceremony_id,
		// 					offenders: BTreeSet::from_iter(bad_account_ids),
		// 				})
		// 				.await;
		// 		},
		// 	}
		// 	Ok(())
		// });
	} else {
		multisig_client.update_latest_ceremony_id(ceremony_id);
	}
}

// Wrap the match so we add a log message before executing the processing of the event
// if we are processing. Else, ignore it.
macro_rules! match_event {
    ($event:expr, { $($(#[$cfg_param:meta])? $bind:pat $(if $condition:expr)? => $block:expr)+ }) => {{
        let event = $event;
        let formatted_event = format!("{:?}", event);
        match event {
            $(
                $(#[$cfg_param])?
                $bind => {
                    $(if !$condition {
                        trace!("Ignoring event {formatted_event}");
                    } else )? {
                        debug!("Handling event {formatted_event}");
                        $block
                    }
                }
            )+
        }
    }}
}

pub async fn start_sc_observer_for_signer<
	StateChainClient,
	BlockStream,
	// EvmRpc,
	// DotRpc,
	// BtcRpc,
	// SolRpc,
	// TronRpc,
	EthMultisigClient,
	PolkadotMultisigClient,
	BitcoinMultisigClient,
	SolMultisigClient,
>(
	validator_account_id: AccountId32,
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	// eth_rpc: EvmRpc,
	// arb_rpc: EvmRpc,
	// btc_rpc: BtcRpc,
	// sol_rpc: SolRpc,
	// hub_rpc: DotRpc,
	// tron_rpc: TronRpc,
	// bsc_rpc: EvmRpc,
	eth_multisig_client: EthMultisigClient,
	dot_multisig_client: PolkadotMultisigClient,
	btc_multisig_client: BitcoinMultisigClient,
	sol_multisig_client: SolMultisigClient,
	to_engine_sender: mpsc::UnboundedSender<engine_signer_protocol_v1::ToEngine>,
) -> Result<(), anyhow::Error>
where
	BlockStream: StreamApi<FINALIZED>,
	// EvmRpc: EvmRetrySigningRpcApi + Send + Sync + 'static,
	// DotRpc: DotRetrySigningRpcApi + Send + Sync + Clone + 'static,
	// BtcRpc: BtcRpcApi + Send + Sync + Clone + 'static,
	// SolRpc: SolRetryRpcApi + Send + Sync + 'static,
	// TronRpc: TronRetrySigningRpcApi + Send + Sync + Clone + 'static,
	EthMultisigClient: MultisigClientApi<EvmCryptoScheme> + Send + Sync + 'static,
	PolkadotMultisigClient: MultisigClientApi<PolkadotCryptoScheme> + Send + Sync + 'static,
	BitcoinMultisigClient: MultisigClientApi<BtcCryptoScheme> + Send + Sync + 'static,
	SolMultisigClient: MultisigClientApi<SolCryptoScheme> + Send + Sync + 'static,
	StateChainClient: StorageApi + ChainApi + UnsignedExtrinsicApi + 'static + Send + Sync,
{
	task_scope(|scope| async {
        let account_id = validator_account_id.clone();

        // let heartbeat_block_interval = {
        //     use frame_support::traits::TypedGet;
        //     <Runtime as pallet_cf_reputation::Config>::HeartbeatBlockInterval::get()
        // };

        // Ensure we don't submit initial heartbeat too early. Early heartbeats could falsely indicate
        // liveness
        let has_submitted_init_heartbeat = Arc::new(AtomicBool::new(false));
        scope.spawn({
            let state_chain_client = state_chain_client.clone();
            let has_submitted_init_heartbeat = has_submitted_init_heartbeat.clone();
            let to_engine_sender = to_engine_sender.clone();
            async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                to_engine_sender.send(engine_signer_protocol_v1::ToEngine::SignerHeartBeat())
                // state_chain_client
                //     .finalize_signed_extrinsic(
                //         pallet_cf_reputation::Call::heartbeat {},
                //     )
                //     .await
                //     .until_finalized()
                //     .await
                    .context("Failed to submit initial heartbeat")?;
                has_submitted_init_heartbeat.store(true, Ordering::Relaxed);
            Ok(())
            }.boxed()
        });

        // let mut last_heartbeat_submitted_at = 0;

        // // We want to submit a little more frequently than the interval, just in case we submit
        // // close to the boundary, and our heartbeat ends up on the wrong side of the interval we're submitting for.
        // // The assumption here is that `HEARTBEAT_SAFETY_MARGIN` >> `heartbeat_block_interval`
        // const HEARTBEAT_SAFETY_MARGIN: BlockNumber = 10;
        // let blocks_per_heartbeat =  heartbeat_block_interval - HEARTBEAT_SAFETY_MARGIN;

        // info!("Sending heartbeat every {blocks_per_heartbeat} blocks");

        // Add the initial (cached) block to the stream so we can process the events in it.
        let mut sc_block_stream =
        Box::pin(
            futures::stream::once(futures::future::ready(*sc_block_stream.cache()))
                .chain(sc_block_stream)
        );

        loop {
            match sc_block_stream.next().await {
                Some(current_block) => {
                    debug!("Processing SC block {} with block hash: {:#x}", current_block.number, current_block.hash);

                    match state_chain_client
                        .storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>(
                            current_block.hash,
                        )
                        .await {

                        Ok(events) => {
                            for event in events {
                                match_event! {event, {
                                    CfeEvent::EvmThresholdSignatureRequest(req) => {
                                        handle_signing_request_in_signer::<_, _, EvmInstance, _>(
                                        scope,
                                        &eth_multisig_client,
                                        // state_chain_client.clone(),
                                        &validator_account_id,
                                        req.ceremony_id,
                                        req.signatories,
                                        vec![(
                                            KeyId::new(req.epoch_index, req.key),
                                            multisig::eth::SigningPayload(req.payload.0)
                                        )],
                                        to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::DotThresholdSignatureRequest(req) => {

                                        handle_signing_request_in_signer::<_, _, PolkadotCryptoInstance, _>(
                                            scope,
                                            &dot_multisig_client,
                                            &validator_account_id,
                                            // state_chain_client.clone(),
                                            req.ceremony_id,
                                            req.signatories,
                                            vec![(
                                                KeyId::new(req.epoch_index, req.key),
                                                multisig::polkadot::SigningPayload::new(req.payload.0)
                                                    .expect("Payload should be correct size")
                                            )],
                                            to_engine_sender.clone()
                                        ).await;

                                    }
                                    CfeEvent::BtcThresholdSignatureRequest(ThresholdSignatureRequest::<Runtime, _> { ceremony_id, epoch_index, key, signatories, payload : payloads }) => {
                                        if payloads.len() > multisig::MAX_BTC_SIGNING_PAYLOADS {
                                            error!(ceremony_id = ceremony_id, "Too many payloads, ignoring Bitcoin signing request ({}/{})", payloads.len(), multisig::MAX_BTC_SIGNING_PAYLOADS);
                                            btc_multisig_client.update_latest_ceremony_id(ceremony_id);
                                        } else {
                                            let signing_info = payloads.into_iter().map(|(previous_or_current, payload)| {
                                                    (
                                                        KeyId::new(
                                                            epoch_index,
                                                            match previous_or_current {
                                                                PreviousOrCurrent::Current => key.current,
                                                                PreviousOrCurrent::Previous => key.previous
                                                                    .expect("Cannot be asked to sign with previous key if none exists."),
                                                            },
                                                        ),
                                                        multisig::bitcoin::SigningPayload(payload),
                                                    )
                                                })
                                                .collect::<Vec<_>>();

                                            handle_signing_request_in_signer::<_, _, BitcoinInstance, _>(
                                                scope,
                                                &btc_multisig_client,
                                                // state_chain_client.clone(),
                                                &validator_account_id,
                                                ceremony_id,
                                                signatories,
                                                signing_info,
                                                to_engine_sender.clone(),
                                            ).await;
                                        }
                                    }
                                    CfeEvent::EvmKeygenRequest(req) => {
                                        handle_keygen_request_in_signer::<_, _, EvmInstance>(
                                            scope,
                                            &eth_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.epoch_index,
                                            req.participants,
                                            to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::BtcKeygenRequest(req) => {
                                        handle_keygen_request_in_signer::<_, _, BitcoinInstance>(
                                            scope,
                                            &btc_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.epoch_index,
                                            req.participants,
                                            to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::DotKeygenRequest(req) => {
                                        handle_keygen_request_in_signer::<_, _, PolkadotCryptoInstance>(
                                            scope,
                                            &dot_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.epoch_index,
                                            req.participants,
                                            to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::BtcKeyHandoverRequest(req) => {

                                        handle_key_handover_request_in_signer::<_>(
                                            scope,
                                            &btc_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.from_epoch,
                                            req.to_epoch,
                                            req.sharing_participants,
                                            req.receiving_participants,
                                            req.key_to_share,
                                            req.new_key,
                                            to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::BtcTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::DotTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { .. }) => {
                                    }
                                    CfeEvent::EthTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::ArbTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::TronTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::BscTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::PeerIdRegistered { .. } |
                                    CfeEvent::PeerIdDeregistered { .. } => {
                                        // p2p registration is handled in the p2p module.
                                        // Matching here to log the event due to the match_event macro.
                                    }
                                    CfeEvent::SolThresholdSignatureRequest(req) => {
                                        handle_signing_request_in_signer::<_, _, SolanaInstance, _>(
                                            scope,
                                            &sol_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.signatories,
                                            vec![(
                                                KeyId::new(req.epoch_index, req.key),
                                                multisig::ed25519::SigningPayload::new(req.payload.serialize())
                                                    .expect("Payload should be correct size")
                                            )],
                                            to_engine_sender.clone(),
                                        ).await;

                                    }
                                    CfeEvent::SolKeygenRequest(req) => {
                                        handle_keygen_request_in_signer::<_, _, SolanaInstance>(
                                            scope,
                                            &sol_multisig_client,
                                            // state_chain_client.clone(),
                                            &validator_account_id,
                                            req.ceremony_id,
                                            req.epoch_index,
                                            req.participants,
                                            to_engine_sender.clone(),
                                        ).await;
                                    }
                                    CfeEvent::SolTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                    CfeEvent::HubTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                    }
                                }
                            }}
                        }
                        Err(error) => {
                            error!("Failed to decode events at block {}. {error}", current_block.number);
                        }
                    }
                }
                None => {
                    error!("Exiting as State Chain block stream ended");
                    break;
                }
            }
        }
        Err(anyhow!("State Chain block stream ended"))
    }.instrument(info_span!("SCObserver")).boxed()).await
}

pub async fn start_sc_observer_for_engine<
	StateChainClient,
	BlockStream,
	EvmRpc,
	DotRpc,
	BtcRpc,
	SolRpc,
	TronRpc,
>(
	state_chain_client: Arc<StateChainClient>,
	sc_block_stream: BlockStream,
	eth_rpc: EvmRpc,
	arb_rpc: EvmRpc,
	btc_rpc: BtcRpc,
	sol_rpc: SolRpc,
	hub_rpc: DotRpc,
	tron_rpc: TronRpc,
	bsc_rpc: EvmRpc,
) -> Result<(), anyhow::Error>
where
	BlockStream: StreamApi<FINALIZED>,
	EvmRpc: EvmRetrySigningRpcApi + Send + Sync + 'static,
	DotRpc: DotRetrySigningRpcApi + Send + Sync + Clone + 'static,
	BtcRpc: BtcRpcApi + Send + Sync + Clone + 'static,
	SolRpc: SolRetryRpcApi + Send + Sync + 'static,
	TronRpc: TronRetrySigningRpcApi + Send + Sync + Clone + 'static,
	StateChainClient:
		StorageApi + ChainApi + UnsignedExtrinsicApi + SignedExtrinsicApi + 'static + Send + Sync,
{
	task_scope(|scope| async {
        let account_id = state_chain_client.account_id();

        let heartbeat_block_interval = {
            use frame_support::traits::TypedGet;
            <Runtime as pallet_cf_reputation::Config>::HeartbeatBlockInterval::get()
        };

        // Ensure we don't submit initial heartbeat too early. Early heartbeats could falsely indicate
        // liveness
        let has_submitted_init_heartbeat = Arc::new(AtomicBool::new(false));
        scope.spawn({
            let state_chain_client = state_chain_client.clone();
            let has_submitted_init_heartbeat = has_submitted_init_heartbeat.clone();
            async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                state_chain_client
                    .finalize_signed_extrinsic(
                        pallet_cf_reputation::Call::heartbeat {},
                    )
                    .await
                    .until_finalized()
                    .await
                    .context("Failed to submit initial heartbeat")?;
                has_submitted_init_heartbeat.store(true, Ordering::Relaxed);
            Ok(())
            }.boxed()
        });

        let mut last_heartbeat_submitted_at = 0;

        // We want to submit a little more frequently than the interval, just in case we submit
        // close to the boundary, and our heartbeat ends up on the wrong side of the interval we're submitting for.
        // The assumption here is that `HEARTBEAT_SAFETY_MARGIN` >> `heartbeat_block_interval`
        const HEARTBEAT_SAFETY_MARGIN: BlockNumber = 10;
        let blocks_per_heartbeat =  heartbeat_block_interval - HEARTBEAT_SAFETY_MARGIN;

        info!("Sending heartbeat every {blocks_per_heartbeat} blocks");

        // Add the initial (cached) block to the stream so we can process the events in it.
        let mut sc_block_stream =
        Box::pin(
            futures::stream::once(futures::future::ready(*sc_block_stream.cache()))
                .chain(sc_block_stream)
        );

        loop {
            match sc_block_stream.next().await {
                Some(current_block) => {
                    debug!("Processing SC block {} with block hash: {:#x}", current_block.number, current_block.hash);

                    match state_chain_client
                        .storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>(
                            current_block.hash,
                        )
                        .await {

                        Ok(events) => {
                            for event in events {
                                match_event! {event, {
                                    CfeEvent::EvmThresholdSignatureRequest(req) => {
                                    }
                                    CfeEvent::DotThresholdSignatureRequest(req) => {
                                    }
                                    CfeEvent::BtcThresholdSignatureRequest(ThresholdSignatureRequest::<Runtime, _> { ceremony_id, epoch_index, key, signatories, payload : payloads }) => {
                                    }
                                    CfeEvent::EvmKeygenRequest(req) => {
                                    }
                                    CfeEvent::BtcKeygenRequest(req) => {
                                    }
                                    CfeEvent::DotKeygenRequest(req) => {
                                    }
                                    CfeEvent::BtcKeyHandoverRequest(req) => {
                                    }
                                    CfeEvent::BtcTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let btc_rpc = btc_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                // We check for PendingBroadcasts for Bitcoin specifically because if the previous broadcast was not broadcast,
                                                // it can cause ours to fail, as we could be using a change UTXO that's only created in the previous broadcast.
                                                for awaiting_broadcast_id in state_chain_client
                                                    .storage_value::<pallet_cf_broadcast::PendingBroadcasts<Runtime, BitcoinInstance>>(current_block.hash)
                                                    .await?
                                                    .into_iter()
                                                    .filter(|b_id| *b_id < broadcast_id)
                                                    // Sort by id to ensure we process them in order, as they may depend on each other.
                                                    .sorted() {
                                                        if let Some(awaiting_broadcast_data) = state_chain_client
                                                            .storage_map_entry::<pallet_cf_broadcast::AwaitingBroadcast<Runtime, BitcoinInstance>>(current_block.hash, &awaiting_broadcast_id)
                                                            .await? {
                                                                match btc_rpc.send_raw_transaction(awaiting_broadcast_data.transaction_payload.encoded_transaction).await {
                                                                    Ok(tx_hash) => info!("Bitcoin PendingBroadcast {awaiting_broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                                    Err(error) => {
                                                                        // Just log any errors, don't throw, as this one is not technically our responsibility to broadcast.
                                                                        // and we want to get to attempting broadcasting our one.
                                                                        warn!("Error on Bitcoin PendingBroadcast {awaiting_broadcast_id:?}: {error:?}");
                                                                    }
                                                                }
                                                            }
                                                    }

                                                match btc_rpc.send_raw_transaction(payload.encoded_transaction).await {
                                                    Ok(tx_hash) => info!("Bitcoin TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        error!("Error on Bitcoin TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::BitcoinBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            });
                                        }
                                    }
                                    CfeEvent::DotTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { .. }) => {
                                        warn!("Polkadot is disabled, there shouldn't be any Polkadot Broadcast request going on");
                                    }
                                    CfeEvent::EthTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let eth_rpc = eth_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                match eth_rpc.broadcast_transaction(payload).await {
                                                    Ok(tx_hash) => info!("Ethereum TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        // Note: this error can indicate that we failed to estimate gas, or that there is
                                                        // a problem with the ethereum rpc node, or with the configured account. For example
                                                        // if the account balance is too low to pay for required gas.
                                                        error!("Error on Ethereum TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::EthereumBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            })
                                        }
                                    }
                                    CfeEvent::ArbTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let arb_rpc = arb_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                match arb_rpc.broadcast_transaction(payload).await {
                                                    Ok(tx_hash) => info!("Arbitrum TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        // Note: this error can indicate that we failed to estimate gas, or that there is
                                                        // a problem with the arbitrum rpc node, or with the configured account. For example
                                                        // if the account balance is too low to pay for required gas.
                                                        error!("Error on Arbitrum TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::ArbitrumBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            })
                                        }
                                    }
                                    CfeEvent::TronTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let tron_rpc = tron_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                match tron_rpc.broadcast_transaction(payload).await {
                                                    Ok(tx_hash) => info!("Tron TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        error!("Error on Tron TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::TronBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            })
                                        }
                                    }
                                    CfeEvent::BscTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let bsc_rpc = bsc_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                match bsc_rpc.broadcast_transaction(payload).await {
                                                    Ok(tx_hash) => info!("BSC TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        error!("Error on BSC TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::BscBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            })
                                        }
                                    }
                                    CfeEvent::PeerIdRegistered { .. } |
                                    CfeEvent::PeerIdDeregistered { .. } => {
                                        // p2p registration is handled in the p2p module.
                                        // Matching here to log the event due to the match_event macro.
                                    }
                                    CfeEvent::SolThresholdSignatureRequest(req) => {
                                    }
                                    CfeEvent::SolKeygenRequest(req) => {
                                    }
                                    CfeEvent::SolTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let sol_rpc = sol_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                match sol_rpc.broadcast_transaction(payload).await {
                                                    Ok(tx_signature) => info!("Solana TransactionBroadcastRequest {broadcast_id:?} success: tx_signature: {tx_signature:?}"),
                                                    Err(error) => {
                                                        warn!("Error on Solana TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::SolanaBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            });
                                        }
                                    }
                                    CfeEvent::HubTxBroadcastRequest(TxBroadcastRequest::<Runtime, _> { broadcast_id, nominee, payload }) => {
                                        if nominee == account_id {
                                            let hub_rpc = hub_rpc.clone();
                                            let state_chain_client = state_chain_client.clone();
                                            scope.spawn(async move {
                                                // Assethub proxy account nonces are allocated in broadcast-id order, so our
                                                // transaction cannot execute until every lower-nonce transaction is in the pool:
                                                // a missing one would park ours in the future queue until the broadcast times
                                                // out. (Re)submit still-pending lower-id broadcasts first, in order.
                                                for awaiting_broadcast_id in state_chain_client
                                                    .storage_value::<pallet_cf_broadcast::PendingBroadcasts<Runtime, AssethubInstance>>(current_block.hash)
                                                    .await?
                                                    .into_iter()
                                                    .filter(|b_id| *b_id < broadcast_id)
                                                    .sorted() {
                                                        if let Some(awaiting_broadcast_data) = state_chain_client
                                                            .storage_map_entry::<pallet_cf_broadcast::AwaitingBroadcast<Runtime, AssethubInstance>>(current_block.hash, &awaiting_broadcast_id)
                                                            .await? {
                                                                match hub_rpc.submit_raw_encoded_extrinsic(awaiting_broadcast_data.transaction_payload.encoded_extrinsic).await {
                                                                    Ok(tx_hash) => info!("Assethub PendingBroadcast {awaiting_broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                                    Err(error) => {
                                                                        // Just log: this backfill is best-effort (the tx is usually
                                                                        // already in the pool) and not our broadcast to report on.
                                                                        warn!("Error on Assethub PendingBroadcast {awaiting_broadcast_id:?}: {error:?}");
                                                                    }
                                                                }
                                                            }
                                                    }

                                                match hub_rpc.submit_raw_encoded_extrinsic(payload.encoded_extrinsic).await {
                                                    Ok(tx_hash) => info!("Assethub TransactionBroadcastRequest {broadcast_id:?} success: tx_hash: {tx_hash:#x}"),
                                                    Err(error) => {
                                                        error!("Error on Assethub TransactionBroadcastRequest {broadcast_id:?}: {error:?}");
                                                        state_chain_client.finalize_signed_extrinsic(
                                                            RuntimeCall::AssethubBroadcaster(
                                                                pallet_cf_broadcast::Call::transaction_failed {
                                                                    broadcast_id,
                                                                },
                                                            ),
                                                        )
                                                        .await;
                                                    }
                                                }
                                                Ok(())
                                            });
                                        }
                                    }
                                }
                            }}
                        }
                        Err(error) => {
                            error!("Failed to decode events at block {}. {error}", current_block.number);
                        }
                    }

                    // All nodes must send a heartbeat regardless of their validator status (at least for now).
                    // We send it every `blocks_per_heartbeat` from the block they started up at.
                    if ((current_block.number - last_heartbeat_submitted_at) >= blocks_per_heartbeat
                        // Submitting earlier than one minute in may falsely indicate liveness.
                        ) && has_submitted_init_heartbeat.load(Ordering::Relaxed)
                    {
                        info!("Sending heartbeat at block: {}", current_block.number);
                        state_chain_client
                            .finalize_signed_extrinsic(
                                pallet_cf_reputation::Call::heartbeat {},
                            )
                            .await;

                        last_heartbeat_submitted_at = current_block.number;
                    }
                }
                None => {
                    error!("Exiting as State Chain block stream ended");
                    break;
                }
            }
        }
        Err(anyhow!("State Chain block stream ended"))
    }.instrument(info_span!("SCObserver")).boxed()).await
}

pub struct CeremonyIdCounters {
	pub ethereum: CeremonyId,
	pub polkadot: CeremonyId,
	pub bitcoin: CeremonyId,
	pub solana: CeremonyId,
}

/// Get the ceremony id counters for each chain at the **start** of the given block without
/// accessing the previous block
pub async fn get_ceremony_id_counters_before_block<StateChainClient>(
	block_hash: state_chain_runtime::Hash,
	state_chain_client: Arc<StateChainClient>,
) -> Result<CeremonyIdCounters, anyhow::Error>
where
	StateChainClient:
		UnsignedExtrinsicApi + 'static + Send + Sync + engine_sc_client::storage_api::StorageApi,
{
	let events: Vec<_> = state_chain_client
		.storage_value::<pallet_cf_cfe_interface::CfeEvents<Runtime>>(block_hash)
		.await
		.map_err(|error| anyhow!("Failed to decode events at block hash {block_hash}. {error}"))?;

	// Find the first event for each chain that contains a ceremony id and subtract 1 from it. If
	// none is found, use the ceremony id counter from storage (ceremony id did not change during
	// this block).
	Ok(CeremonyIdCounters {
		ethereum: if let Some(ceremony_id) = events.iter().find_map(|event| match event {
			CfeEvent::EvmThresholdSignatureRequest(req) => Some(req.ceremony_id),
			CfeEvent::EvmKeygenRequest(req) => Some(req.ceremony_id),
			_ => None,
		}) {
			ceremony_id.saturating_sub(1)
		} else {
			state_chain_client
				.storage_value::<pallet_cf_threshold_signature::CeremonyIdCounter<
					state_chain_runtime::Runtime,
					state_chain_runtime::EvmInstance,
				>>(block_hash)
				.await
				.context("Failed to get Ethereum CeremonyIdCounter from SC")?
		},
		polkadot: if let Some(ceremony_id) = events.iter().find_map(|event| match event {
			CfeEvent::DotThresholdSignatureRequest(req) => Some(req.ceremony_id),
			CfeEvent::DotKeygenRequest(req) => Some(req.ceremony_id),
			_ => None,
		}) {
			ceremony_id.saturating_sub(1)
		} else {
			state_chain_client
				.storage_value::<pallet_cf_threshold_signature::CeremonyIdCounter<
					state_chain_runtime::Runtime,
					state_chain_runtime::PolkadotCryptoInstance,
				>>(block_hash)
				.await
				.context("Failed to get Polkadot CeremonyIdCounter from SC")?
		},
		bitcoin: if let Some(ceremony_id) = events.iter().find_map(|event| match event {
			CfeEvent::BtcThresholdSignatureRequest(req) => Some(req.ceremony_id),
			CfeEvent::BtcKeygenRequest(req) => Some(req.ceremony_id),
			CfeEvent::BtcKeyHandoverRequest(req) => Some(req.ceremony_id),
			_ => None,
		}) {
			ceremony_id.saturating_sub(1)
		} else {
			state_chain_client
				.storage_value::<pallet_cf_threshold_signature::CeremonyIdCounter<
					state_chain_runtime::Runtime,
					state_chain_runtime::BitcoinInstance,
				>>(block_hash)
				.await
				.context("Failed to get Bitcoin CeremonyIdCounter from SC")?
		},
		solana: if let Some(ceremony_id) = events.iter().find_map(|event| match event {
			CfeEvent::SolThresholdSignatureRequest(req) => Some(req.ceremony_id),
			CfeEvent::SolKeygenRequest(req) => Some(req.ceremony_id),
			_ => None,
		}) {
			ceremony_id.saturating_sub(1)
		} else {
			state_chain_client
				.storage_value::<pallet_cf_threshold_signature::CeremonyIdCounter<
					state_chain_runtime::Runtime,
					state_chain_runtime::SolanaInstance,
				>>(block_hash)
				.await
				.context("Failed to get Solana CeremonyIdCounter from SC")?
		},
	})
}
