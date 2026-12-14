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

//! Certificate generation for QUIC transport.
//!
//! Generates self-signed TLS certificates from Ed25519 keys. Peers are identified by the
//! certificate's own public key, the one the handshake signature is checked against.

use ed25519_dalek::{pkcs8::EncodePrivateKey, SigningKey};
use rcgen::{CertificateParams, DnType, KeyPair};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// TLS certificate and private key generated from an Ed25519 signing key.
pub struct CertificateIdentity {
	/// DER-encoded X.509 certificate
	pub cert_der: CertificateDer<'static>,
	/// DER-encoded PKCS#8 private key
	pub key_der: PrivateKeyDer<'static>,
	/// The Ed25519 public key bytes (for quick access)
	pub ed25519_pubkey: [u8; 32],
}

impl CertificateIdentity {
	/// Generate a self-signed TLS certificate from an Ed25519 signing key.
	///
	/// The certificate:
	/// - Uses Ed25519 for TLS 1.3 signatures
	/// - Names the public key in the CN, for readability only: peers are identified by the
	///   certificate's public key
	/// - Has rcgen's default validity period, which our verifiers don't check: a peer is trusted
	///   for as long as its key is registered
	pub fn from_ed25519(signing_key: &SigningKey) -> anyhow::Result<Self> {
		let pubkey_bytes = signing_key.verifying_key().to_bytes();

		// PKCS#8 v2, which carries the public key too, so ring checks the pair matches when it
		// loads the key. The document is zeroized on drop.
		let keypair_der = signing_key
			.to_pkcs8_der()
			.map_err(|e| anyhow::anyhow!("Failed to encode the node key: {e}"))?;
		let key_pair = KeyPair::try_from(keypair_der.as_bytes())
			.map_err(|e| anyhow::anyhow!("Failed to create KeyPair: {e}"))?;

		let mut params = CertificateParams::default();
		params.distinguished_name.push(DnType::CommonName, hex::encode(pubkey_bytes));
		params.distinguished_name.push(DnType::OrganizationName, "Chainflip");

		let cert = params
			.self_signed(&key_pair)
			.map_err(|e| anyhow::anyhow!("Failed to generate certificate: {e}"))?;

		Ok(CertificateIdentity {
			cert_der: CertificateDer::from(cert.der().to_vec()),
			key_der: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
				keypair_der.as_bytes().to_vec(),
			)),
			ed25519_pubkey: pubkey_bytes,
		})
	}

	/// Extract the Ed25519 public key from a DER-encoded certificate's subject public key info.
	///
	/// This is the key the handshake signature is verified against, so the identity we check
	/// against the allow-list is always the key the peer proved it holds.
	pub fn extract_pubkey_from_cert(cert_der: &[u8]) -> anyhow::Result<[u8; 32]> {
		use x509_parser::{oid_registry::OID_SIG_ED25519, prelude::*};

		let (rest, cert) = X509Certificate::from_der(cert_der)
			.map_err(|e| anyhow::anyhow!("Failed to parse certificate: {e}"))?;
		anyhow::ensure!(rest.is_empty(), "Trailing data after certificate");

		let spki = cert.public_key();
		anyhow::ensure!(
			spki.algorithm.algorithm == OID_SIG_ED25519,
			"Certificate key is not Ed25519"
		);
		spki.subject_public_key
			.data
			.as_ref()
			.try_into()
			.map_err(|_| anyhow::anyhow!("Ed25519 public key must be 32 bytes"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use rand::rngs::OsRng;

	#[test]
	fn certificate_generation_roundtrip() {
		let signing_key = SigningKey::generate(&mut OsRng);
		let identity = CertificateIdentity::from_ed25519(&signing_key).unwrap();

		// Verify the pubkey matches
		assert_eq!(identity.ed25519_pubkey, signing_key.verifying_key().to_bytes());

		// Verify we can extract the pubkey from the certificate
		let extracted = CertificateIdentity::extract_pubkey_from_cert(&identity.cert_der).unwrap();
		assert_eq!(extracted, identity.ed25519_pubkey);
	}

	#[test]
	fn pubkey_is_read_from_the_certificate_key_not_its_common_name() {
		let victim = SigningKey::generate(&mut OsRng).verifying_key().to_bytes();
		let attacker_key = KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
		let mut params = CertificateParams::default();
		params.distinguished_name.push(DnType::CommonName, hex::encode(victim));
		let cert = params.self_signed(&attacker_key).unwrap();

		assert_eq!(
			CertificateIdentity::extract_pubkey_from_cert(cert.der()).unwrap().to_vec(),
			attacker_key.public_key_raw()
		);
	}

	#[test]
	fn non_ed25519_certificate_is_rejected() {
		let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
		let cert = CertificateParams::default().self_signed(&key).unwrap();

		assert!(CertificateIdentity::extract_pubkey_from_cert(cert.der()).is_err());
	}

	#[test]
	fn certificate_key_is_the_node_key() {
		let signing_key = SigningKey::generate(&mut OsRng);
		let identity = CertificateIdentity::from_ed25519(&signing_key).unwrap();

		let PrivateKeyDer::Pkcs8(key_der) = &identity.key_der else {
			panic!("expected a PKCS#8 key");
		};
		let key_pair = KeyPair::try_from(key_der.secret_pkcs8_der()).unwrap();
		assert_eq!(key_pair.public_key_raw(), signing_key.verifying_key().as_bytes());
	}
}
