use crate::{mock::*, Credential, Credentials, Event};
use cf_webauthn::{test_authenticator::TestAuthenticator, Assertion};
use frame_support::{
	assert_noop, assert_ok,
	pallet_prelude::{TransactionSource, TransactionValidityError},
	traits::Authorize,
};
use sp_runtime::{
	traits::Dispatchable, transaction_validity::InvalidTransaction, AccountId32, DispatchError,
};

const VALID_UNTIL: u64 = 10;

fn register(authenticator: &TestAuthenticator) -> AccountId32 {
	let public_key = authenticator.public_key();
	let account_id = cf_webauthn::account_id(&public_key);
	Credentials::<Test>::insert(
		&account_id,
		Credential { public_key, credential_id: Default::default(), aaguid: [0; 16] },
	);
	frame_system::Pallet::<Test>::inc_sufficients(&account_id);
	account_id
}

fn remark() -> RuntimeCall {
	RuntimeCall::System(frame_system::Call::remark { remark: b"approve 42".to_vec() })
}

/// Fails inside the inner dispatch: the credential's account isn't root.
fn root_only() -> RuntimeCall {
	RuntimeCall::System(frame_system::Call::set_heap_pages { pages: 1 })
}

fn nonce(account_id: &AccountId32) -> u32 {
	frame_system::Pallet::<Test>::account_nonce(account_id)
}

fn sign(
	authenticator: &TestAuthenticator,
	account_id: &AccountId32,
	call: &RuntimeCall,
) -> Assertion {
	authenticator.sign(&WebAuthn::dispatch_challenge(
		account_id,
		nonce(account_id),
		VALID_UNTIL,
		call,
	))
}

fn dispatch_as(account_id: &AccountId32, call: RuntimeCall, assertion: Assertion) -> RuntimeCall {
	RuntimeCall::WebAuthn(crate::Call::dispatch_as {
		account_id: account_id.clone(),
		nonce: nonce(account_id),
		valid_until: VALID_UNTIL,
		call: Box::new(call),
		assertion,
	})
}

fn authorize(call: &RuntimeCall) -> Result<(), TransactionValidityError> {
	call.authorize(TransactionSource::External)
		.expect("dispatch_as has an authorize function")
		.map(|_| ())
}

/// What `AuthorizeCall` does with a general transaction: authorize, then dispatch with the
/// `Authorized` origin.
fn apply(call: RuntimeCall) -> Result<(), TransactionValidityError> {
	authorize(&call)?;
	assert_ok!(call.dispatch(frame_system::RawOrigin::Authorized.into()));
	Ok(())
}

#[test]
fn registered_credential_dispatches_call() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = remark();
		let assertion = sign(&authenticator, &account_id, &call);
		assert_eq!(apply(dispatch_as(&account_id, call, assertion)), Ok(()));
		assert_eq!(nonce(&account_id), 1);
		frame_system::Pallet::<Test>::assert_last_event(
			Event::Dispatched { account_id, result: Ok(()) }.into(),
		);
	});
}

#[test]
fn unregistered_signer_is_rejected_before_verification() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = cf_webauthn::account_id(&authenticator.public_key());
		let call = remark();
		let assertion = sign(&authenticator, &account_id, &call);
		assert_eq!(
			authorize(&dispatch_as(&account_id, call, assertion)),
			Err(InvalidTransaction::BadSigner.into())
		);
	});
}

#[test]
fn signature_over_different_call_is_rejected() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let assertion = sign(&authenticator, &account_id, &root_only());
		assert_eq!(
			authorize(&dispatch_as(&account_id, remark(), assertion)),
			Err(InvalidTransaction::BadProof.into())
		);
	});
}

#[test]
fn another_credentials_signature_is_rejected() {
	new_test_ext().execute_with(|| {
		let account_id = register(&TestAuthenticator::new(1, RP_ID));
		let call = remark();
		let assertion = sign(&TestAuthenticator::new(2, RP_ID), &account_id, &call);
		assert_eq!(
			authorize(&dispatch_as(&account_id, call, assertion)),
			Err(InvalidTransaction::BadProof.into())
		);
	});
}

#[test]
fn credential_for_other_rp_is_rejected() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, b"evil.example");
		let account_id = register(&authenticator);
		let call = remark();
		let assertion = sign(&authenticator, &account_id, &call);
		assert_eq!(
			authorize(&dispatch_as(&account_id, call, assertion)),
			Err(InvalidTransaction::BadProof.into())
		);
	});
}

#[test]
fn cannot_be_replayed() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = remark();
		let tx = dispatch_as(&account_id, call.clone(), sign(&authenticator, &account_id, &call));
		assert_eq!(apply(tx.clone()), Ok(()));
		assert_eq!(authorize(&tx), Err(InvalidTransaction::Stale.into()));
	});
}

/// The nonce bump survives a failing inner call, so a failed approval can't be replayed either.
#[test]
fn cannot_be_replayed_after_inner_call_fails() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = root_only();
		let tx = dispatch_as(&account_id, call.clone(), sign(&authenticator, &account_id, &call));
		assert_eq!(apply(tx.clone()), Ok(()));
		frame_system::Pallet::<Test>::assert_last_event(
			Event::Dispatched {
				account_id: account_id.clone(),
				result: Err(DispatchError::BadOrigin),
			}
			.into(),
		);
		assert_eq!(nonce(&account_id), 1);
		assert_eq!(authorize(&tx), Err(InvalidTransaction::Stale.into()));
	});
}

#[test]
fn rejects_wrong_nonce() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = remark();
		frame_system::Pallet::<Test>::inc_account_nonce(&account_id);
		let assertion = sign(&authenticator, &account_id, &call);
		let with_nonce = |nonce| {
			RuntimeCall::WebAuthn(crate::Call::dispatch_as {
				account_id: account_id.clone(),
				nonce,
				valid_until: VALID_UNTIL,
				call: Box::new(call.clone()),
				assertion: assertion.clone(),
			})
		};
		assert_eq!(authorize(&with_nonce(0)), Err(InvalidTransaction::Stale.into()));
		assert_eq!(authorize(&with_nonce(2)), Err(InvalidTransaction::Future.into()));
		assert_eq!(authorize(&with_nonce(1)), Ok(()));
	});
}

#[test]
fn rejects_expired_assertion() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = remark();
		let tx = dispatch_as(&account_id, call.clone(), sign(&authenticator, &account_id, &call));
		frame_system::Pallet::<Test>::set_block_number(VALID_UNTIL);
		assert_eq!(authorize(&tx), Ok(()));
		frame_system::Pallet::<Test>::set_block_number(VALID_UNTIL + 1);
		assert_eq!(authorize(&tx), Err(InvalidTransaction::Stale.into()));
	});
}

/// Only `AuthorizeCall` can produce the `Authorized` origin, and only after authorisation.
#[test]
fn signed_and_bare_origins_cannot_dispatch() {
	new_test_ext().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let account_id = register(&authenticator);
		let call = remark();
		let assertion = sign(&authenticator, &account_id, &call);
		for origin in [RuntimeOrigin::signed(account_id.clone()), RuntimeOrigin::none()] {
			assert_noop!(
				WebAuthn::dispatch_as(
					origin,
					account_id.clone(),
					0,
					VALID_UNTIL,
					Box::new(call.clone()),
					assertion.clone(),
				),
				DispatchError::BadOrigin
			);
		}
	});
}

#[test]
fn killed_account_loses_its_credential() {
	new_test_ext().execute_with(|| {
		let account_id = register(&TestAuthenticator::new(1, RP_ID));
		<crate::Pallet<Test> as frame_support::traits::OnKilledAccount<_>>::on_killed_account(
			&account_id,
		);
		assert!(!Credentials::<Test>::contains_key(&account_id));
	});
}

/// Registration against an attestation recorded from a real YubiKey with
/// `state-chain/webauthn/poc-page`, using [`yubikey::SPONSOR`]'s registration challenge.
mod yubikey {
	use super::*;
	use crate::{Error, Event, TrustAnchors};
	use frame_support::{assert_noop, assert_ok, traits::ConstU32, BoundedVec};

	pub const SPONSOR: AccountId32 = AccountId32::new([1; 32]);
	const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../webauthn/fixtures");
	/// Yubico's FIDO issuing CAs: not the shared attestation root, which also issues PIV/OpenPGP.
	const FIDO_ISSUING_CAS: [&str; 5] = [
		"yubico-fido-attestation-a-1",
		"yubico-fido-attestation-b-1",
		"yubico-fido-attestation-b2-1",
		"yubico-fido-ca-1",
		"yubico-fido-ca-2",
	];

	fn trust_yubico() {
		TrustAnchors::<Test>::put(BoundedVec::truncate_from(
			FIDO_ISSUING_CAS
				.iter()
				.map(|name| {
					BoundedVec::truncate_from(
						std::fs::read(format!("{FIXTURES}/yubico/{name}.der")).unwrap(),
					)
				})
				.collect(),
		));
	}

	fn recording() -> (
		BoundedVec<u8, ConstU32<{ crate::MAX_ATTESTATION_OBJECT_LEN }>>,
		BoundedVec<u8, ConstU32<{ cf_webauthn::MAX_CLIENT_DATA_JSON_LEN }>>,
	) {
		let json: serde_json::Value = serde_json::from_str(
			&std::fs::read_to_string(format!("{FIXTURES}/yubikey_registration.json")).unwrap(),
		)
		.unwrap();
		(
			hex::decode(json["attestation_object"].as_str().unwrap())
				.unwrap()
				.try_into()
				.unwrap(),
			json["client_data_json"]
				.as_str()
				.unwrap()
				.as_bytes()
				.to_vec()
				.try_into()
				.unwrap(),
		)
	}

	#[test]
	#[ignore]
	fn print_registration_challenge() {
		new_test_ext().execute_with(|| {
			println!(
				"challenge: {}",
				hex::encode(crate::Pallet::<Test>::registration_challenge(&SPONSOR))
			);
		});
	}

	#[test]
	fn registers_attested_yubikey() {
		new_test_ext().execute_with(|| {
			trust_yubico();
			let (attestation_object, client_data_json) = recording();
			assert_ok!(WebAuthn::register_credential(
				RuntimeOrigin::signed(SPONSOR),
				attestation_object.clone(),
				client_data_json
			));
			let credential =
				cf_webauthn::attestation::parse_unverified(&attestation_object).unwrap();
			let account_id = cf_webauthn::account_id(&credential.public_key);
			assert_eq!(
				Credentials::<Test>::get(&account_id).unwrap().public_key,
				credential.public_key
			);
			assert_eq!(frame_system::Pallet::<Test>::sufficients(&account_id), 1);
			frame_system::Pallet::<Test>::assert_last_event(
				Event::CredentialRegistered {
					account_id,
					aaguid: credential.aaguid,
					sponsor: SPONSOR,
				}
				.into(),
			);
		});
	}

	#[test]
	fn rejects_duplicate_registration() {
		new_test_ext().execute_with(|| {
			trust_yubico();
			let (attestation_object, client_data_json) = recording();
			assert_ok!(WebAuthn::register_credential(
				RuntimeOrigin::signed(SPONSOR),
				attestation_object.clone(),
				client_data_json.clone()
			));
			assert_noop!(
				WebAuthn::register_credential(
					RuntimeOrigin::signed(SPONSOR),
					attestation_object,
					client_data_json
				),
				Error::<Test>::AlreadyRegistered
			);
		});
	}

	#[test]
	fn rejects_untrusted_issuer() {
		new_test_ext().execute_with(|| {
			let (attestation_object, client_data_json) = recording();
			assert_noop!(
				WebAuthn::register_credential(
					RuntimeOrigin::signed(SPONSOR),
					attestation_object,
					client_data_json
				),
				Error::<Test>::InvalidAttestation
			);
		});
	}

	/// The attestation is bound to the sponsor, so it can't be replayed by someone else.
	#[test]
	fn rejects_other_sponsor() {
		new_test_ext().execute_with(|| {
			trust_yubico();
			let (attestation_object, client_data_json) = recording();
			assert_noop!(
				WebAuthn::register_credential(
					RuntimeOrigin::signed(AccountId32::new([2; 32])),
					attestation_object,
					client_data_json
				),
				Error::<Test>::InvalidAttestation
			);
		});
	}
}
