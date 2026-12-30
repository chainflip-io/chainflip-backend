use std::{collections::BTreeMap, sync::Arc};

use cf_core_statechain_multisigner_protocol::comm_key_store::{v1::*, Protocol};

/*

type CeremonyId = u8;
type CeremonyState = u8;

pub type ValidatorPublicKeys = Arc<u8>;
pub type MyPrivateKeysOldAndNew = u8;

pub struct AuthProcessor {
	pub comm_key_store: CommKeyStore<!>,
	pub private_keys: u8,
}

pub async fn start_auth_processor(
	init: AuthProcessor,
	// auth_server_port: ServerPort<CommKeyStore<!>>,
	// public_keys_receiver: Receiver<ValidatorPublicKeys>,
	// key_rotation_sender: Sender<CommKeyRotation>,
	// keys: MyPrivateKeysOldAndNew,
	// incoming_port: u8,
	// inner_sender: u8,
	// inner_receiver: u8,
	outer_multisigner_port: Port<OuterMultisignerToMultisigner>,
) {

	// private_and_public_keys = RwLock<X>;

	// scope.spawn(incoming_message_processor)
	// scope.spawn(outgoing_message_processor)

	// scope.spawn(sc_updates_processor {
	//    listens to sc events and updates the common key store
	//    possibly decides to push new keys to the server
	//})
}

// the auth processor shares the private keys with the processing threads

// -------------- signer to engine interface -------------------- //

struct EngineToSigner;

enum IncomingE2Ms {
	StatechainToMultisigner,
	MultisignerToMultisigner,
}

// -------------- outer signer to signer interface -------------------- //

struct OuterMultisignerToMultisigner;
impl Interface for OuterMultisignerToMultisigner {
	type Incoming = IncomingMessage;
	type Outgoing = OutgoingMessage;
}

struct IncomingMessage {
	pub version: u16,
	pub sender: Vec<u8>,
	pub message: Vec<u8>,
}

impl Wire for IncomingMessage {
	type Message = ();
	type Error = ();
}
struct OutgoingMessage;
impl Wire for OutgoingMessage {
	type Message = ();
	type Error = ();
}

// -------------- auth to muxer interface -------------------- //
// struct AuthToMuxer;
// impl Interface for AuthToMuxer {}

struct ToMuxerMessage {
	sender_id: u8,
	data: Vec<u8>,
	encrypted: bool,
	// Authenticated {
	//     sender_id: u8,
	//     data: u8,
	// },
	// AuthenticatedAndDec
}

enum ToAuthMessage {
	Broadcast {},
	Individual {},
	EncryptedIndividual {},
	EncryptedBroadcast {},
}

// -------------- general protocol definition -------------------- //

// pub trait Wire: 'static {
// 	type Message: 'static + Send;
// 	type Error: 'static + Send;
// 	// type SendError: 'static + Send;
// 	// type RecvError: 'static + Send;
// 	// type WireIdentity: 'static + Send;
// }

// pub trait Interface {
// 	type Incoming: Wire;
// 	type Outgoing: Wire;
// }


 */
