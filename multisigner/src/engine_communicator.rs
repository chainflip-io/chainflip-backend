use cf_core_definitions::protocol2::Client;
use cf_core_std_protocols::{byte_wire::ByteInterface, port::*};
use cf_core_std_tokio_utils::port::new_bounded_async_port;
use cf_utilities::task_scope::Scope;
use chainflip_engine::engine_signer_connection::engine_signer_protocol_v1;
use std::net::SocketAddr;
// use chainflip_engine::engine_signer_connection::{
// 	self, engine_signer_protocol_v1, lift_port, Port,
// };
use engine_p2p::fair_channel::FairReceiver;
use futures_util::{SinkExt, StreamExt};
use multisig::p2p::OutgoingMultisigStageMessages;
use tokio::sync::mpsc::UnboundedSender;

use crate::{settings::Settings, AccountId};

// This implements engine-signer-protocol v1
pub fn start_engine_communicator<'env>(
	scope: &Scope<'env, anyhow::Error>,
	settings: Settings,
) -> (
	FairReceiver<AccountId, Vec<u8>>,
	UnboundedSender<OutgoingMultisigStageMessages>,
	UnboundedSender<engine_signer_protocol_v1::ToEngine>,
) {
	// todo better limit
	let (s, r, coded_port) = new_bounded_async_port::<Client, ByteInterface>(1000000);

	scope.spawn(
		// the low level communication task that talks over tcp
		async move {
			let socket_address: SocketAddr =
				SocketAddr::new(settings.engine.ip_address, settings.engine.port);
			cf_core_std_tokio_utils::tcp_link::client::run(socket_address, r, &s).await;

			Ok(())
		},
	);

	let mut plain_port: Port<EngineToSigner, SignerToEngine> =
		lift_port(engine_signer_protocol_v1::Codec, engine_signer_protocol_v1::Codec, coded_port);

	let (incoming_message_sender, incoming_message_receiver) =
		engine_p2p::fair_channel::fair_channel(engine_p2p::core::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, mut outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let (full_outgoing_message_sender, mut full_outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	scope.spawn(async move {
		loop {
			tokio::select! {
				Some(message) = plain_port.incoming.next() => {
					match message {
						Ok(engine_signer_protocol_v1::ToSigner::EngineP2PMessageReceived((sender, msg))) => {
							let _ = incoming_message_sender.try_send(sender, msg);
						},
						Err(_) => {

						}
					}
				},
				Some(message) = outgoing_message_receiver.recv() => {
					let _ = plain_port.outgoing.send(ToEngine::EngineP2PMessageSend(message)).await;
				},

				Some(message) = full_outgoing_message_receiver.recv() => {
					let _ = plain_port.outgoing.send(message).await;
				},
			}
		}
	});

	(incoming_message_receiver, outgoing_message_sender, full_outgoing_message_sender)
}
