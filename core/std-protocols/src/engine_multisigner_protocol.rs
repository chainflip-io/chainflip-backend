pub mod v1 {
	use crate::{
		byte_wire::{ByteWire, ByteWireError},
		multisigner_multisigner_protocol::v1 as msms,
		types::StdStatechainTypes,
	};
	use cf_core_definitions::{
		imports::*,
		protocol2::{Client, Interface, Wire, WireCodec},
	};
	use cf_core_statechain_protocols::statechain_multisigner_protocol_v1 as scms;

	pub struct EngineMultisignerProtocolV1;

	// ------------ logical encoding --------------

	#[derive_common_traits]
	pub enum ToMultisigner {
		MultisignerMessage(msms::Incoming),
	}

	#[derive_common_traits]
	pub enum ToEngine {
		MultisignerMessage(msms::Outgoing),
		StatechainMessage(scms::ToStatechain<StdStatechainTypes>),
	}

	pub enum Error {
		Serialization,
		Transport(ByteWireError),
	}

	impl Wire for ToMultisigner {
		type Error = Error;
	}

	impl Wire for ToEngine {
		type Error = Error;
	}

	impl Interface<Client> for EngineMultisignerProtocolV1 {
		type Incoming = ToMultisigner;
		type Outgoing = ToEngine;
	}

	// SCALE, so that `ToStatechain` arrives at the engine in the encoding the State Chain expects.

	impl WireCodec<ToMultisigner, ByteWire> for EngineMultisignerProtocolV1 {
		fn encode(plain: ToMultisigner) -> Result<ByteWire, <ToMultisigner as Wire>::Error> {
			// todo add version
			Ok(ByteWire { data: plain.encode() })
		}

		fn decode(coded: ByteWire) -> Result<ToMultisigner, <ToMultisigner as Wire>::Error> {
			// todo add version
			ToMultisigner::decode_all(&mut &coded.data[..]).map_err(|_| Error::Serialization)
		}

		fn decode_error(error: <ByteWire as Wire>::Error) -> <ToMultisigner as Wire>::Error {
			Error::Transport(error)
		}
	}

	impl WireCodec<ToEngine, ByteWire> for EngineMultisignerProtocolV1 {
		fn encode(plain: ToEngine) -> Result<ByteWire, <ToEngine as Wire>::Error> {
			// todo add version
			Ok(ByteWire { data: plain.encode() })
		}

		fn decode(coded: ByteWire) -> Result<ToEngine, <ToEngine as Wire>::Error> {
			// todo add version
			ToEngine::decode_all(&mut &coded.data[..]).map_err(|_| Error::Serialization)
		}

		fn decode_error(error: <ByteWire as Wire>::Error) -> <ToEngine as Wire>::Error {
			Error::Transport(error)
		}
	}
}
