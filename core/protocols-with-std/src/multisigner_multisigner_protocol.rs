pub mod v1 {
	use crate::types::*;
	use cf_core_definitions::protocol2::{ServerClientInterface, Wire};
	use serde::{Deserialize, Serialize};

	pub struct Incoming {
		pub sender: ValidatorId,
		pub message: Vec<u8>,
	}

	#[derive(Serialize, Deserialize)]
	pub enum Outgoing {
		Broadcast(Vec<ValidatorId>, Vec<u8>),
		Private(Vec<(ValidatorId, Vec<u8>)>),
	}

	pub enum Error {
		SerializationError,
	}

	pub struct MultisignerMultisigner;
	impl ServerClientInterface for MultisignerMultisigner {
		type ClientIncoming = Incoming;
		type ClientOutgoing = Outgoing;
	}
	impl Wire for Incoming {
		type Error = Error;
	}
	impl Wire for Outgoing {
		type Error = Error;
	}
}
