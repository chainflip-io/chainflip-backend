pub mod v1 {
	use crate::types::*;
	use cf_core_definitions::protocol2::{Client, Interface, Wire};
	use cf_proc_macros::derive_common_traits;

	#[derive_common_traits]
	pub struct Incoming {
		pub sender: ValidatorId,
		pub message: Vec<u8>,
	}

	#[derive_common_traits]
	pub enum Outgoing {
		Broadcast(Vec<ValidatorId>, Vec<u8>),
		Private(Vec<(ValidatorId, Vec<u8>)>),
	}

	pub enum Error {
		SerializationError,
	}

	pub struct MultisignerMultisigner;
	impl Interface<Client> for MultisignerMultisigner {
		type Incoming = Incoming;
		type Outgoing = Outgoing;
	}
	impl Wire for Incoming {
		type Error = Error;
	}
	impl Wire for Outgoing {
		type Error = Error;
	}
}
