//! Registry of hardware-attested WebAuthn credentials.
//!
//! A credential is admitted only if its `packed` attestation chains to a governance-pinned FIDO
//! issuing CA. Its account id is derived from the credential key, so nobody holds a native key for
//! that account. [`Pallet::dispatch_as`] lets registered credentials sign calls.
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

mod benchmarking;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;
pub mod weights;

pub use pallet::*;
pub use weights::WeightInfo;

use alloc::{boxed::Box, vec::Vec};
use cf_webauthn::{Assertion, Policy, PublicKey, MAX_CLIENT_DATA_JSON_LEN, MAX_CREDENTIAL_ID_LEN};
use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use frame_support::{
	dispatch::{DispatchInfo, GetDispatchInfo, PostDispatchInfo},
	pallet_prelude::*,
	traits::OriginTrait,
	BoundedVec,
};
use frame_system::pallet_prelude::BlockNumberFor;
use scale_info::TypeInfo;
use sp_runtime::{
	traits::{Dispatchable, One, Saturating, TransactionExtension, TxBaseImplication, Zero},
	AccountId32, SaturatedConversion,
};

const REGISTRATION_DOMAIN: &[u8] = b"chainflip/webauthn-register";
const DISPATCH_DOMAIN: &[u8] = b"chainflip/webauthn-dispatch";
pub const MAX_ATTESTATION_OBJECT_LEN: u32 = 4096;
pub const MAX_CERTIFICATE_LEN: u32 = 2048;
pub const MAX_TRUST_ANCHORS: u32 = 8;
/// DNS names are at most 253 characters.
pub const MAX_RP_ID_LEN: u32 = 253;

pub type TrustAnchor = BoundedVec<u8, ConstU32<MAX_CERTIFICATE_LEN>>;

#[derive(
	Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen, Debug,
)]
pub struct Credential {
	pub public_key: PublicKey,
	/// Needed by clients for `allowCredentials`, as security-key credentials are not
	/// discoverable.
	pub credential_id: BoundedVec<u8, ConstU32<MAX_CREDENTIAL_ID_LEN>>,
	pub aaguid: [u8; 16],
}

// `#[pallet::authorize]` generates a function pointer type naming every argument of
// `dispatch_as`.
#[expect(clippy::type_complexity)]
#[frame_support::pallet]
pub mod pallet {
	use super::*;
	use frame_system::pallet_prelude::*;

	#[pallet::pallet]
	pub struct Pallet<T>(_);

	#[pallet::config]
	pub trait Config: frame_system::Config<AccountId = AccountId32> {
		type RuntimeCall: Parameter
			+ Dispatchable<
				RuntimeOrigin = Self::RuntimeOrigin,
				Info = DispatchInfo,
				PostInfo = PostDispatchInfo,
			> + GetDispatchInfo
			+ From<frame_system::Call<Self>>;
		type EnsureGovernance: EnsureOrigin<Self::RuntimeOrigin>;
		/// Charges the credential's account for the calls it dispatches: the transaction is
		/// authorised rather than signed, so the usual payment extension skips it.
		type TransactionPayments: TransactionExtension<<Self as Config>::RuntimeCall, Implicit = ()>;
		type GetTransactionPayments: Get<Self::TransactionPayments>;
		type WeightInfo: WeightInfo;
	}

	#[pallet::storage]
	pub type RelyingPartyId<T> =
		StorageValue<_, BoundedVec<u8, ConstU32<MAX_RP_ID_LEN>>, ValueQuery>;

	/// DER certificates of the FIDO issuing CAs whose attestations are accepted.
	#[pallet::storage]
	pub type TrustAnchors<T> =
		StorageValue<_, BoundedVec<TrustAnchor, ConstU32<MAX_TRUST_ANCHORS>>, ValueQuery>;

	#[pallet::storage]
	pub type Credentials<T: Config> = StorageMap<_, Blake2_128Concat, T::AccountId, Credential>;

	#[pallet::event]
	#[pallet::generate_deposit(pub(super) fn deposit_event)]
	pub enum Event<T: Config> {
		CredentialRegistered { account_id: T::AccountId, aaguid: [u8; 16], sponsor: T::AccountId },
		RelyingPartyUpdated,
		Dispatched { account_id: T::AccountId, result: DispatchResult },
	}

	#[pallet::error]
	pub enum Error<T> {
		RelyingPartyNotConfigured,
		InvalidAttestation,
		AlreadyRegistered,
		FeePaymentFailed,
	}

	#[pallet::genesis_config]
	#[derive(frame_support::DefaultNoBound)]
	pub struct GenesisConfig<T> {
		pub rp_id: BoundedVec<u8, ConstU32<MAX_RP_ID_LEN>>,
		pub trust_anchors: BoundedVec<TrustAnchor, ConstU32<MAX_TRUST_ANCHORS>>,
		#[serde(skip)]
		pub _phantom: PhantomData<T>,
	}

	#[pallet::genesis_build]
	impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
		fn build(&self) {
			RelyingPartyId::<T>::put(&self.rp_id);
			TrustAnchors::<T>::put(&self.trust_anchors);
		}
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// Registers the credential in a `navigator.credentials.create()` response. The
		/// ceremony's challenge must be [`Pallet::registration_challenge`] for the submitter,
		/// which binds the attestation to this chain and sponsor.
		///
		/// The submitter sponsors the new account: it has no native key, so it can't submit
		/// its own registration.
		#[pallet::call_index(0)]
		#[pallet::weight(T::WeightInfo::register_credential())]
		pub fn register_credential(
			origin: OriginFor<T>,
			attestation_object: BoundedVec<u8, ConstU32<MAX_ATTESTATION_OBJECT_LEN>>,
			client_data_json: BoundedVec<u8, ConstU32<MAX_CLIENT_DATA_JSON_LEN>>,
		) -> DispatchResult {
			let sponsor = ensure_signed(origin)?;
			let policy = Self::policy().ok_or(Error::<T>::RelyingPartyNotConfigured)?;
			let trust_anchors = TrustAnchors::<T>::get();
			let registered = cf_webauthn::attestation::verify_registration(
				&attestation_object,
				&client_data_json,
				&Self::registration_challenge(&sponsor),
				&policy,
				&trust_anchors.iter().map(|anchor| anchor.as_slice()).collect::<Vec<_>>(),
			)
			.map_err(|_| Error::<T>::InvalidAttestation)?;

			let account_id = cf_webauthn::account_id(&registered.public_key);
			ensure!(!Credentials::<T>::contains_key(&account_id), Error::<T>::AlreadyRegistered);
			Credentials::<T>::insert(
				&account_id,
				Credential {
					public_key: registered.public_key,
					credential_id: registered
						.credential_id
						.try_into()
						.map_err(|_| Error::<T>::InvalidAttestation)?,
					aaguid: registered.aaguid,
				},
			);
			// The account must exist for its nonce to persist and its fees to be charged.
			frame_system::Pallet::<T>::inc_sufficients(&account_id);
			Self::deposit_event(Event::CredentialRegistered {
				account_id,
				aaguid: registered.aaguid,
				sponsor,
			});
			Ok(())
		}

		#[pallet::call_index(1)]
		#[pallet::weight(T::DbWeight::get().writes(2))]
		pub fn set_relying_party(
			origin: OriginFor<T>,
			rp_id: BoundedVec<u8, ConstU32<MAX_RP_ID_LEN>>,
			trust_anchors: BoundedVec<TrustAnchor, ConstU32<MAX_TRUST_ANCHORS>>,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;
			RelyingPartyId::<T>::put(rp_id);
			TrustAnchors::<T>::put(trust_anchors);
			Self::deposit_event(Event::RelyingPartyUpdated);
			Ok(())
		}

		/// Dispatches `call` as `account_id`, authorised by an assertion from its credential over
		/// [`Pallet::dispatch_challenge`]. Submitted as a general transaction that nobody signs;
		/// [`Pallet::authorize_dispatch_as`] checks it before it enters the pool and again in the
		/// block.
		///
		/// Succeeds even if `call` fails (see [`Event::Dispatched`]), so that the nonce bump and
		/// the fee stick and the assertion can't be replayed.
		#[pallet::call_index(2)]
		#[pallet::authorize(Pallet::<T>::authorize_dispatch_as)]
		#[pallet::weight_of_authorize(Pallet::<T>::authorize_weight())]
		#[pallet::weight({
			let info = call.get_dispatch_info();
			(info.call_weight.saturating_add(Pallet::<T>::dispatch_overhead()), info.class)
		})]
		pub fn dispatch_as(
			origin: OriginFor<T>,
			account_id: T::AccountId,
			nonce: T::Nonce,
			valid_until: BlockNumberFor<T>,
			call: Box<<T as Config>::RuntimeCall>,
			assertion: Assertion,
		) -> DispatchResultWithPostInfo {
			// Checked by `authorize_dispatch_as`.
			let _ = (nonce, valid_until, assertion);
			ensure_authorized(origin)?;
			frame_system::Pallet::<T>::inc_account_nonce(&account_id);

			// Mirrors `pallet_cf_environment::non_native_signed_call`.
			let fee_processor = T::GetTransactionPayments::get();
			let info = call.get_dispatch_info();
			let len = call.encoded_size();
			let (_, val, signed_origin) = fee_processor
				.validate(
					<T as frame_system::Config>::RuntimeOrigin::signed(account_id.clone()),
					&*call,
					&info,
					len,
					(),
					&TxBaseImplication(()),
					TransactionSource::InBlock,
				)
				.map_err(|_| Error::<T>::FeePaymentFailed)?;
			let pre = fee_processor
				.prepare(val, &signed_origin, &*call, &info, len)
				.map_err(|_| Error::<T>::FeePaymentFailed)?;

			let result = call.dispatch(OriginTrait::signed(account_id.clone()));
			let mut post_info = match result {
				Ok(post_info) => post_info,
				Err(e) => e.post_info,
			};
			let result = result.map(|_| ()).map_err(|e| e.error);
			// Never fails, per its documentation.
			let _ = T::TransactionPayments::post_dispatch(pre, &info, &mut post_info, len, &result);

			Self::deposit_event(Event::Dispatched { account_id, result });
			Ok(PostDispatchInfo {
				actual_weight: post_info
					.actual_weight
					.map(|weight| weight.saturating_add(Self::dispatch_overhead())),
				pays_fee: Pays::No,
			})
		}
	}
}

impl<T: Config> Pallet<T> {
	pub fn registration_challenge(sponsor: &T::AccountId) -> [u8; 32] {
		(REGISTRATION_DOMAIN, Self::genesis_hash(), sponsor)
			.using_encoded(sp_io::hashing::blake2_256)
	}

	/// What the credential signs for [`Pallet::dispatch_as`]. The transaction's extensions aren't
	/// covered, so this binds everything replay protection relies on: the chain, the runtime
	/// version, the account's nonce and an expiry.
	pub fn dispatch_challenge(
		account_id: &T::AccountId,
		nonce: T::Nonce,
		valid_until: BlockNumberFor<T>,
		call: &<T as Config>::RuntimeCall,
	) -> [u8; 32] {
		(
			DISPATCH_DOMAIN,
			Self::genesis_hash(),
			<T as frame_system::Config>::Version::get().spec_version,
			account_id,
			nonce,
			valid_until,
			call,
		)
			.using_encoded(sp_io::hashing::blake2_256)
	}

	/// Cheap checks first, so that garbage is rejected before the signature check, which is
	/// comparatively expensive (P-256 has no host function).
	// `#[pallet::authorize]` passes the call's arguments by reference, so the types must match.
	#[expect(clippy::borrowed_box)]
	pub fn authorize_dispatch_as(
		source: TransactionSource,
		account_id: &T::AccountId,
		nonce: &T::Nonce,
		valid_until: &BlockNumberFor<T>,
		call: &Box<<T as Config>::RuntimeCall>,
		assertion: &Assertion,
	) -> TransactionValidityWithRefund {
		let credential = Credentials::<T>::get(account_id).ok_or(InvalidTransaction::BadSigner)?;
		let policy = Self::policy().ok_or(InvalidTransaction::BadSigner)?;

		let now = frame_system::Pallet::<T>::block_number();
		ensure!(*valid_until >= now, InvalidTransaction::Stale);
		let current_nonce = frame_system::Pallet::<T>::account_nonce(account_id);
		ensure!(*nonce >= current_nonce, InvalidTransaction::Stale);
		ensure!(*nonce == current_nonce, InvalidTransaction::Future);

		let (fee_validity, _, _) = T::GetTransactionPayments::get().validate(
			<T as frame_system::Config>::RuntimeOrigin::signed(account_id.clone()),
			&**call,
			&call.get_dispatch_info(),
			call.encoded_size(),
			(),
			&TxBaseImplication(()),
			source,
		)?;

		cf_webauthn::verify_assertion(
			&credential.public_key,
			&Self::dispatch_challenge(account_id, *nonce, *valid_until, call),
			assertion,
			&policy,
		)
		.map_err(|_| InvalidTransaction::BadProof)?;

		let validity = ValidTransaction::with_tag_prefix("WebAuthnDispatchAs")
			.priority(fee_validity.priority)
			.and_provides((account_id, nonce))
			.longevity(valid_until.saturating_sub(now).saturating_add(One::one()).saturated_into())
			.propagate(true)
			.build()?;
		Ok((validity, Weight::zero()))
	}

	/// The signature check plus the reads of the fee check.
	fn authorize_weight() -> Weight {
		T::WeightInfo::verify_assertion().saturating_add(T::DbWeight::get().reads(3))
	}

	/// The nonce bump and fee withdrawal around the inner call.
	fn dispatch_overhead() -> Weight {
		T::DbWeight::get().reads_writes(3, 3)
	}

	/// Policy applied to both registration and signing. Changing the RP id invalidates every
	/// registered credential, since authenticators scope credentials to it.
	pub fn policy() -> Option<Policy> {
		let rp_id = RelyingPartyId::<T>::get();
		(!rp_id.is_empty()).then(|| Policy {
			rp_id_hash: Some(cf_webauthn::rp_id_hash(&rp_id)),
			require_user_verification: false,
			reject_backup_eligible: true,
		})
	}

	fn genesis_hash() -> T::Hash {
		frame_system::Pallet::<T>::block_hash(BlockNumberFor::<T>::zero())
	}
}

impl<T: Config> frame_support::traits::OnKilledAccount<T::AccountId> for Pallet<T> {
	fn on_killed_account(who: &T::AccountId) {
		Credentials::<T>::remove(who);
	}
}
