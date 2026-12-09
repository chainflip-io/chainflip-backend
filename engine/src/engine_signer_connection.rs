// pub struct VersionedMessage<> {
//     pub version: u32,
// }

pub mod common;
pub mod engine;
pub mod signer;

use std::pin::Pin;

use cf_traits::Validate;
use futures::{future, Sink, SinkExt, Stream, StreamExt};
use tokio::sync::{self, mpsc::UnboundedSender};
use tokio_stream::wrappers::{ReceiverStream, UnboundedReceiverStream};
use tokio_util::sync::PollSender;

// ----------------------------------------------- //
// Abstract definitions of protocols (with 2 participants)
// ----------------------------------------------- //

pub trait Protocol {
	const NAME: &'static str;
	const VERSION: u16;
	type ToServer: Validate;
	type ToClient: Validate;
}

pub trait Wire: 'static {
	type Data: 'static + Send;
	type SendError: 'static + Send;
	type RecvError: 'static + Send;
}

pub trait WireCodec<Coded: Wire, Plain: Wire> {
	fn encode(plain: Plain::Data) -> Result<Coded::Data, Plain::SendError>;
	fn decode(coded: Coded::Data) -> Result<Plain::Data, Plain::RecvError>;
	fn decode_recv_error(err: Coded::RecvError) -> Plain::RecvError;
	fn decode_send_error(err: Coded::SendError) -> Plain::SendError;
}

pub trait PortType {
	type Incoming: Wire;
	type Outgoing: Wire;
}

pub type PortFor<Ty: PortType> = Port<Ty::Incoming, Ty::Outgoing>;

pub struct Port<Incoming: Wire, Outgoing: Wire> {
	pub incoming: Pin<Box<dyn Stream<Item = Result<Incoming::Data, Incoming::RecvError>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<Outgoing::Data, Error = Outgoing::SendError> + Send>>,
}

impl<Incoming: Wire, Outgoing: Wire> Port<Incoming, Outgoing> {
	pub fn new_bounded(
		limit: usize,
	) -> (
		sync::mpsc::Sender<Result<Incoming::Data, Incoming::RecvError>>,
		sync::mpsc::Receiver<Outgoing::Data>,
		Self,
	) {
		let (raw_incoming_s, raw_incoming_r) = tokio::sync::mpsc::channel(limit);
		let (raw_outgoing_s, raw_outgoing_r) = tokio::sync::mpsc::channel(limit);

		(
			raw_incoming_s,
			raw_outgoing_r,
			Port {
				incoming: Box::pin(ReceiverStream::new(raw_incoming_r)),
				outgoing: Box::pin(PollSender::new(raw_outgoing_s).sink_map_err(|_| todo!())),
			},
		)
	}
}

pub fn lift_port<
	CodedIncoming: Wire,
	CodedOutgoing: Wire,
	PlainIncoming: Wire,
	PlainOutgoing: Wire,
	IncomingCodec: WireCodec<CodedIncoming, PlainIncoming>,
	OutgoingCodec: WireCodec<CodedOutgoing, PlainOutgoing> + 'static,
>(
	_incoming_codec: IncomingCodec,
	_outgoing_codec: OutgoingCodec,
	p: Port<CodedIncoming, CodedOutgoing>,
) -> Port<PlainIncoming, PlainOutgoing> {
	let incoming = p.incoming.map(|message| {
		message
			.map_err(IncomingCodec::decode_recv_error)
			.and_then(IncomingCodec::decode)
	});
	let outgoing = p
		.outgoing
		.sink_map_err(OutgoingCodec::decode_send_error)
		.with(|message| future::ready(OutgoingCodec::encode(message)));
	Port { incoming: Box::pin(incoming), outgoing: Box::pin(outgoing) }
}

pub trait CommType {
	type Outgoing;
	type Incoming;
}

pub struct UnboundedComm<I: CommType> {
	pub incoming: UnboundedReceiverStream<I::Incoming>,
	pub outgoing: UnboundedSender<I::Outgoing>,
}

pub trait ProtocolCodec<P: Protocol, Q: Protocol> {
	fn encode_to_server(msg: P::ToServer) -> Result<Q::ToServer, ()>;
	fn decode_to_server(msg: Q::ToServer) -> Result<P::ToServer, ()>;
	fn encode_to_client(msg: P::ToClient) -> Result<Q::ToClient, ()>;
	fn decode_to_client(msg: Q::ToClient) -> Result<P::ToClient, ()>;
}

// ----------------------------------------------- //
// Definition of the engine-signer-protocol
// ----------------------------------------------- //

struct EngineSignerProtocolV1;

impl Protocol for EngineSignerProtocolV1 {
	const NAME: &'static str = "chainflip/engine-signer-protocol";
	const VERSION: u16 = 1;

	type ToServer = engine_signer_protocol_v1::ToEngine;
	type ToClient = engine_signer_protocol_v1::ToSigner;
}

pub mod engine_signer_protocol_v1 {
	use std::collections::{BTreeMap, BTreeSet};

	use cf_chains::{
		btc::BitcoinCrypto, dot::PolkadotCrypto, evm::EvmCrypto, sol::SolanaCrypto, ChainCrypto,
	};
	use multisig::p2p::OutgoingMultisigStageMessages;
	use serde::{Deserialize, Serialize};

	use crate::engine_signer_connection::{Wire, WireCodec};

	use super::Validate;

	const ENGINE_SIGNER_PROTOCOL_VERSION: u16 = 1;

	type ValidatorId = sp_runtime::AccountId32;
	type AccountId32 = sp_runtime::AccountId32;

	// ---------------------- //
	// top level protocol
	// ---------------------- //

	#[derive(Serialize, Deserialize)]
	pub enum ToSigner {
		EngineP2PMessageReceived((AccountId32, Vec<u8>)),
	}

	#[derive(Serialize, Deserialize)]
	pub enum ToEngine {
		CeremonyStatusNotification(CeremonyStatusNotification),
		EngineP2PMessageSend(OutgoingMultisigStageMessages),
		SignerHeartBeat(),
		Startup(),
	}

	impl Validate for ToSigner {
		type Error = ();

		fn is_valid(&self) -> Result<(), Self::Error> {
			todo!()
		}
	}

	impl Validate for ToEngine {
		type Error = ();

		fn is_valid(&self) -> Result<(), Self::Error> {
			todo!()
		}
	}

	// ---------------------- //
	// ceremony notifications
	// ---------------------- //
	#[derive(Serialize, Deserialize)]
	pub enum CeremonyStatusNotification {
		Bitcoin(CeremonyStatusNotificationFor<BitcoinCrypto>),
		Evm(CeremonyStatusNotificationFor<EvmCrypto>),
		Polkadot(CeremonyStatusNotificationFor<PolkadotCrypto>),
		Solana(CeremonyStatusNotificationFor<SolanaCrypto>),
	}
	#[derive(Serialize, Deserialize)]
	pub enum CeremonyStatusNotificationFor<Crypto: ChainCrypto> {
		KeygenOutcome {
			ceremony_id: u64,
			reported_outcome: Result<Crypto::AggKey, BTreeSet<ValidatorId>>,
		},
		KeyHandoverOutcome {
			ceremony_id: u64,
			reported_outcome: Result<Crypto::AggKey, BTreeSet<ValidatorId>>,
		},
		SigningRequestOutcome {
			ceremony_id: u64,
			// Not every `ThresholdSignature` implements serde (e.g. btc's `Vec<[u8; 64]>`), but
			// all are SCALE-encodable.
			#[serde(with = "scale_bytes")]
			reported_outcome: Result<Crypto::ThresholdSignature, BTreeSet<ValidatorId>>,
		},
	}
	mod scale_bytes {
		use codec::{Decode, Encode};
		use serde::{Deserializer, Serializer};

		pub fn serialize<T: Encode, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
			serde_bytes::serialize(&value.encode(), s)
		}

		pub fn deserialize<'de, T: Decode, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
			let bytes: Vec<u8> = serde_bytes::deserialize(d)?;
			T::decode(&mut &bytes[..]).map_err(serde::de::Error::custom)
		}
	}

	pub trait IntoCeremonyStatusNotification {
		fn into_ceremony_status_notification(self) -> CeremonyStatusNotification;
	}
	impl IntoCeremonyStatusNotification for CeremonyStatusNotificationFor<BitcoinCrypto> {
		fn into_ceremony_status_notification(self) -> CeremonyStatusNotification {
			CeremonyStatusNotification::Bitcoin(self)
		}
	}
	impl IntoCeremonyStatusNotification for CeremonyStatusNotificationFor<EvmCrypto> {
		fn into_ceremony_status_notification(self) -> CeremonyStatusNotification {
			CeremonyStatusNotification::Evm(self)
		}
	}
	impl IntoCeremonyStatusNotification for CeremonyStatusNotificationFor<PolkadotCrypto> {
		fn into_ceremony_status_notification(self) -> CeremonyStatusNotification {
			CeremonyStatusNotification::Polkadot(self)
		}
	}
	impl IntoCeremonyStatusNotification for CeremonyStatusNotificationFor<SolanaCrypto> {
		fn into_ceremony_status_notification(self) -> CeremonyStatusNotification {
			CeremonyStatusNotification::Solana(self)
		}
	}

	// ---------------------- //
	// possible errors
	// ---------------------- //

	pub enum SendError {
		SerializationError,
	}

	pub enum RecvError {
		SerializationError,
	}

	// ---------------------- //
	// wire definitions
	// ---------------------- //
	pub struct EngineToSigner;
	impl Wire for EngineToSigner {
		type Data = ToSigner;
		type SendError = SendError;
		type RecvError = RecvError;
	}
	pub struct SignerToEngine;
	impl Wire for SignerToEngine {
		type Data = ToEngine;
		type SendError = SendError;
		type RecvError = RecvError;
	}

	pub struct ByteWire;
	impl Wire for ByteWire {
		type Data = Vec<u8>;
		type SendError = ByteWireError;
		type RecvError = ByteWireError;
	}

	pub enum ByteWireError {
		Oversized(),
	}

	// ---------------------- //
	// wire codecs
	// ---------------------- //
	pub struct Codec;

	impl WireCodec<ByteWire, EngineToSigner> for Codec {
		fn encode(
			plain: <EngineToSigner as Wire>::Data,
		) -> Result<<ByteWire as Wire>::Data, SendError> {
			// todo add version
			bincode::serialize(&plain).map_err(|_| SendError::SerializationError)
		}

		fn decode(
			coded: <ByteWire as Wire>::Data,
		) -> Result<<EngineToSigner as Wire>::Data, RecvError> {
			// todo add version
			bincode::deserialize(&coded).map_err(|_| RecvError::SerializationError)
		}

		fn decode_recv_error(
			err: <ByteWire as Wire>::RecvError,
		) -> <EngineToSigner as Wire>::RecvError {
			todo!()
		}

		fn decode_send_error(
			err: <ByteWire as Wire>::SendError,
		) -> <EngineToSigner as Wire>::SendError {
			todo!()
		}
	}

	impl WireCodec<ByteWire, SignerToEngine> for Codec {
		fn encode(
			plain: <SignerToEngine as Wire>::Data,
		) -> Result<<ByteWire as Wire>::Data, SendError> {
			// todo add version
			bincode::serialize(&plain).map_err(|_| SendError::SerializationError)
		}

		fn decode(
			coded: <ByteWire as Wire>::Data,
		) -> Result<<SignerToEngine as Wire>::Data, RecvError> {
			// todo add version
			bincode::deserialize(&coded).map_err(|_| RecvError::SerializationError)
		}

		fn decode_recv_error(
			err: <ByteWire as Wire>::RecvError,
		) -> <SignerToEngine as Wire>::RecvError {
			todo!()
		}

		fn decode_send_error(
			err: <ByteWire as Wire>::SendError,
		) -> <SignerToEngine as Wire>::SendError {
			todo!()
		}
	}
}

// ----------------------------------------------- //
// Definition of the underlying binary protocol
// ----------------------------------------------- //

struct BinaryProtocol;

impl Protocol for BinaryProtocol {
	const NAME: &'static str = "chainflip/engine-signer-protocol/binary";
	const VERSION: u16 = 1;

	type ToServer = Vec<u8>;
	type ToClient = Vec<u8>;
}

/*

struct VersionedBinaryProtocol<Stack: ProtocolStack>(Stack);

impl<Stack: ProtocolStack> Protocol for VersionedBinaryProtocol<Stack> {
	type Stack;
	type ToServer;
	type ToClient;
}

pub trait CommunicationProtocolServerInstance: Protocol {
	type Settings;
	type SenderAndReceiver;
}

pub trait ProtocolTranslation<P: Protocol, Q: Protocol> {}
 */
