use std::net::SocketAddr;

use cf_utilities::task_scope::Scope;
use engine_p2p::fair_channel::FairReceiver;
use futures_util::{select, SinkExt, StreamExt};
use multisig::p2p::OutgoingMultisigStageMessages;
use sp_runtime::AccountId32;
use tokio::{net::TcpListener, sync::mpsc::UnboundedSender};

use crate::{
	engine_signer_connection::{
		self,
		engine_signer_protocol_v1::{self, ByteWire, EngineToSigner, SignerToEngine},
		lift_port, Port,
	},
	settings::SignerConnection,
};

pub fn start_signer_communicator<'env>(
	scope: &Scope<'env, anyhow::Error>,
	settings: SignerConnection,
	mut incoming_message_receiver: FairReceiver<AccountId32, Vec<u8>>,
	outgoing_message_sender: UnboundedSender<OutgoingMultisigStageMessages>,
) {
	// todo better limit
	let (s, r, coded_port) = Port::<ByteWire, ByteWire>::new_bounded(1000000);

	let mut plain_port: Port<SignerToEngine, EngineToSigner> = lift_port::<
		_,
		_,
		_,
		_,
		engine_signer_protocol_v1::Codec,
		engine_signer_protocol_v1::Codec,
	>(coded_port);

	scope.spawn(
		// the low level communication task that talks over tcp
		async move {
			let socket_address: SocketAddr =
				SocketAddr::new(settings.engine_ip_address, settings.engine_port);

			let listener = TcpListener::bind(socket_address).await.unwrap();
			engine_signer_connection::engine::serve(listener, settings.signer_ip_address, r, s)
				.await;

			Ok(())
		},
	);

	scope.spawn(async move {
		loop {
			tokio::select! {
				Some(message_from_signer) = plain_port.incoming.next() => {
					match message_from_signer {
						Ok(msg) => match msg {
                                engine_signer_protocol_v1::ToEngine::CeremonyStatusNotification(ceremony_status_notification) => {
                                    // todo
                                },
                                engine_signer_protocol_v1::ToEngine::EngineP2PMessageSend(outgoing_multisig_stage_messages) => {
                                    let _ = outgoing_message_sender.send(outgoing_multisig_stage_messages);
                                },
                                engine_signer_protocol_v1::ToEngine::SignerHeartBeat() => {
                                    // todo
                                },
                                engine_signer_protocol_v1::ToEngine::Startup() => {
                                    // todo
                                },
                            },
						Err(_) => {
                            // todo
                        },
					}
				},
				Some(message_from_peer) = incoming_message_receiver.recv() => {
                    let _ = plain_port.outgoing.send(engine_signer_protocol_v1::ToSigner::EngineP2PMessageReceived(message_from_peer)).await;
				},
			}
		}
	});
}
