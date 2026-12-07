// pub struct VersionedMessage<> {
//     pub version: u32,
// }

pub mod common;
pub mod engine;
pub mod signer;

use cf_traits::Validate;

// ----------------------------------------------- //
// Abstract definitions of protocols
// ----------------------------------------------- //

pub trait Protocol {
	const NAME: &'static str;
	const VERSION: u16;
	type ToServer: Validate;
	type ToClient: Validate;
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

	use super::Validate;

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
