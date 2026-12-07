use std::{future::Future, net::SocketAddr};

use cf_utilities::task_scope::Scope;
use chainflip_engine::engine_signer_connection::{self, engine_signer_protocol_v1};
use engine_p2p::fair_channel::FairReceiver;
use futures_util::select;
use multisig::p2p::OutgoingMultisigStageMessages;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{settings::Settings, AccountId};

use engine_signer_protocol_v1::*;

// This implements engine-signer-protocol v1
pub fn start_engine_communicator<'env>(
	scope: &Scope<'env, anyhow::Error>,
	// sender_to_engine: UnboundedSender<engine_signer_protocol_v1::ToEngine>,
	// receiver_from_engine: UnboundedReceiver<engine_signer_protocol_v1::ToSigner>,
	settings: Settings,
) -> (
	FairReceiver<AccountId, Vec<u8>>,
	UnboundedSender<OutgoingMultisigStageMessages>,
	UnboundedSender<engine_signer_protocol_v1::ToEngine>,
	// UnboundedReceiver<engine_signer_protocol_v1::ToSigner>,
	// impl Future<Output = anyhow::Result<()>>,
	// impl Future<Output = anyhow::Result<()>>,
) {
	let (good_outgoing_s, mut good_outgoing_r) = tokio::sync::mpsc::unbounded_channel();
	let (good_incoming_s, mut good_incoming_r) = tokio::sync::mpsc::unbounded_channel();

	// TODO better capacity
	let (raw_incoming_s, mut raw_incoming_r) = tokio::sync::mpsc::channel::<Vec<u8>>(1000000);
	let (raw_outgoing_s, raw_outgoing_r) = tokio::sync::mpsc::channel::<Vec<u8>>(1000000);

	scope.spawn(
		// the encoding/decoding and forwarder
		async move {
			loop {
				tokio::select! {
					Some(message) = raw_incoming_r.recv() => {
						if let Ok(deserialized) = bincode::deserialize::<'_, engine_signer_protocol_v1::ToSigner>(&message) {
							let _ = good_incoming_s.send(deserialized);
						}
					},
					Some(message) = good_outgoing_r.recv() => {
						if let Ok(serialized) = bincode::serialize(&message) {
							let _ = raw_outgoing_s.send(serialized);
						}
					},
					else => break,
				}
			}
			Ok(())
		}
	);

	scope.spawn(
		// the low level communication task that talks over tcp
		async move {
			let socket_address: SocketAddr =
				SocketAddr::new(settings.engine.ip_address, settings.engine.port);
			engine_signer_connection::signer::run(socket_address, raw_outgoing_r, raw_incoming_s)
				.await;

			Ok(())
		},
	);

	let (incoming_message_sender, incoming_message_receiver) =
		engine_p2p::fair_channel::fair_channel(engine_p2p::core::INCOMING_MESSAGE_PER_PEER_LIMIT);

	let (outgoing_message_sender, mut outgoing_message_receiver) =
		tokio::sync::mpsc::unbounded_channel();

	let good_outgoing_s_clone = good_outgoing_s.clone();

	scope.spawn(async move {
		loop {
			tokio::select! {
				Some(message) = good_incoming_r.recv() => {
					match message {
						engine_signer_protocol_v1::ToSigner::EngineP2PMessageReceived((sender, msg)) => {
							let _ = incoming_message_sender.try_send(sender, msg);
						},
					}
				},
				Some(message) = outgoing_message_receiver.recv() => {
					let _ = good_outgoing_s.send(ToEngine::EngineP2PMessageSend(message));
				},
			}
		}
	});

	(incoming_message_receiver, outgoing_message_sender, good_outgoing_s_clone)
}
