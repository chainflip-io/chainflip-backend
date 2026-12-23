/// A protocol with two roles, client and server
pub trait Protocol {
	type ToServer;
	type ToClient;

	fn process_to_server(&mut self, msg: Self::ToServer);
	fn process_to_client(&mut self, msg: Self::ToClient);
}

// pub type ServerPort<P : Protocol> = u8;

pub mod v1 {
	use cf_core_definitions::Storage;

	use super::*;

	pub struct CommKeyStore<S: Storage> {
		pub keysets: S::MutableMap<u8, u8>,
		pub request: S::MutableValue<u8>,
	}

	pub enum CksToServer {
		RequestKeyUpdate,
	}

	pub enum CksToClient {
		KeysetUpdateSuccess {},
		KeysetUpdateFailed {},
	}

	impl<S: Storage> Protocol for CommKeyStore<S> {
		type ToServer = CksToServer;
		type ToClient = CksToClient;

		fn process_to_server(&mut self, msg: Self::ToServer) {
			todo!()
		}

		fn process_to_client(&mut self, msg: Self::ToClient) {
			todo!()
		}
	}
}

/*
struct StatechainMultisignerProtocol {
	comm_key_store: v1::CommKeyStore,
}

// the messages are
enum StatechainMultisignerProtocolMessage {
	CksMessage(v1::CksToServer),
}

 */
