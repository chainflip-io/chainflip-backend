pub mod v1 {
	use crate::{
		byte_wire::ByteWire, multisigner_multisigner_protocol::v1 as msms,
		types::StdStatechainTypes,
	};
	use cf_core_definitions::protocol2::{Wire, WireCodec};
	use cf_core_multisigner_protocols::statechain_multisigner_protocol_v1 as scms;
	use serde::{Deserialize, Serialize};

	// ------------ logical encoding --------------

	#[derive(Serialize, Deserialize)]
	pub enum ToMultisigner {
		MultisignerMessage(msms::Outgoing),
	}

	pub enum ToEngine {
		MultisignerMessage(msms::Incoming),
		StatechainMessage(scms::ToStatechain<StdStatechainTypes>),
	}

	pub enum Error {
		Serialization,
	}

	impl Wire for ToMultisigner {
		type Error = Error;
	}

	impl Wire for ToEngine {
		type Error = Error;
	}

	pub struct EngineMultisignerProtocolV1;
	impl WireCodec<ToMultisigner, ByteWire> for EngineMultisignerProtocolV1 {
		fn encode(plain: ToMultisigner) -> Result<ByteWire, <ToMultisigner as Wire>::Error> {
			// todo add version
			bincode::serialize(&plain)
				.map_err(|_| Error::Serialization)
				.map(|data| ByteWire { data })
		}

		fn decode(coded: ByteWire) -> Result<ToMultisigner, <ToMultisigner as Wire>::Error> {
			// todo add version
			bincode::deserialize(&coded.data).map_err(|_| Error::Serialization)
		}
	}
}
