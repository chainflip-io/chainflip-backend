// Copyright 2025 Chainflip Labs GmbH
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// SPDX-License-Identifier: Apache-2.0

//! Custom TLS certificate verifier for allowlist-based peer authentication.
//!
//! Implements rustls verifier traits to check that connecting peers have
//! Ed25519 public keys that are on our allowlist (registered validators).

use std::{
	collections::HashMap,
	fmt::Debug,
	sync::{Arc, RwLock},
};

use rustls::{
	client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
	pki_types::{CertificateDer, ServerName, UnixTime},
	server::danger::{ClientCertVerified, ClientCertVerifier},
	CertificateError, DigitallySignedStruct, DistinguishedName, Error as TlsError, SignatureScheme,
};
use tracing::{debug, trace};

use crate::message::AccountId;
use cf_utilities::metrics::{P2P_ALLOWED_PUBKEYS, P2P_DECLINED_CONNECTIONS};

use super::cert::CertificateIdentity;

/// The key each admitted account authenticates with. Keyed by account, so that an account has one
/// key at a time: registering a new one revokes the old.
#[derive(Default)]
struct AllowedKeys {
	by_account: HashMap<AccountId, [u8; 32]>,
	by_key: HashMap<[u8; 32], AccountId>,
}

impl AllowedKeys {
	fn set(&mut self, account_id: AccountId, pubkey: [u8; 32]) {
		if let Some(previous) = self.by_account.insert(account_id.clone(), pubkey) {
			self.remove_key(&previous, &account_id);
		}
		// A key belongs to one account at a time too: the account that had it loses it.
		if let Some(other) = self.by_key.insert(pubkey, account_id.clone()) {
			if other != account_id {
				self.by_account.remove(&other);
			}
		}
		P2P_ALLOWED_PUBKEYS.set(self.by_account.len());
	}

	fn remove(&mut self, account_id: &AccountId) {
		if let Some(pubkey) = self.by_account.remove(account_id) {
			self.remove_key(&pubkey, account_id);
		}
		P2P_ALLOWED_PUBKEYS.set(self.by_account.len());
	}

	/// Removes the reverse entry for `pubkey`, unless another account has since registered it.
	fn remove_key(&mut self, pubkey: &[u8; 32], account_id: &AccountId) {
		if self.by_key.get(pubkey) == Some(account_id) {
			self.by_key.remove(pubkey);
		}
	}
}

/// Allowlist-based TLS certificate verifier.
///
/// Verifies that connecting peers have Ed25519 public keys that are
/// registered in our allowlist. This mirrors the ZAP authentication
/// approach used by ZMQ.
#[derive(Clone)]
pub struct AllowlistVerifier {
	allowed: Arc<RwLock<AllowedKeys>>,
}

impl Debug for AllowlistVerifier {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("AllowlistVerifier")
			.field("allowed_count", &self.allowed.read().unwrap().by_account.len())
			.finish()
	}
}

impl AllowlistVerifier {
	/// Create a new empty allowlist verifier.
	pub fn new() -> Self {
		// The gauge is shared with the other transport, which may have run before this one.
		P2P_ALLOWED_PUBKEYS.set(0);
		AllowlistVerifier { allowed: Default::default() }
	}

	/// Allow `account_id` to authenticate with `pubkey`, and with no other key.
	pub fn set_key(&self, account_id: AccountId, pubkey: [u8; 32]) {
		trace!("Allowing {account_id} with pubkey {}", hex::encode(pubkey));
		self.allowed.write().unwrap().set(account_id, pubkey);
	}

	pub fn remove_account(&self, account_id: &AccountId) {
		trace!("Removing from allowlist: {account_id}");
		self.allowed.write().unwrap().remove(account_id);
	}

	/// The account a key authenticates as, if any.
	pub fn account_id(&self, pubkey: &[u8; 32]) -> Option<AccountId> {
		self.allowed.read().unwrap().by_key.get(pubkey).cloned()
	}

	/// Whether `pubkey` is the key `account_id` authenticates with.
	pub fn is_key_of(&self, account_id: &AccountId, pubkey: &[u8; 32]) -> bool {
		self.allowed.read().unwrap().by_account.get(account_id) == Some(pubkey)
	}

	/// Verify a certificate and return the Ed25519 public key if valid.
	fn verify_certificate(&self, cert: &CertificateDer<'_>) -> Result<[u8; 32], TlsError> {
		// Extract the Ed25519 public key from the certificate
		let pubkey = CertificateIdentity::extract_pubkey_from_cert(cert)
			.map_err(|e| TlsError::General(format!("Failed to extract pubkey: {e}")))?;

		if self.account_id(&pubkey).is_some() {
			trace!("Allowing connection for pubkey: {}", hex::encode(pubkey));
			Ok(pubkey)
		} else {
			debug!("Declining connection for unknown pubkey: {}", hex::encode(pubkey));
			P2P_DECLINED_CONNECTIONS.inc();
			Err(TlsError::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
		}
	}
}

impl Default for AllowlistVerifier {
	fn default() -> Self {
		Self::new()
	}
}

/// The TLS server name we dial the peer with `node_key` by. The verifier only accepts that peer's
/// certificate.
pub fn server_name_for(node_key: &[u8; 32]) -> ServerName<'static> {
	// Two labels, as a DNS label is at most 63 characters.
	ServerName::try_from(format!(
		"{}.{}",
		hex::encode(&node_key[..16]),
		hex::encode(&node_key[16..])
	))
	.expect("two 32-character hex labels form a valid DNS name")
}

/// The node key a server name from [`server_name_for`] names.
fn node_key_in(server_name: &ServerName<'_>) -> Option<[u8; 32]> {
	let ServerName::DnsName(name) = server_name else { return None };
	let (first, second) = name.as_ref().split_once('.')?;
	hex::decode([first, second].concat()).ok()?.try_into().ok()
}

// Implement ServerCertVerifier for client-side verification of servers
impl ServerCertVerifier for AllowlistVerifier {
	fn verify_server_cert(
		&self,
		end_entity: &CertificateDer<'_>,
		_intermediates: &[CertificateDer<'_>],
		server_name: &ServerName<'_>,
		_ocsp_response: &[u8],
		_now: UnixTime,
	) -> Result<ServerCertVerified, TlsError> {
		let pubkey = self.verify_certificate(end_entity)?;
		// Checked here rather than once connected, as by then we have authenticated ourselves
		// to whoever answered.
		if node_key_in(server_name) != Some(pubkey) {
			debug!("Declining connection: {} is not the peer we dialled", hex::encode(pubkey));
			return Err(TlsError::InvalidCertificate(CertificateError::NotValidForName));
		}
		Ok(ServerCertVerified::assertion())
	}

	fn verify_tls12_signature(
		&self,
		_message: &[u8],
		_cert: &CertificateDer<'_>,
		_dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, TlsError> {
		// We don't support TLS 1.2, only TLS 1.3 with Ed25519
		Err(TlsError::General("TLS 1.2 not supported".into()))
	}

	fn verify_tls13_signature(
		&self,
		message: &[u8],
		cert: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, TlsError> {
		// Verify the signature using the certificate's public key
		verify_ed25519_signature(message, cert, dss.scheme, dss.signature())
	}

	fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
		vec![SignatureScheme::ED25519]
	}
}

// Implement ClientCertVerifier for server-side verification of clients
impl ClientCertVerifier for AllowlistVerifier {
	fn root_hint_subjects(&self) -> &[DistinguishedName] {
		// We don't use a CA, so no root hints
		&[]
	}

	fn verify_client_cert(
		&self,
		end_entity: &CertificateDer<'_>,
		_intermediates: &[CertificateDer<'_>],
		_now: UnixTime,
	) -> Result<ClientCertVerified, TlsError> {
		self.verify_certificate(end_entity)?;
		Ok(ClientCertVerified::assertion())
	}

	fn verify_tls12_signature(
		&self,
		_message: &[u8],
		_cert: &CertificateDer<'_>,
		_dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, TlsError> {
		// We don't support TLS 1.2
		Err(TlsError::General("TLS 1.2 not supported".into()))
	}

	fn verify_tls13_signature(
		&self,
		message: &[u8],
		cert: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, TlsError> {
		verify_ed25519_signature(message, cert, dss.scheme, dss.signature())
	}

	fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
		vec![SignatureScheme::ED25519]
	}

	fn client_auth_mandatory(&self) -> bool {
		// Require client certificates for mutual TLS
		true
	}
}

/// Verify an Ed25519 signature from a TLS handshake.
fn verify_ed25519_signature(
	message: &[u8],
	cert: &CertificateDer<'_>,
	scheme: SignatureScheme,
	signature: &[u8],
) -> Result<HandshakeSignatureValid, TlsError> {
	if scheme != SignatureScheme::ED25519 {
		return Err(TlsError::General(format!("Unsupported signature scheme: {scheme:?}")));
	}

	// Extract the public key from the certificate
	let pubkey_bytes = CertificateIdentity::extract_pubkey_from_cert(cert)
		.map_err(|e| TlsError::General(format!("Failed to extract pubkey: {e}")))?;

	// Create the verifying key
	let verifying_key = ed25519_dalek::VerifyingKey::from_bytes(&pubkey_bytes)
		.map_err(|e| TlsError::General(format!("Invalid Ed25519 public key: {e}")))?;

	// Parse the signature
	let signature_bytes: [u8; 64] = signature
		.try_into()
		.map_err(|_| TlsError::General("Invalid Ed25519 signature length".into()))?;
	let signature = ed25519_dalek::Signature::from_bytes(&signature_bytes);

	// Verify the signature. `verify_strict` rejects non-canonical signatures and
	// small-order keys, which is the recommended choice for an authentication boundary.
	verifying_key
		.verify_strict(message, &signature)
		.map_err(|e| TlsError::General(format!("Signature verification failed: {e}")))?;

	Ok(HandshakeSignatureValid::assertion())
}

#[cfg(test)]
mod tests {
	use super::*;
	use ed25519_dalek::SigningKey;
	use rand::rngs::OsRng;

	fn new_key() -> [u8; 32] {
		SigningKey::generate(&mut OsRng).verifying_key().to_bytes()
	}

	#[test]
	fn an_account_authenticates_with_its_key_only() {
		let verifier = AllowlistVerifier::new();
		let account_id = AccountId::new([1; 32]);
		let key = new_key();

		verifier.set_key(account_id.clone(), key);

		assert_eq!(verifier.account_id(&key), Some(account_id.clone()));
		assert!(verifier.is_key_of(&account_id, &key));
		let unknown_key = new_key();
		assert_eq!(verifier.account_id(&unknown_key), None);
		assert!(!verifier.is_key_of(&account_id, &unknown_key));
	}

	#[test]
	fn a_new_key_revokes_the_old_one() {
		let verifier = AllowlistVerifier::new();
		let account_a = AccountId::new([1; 32]);
		let account_b = AccountId::new([2; 32]);
		let (key_a, key_a2, key_b) = (new_key(), new_key(), new_key());
		verifier.set_key(account_a.clone(), key_a);
		verifier.set_key(account_b.clone(), key_b);

		verifier.set_key(account_a.clone(), key_a2);

		assert_eq!(verifier.account_id(&key_a), None, "the old key must be revoked");
		assert_eq!(verifier.account_id(&key_a2), Some(account_a.clone()));
		assert_eq!(verifier.account_id(&key_b), Some(account_b.clone()), "others are unaffected");

		// Setting the same key again keeps it.
		verifier.set_key(account_a.clone(), key_a2);
		assert_eq!(verifier.account_id(&key_a2), Some(account_a));
	}

	#[test]
	fn removing_an_account_revokes_its_key() {
		let verifier = AllowlistVerifier::new();
		let account_a = AccountId::new([1; 32]);
		let account_b = AccountId::new([2; 32]);
		let (key_a, key_b) = (new_key(), new_key());
		verifier.set_key(account_a.clone(), key_a);
		verifier.set_key(account_b.clone(), key_b);

		verifier.remove_account(&account_a);

		assert_eq!(verifier.account_id(&key_a), None);
		assert!(!verifier.is_key_of(&account_a, &key_a));
		assert_eq!(verifier.account_id(&key_b), Some(account_b));
	}

	#[test]
	fn a_key_taken_over_by_another_account_stays_with_it() {
		let verifier = AllowlistVerifier::new();
		let account_a = AccountId::new([1; 32]);
		let account_b = AccountId::new([2; 32]);
		let key = new_key();
		verifier.set_key(account_a.clone(), key);
		verifier.set_key(account_b.clone(), key);
		assert!(!verifier.is_key_of(&account_a, &key), "the key is no longer account a's");

		verifier.remove_account(&account_a);

		assert_eq!(verifier.account_id(&key), Some(account_b));
	}

	#[test]
	fn handshake_signatures_must_be_made_with_the_certificate_key() {
		use ed25519_dalek::Signer;

		let key = SigningKey::generate(&mut OsRng);
		let cert = CertificateIdentity::from_ed25519(&key).unwrap().cert_der;
		let message = b"handshake transcript";
		let signature = key.sign(message).to_bytes();
		let verify = |message: &[u8], scheme, signature: &[u8]| {
			verify_ed25519_signature(message, &cert, scheme, signature).is_ok()
		};

		assert!(verify(message, SignatureScheme::ED25519, &signature));
		assert!(!verify(b"another transcript", SignatureScheme::ED25519, &signature));
		let other_key = SigningKey::generate(&mut OsRng);
		assert!(
			!verify(message, SignatureScheme::ED25519, &other_key.sign(message).to_bytes()),
			"a signature by another key"
		);
		assert!(!verify(message, SignatureScheme::ED25519, &signature[..63]));
		assert!(!verify(message, SignatureScheme::ECDSA_NISTP256_SHA256, &signature));
	}
}
