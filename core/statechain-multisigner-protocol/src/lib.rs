#![no_std]
#![feature(never_type)]

use cf_core_definitions::SemVer;

// pub type AccountId32 = [u8; 32];
pub type Timestamp = u64;
pub type Version = SemVer;

pub mod statechain_multisigner_protocol_v1 {

	use crate::Version;
	use cf_core_definitions::{
		protocol::{Protocol, Wire, WireDataOf, WireIdentityOf},
		IsMutableMap, IsMutableValue, StateStoredIn, Storage, StoredState,
	};
	use codec::{Decode, DecodeWithMemTracking, Encode};
	use scale_info::TypeInfo;

	macro_rules! derive_common_traits {
		($definition:item) => {
			#[derive_where::derive_where(Clone, Debug, PartialEq;)]
			#[derive(Encode, Decode, DecodeWithMemTracking, TypeInfo)]
			#[codec(encode_bound())]
			#[codec(decode_bound())]
			#[codec(decode_with_mem_tracking_bound())]
			#[scale_info(bounds())]
			$definition
		};
	}

	// ------------------------------------- //
	// top level protocol
	// ------------------------------------- //

	pub trait StatechainTypes: 'static {
		type AccountId: core::fmt::Debug
			+ Clone
			+ PartialEq
			+ Send
			+ Encode
			+ DecodeWithMemTracking
			+ TypeInfo
			+ 'static;
		type BlockNumber: core::fmt::Debug
			+ Clone
			+ PartialEq
			+ Send
			+ Encode
			+ DecodeWithMemTracking
			+ TypeInfo
			+ 'static;
	}

	pub struct StatechainMultisignerProtocolV1<T: StatechainTypes>(T, !);

	derive_common_traits! {
		#[scale_info(skip_type_params(T))]
		pub enum ToStatechain<T: StatechainTypes> {
			UpdateSignerPublicKeys(KeysetUpdateEnvelope<T>),
			HeartBeat(),
			SetVersion(Version),
		}
	}
	pub struct ToStatechainWire<T: StatechainTypes>(T, !);

	#[derive_where::derive_where(Clone;)]
	pub enum ToMultisigner<T: StatechainTypes> {
		RequestAccepted { validator_id: T::AccountId, request_accepted: RequestAccepted<T> },
		RequestDenied { validator_id: T::AccountId, request_denied: RequestDenied<T> },
	}
	pub struct ToMultisignerWire<T: StatechainTypes>(T, !);

	#[derive_where::derive_where(Clone;)]
	pub enum RequestAccepted<T: StatechainTypes> {
		UpdateKeyset { message: KeysetUpdateMessage<T> },
		HeartBeat { block_height: T::BlockNumber },
		SetVersion { version: Version },
	}

	#[derive_where::derive_where(Clone;)]
	pub enum RequestDenied<T: StatechainTypes> {
		UpdateKeysetFailure { message: KeysetUpdateMessage<T> },
	}

	pub fn request_accepted_matches<T: StatechainTypes>(
		request: &ToStatechain<T>,
		accepted: &RequestAccepted<T>,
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

	pub struct State<T: StatechainTypes, S: Storage> {
		// persistent state
		pub heartbeat: S::MutableMap<T::AccountId, T::BlockNumber>,
		pub version: S::MutableMap<T::AccountId, Version>,
		pub keys: S::MutableMap<T::AccountId, Keyset>,

		// configuration
		pub heartbeat_block_interval: S::ReadableValue<T::BlockNumber>,

		// request
		pub current_request: S::MutableTempValue<Option<(T::AccountId, ToStatechain<T>)>>,
	}
	impl<T: StatechainTypes> StoredState for State<T, !> {
		type State<S: Storage> = State<T, S>;
	}

	pub struct Server<T: StatechainTypes, S: Storage> {
		block_height: S::MutableValue<T::BlockNumber>,
	}
	impl<T: StatechainTypes> StoredState for Server<T, !> {
		type State<S: Storage> = Server<T, S>;
	}

	pub struct Client<T: StatechainTypes, S: Storage> {
		version: S::MutableValue<Version>,
		block_height: S::MutableValue<T::BlockNumber>,
		keyset: S::MutableValue<Keyset>,
		old_keyset: S::MutableValue<Keyset>,
	}
	impl<T: StatechainTypes> StoredState for Client<T, !> {
		type State<S: Storage> = Client<T, S>;
	}

	// ------------------------------------- //
	// implementing the protocol traits
	// ------------------------------------- //

	impl<T: StatechainTypes> Wire for ToStatechainWire<T> {
		type Message = ToStatechain<T>;
		type SendError = ();
		type RecvError = ();
		type State = State<T, !>;
		type WireIdentity = T::AccountId;

		fn process<S: Storage>(
			wire_identity: &Self::WireIdentity,
			message: Self::Message,
			state: &mut StateStoredIn<Self::State, S>,
		) -> Result<(), Self::RecvError> {
			if state.current_request.get().is_none() {
				state.current_request.set(&Some((wire_identity.clone(), message)));
				Ok(())
			} else {
				Err(())
			}
		}
	}

	impl<T: StatechainTypes> Wire for ToMultisignerWire<T> {
		type Message = ToMultisigner<T>;
		type SendError = ();
		type RecvError = ();
		type State = State<T, !>;
		type WireIdentity = ();

		fn process<S: Storage>(
			_wire_identity: &Self::WireIdentity,
			message: Self::Message,
			state: &mut StateStoredIn<Self::State, S>,
		) -> Result<(), Self::RecvError> {
			match message {
				ToMultisigner::RequestAccepted { validator_id, request_accepted } => {
					// update request state
					if let Some((requester_id, request)) = state.current_request.get() {
						if validator_id == requester_id {
							if request_accepted_matches(&request, &request_accepted).is_ok() {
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
				ToMultisigner::RequestDenied { validator_id, request_denied } => Ok(()),
			}
		}
	}

	impl<T: StatechainTypes> Protocol for StatechainMultisignerProtocolV1<T> {
		type SharedState = State<T, !>;
		type ToServer = ToStatechainWire<T>;
		type ToClient = ToMultisignerWire<T>;

		type ServerState = Server<T, !>;
		type ClientState = Client<T, !>;

		fn server<S: Storage>(
			shared: &StateStoredIn<Self::SharedState, S>,
			private: &StateStoredIn<Self::ServerState, S>,
		) -> Option<WireDataOf<Self::ToClient>> {
			use ToStatechain::*;
			shared.current_request.get().as_ref().map(
				|(validator_id, message)| -> ToMultisigner<T> {
					let validator_id = validator_id.clone();
					match message {
						UpdateSignerPublicKeys(keyset_update_envelope) => {
							// verify envelope
							if true {
								ToMultisigner::RequestAccepted {
									validator_id,
									request_accepted: RequestAccepted::UpdateKeyset {
										message: keyset_update_envelope.message.clone(),
									},
								}
							} else {
								ToMultisigner::RequestDenied {
									validator_id,
									request_denied: RequestDenied::UpdateKeysetFailure {
										message: keyset_update_envelope.message.clone(),
									},
								}
							}
						},
						HeartBeat() => ToMultisigner::RequestAccepted {
							validator_id,
							request_accepted: RequestAccepted::HeartBeat {
								block_height: private.block_height.get(),
							},
						},
						SetVersion(version) => ToMultisigner::RequestAccepted {
							validator_id,
							request_accepted: RequestAccepted::SetVersion { version: *version },
						},
					}
				},
			)
		}

		fn client<S: Storage>(
			identity: &WireIdentityOf<Self::ToServer>,
			shared: &StateStoredIn<Self::SharedState, S>,
			client: &StateStoredIn<Self::ClientState, S>,
		) -> Option<cf_core_definitions::protocol::WireDataOf<Self::ToServer>> {
			// ----- we only continue if there is no pending message -----
			if shared.current_request.get().is_some() {
				return None;
			}

			// ----- check version -----
			if Some(client.version.get()) != shared.version.get(identity) {
				return Some(ToStatechain::SetVersion(client.version.get()))
			}

			// ----- check keyset -----
			if Some(client.keyset.get()) != shared.keys.get(identity) {
				return Some(ToStatechain::UpdateSignerPublicKeys(todo!()))
			}

			// ----- check heartbeat -----
			/*
			const HEARTBEAT_SAFETY_MARGIN: T::BlockNumber = 10;
			if shared
				.heartbeat
				.get(identity)
				.unwrap_or(0)
				.saturating_add(shared.heartbeat_block_interval.get())
				.saturating_add(HEARTBEAT_SAFETY_MARGIN) >
				client.block_height.get()
			{
				return Some(ToStatechain::HeartBeat())
			}
			 */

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

	derive_common_traits! {
		#[scale_info(skip_type_params(T))]
		pub struct KeysetUpdateMessage<T: StatechainTypes> {
			validator_id: T::AccountId,
			new_keyset: Keyset,
			recent_block_height: T::BlockNumber,
		}
	}

	derive_common_traits! {
		#[scale_info(skip_type_params(T))]
		pub struct KeysetUpdateEnvelope<T: StatechainTypes> {
			message: KeysetUpdateMessage<T>,
			current_signer_signature: Option<AuthSignature>,
			new_signer_signature: AuthSignature,
		}
	}
}
