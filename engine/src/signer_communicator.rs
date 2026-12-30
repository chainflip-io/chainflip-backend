use std::{net::SocketAddr, sync::Arc};

use cf_core_definitions::protocol2::Server;
use cf_core_std_protocols::{
	byte_wire::{ByteInterface, ByteVec},
	engine_multisigner_protocol::v1::EngineMultisignerProtocolV1,
	port::{lift_port, AsyncPort},
};
use cf_core_std_tokio_utils::port::new_bounded_async_port;
use cf_utilities::task_scope::Scope;
use engine_p2p::fair_channel::FairReceiver;
use engine_sc_client::extrinsic_api::{signed::SignedExtrinsicApi, unsigned::UnsignedExtrinsicApi};
use futures_util::{SinkExt, StreamExt};
use multisig::p2p::OutgoingMultisigStageMessages;
use sp_runtime::AccountId32;
use state_chain_runtime::{
	BitcoinInstance, EvmInstance, PolkadotCryptoInstance, Runtime, RuntimeCall, SolanaInstance,
};
use tokio::{net::TcpListener, sync::mpsc::UnboundedSender};

use crate::{
	// engine_signer_connection::{
	// 	self,
	// 	engine_signer_protocol_v1::{
	// 		self, ByteWire, CeremonyStatusNotification, CeremonyStatusNotificationFor,
	// 		EngineToSigner, SignerToEngine,
	// 	},
	// 	lift_port, Port,
	// },
	settings::SignerConnection,
};

/// The State Chain types exactly as the multisigner-interface pallet is configured in the runtime,
/// so that received `ToStatechain` messages can be submitted without conversion. The multisigner
/// sends them with `StdStatechainTypes`, whose SCALE encoding must match.
pub type RuntimeStatechainTypes =
	pallet_cf_multisigner_interface::ConfiguredStatechainTypes<Runtime>;

pub fn start_signer_communicator<'env>(
	scope: &Scope<'env, anyhow::Error>,
	state_chain_client: Arc<impl SignedExtrinsicApi + UnsignedExtrinsicApi + 'static + Send + Sync>,
	settings: SignerConnection,
	mut incoming_message_receiver: FairReceiver<AccountId32, Vec<u8>>,
	outgoing_message_sender: UnboundedSender<OutgoingMultisigStageMessages>,
) {
	// todo better limit
	let (s, r, coded_port) = new_bounded_async_port::<Server, ByteInterface>(1000000);

	/*

	   let mut plain_port: AsyncPort<Server, EngineMultisignerProtocolV1<RuntimeStatechainTypes>> =
		   lift_port::<Server, _, _, _, _>(coded_port);

	   scope.spawn(
		   // the low level communication task that talks over tcp
		   async move {
			   let socket_address: SocketAddr =
				   SocketAddr::new(settings.engine_ip_address, settings.engine_port);

			   let listener = TcpListener::bind(socket_address).await.unwrap();
			   cf_core_std_tokio_utils::tcp_link::server::serve(
				   listener,
				   settings.signer_ip_address,
				   r,
				   s,
			   )
			   .await;

			   Ok(())
		   },
	   );


	   scope.spawn(async move {
		   loop {


			   tokio::select! {
				   Some(message_from_signer) = plain_port.incoming.next() => {
					   use cf_core_std_protocols::engine_multisigner_protocol::v1::*;
					   match message_from_signer {
						   Ok(msg) => match msg {
								   ToEngine::MultisignerMessage(outgoing) => {
									   // none
								   },
								   ToEngine::StatechainMessage(to_statechain) => {
									   let _ = state_chain_client.finalize_signed_extrinsic(pallet_cf_multisigner_interface::Call::<Runtime>::submit_multisigner_message_v1 { message: to_statechain }).await;

								   },
							   },
						   Err(_) => {
							   // todo
						   },
					   }

								   // engine_signer_protocol_v1::ToEngine::CeremonyStatusNotification(ceremony_status_notification) => {
								   //     // Only waits for submission, not for inclusion or finalization.
								   //     match ceremony_notification_to_extrinsic(ceremony_status_notification) {
								   //         CeremonyExtrinsic::Signed(call) => {
								   //             let _ = state_chain_client.finalize_signed_extrinsic(call).await;
								   //         },
								   //         CeremonyExtrinsic::Unsigned(call) => {
								   //             let _ = state_chain_client.submit_unsigned_extrinsic(call).await;
								   //         },
								   //     }
								   // },
								   // engine_signer_protocol_v1::ToEngine::EngineP2PMessageSend(outgoing_multisig_stage_messages) => {
								   //     let _ = outgoing_message_sender.send(outgoing_multisig_stage_messages);
								   // },
								   // engine_signer_protocol_v1::ToEngine::SignerHeartBeat() => {
								   //     // todo
								   // },
								   // engine_signer_protocol_v1::ToEngine::Startup() => {
								   //     // todo
								   // },
				   },
				   Some(message_from_peer) = incoming_message_receiver.recv() => {
					   // let _ = plain_port.outgoing.send(engine_signer_protocol_v1::ToSigner::EngineP2PMessageReceived(message_from_peer)).await;
				   },
			   }
		   }
	   });
	*/
}

/// `signature_success` is unsigned: any validator may submit the signature, and the pallet
/// accepts the first valid one. All other outcomes are reports by this validator, so they are
/// signed.
enum CeremonyExtrinsic {
	Signed(RuntimeCall),
	Unsigned(RuntimeCall),
}

/*

fn ceremony_notification_to_extrinsic(
	notification: CeremonyStatusNotification,
) -> CeremonyExtrinsic {
	fn for_instance<I: 'static>(
		notification: CeremonyStatusNotificationFor<
			<Runtime as pallet_cf_threshold_signature::Config<I>>::TargetChainCrypto,
		>,
	) -> CeremonyExtrinsic
	where
		Runtime: pallet_cf_threshold_signature::Config<I>,
		RuntimeCall: From<pallet_cf_threshold_signature::Call<Runtime, I>>,
	{
		type Call<I> = pallet_cf_threshold_signature::Call<Runtime, I>;
		match notification {
			CeremonyStatusNotificationFor::KeygenOutcome { ceremony_id, reported_outcome } =>
				CeremonyExtrinsic::Signed(
					Call::<I>::report_keygen_outcome { ceremony_id, reported_outcome }.into(),
				),
			CeremonyStatusNotificationFor::KeyHandoverOutcome { ceremony_id, reported_outcome } =>
				CeremonyExtrinsic::Signed(
					Call::<I>::report_key_handover_outcome { ceremony_id, reported_outcome }.into(),
				),
			CeremonyStatusNotificationFor::SigningRequestOutcome {
				ceremony_id,
				reported_outcome: Ok(signature),
			} => CeremonyExtrinsic::Unsigned(
				Call::<I>::signature_success { ceremony_id, signature }.into(),
			),
			CeremonyStatusNotificationFor::SigningRequestOutcome {
				ceremony_id,
				reported_outcome: Err(offenders),
			} => CeremonyExtrinsic::Signed(
				Call::<I>::report_signature_failed { ceremony_id, offenders }.into(),
			),
		}
	}

	match notification {
		CeremonyStatusNotification::Bitcoin(n) => for_instance::<BitcoinInstance>(n),
		CeremonyStatusNotification::Evm(n) => for_instance::<EvmInstance>(n),
		CeremonyStatusNotification::Polkadot(n) => for_instance::<PolkadotCryptoInstance>(n),
		CeremonyStatusNotification::Solana(n) => for_instance::<SolanaInstance>(n),
	}
}

 */
