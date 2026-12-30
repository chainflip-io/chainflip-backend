use cf_core_definitions::{
	imports::*,
	protocol2::{Client, Interface, Protocol, Role, Server, Wire},
	roles::{ConditionalField, Member, Multisigner, Statechain},
	BasicTypes, Either, Storage,
};

// enum KeysetAuthV2<T: BasicTypes, S: Storage> {
// 	State { keysets: S::MutableMap<T::ValidatorId, Keysets> },
// 	Multisigner(KeysetUpdateMessage<T>),
// 	Statechain(KeysetUpdateRejected),
// }

pub enum KeysetAuthMessageV1<T: BasicTypes, Sender: Member<(Statechain<T>, Multisigner<T>)>> {
	KeysetUpdate {
		request: KeysetUpdateMessage<T>,

		// #[conditional(Sender::Is<Multisigner<T>>)]
		// envelope: KeysetUpdateEnvelope<T>,
		envelope: ConditionalField<KeysetUpdateEnvelope<T>, Sender::Is<Multisigner<T>>>,

		// #[conditional(Sender::Is<Statechain<T>>)]
		// result: Result<(), ()>,
		result: ConditionalField<Result<(), ()>, Sender::Is<Statechain<T>>>,
	},
}

pub struct KeysetAuthV1<T: BasicTypes, S: Storage> {
	pub keysets: S::MutableMap<T::ValidatorId, Keysets>,
}

pub struct Keysets {
	preferred: Keyset,
	alternative: Option<Keyset>,
}

pub type EncryptionPublicKey = [u8; 32];
pub type AuthPublicKey = [u8; 32];
pub type AuthSignature = [u8; 32];

// #[derive(Clone, Debug, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
#[derive_common_traits]
pub struct Keyset {
	keyset_id: u32,
	encryption_public_key: EncryptionPublicKey,
	auth_public_key: AuthPublicKey,
}

#[derive_common_traits]
pub struct KeysetUpdateMessage<T: BasicTypes> {
	validator_id: T::AccountId,
	new_keyset: Keyset,
	recent_block_height: T::BlockNumber,
}

pub struct KeysetUpdateRejected;

pub struct KeysetUpdated<T: BasicTypes> {
	validator_id: T::ValidatorId,
}

#[derive_common_traits]
pub struct KeysetUpdateEnvelope<T: BasicTypes> {
	message: KeysetUpdateMessage<T>,
	current_signer_signature: Option<AuthSignature>,
	new_signer_signature: AuthSignature,
}

// ------------- protocol ----------------

impl<T: BasicTypes> Wire for KeysetUpdateMessage<T> {
	type Error = KeysetUpdateRejected;
}

impl<T: BasicTypes> Wire for KeysetUpdated<T> {
	type Error = ();
}

impl<T: BasicTypes> Wire for KeysetAuthMessageV1<T, Statechain<T>> {
	type Error = ();
}

impl<T: BasicTypes> Wire for KeysetAuthMessageV1<T, Multisigner<T>> {
	type Error = ();
}

impl<T: BasicTypes, S: Storage> Interface<Statechain<T>> for KeysetAuthV1<T, S> {
	type Incoming = KeysetAuthMessageV1<T, Multisigner<T>>;
	type Outgoing = KeysetAuthMessageV1<T, Statechain<T>>;
}

impl<T: BasicTypes, S: Storage> Interface<Multisigner<T>> for KeysetAuthV1<T, S> {
	type Outgoing = KeysetAuthMessageV1<T, Multisigner<T>>;
	type Incoming = KeysetAuthMessageV1<T, Statechain<T>>;
}

impl<T: BasicTypes, S: Storage> Protocol for KeysetAuthV1<T, S> {
	type Roles = (Statechain<T>, Multisigner<T>);
	type Message =
		Either<KeysetAuthMessageV1<T, Multisigner<T>>, KeysetAuthMessageV1<T, Statechain<T>>>;
	type Error = ();

	fn process(
		&mut self,
		identity: &(Statechain<T>, Multisigner<T>),
		msg: Self::Message,
	) -> Result<(), Self::Error> {
		match msg {
			Either::Left(to_statechain) => match to_statechain {
				KeysetAuthMessageV1::KeysetUpdate { request, envelope, result } => todo!(),
			},
			Either::Right(_) => todo!(),
		}
	}
}
