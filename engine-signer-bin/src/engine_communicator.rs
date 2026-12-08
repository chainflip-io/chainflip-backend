use std::{future::Future, net::SocketAddr};

use cf_utilities::task_scope::Scope;
use chainflip_engine::engine_signer_connection::{
	self, engine_signer_protocol_v1, lift_port, Port,
};
use engine_p2p::fair_channel::FairReceiver;
use futures_util::{select, SinkExt, StreamExt};
use multisig::p2p::OutgoingMultisigStageMessages;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{settings::Settings, AccountId};

use engine_signer_protocol_v1::*;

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
	let (s, r, coded_port) = Port::<ByteWire, ByteWire>::new_bounded(1000000);

	scope.spawn(
		// the low level communication task that talks over tcp
		async move {
			let socket_address: SocketAddr =
				SocketAddr::new(settings.engine.ip_address, settings.engine.port);
			engine_signer_connection::signer::run(socket_address, r, &s).await;

			Ok(())
		},
	);

	let mut plain_port: Port<EngineToSigner, SignerToEngine> = lift_port::<
		_,
		_,
		_,
		_,
		engine_signer_protocol_v1::Codec,
		engine_signer_protocol_v1::Codec,
	>(coded_port);

	let (incoming_message_sender, incoming_message_receiver) =
		engine_p2p::fair_channel::fair_channel(engine_p2p::core::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, mut outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	// let good_outgoing_s_clone = good_outgoing_s.clone();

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
