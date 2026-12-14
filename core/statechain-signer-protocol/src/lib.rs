#![feature(never_type)]

pub type AccountId = [u8; 32];
pub type Timestamp = u64;
pub type Version = (u8, u8, u8);
pub type BlockHeight = u32;

pub mod statechain_signer_protocol_v1 {

	use crate::{AccountId, BlockHeight, Timestamp, Version};
	use cf_core_definitions::{
		protocol::{Protocol, Wire, WireDataOf, WireIdentityOf},
		AbstractState, AbstractStateWith, LikeBTreeMap, LikeSingle, Storage,
	};
	use codec::{Decode, DecodeWithMemTracking, Encode};
	use scale_info::TypeInfo;

	// ------------------------------------- //
	// top level protocol
	// ------------------------------------- //

	struct StatechainSignerProtocolV1;

	#[derive(Clone, Debug, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
	pub enum ToStatechain {
		UpdateSignerPublicKeys(KeysetUpdateEnvelope),
		HeartBeat(),
		SetVersion(Version),
	}

	pub enum ToSigner {
		RequestAccepted { validator_id: AccountId, request_accepted: RequestAccepted },
		RequestDenied { validator_id: AccountId, request_denied: RequestDenied },
	}

	pub enum RequestAccepted {
		UpdateKeyset { message: KeysetUpdateMessage },
		HeartBeat { block_height: BlockHeight },
		SetVersion { version: Version },
	}

	pub enum RequestDenied {
		UpdateKeysetFailure { message: KeysetUpdateMessage },
	}

	pub fn request_accepted_matches(
		request: &ToStatechain,
		accepted: &RequestAccepted,
	) -> Result<(), ()> {
		match (request, accepted) {
			(
				ToStatechain::UpdateSignerPublicKeys(keyset_update_envelope),
				RequestAccepted::UpdateKeyset { message },
			) => todo!(),
			(ToStatechain::HeartBeat(), RequestAccepted::HeartBeat { block_height }) => todo!(),
			(ToStatechain::SetVersion(_), RequestAccepted::SetVersion { version }) => todo!(),
			_ => todo!(),
		}
	}

	pub enum Error {
		NotAllowed,
	}

	// ------------------------------------- //
	// definition of state
	// ------------------------------------- //

	pub struct State<S: Storage> {
		// persistent state
		heartbeat: S::BTreeMap<AccountId, BlockHeight>,
		version: S::BTreeMap<AccountId, Version>,
		keys: S::BTreeMap<AccountId, Keyset>,

		// configuration
		heartbeat_block_interval: S::Single<BlockHeight>,

		// request
		current_request: S::Single<Option<(AccountId, ToStatechain)>>,
	}
	impl AbstractState for State<!> {
		type State<S: Storage> = State<S>;
	}

	pub struct Server<S: Storage> {
		block_height: S::Single<BlockHeight>,
	}
	impl AbstractState for Server<!> {
		type State<S: Storage> = Server<S>;
	}

	pub struct Client<S: Storage> {
		version: S::Single<Version>,
		block_height: S::Single<BlockHeight>,
		keyset: S::Single<Keyset>,
		old_keyset: S::Single<Keyset>,
	}
	impl AbstractState for Client<!> {
		type State<S: Storage> = Client<S>;
	}

	// ------------------------------------- //
	// implementing the protocol traits
	// ------------------------------------- //

	impl Wire for ToStatechain {
		type Message = ToStatechain;
		type SendError = ();
		type RecvError = ();
		type State = State<!>;
		type WireIdentity = AccountId;

		fn process<S: Storage>(
			wire_identity: &Self::WireIdentity,
			message: Self::Message,
			state: &mut AbstractStateWith<Self::State, S>,
		) -> Result<(), Self::RecvError> {
			if state.current_request.get().is_none() {
				state.current_request.set(&Some((*wire_identity, message)));
				Ok(())
			} else {
				Err(())
			}
		}
	}

	impl Wire for ToSigner {
		type Message = ToSigner;
		type SendError = ();
		type RecvError = ();
		type State = State<!>;
		type WireIdentity = ();

		fn process<S: Storage>(
			_wire_identity: &Self::WireIdentity,
			message: Self::Message,
			state: &mut AbstractStateWith<Self::State, S>,
		) -> Result<(), Self::RecvError> {
			match message {
				ToSigner::RequestAccepted { validator_id, request_accepted } => {
					// update request state
					if let Some((requester_id, request)) = state.current_request.get() {
						if validator_id == *requester_id {
							if request_accepted_matches(request, &request_accepted).is_ok() {
								state.current_request.set(&None);
							}
						}
					}

					// update shared state
					use RequestAccepted::*;
					match request_accepted {
						UpdateKeyset { message } => {
							state.keys.insert(&validator_id, &message.new_keyset);
							Ok(())
						},
						HeartBeat { block_height } => {
							state.heartbeat.insert(&validator_id, &block_height);
							Ok(())
						},
						SetVersion { version } => {
							state.version.insert(&validator_id, &version);
							Ok(())
						},
					}
				},
				ToSigner::RequestDenied { validator_id, request_denied } => Ok(()),
			}
		}
	}

	impl Protocol for StatechainSignerProtocolV1 {
		type SharedState = State<!>;
		type ToServer = ToStatechain;
		type ToClient = ToSigner;

		type ServerState = Server<!>;
		type ClientState = Client<!>;

		fn server<S: Storage>(
			shared: &AbstractStateWith<Self::SharedState, S>,
			private: &AbstractStateWith<Self::ServerState, S>,
		) -> Option<WireDataOf<Self::ToClient>> {
			use ToStatechain::*;
			shared
				.current_request
				.get()
				.as_ref()
				.map(|(validator_id, message)| -> ToSigner {
					let validator_id = *validator_id;
					match message {
						UpdateSignerPublicKeys(keyset_update_envelope) => {
							// verify envelope
							if true {
								ToSigner::RequestAccepted {
									validator_id,
									request_accepted: RequestAccepted::UpdateKeyset {
										message: keyset_update_envelope.message.clone(),
									},
								}
							} else {
								ToSigner::RequestDenied {
									validator_id,
									request_denied: RequestDenied::UpdateKeysetFailure {
										message: keyset_update_envelope.message.clone(),
									},
								}
							}
						},
						HeartBeat() => ToSigner::RequestAccepted {
							validator_id,
							request_accepted: RequestAccepted::HeartBeat {
								block_height: *private.block_height.get(),
							},
						},
						SetVersion(version) => ToSigner::RequestAccepted {
							validator_id,
							request_accepted: RequestAccepted::SetVersion { version: *version },
						},
					}
				})
		}

		fn client<S: Storage>(
			identity: &WireIdentityOf<Self::ToServer>,
			shared: &AbstractStateWith<Self::SharedState, S>,
			client: &AbstractStateWith<Self::ClientState, S>,
		) -> Option<cf_core_definitions::protocol::WireDataOf<Self::ToServer>> {
			// ----- we only continue if there is no pending message -----
			if shared.current_request.get().is_some() {
				return None;
			}

			// ----- check version -----
			if client.version.get() != shared.version.get(identity) {
				return Some(ToStatechain::SetVersion(*client.version.get()))
			}

			// ----- check keyset -----
			if client.keyset.get() != shared.keys.get(identity) {
				return Some(ToStatechain::UpdateSignerPublicKeys(todo!()))
			}

			// ----- check heartbeat -----
			const HEARTBEAT_SAFETY_MARGIN: BlockHeight = 10;
			if shared
				.heartbeat
				.get(identity)
				.saturating_add(*shared.heartbeat_block_interval.get())
				.saturating_add(HEARTBEAT_SAFETY_MARGIN) >
				*client.block_height.get()
			{
				return Some(ToStatechain::HeartBeat())
			}

			None
		}
	}

	// ------------------------------------- //
	// underlying types
	// ------------------------------------- //

	pub type EncryptionPublicKey = [u8; 32];
	pub type AuthPublicKey = [u8; 32];
	pub type AuthSignature = [u8; 32];

	#[derive(Clone, Debug, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
	pub struct Keyset {
		keyset_id: u32,
		encryption_public_key: EncryptionPublicKey,
		auth_public_key: AuthPublicKey,
	}

	#[derive(Clone, Debug, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
	pub struct KeysetUpdateMessage {
		validator_id: AccountId,
		new_keyset: Keyset,
		recent_block_height: BlockHeight,
	}

	#[derive(Clone, Debug, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
	pub struct KeysetUpdateEnvelope {
		message: KeysetUpdateMessage,
		current_signer_signature: Option<AuthSignature>,
		new_signer_signature: AuthSignature,
	}
}
