pub mod v1 {
	use crate::{
		byte_wire::{ByteVec, ByteVecError},
		multisigner_multisigner_protocol::v1 as msms,
		types::StdStatechainTypes,
	};
	use cf_core_definitions::{
		imports::*,
		protocol2::{Client, Interface, Server, Wire, WireCodec},
		BasicTypes,
	};
	use cf_core_statechain_protocols::statechain_multisigner_protocol_v1 as scms;

	/// Generic over the State Chain types: the multisigner uses `StdStatechainTypes`, the engine
	/// the runtime's own, and both must have the same SCALE encoding.
	pub struct EngineMultisignerProtocolV1<T: BasicTypes>(T, !);

	// ------------ logical encoding --------------

	#[derive_common_traits]
	pub enum ToMultisigner {
		MultisignerMessage(msms::Incoming),
	}

	#[derive_common_traits]
	pub enum ToEngine<T: BasicTypes> {
		MultisignerMessage(msms::Outgoing),
		StatechainMessage(scms::ToStatechain<T>),
	}

	pub enum Error {
		Serialization,
		Transport(ByteVecError),
	}

	impl Wire for ToMultisigner {
		type Error = Error;
	}

	impl<T: BasicTypes> Wire for ToEngine<T> {
		type Error = Error;
	}

	impl<T: BasicTypes> Interface<Client> for EngineMultisignerProtocolV1<T> {
		type Incoming = ToMultisigner;
		type Outgoing = ToEngine<T>;
	}

	impl<T: BasicTypes> Interface<Server> for EngineMultisignerProtocolV1<T> {
		type Incoming = ToEngine<T>;
		type Outgoing = ToMultisigner;
	}

	// SCALE, so that `ToStatechain` arrives at the engine in the encoding the State Chain expects.

	impl<T: BasicTypes> WireCodec<ToMultisigner, ByteVec> for EngineMultisignerProtocolV1<T> {
		fn encode(plain: ToMultisigner) -> Result<ByteVec, <ToMultisigner as Wire>::Error> {
			// todo add version
			Ok(ByteVec { data: plain.encode() })
		}

		fn decode(coded: ByteVec) -> Result<ToMultisigner, <ToMultisigner as Wire>::Error> {
			// todo add version
			ToMultisigner::decode_all(&mut &coded.data[..]).map_err(|_| Error::Serialization)
		}

		fn decode_error(error: <ByteVec as Wire>::Error) -> <ToMultisigner as Wire>::Error {
			Error::Transport(error)
		}
	}

	impl<T: BasicTypes> WireCodec<ToEngine<T>, ByteVec> for EngineMultisignerProtocolV1<T> {
		fn encode(plain: ToEngine<T>) -> Result<ByteVec, <ToEngine<T> as Wire>::Error> {
			// todo add version
			Ok(ByteVec { data: plain.encode() })
		}

		fn decode(coded: ByteVec) -> Result<ToEngine<T>, <ToEngine<T> as Wire>::Error> {
			// todo add version
			ToEngine::decode_all(&mut &coded.data[..]).map_err(|_| Error::Serialization)
		}

		fn decode_error(error: <ByteVec as Wire>::Error) -> <ToEngine<T> as Wire>::Error {
			Error::Transport(error)
		}
	}
}
