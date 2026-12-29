#![cfg(feature = "runtime-benchmarks")]

use super::*;
use cf_webauthn::test_authenticator::TestAuthenticator;
use codec::Decode;
use frame_benchmarking::v2::*;
use frame_system::RawOrigin;

const RP_ID: &[u8] = b"localhost";

/// Recorded from a real YubiKey. Its challenge is [`Pallet::registration_challenge`] for
/// `[1; 32]` on a chain whose genesis hash is `[69; 32]` (the `frame_system` test default).
const ATTESTATION_OBJECT: &[u8] =
	include_bytes!("../../../webauthn/fixtures/yubikey_attestation_object.bin");
const CLIENT_DATA_JSON: &[u8] =
	include_bytes!("../../../webauthn/fixtures/yubikey_client_data_create.json");
/// The issuing CA of the recorded attestation is last, so every anchor is parsed.
const TRUST_ANCHORS: [&[u8]; 5] = [
	include_bytes!("../../../webauthn/fixtures/yubico/yubico-fido-attestation-a-1.der"),
	include_bytes!("../../../webauthn/fixtures/yubico/yubico-fido-attestation-b-1.der"),
	include_bytes!("../../../webauthn/fixtures/yubico/yubico-fido-attestation-b2-1.der"),
	include_bytes!("../../../webauthn/fixtures/yubico/yubico-fido-ca-2.der"),
	include_bytes!("../../../webauthn/fixtures/yubico/yubico-fido-ca-1.der"),
];

fn configure_relying_party<T: Config>() {
	RelyingPartyId::<T>::put(BoundedVec::truncate_from(RP_ID.to_vec()));
	TrustAnchors::<T>::put(BoundedVec::truncate_from(
		TRUST_ANCHORS
			.iter()
			.map(|der| BoundedVec::truncate_from(der.to_vec()))
			.collect(),
	));
}

#[benchmarks]
mod benchmarks {
	use super::*;

	/// The registry lookup and signature check of [`Pallet::authorize_dispatch_as`].
	#[benchmark]
	fn verify_assertion() {
		configure_relying_party::<T>();
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let public_key = authenticator.public_key();
		let account_id = cf_webauthn::account_id(&public_key);
		Credentials::<T>::insert(
			&account_id,
			Credential { public_key, credential_id: Default::default(), aaguid: [0; 16] },
		);
		let call: <T as Config>::RuntimeCall =
			frame_system::Call::<T>::remark { remark: Vec::new() }.into();
		let valid_until = BlockNumberFor::<T>::zero();
		let challenge =
			Pallet::<T>::dispatch_challenge(&account_id, Zero::zero(), valid_until, &call);
		let assertion = authenticator.sign(&challenge);

		#[block]
		{
			let credential = Credentials::<T>::get(&account_id).unwrap();
			let policy = Pallet::<T>::policy().unwrap();
			assert!(cf_webauthn::verify_assertion(
				&credential.public_key,
				&Pallet::<T>::dispatch_challenge(&account_id, Zero::zero(), valid_until, &call),
				&assertion,
				&policy,
			)
			.is_ok());
		}
	}

	#[benchmark]
	fn register_credential() {
		configure_relying_party::<T>();
		frame_system::BlockHash::<T>::insert(
			BlockNumberFor::<T>::zero(),
			T::Hash::decode(&mut &[69u8; 32][..]).unwrap(),
		);
		let sponsor = AccountId32::new([1; 32]);

		#[extrinsic_call]
		register_credential(
			RawOrigin::Signed(sponsor),
			BoundedVec::truncate_from(ATTESTATION_OBJECT.to_vec()),
			BoundedVec::truncate_from(CLIENT_DATA_JSON.to_vec()),
		);

		assert_eq!(Credentials::<T>::iter().count(), 1);
	}

	impl_benchmark_test_suite!(Pallet, crate::mock::new_test_ext(), crate::mock::Test);
}
