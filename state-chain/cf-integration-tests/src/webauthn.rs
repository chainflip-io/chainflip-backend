//! A governance member whose only key is a WebAuthn credential approves a proposal with
//! `WebAuthn::dispatch_as`, submitted as a general (v5) transaction at extension version 0.
use super::*;
use cf_webauthn::{test_authenticator::TestAuthenticator, Assertion, PublicKey};
use codec::{Decode, Encode};
use frame_support::pallet_prelude::{
	InvalidTransaction, TransactionSource, TransactionValidity, TransactionValidityError,
};
use pallet_cf_governance::{ExecutionMode, ProposalIdCounter};
use sp_runtime::{generic::Era, ApplyExtrinsicResult};
use state_chain_runtime::{
	Executive, Governance, SignedPayload, TxExtension, UncheckedExtrinsic, WebAuthn,
};
use std::collections::BTreeSet;

const RP_ID: &[u8] = b"localhost";
/// Blocks for which a signed dispatch stays valid.
const VALIDITY: u32 = 10;

/// Anything that can answer a WebAuthn `get()` ceremony.
trait Authenticator {
	fn public_key(&self) -> PublicKey;
	fn sign(&self, challenge: &[u8]) -> Assertion;
}

impl Authenticator for TestAuthenticator {
	fn public_key(&self) -> PublicKey {
		TestAuthenticator::public_key(self)
	}
	fn sign(&self, challenge: &[u8]) -> Assertion {
		TestAuthenticator::sign(self, challenge)
	}
}

/// The version-0 extensions of a general transaction. Nobody signs it, and `CheckNonce` and
/// `ChargeTransactionPayment` skip the `Authorized` origin, so only the era is meaningful.
fn extensions() -> TxExtension {
	(
		frame_system::AuthorizeCall::new(),
		frame_system::CheckNonZeroSender::new(),
		frame_system::CheckSpecVersion::new(),
		frame_system::CheckTxVersion::new(),
		frame_system::CheckGenesis::new(),
		frame_system::CheckEra::from(Era::Immortal),
		frame_system::CheckNonce::from(0),
		frame_system::CheckWeight::new(),
		pallet_transaction_payment::ChargeTransactionPayment::from(0),
		frame_metadata_hash_extension::CheckMetadataHash::new(false),
		frame_system::WeightReclaim::new(),
	)
}

/// A governance member with no native key, and a pending proposal for them to approve.
fn setup(authenticator: &impl Authenticator) -> (AccountId, u32) {
	let public_key = authenticator.public_key();
	let account_id = cf_webauthn::account_id(&public_key);
	pallet_cf_webauthn::RelyingPartyId::<Runtime>::put(
		frame_support::BoundedVec::try_from(RP_ID.to_vec()).unwrap(),
	);
	// Registration (attestation) is covered by the pallet tests against a real YubiKey recording.
	pallet_cf_webauthn::Credentials::<Runtime>::insert(
		&account_id,
		pallet_cf_webauthn::Credential {
			public_key,
			credential_id: Default::default(),
			aaguid: [0; 16],
		},
	);
	System::inc_sufficients(&account_id);
	set_council(2, |members| {
		members.insert(account_id.clone());
	});

	assert_ok!(Governance::propose_governance_extrinsic(
		RuntimeOrigin::signed(ERIN.into()),
		Box::new(frame_system::Call::remark { remark: vec![] }.into()),
		ExecutionMode::Manual,
	));
	(account_id, ProposalIdCounter::<Runtime>::get())
}

/// Replaces the council with a simple group of the current members, edited.
fn set_council(threshold: u8, edit: impl FnOnce(&mut BTreeSet<AccountId>)) {
	let mut members = pallet_cf_governance::Members::<Runtime>::get().members();
	edit(&mut members);
	pallet_cf_governance::Members::<Runtime>::put(
		pallet_cf_governance::Council::simple_group(threshold, members).unwrap(),
	);
}

fn approve(id: u32) -> RuntimeCall {
	pallet_cf_governance::Call::approve { approved_id: id }.into()
}

fn assert_approved(id: u32) {
	assert!(System::events().iter().any(|record| matches!(
		record.event,
		state_chain_runtime::RuntimeEvent::Governance(pallet_cf_governance::Event::Approved(approved))
			if approved == id
	)));
}

fn dispatch_as(account_id: &AccountId, call: RuntimeCall, assertion: Assertion) -> RuntimeCall {
	pallet_cf_webauthn::Call::dispatch_as {
		account_id: account_id.clone(),
		nonce: System::account_nonce(account_id),
		valid_until: System::block_number() + VALIDITY,
		call: Box::new(call),
		assertion,
	}
	.into()
}

fn webauthn_transaction(
	authenticator: &impl Authenticator,
	account_id: &AccountId,
	call: RuntimeCall,
) -> UncheckedExtrinsic {
	let challenge = WebAuthn::dispatch_challenge(
		account_id,
		System::account_nonce(account_id),
		System::block_number() + VALIDITY,
		&call,
	);
	UncheckedExtrinsic::new_transaction(
		dispatch_as(account_id, call, authenticator.sign(&challenge)),
		extensions(),
	)
}

/// Round-trips through the wire encoding first, as a transaction from a client would.
fn apply(uxt: UncheckedExtrinsic) -> ApplyExtrinsicResult {
	Executive::apply_extrinsic(UncheckedExtrinsic::decode(&mut &uxt.encode()[..]).unwrap())
}

fn last_dispatch_result() -> Option<sp_runtime::DispatchResult> {
	System::events().iter().rev().find_map(|record| match &record.event {
		state_chain_runtime::RuntimeEvent::WebAuthn(pallet_cf_webauthn::Event::Dispatched {
			result,
			..
		}) => Some(*result),
		_ => None,
	})
}

#[test]
fn webauthn_transaction_approves_proposal() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);

		assert_eq!(
			apply(webauthn_transaction(&authenticator, &account_id, approve(id))),
			Ok(Ok(()))
		);
		assert_approved(id);
		assert_eq!(System::account_nonce(&account_id), 1);
	});
}

#[test]
fn webauthn_transactions_cannot_be_replayed() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);
		let uxt = webauthn_transaction(&authenticator, &account_id, approve(id));

		assert_eq!(apply(uxt.clone()), Ok(Ok(())));
		assert_eq!(apply(uxt), Err(TransactionValidityError::Invalid(InvalidTransaction::Stale)));
	});
}

/// The outer call succeeds when the inner one fails, so the nonce bump and the fee persist.
#[test]
fn failed_inner_call_is_charged_and_cannot_be_replayed() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, _) = setup(&authenticator);
		set_council(1, |members| {
			members.remove(&account_id);
		});
		<Flip as cf_traits::Funding>::credit_funds(&account_id, super::genesis::GENESIS_BALANCE);
		let before = Flip::total_balance_of(&account_id);
		let uxt = webauthn_transaction(&authenticator, &account_id, approve(1));

		assert_eq!(apply(uxt.clone()), Ok(Ok(())));
		assert!(matches!(last_dispatch_result(), Some(Err(_))));
		assert_eq!(System::account_nonce(&account_id), 1);
		assert!(Flip::total_balance_of(&account_id) < before);
		assert_eq!(apply(uxt), Err(TransactionValidityError::Invalid(InvalidTransaction::Stale)));
	});
}

#[test]
fn webauthn_transaction_rejects_unregistered_credential() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let registered = TestAuthenticator::new(1, RP_ID);
		let (_, id) = setup(&registered);
		let unregistered = TestAuthenticator::new(2, RP_ID);
		let account_id = cf_webauthn::account_id(&unregistered.public_key());

		assert_eq!(
			apply(webauthn_transaction(&unregistered, &account_id, approve(id))),
			Err(TransactionValidityError::Invalid(InvalidTransaction::BadSigner))
		);
	});
}

#[test]
fn webauthn_transaction_rejects_another_credentials_signature() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);

		assert_eq!(
			apply(webauthn_transaction(
				&TestAuthenticator::new(2, RP_ID),
				&account_id,
				approve(id)
			)),
			Err(TransactionValidityError::Invalid(InvalidTransaction::BadProof))
		);
	});
}

#[test]
fn webauthn_signature_does_not_cover_a_different_call() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);
		let mut uxt = webauthn_transaction(&authenticator, &account_id, approve(id));
		let RuntimeCall::WebAuthn(pallet_cf_webauthn::Call::dispatch_as { call, .. }) =
			&mut uxt.function
		else {
			panic!("expected dispatch_as")
		};
		**call = approve(id + 1);

		assert_eq!(
			apply(uxt),
			Err(TransactionValidityError::Invalid(InvalidTransaction::BadProof))
		);
	});
}

/// `author_submitExtrinsic` goes through the pool's validation rather than `apply_extrinsic`.
fn validate_in_pool(uxt: UncheckedExtrinsic) -> TransactionValidity {
	Executive::validate_transaction(
		TransactionSource::External,
		UncheckedExtrinsic::decode(&mut &uxt.encode()[..]).unwrap(),
		System::parent_hash(),
	)
}

#[test]
fn pool_accepts_webauthn_transaction() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);

		assert_ok!(validate_in_pool(webauthn_transaction(
			&authenticator,
			&account_id,
			approve(id)
		)));
	});
}

#[test]
fn pool_rejects_bad_webauthn_signature() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);

		assert_eq!(
			validate_in_pool(webauthn_transaction(
				&TestAuthenticator::new(2, RP_ID),
				&account_id,
				approve(id)
			)),
			Err(TransactionValidityError::Invalid(InvalidTransaction::BadProof))
		);
	});
}

/// A non-member's call is charged to the credential's account.
#[test]
fn webauthn_transactions_pay_fees() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, _) = setup(&authenticator);
		<Flip as cf_traits::Funding>::credit_funds(&account_id, super::genesis::GENESIS_BALANCE);
		let before = Flip::total_balance_of(&account_id);

		assert_eq!(
			apply(webauthn_transaction(
				&authenticator,
				&account_id,
				frame_system::Call::remark { remark: vec![] }.into()
			)),
			Ok(Ok(()))
		);
		assert_eq!(last_dispatch_result(), Some(Ok(())));
		assert!(Flip::total_balance_of(&account_id) < before);
	});
}

/// Governance calls by members are fee-waived, and the member needs no balance at all.
#[test]
fn member_approval_is_free() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);
		assert_eq!(Flip::total_balance_of(&account_id), 0);

		assert_eq!(
			apply(webauthn_transaction(&authenticator, &account_id, approve(id))),
			Ok(Ok(()))
		);
		assert_eq!(last_dispatch_result(), Some(Ok(())));
		assert_eq!(Flip::total_balance_of(&account_id), 0);
	});
}

/// Pins what `bouncer/commands/webauthn_governance.ts` computes and encodes by hand.
#[test]
fn wire_layout_matches_hand_encoding() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let authenticator = TestAuthenticator::new(1, RP_ID);
		let (account_id, id) = setup(&authenticator);
		System::inc_account_nonce(&account_id);
		let nonce = System::account_nonce(&account_id);
		let valid_until = System::block_number() + VALIDITY;
		let call = approve(id);
		let uxt = webauthn_transaction(&authenticator, &account_id, call.clone());

		let challenge = <sp_runtime::traits::BlakeTwo256 as sp_runtime::traits::Hash>::hash(
			&[
				b"chainflip/webauthn-dispatch".to_vec().encode(),
				System::block_hash(0).encode(),
				state_chain_runtime::VERSION.spec_version.encode(),
				account_id.encode(),
				nonce.encode(),
				valid_until.encode(),
				call.encode(),
			]
			.concat(),
		)
		.0;
		assert_eq!(challenge, WebAuthn::dispatch_challenge(&account_id, nonce, valid_until, &call));

		let RuntimeCall::WebAuthn(pallet_cf_webauthn::Call::dispatch_as { assertion, .. }) =
			&uxt.function
		else {
			panic!("expected dispatch_as")
		};
		let body = [
			vec![0b0100_0101, 0], // general transaction, extension version 0
			vec![0],              // CheckEra: immortal
			vec![0],              // CheckNonce: 0, ignored for authorized transactions
			vec![0],              // ChargeTransactionPayment: no tip
			vec![0],              // CheckMetadataHash: disabled
			vec![<WebAuthn as frame_support::traits::PalletInfoAccess>::index() as u8, 2], // dispatch_as
			account_id.encode(),
			nonce.encode(),
			valid_until.encode(),
			call.encode(),
			assertion.encode(),
		]
		.concat();
		assert_eq!(uxt.encode(), [codec::Compact(body.len() as u32).encode(), body].concat());
	});
}

#[test]
fn signed_transactions_are_unaffected() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let caller = sp_keyring::sr25519::Keyring::Alice;
		let account_id: AccountId = caller.to_account_id();
		<Flip as cf_traits::Funding>::credit_funds(&account_id, super::genesis::GENESIS_BALANCE);
		System::inc_sufficients(&account_id);
		let call: RuntimeCall = frame_system::Call::remark { remark: vec![] }.into();
		let mut ext = extensions();
		ext.6 = frame_system::CheckNonce::from(System::account_nonce(&account_id));
		let signature = SignedPayload::new(call.clone(), ext.clone())
			.unwrap()
			.using_encoded(|payload| caller.sign(payload));

		assert_eq!(
			apply(UncheckedExtrinsic::new_signed(
				call,
				account_id.into(),
				sp_runtime::MultiSignature::from(signature),
				ext
			)),
			Ok(Ok(()))
		);
	});
}

/// Clients sign with the newest metadata they support, and some of them mishandle more than one
/// extension version (see the PRO-3134 notes in `state-chain/webauthn/README.md`). WebAuthn
/// needs no second version, so V16 is served and lists version 0 only.
#[test]
fn metadata_v16_lists_only_extension_version_0() {
	use sp_api::runtime_decl_for_metadata::MetadataV2;
	assert!(<Runtime as MetadataV2<state_chain_runtime::Block>>::metadata_versions().contains(&16));
	let metadata = <Runtime as MetadataV2<state_chain_runtime::Block>>::metadata_at_version(16)
		.expect("V16 is served");
	let frame_metadata::RuntimeMetadataPrefixed(_, frame_metadata::RuntimeMetadata::V16(metadata)) =
		Decode::decode(&mut &metadata[..]).unwrap()
	else {
		panic!("expected V16 metadata")
	};
	assert_eq!(
		metadata
			.extrinsic
			.transaction_extensions_by_version
			.keys()
			.copied()
			.collect::<Vec<_>>(),
		vec![0]
	);
}

/// Assertions recorded from a real YubiKey with `state-chain/webauthn/poc-page`.
///
/// The challenge commits to the genesis hash, spec version, nonce and expiry, so this recording
/// goes stale whenever any of them changes; re-record with the challenge that `print_challenge`
/// prints.
mod yubikey {
	use super::*;
	use serde_json::Value;

	const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../webauthn/fixtures");

	fn fixture(name: &str) -> Value {
		let path = format!("{FIXTURES}/{name}.json");
		serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{path}")))
			.unwrap()
	}

	struct Recorded {
		public_key: PublicKey,
		assertion: Value,
	}

	impl Recorded {
		fn load() -> Self {
			let registration = fixture("yubikey_registration");
			let credential = cf_webauthn::attestation::parse_unverified(
				&hex::decode(registration["attestation_object"].as_str().unwrap()).unwrap(),
			)
			.unwrap();
			Self { public_key: credential.public_key, assertion: fixture("yubikey_assertion") }
		}
	}

	impl Authenticator for Recorded {
		fn public_key(&self) -> PublicKey {
			self.public_key
		}

		fn sign(&self, challenge: &[u8]) -> Assertion {
			let challenge = hex::encode(challenge);
			assert_eq!(
				self.assertion["challenge"], challenge,
				"recorded assertion is stale; re-record for challenge {challenge}"
			);
			let bytes = |field: &str| hex::decode(self.assertion[field].as_str().unwrap()).unwrap();
			Assertion {
				authenticator_data: bytes("authenticator_data").try_into().unwrap(),
				client_data_json: self.assertion["client_data_json"]
					.as_str()
					.unwrap()
					.as_bytes()
					.to_vec()
					.try_into()
					.unwrap(),
				signature: bytes("signature").try_into().unwrap(),
			}
		}
	}

	/// Prints the challenge to sign for `yubikey_approves_proposal`.
	#[test]
	#[ignore]
	fn print_challenge() {
		super::super::genesis::with_test_defaults().build().execute_with(|| {
			let yubikey = Recorded::load();
			let (account_id, id) = setup(&yubikey);
			println!(
				"challenge: {}",
				hex::encode(WebAuthn::dispatch_challenge(
					&account_id,
					System::account_nonce(&account_id),
					System::block_number() + VALIDITY,
					&approve(id),
				))
			);
		});
	}

	#[test]
	#[ignore]
	fn yubikey_approves_proposal() {
		super::super::genesis::with_test_defaults().build().execute_with(|| {
			let yubikey = Recorded::load();
			let (account_id, id) = setup(&yubikey);
			assert_eq!(apply(webauthn_transaction(&yubikey, &account_id, approve(id))), Ok(Ok(())));
			assert_approved(id);
		});
	}
}
