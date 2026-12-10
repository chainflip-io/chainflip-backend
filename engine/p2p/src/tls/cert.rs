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

//! Certificates for the TLS transports.
//!
//! The node key registered on the State Chain never takes part in a handshake. Each certificate
//! holds a transport key generated for it, and a [`Delegation`]: a statement signed by the node
//! key that the transport key speaks for it until a given time. A peer is identified by the node
//! key of a delegation that verifies, never by the certificate's own key.
//!
//! The node key therefore signs one short, fixed-format statement per certificate and nothing
//! else: in particular, no handshake transcript, which is shaped by a peer that isn't yet
//! authenticated. That also makes it possible to hold the node key somewhere other than the
//! process facing the network, which only needs a delegation from time to time. Until then both
//! keys are in one process, so the expiry protects little: whatever can read the transport key
//! can read the node key.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{pkcs8::EncodePrivateKey, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use rcgen::{CertificateParams, CustomExtension, DnType, KeyPair};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// Identifies the certificate extension that carries the delegation.
///
/// An arbitrary value under the UUID arc (2.25), not a registered one: only Chainflip engines
/// read these certificates. It is part of the wire format, so every node must use the same value.
const DELEGATION_OID: &[u64] = &[2, 25, 862489149834522367];

/// Prefixed to the statement the node key signs, so that the signature can't be taken for, or
/// reused as, anything else the node key signs (it also signs our account id, to register).
const DELEGATION_DOMAIN: &[u8] = b"chainflip-p2p-tls-delegation-v1:";

const KEY_LEN: usize = 32;
const SIGNATURE_LEN: usize = 64;
const DELEGATION_LEN: usize = KEY_LEN + 8 + SIGNATURE_LEN;

/// How far ahead a delegation's expiry may be. A node key that signs longer-lived delegations
/// would defeat their purpose, so peers refuse them.
pub const MAX_DELEGATION_VALIDITY: Duration = Duration::from_secs(48 * 60 * 60);

/// How we issue our own delegations.
#[derive(Clone, Copy)]
pub struct DelegationPolicy {
	/// How long each delegation is valid for.
	pub lifetime: Duration,
	/// How often we replace our certificate with a new transport key and delegation. A
	/// certificate we dial with therefore has at least `lifetime - renewal_interval` left.
	pub renewal_interval: Duration,
}

pub const DELEGATION_POLICY: DelegationPolicy = DelegationPolicy {
	lifetime: Duration::from_secs(24 * 60 * 60),
	renewal_interval: Duration::from_secs(8 * 60 * 60),
};

impl DelegationPolicy {
	/// Whether our delegation, expiring at `not_after`, is due for renewal at `now`, having been
	/// due at `renew_at`.
	pub fn renewal_due(&self, now: u64, renew_at: u64, not_after: u64) -> bool {
		// After the clock steps back, the delegation runs for longer than we issue them, which
		// peers may refuse, and `renew_at` is as far off.
		now >= renew_at || not_after.saturating_sub(now) > self.lifetime.as_secs()
	}
}

/// Seconds since the Unix epoch, the unit delegation expiries are expressed in.
pub fn unix_now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |since_epoch| since_epoch.as_secs())
}

/// A node key's statement that a transport key speaks for it until `not_after`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Delegation {
	node_key: [u8; KEY_LEN],
	/// Seconds since the Unix epoch. The delegation is valid strictly before this.
	not_after: u64,
	signature: [u8; SIGNATURE_LEN],
}

impl Delegation {
	/// What the node key signs. Fixed length, so that whatever holds the node key can check
	/// exactly what it is asked to sign.
	fn statement(transport_key: &[u8; KEY_LEN], not_after: u64) -> Vec<u8> {
		[DELEGATION_DOMAIN, transport_key, &not_after.to_be_bytes()].concat()
	}

	fn issue(node_key: &SigningKey, transport_key: &[u8; KEY_LEN], not_after: u64) -> Self {
		Delegation {
			node_key: node_key.verifying_key().to_bytes(),
			not_after,
			signature: node_key.sign(&Self::statement(transport_key, not_after)).to_bytes(),
		}
	}

	fn encode(&self) -> Vec<u8> {
		[&self.node_key[..], &self.not_after.to_be_bytes(), &self.signature].concat()
	}

	fn decode(bytes: &[u8]) -> Option<Self> {
		let bytes: &[u8; DELEGATION_LEN] = bytes.try_into().ok()?;
		let (node_key, rest) = bytes.split_at(KEY_LEN);
		let (not_after, signature) = rest.split_at(8);
		Some(Delegation {
			node_key: node_key.try_into().ok()?,
			not_after: u64::from_be_bytes(not_after.try_into().ok()?),
			signature: signature.try_into().ok()?,
		})
	}
}

/// Why a peer's certificate doesn't identify it.
#[derive(Debug, PartialEq, Eq)]
pub enum CertificateRejected {
	Malformed(String),
	/// The delegating node key is not one the caller accepts.
	NotAdmitted([u8; KEY_LEN]),
	Expired,
	ValidForTooLong,
	BadSignature,
}

impl std::fmt::Display for CertificateRejected {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Malformed(reason) => write!(f, "malformed certificate: {reason}"),
			Self::NotAdmitted(node_key) =>
				write!(f, "node key {} is not admitted", hex::encode(node_key)),
			Self::Expired => write!(f, "the delegation has expired"),
			Self::ValidForTooLong => write!(f, "the delegation is valid for too long"),
			Self::BadSignature => write!(f, "the delegation is not signed by the node key"),
		}
	}
}

impl std::error::Error for CertificateRejected {}

/// The node key a certificate was shown to speak for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerIdentity {
	pub node_key: [u8; KEY_LEN],
	/// When the delegation expires, in seconds since the Unix epoch. Nothing authenticated by
	/// this certificate should be trusted from then on.
	pub not_after: u64,
}

/// The Ed25519 key a certificate holds: the transport key, which signs the handshake.
pub fn transport_key(cert_der: &[u8]) -> Result<[u8; KEY_LEN], CertificateRejected> {
	parse(cert_der).map(|(transport_key, _)| transport_key)
}

/// Identify the peer that presented `cert_der`, as of `now` (seconds since the Unix epoch).
///
/// This is the only way to get a peer's node key from its certificate, and it only returns one
/// that delegated to the certificate's key. `admit` says whether a node key is acceptable, and
/// what it is admitted as, which is returned with the identity.
///
/// Certificates arrive from unauthenticated sources, so `admit` is asked before any signature is
/// verified. The expiry is only judged once the signature has verified, so `Expired` and
/// `ValidForTooLong` are always about a delegation the node key really signed.
pub fn identify_peer<Admitted>(
	cert_der: &[u8],
	now: u64,
	admit: impl FnOnce(&[u8; KEY_LEN]) -> Option<Admitted>,
) -> Result<(PeerIdentity, Admitted), CertificateRejected> {
	let (transport_key, delegation) = parse(cert_der)?;
	let delegation =
		delegation.ok_or_else(|| CertificateRejected::Malformed("no delegation".to_string()))?;

	let admitted =
		admit(&delegation.node_key).ok_or(CertificateRejected::NotAdmitted(delegation.node_key))?;

	// `verify_strict` rejects non-canonical signatures and small-order keys.
	VerifyingKey::from_bytes(&delegation.node_key)
		.and_then(|node_key| {
			node_key.verify_strict(
				&Delegation::statement(&transport_key, delegation.not_after),
				&ed25519_dalek::Signature::from_bytes(&delegation.signature),
			)
		})
		.map_err(|_| CertificateRejected::BadSignature)?;

	if now >= delegation.not_after {
		return Err(CertificateRejected::Expired);
	}
	if delegation.not_after - now > MAX_DELEGATION_VALIDITY.as_secs() {
		return Err(CertificateRejected::ValidForTooLong);
	}

	Ok((PeerIdentity { node_key: delegation.node_key, not_after: delegation.not_after }, admitted))
}

/// The certificate's key and its delegation, if it has one. Neither is verified.
fn parse(cert_der: &[u8]) -> Result<([u8; KEY_LEN], Option<Delegation>), CertificateRejected> {
	use x509_parser::{oid_registry::OID_SIG_ED25519, prelude::*};

	let malformed = |reason: &str| CertificateRejected::Malformed(reason.to_string());

	let (rest, cert) = X509Certificate::from_der(cert_der)
		.map_err(|e| CertificateRejected::Malformed(e.to_string()))?;
	if !rest.is_empty() {
		return Err(malformed("trailing data"));
	}

	let spki = cert.public_key();
	if spki.algorithm.algorithm != OID_SIG_ED25519 {
		return Err(malformed("the key is not Ed25519"));
	}
	let transport_key = spki
		.subject_public_key
		.data
		.as_ref()
		.try_into()
		.map_err(|_| malformed("the key is not 32 bytes"))?;

	let mut delegations = cert.extensions().iter().filter(|extension| {
		extension.oid.iter().is_some_and(|arcs| arcs.eq(DELEGATION_OID.iter().copied()))
	});
	let delegation = match (delegations.next(), delegations.next()) {
		(None, _) => None,
		(Some(extension), None) => Some(
			Delegation::decode(extension.value)
				.ok_or_else(|| malformed("the delegation has the wrong length"))?,
		),
		(Some(_), Some(_)) => return Err(malformed("more than one delegation")),
	};

	Ok((transport_key, delegation))
}

/// A certificate for a freshly generated transport key, with the key and the node key's
/// delegation to it.
pub struct CertificateIdentity {
	/// DER-encoded X.509 certificate
	pub cert_der: CertificateDer<'static>,
	/// The transport key, as DER-encoded PKCS#8
	pub key_der: PrivateKeyDer<'static>,
	/// When the delegation expires, in seconds since the Unix epoch.
	pub not_after: u64,
}

impl CertificateIdentity {
	/// Generate a transport key and have `node_key` delegate to it for `lifetime` from now.
	pub fn issue(node_key: &SigningKey, lifetime: Duration) -> anyhow::Result<Self> {
		Self::issue_until(node_key, unix_now().saturating_add(lifetime.as_secs()))
	}

	/// The certificate:
	/// - Is self-signed by the transport key, which TLS 1.3 uses to sign the handshake
	/// - Carries the delegation in an extension
	/// - Names the node key in the CN, for readability only
	/// - Has rcgen's default validity period, which nothing checks: it is set by the transport
	///   key's holder, so only the delegation's expiry counts
	pub fn issue_until(node_key: &SigningKey, not_after: u64) -> anyhow::Result<Self> {
		let transport_key = SigningKey::generate(&mut OsRng);
		let delegation =
			Delegation::issue(node_key, &transport_key.verifying_key().to_bytes(), not_after);

		// PKCS#8 v2, which carries the public key too, so ring checks the pair matches when it
		// loads the key. The document is zeroized on drop.
		let keypair_der = transport_key
			.to_pkcs8_der()
			.map_err(|e| anyhow::anyhow!("Failed to encode the transport key: {e}"))?;
		let key_pair = KeyPair::try_from(keypair_der.as_bytes())
			.map_err(|e| anyhow::anyhow!("Failed to create KeyPair: {e}"))?;

		let mut params = CertificateParams::default();
		params
			.distinguished_name
			.push(DnType::CommonName, hex::encode(delegation.node_key));
		params.distinguished_name.push(DnType::OrganizationName, "Chainflip");
		params
			.custom_extensions
			.push(CustomExtension::from_oid_content(DELEGATION_OID, delegation.encode()));

		let cert = params
			.self_signed(&key_pair)
			.map_err(|e| anyhow::anyhow!("Failed to generate certificate: {e}"))?;

		Ok(CertificateIdentity {
			cert_der: CertificateDer::from(cert.der().to_vec()),
			key_der: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
				keypair_der.as_bytes().to_vec(),
			)),
			not_after,
		})
	}
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	#[test]
	fn renewal_is_due_at_its_time_or_once_the_clock_has_stepped_back() {
		let policy = DELEGATION_POLICY;
		let (lifetime, interval) = (policy.lifetime.as_secs(), policy.renewal_interval.as_secs());
		let (renew_at, not_after) = (NOW + interval, NOW + lifetime);

		assert!(!policy.renewal_due(NOW, renew_at, not_after));
		assert!(!policy.renewal_due(renew_at - 1, renew_at, not_after));
		assert!(policy.renewal_due(renew_at, renew_at, not_after));
		// The clock steps back by a minute: our delegation now runs longer than we issue them.
		assert!(policy.renewal_due(NOW - 60, renew_at, not_after));
	}

	const NOW: u64 = 1_800_000_000;
	const NOT_AFTER: u64 = NOW + 3600;

	fn new_key() -> SigningKey {
		SigningKey::generate(&mut OsRng)
	}

	fn rcgen_key(key: &SigningKey) -> KeyPair {
		KeyPair::try_from(key.to_pkcs8_der().unwrap().as_bytes()).unwrap()
	}

	/// A certificate for `transport_key` carrying each of `extensions` as a delegation extension.
	pub fn cert_with_extensions(transport_key: &SigningKey, extensions: &[Vec<u8>]) -> Vec<u8> {
		let mut params = CertificateParams::default();
		for extension in extensions {
			params
				.custom_extensions
				.push(CustomExtension::from_oid_content(DELEGATION_OID, extension.clone()));
		}
		params.self_signed(&rcgen_key(transport_key)).unwrap().der().to_vec()
	}

	fn identity(transport_key: &SigningKey, cert_der: Vec<u8>) -> CertificateIdentity {
		CertificateIdentity {
			cert_der: CertificateDer::from(cert_der),
			key_der: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
				transport_key.to_pkcs8_der().unwrap().as_bytes().to_vec(),
			)),
			not_after: u64::MAX,
		}
	}

	/// What a thief who has seen `node_key`'s certificate can present: its delegation, which is
	/// public, on a certificate for a key of the thief's own.
	pub fn identity_with_copied_delegation(node_key: &SigningKey) -> CertificateIdentity {
		let (transport_key, thief_key) = (new_key(), new_key());
		let copied = Delegation::issue(
			node_key,
			&transport_key.verifying_key().to_bytes(),
			unix_now() + 3600,
		);
		identity(&thief_key, cert_with_extensions(&thief_key, &[copied.encode()]))
	}

	/// A certificate for the node key itself, with no delegation.
	pub fn identity_keyed_by_node_key(node_key: &SigningKey) -> CertificateIdentity {
		identity(node_key, cert_with_extensions(node_key, &[]))
	}

	fn delegated_cert(
		node_key: &SigningKey,
		transport_key: &SigningKey,
		not_after: u64,
	) -> Vec<u8> {
		cert_with_extensions(
			transport_key,
			&[Delegation::issue(node_key, &transport_key.verifying_key().to_bytes(), not_after)
				.encode()],
		)
	}

	fn identify(cert_der: &[u8], now: u64) -> Result<PeerIdentity, CertificateRejected> {
		identify_peer(cert_der, now, |_| Some(())).map(|(identity, ())| identity)
	}

	#[test]
	fn an_issued_certificate_identifies_the_node_key_not_the_transport_key() {
		let node_key = new_key();
		let identity = CertificateIdentity::issue_until(&node_key, NOT_AFTER).unwrap();

		assert_eq!(
			identify(&identity.cert_der, NOW),
			Ok(PeerIdentity {
				node_key: node_key.verifying_key().to_bytes(),
				not_after: NOT_AFTER
			})
		);

		let PrivateKeyDer::Pkcs8(key_der) = &identity.key_der else {
			panic!("expected a PKCS#8 key");
		};
		let handshake_key = KeyPair::try_from(key_der.secret_pkcs8_der()).unwrap();
		assert_eq!(handshake_key.public_key_raw(), transport_key(&identity.cert_der).unwrap());
		assert_ne!(handshake_key.public_key_raw(), node_key.verifying_key().as_bytes());
	}

	#[test]
	fn each_certificate_has_its_own_transport_key() {
		let node_key = new_key();
		let transport_key_of =
			|identity: CertificateIdentity| transport_key(&identity.cert_der).unwrap();

		assert_ne!(
			transport_key_of(CertificateIdentity::issue_until(&node_key, NOT_AFTER).unwrap()),
			transport_key_of(CertificateIdentity::issue_until(&node_key, NOT_AFTER).unwrap())
		);
	}

	#[test]
	fn a_delegation_is_only_valid_for_the_key_it_names() {
		let (node_key, transport_key, thief_key) = (new_key(), new_key(), new_key());
		// Delegations are public: every peer we dial sees ours.
		let copied =
			Delegation::issue(&node_key, &transport_key.verifying_key().to_bytes(), NOT_AFTER);

		assert_eq!(
			identify(&cert_with_extensions(&thief_key, &[copied.encode()]), NOW),
			Err(CertificateRejected::BadSignature)
		);
	}

	#[test]
	fn a_delegation_must_be_signed_by_the_node_key_it_names() {
		let (node_key, transport_key, other_key) = (new_key(), new_key(), new_key());
		let forged = Delegation {
			node_key: node_key.verifying_key().to_bytes(),
			..Delegation::issue(&other_key, &transport_key.verifying_key().to_bytes(), NOT_AFTER)
		};

		assert_eq!(
			identify(&cert_with_extensions(&transport_key, &[forged.encode()]), NOW),
			Err(CertificateRejected::BadSignature)
		);
	}

	#[test]
	fn the_expiry_is_covered_by_the_signature() {
		let (node_key, transport_key) = (new_key(), new_key());
		let extended = Delegation {
			not_after: NOT_AFTER + 3600,
			..Delegation::issue(&node_key, &transport_key.verifying_key().to_bytes(), NOT_AFTER)
		};

		assert_eq!(
			identify(&cert_with_extensions(&transport_key, &[extended.encode()]), NOW),
			Err(CertificateRejected::BadSignature)
		);
	}

	#[test]
	fn a_delegation_is_valid_strictly_before_its_expiry() {
		let cert = delegated_cert(&new_key(), &new_key(), NOT_AFTER);

		assert!(identify(&cert, NOT_AFTER - 1).is_ok());
		assert_eq!(identify(&cert, NOT_AFTER), Err(CertificateRejected::Expired));
		assert_eq!(identify(&cert, NOT_AFTER + 1), Err(CertificateRejected::Expired));
	}

	/// Otherwise anyone could make us report an admitted peer's delegation as expired.
	#[test]
	fn the_expiry_of_an_unsigned_delegation_is_not_judged() {
		let (node_key, transport_key) = (new_key(), new_key());
		let unsigned = |not_after| Delegation {
			signature: [0; SIGNATURE_LEN],
			..Delegation::issue(&node_key, &transport_key.verifying_key().to_bytes(), not_after)
		};
		let identify = |delegation: Delegation| {
			identify(&cert_with_extensions(&transport_key, &[delegation.encode()]), NOW)
		};

		assert_eq!(identify(unsigned(NOW - 1)), Err(CertificateRejected::BadSignature));
		assert_eq!(identify(unsigned(u64::MAX)), Err(CertificateRejected::BadSignature));
	}

	#[test]
	fn a_delegation_valid_for_too_long_is_rejected() {
		let max = MAX_DELEGATION_VALIDITY.as_secs();
		let cert = |not_after| delegated_cert(&new_key(), &new_key(), not_after);

		assert!(identify(&cert(NOW + max), NOW).is_ok());
		assert_eq!(identify(&cert(NOW + max + 1), NOW), Err(CertificateRejected::ValidForTooLong));
		assert_eq!(identify(&cert(u64::MAX), NOW), Err(CertificateRejected::ValidForTooLong));
	}

	#[test]
	fn the_node_key_is_checked_for_admission() {
		let node_key = new_key();
		let cert = delegated_cert(&node_key, &new_key(), NOT_AFTER);
		let node_key = node_key.verifying_key().to_bytes();

		assert_eq!(
			identify_peer(&cert, NOW, |key| (*key == node_key).then_some("admitted")),
			Ok((PeerIdentity { node_key, not_after: NOT_AFTER }, "admitted"))
		);
		assert_eq!(
			identify_peer(&cert, NOW, |_| None::<()>),
			Err(CertificateRejected::NotAdmitted(node_key))
		);
	}

	#[test]
	fn a_node_key_that_is_not_admitted_is_rejected_before_its_signature_is_checked() {
		let (node_key, transport_key) = (new_key(), new_key());
		let unsigned = Delegation {
			signature: [0; SIGNATURE_LEN],
			..Delegation::issue(&node_key, &transport_key.verifying_key().to_bytes(), NOT_AFTER)
		};

		assert_eq!(
			identify_peer(&cert_with_extensions(&transport_key, &[unsigned.encode()]), NOW, |_| {
				None::<()>
			}),
			Err(CertificateRejected::NotAdmitted(node_key.verifying_key().to_bytes()))
		);
	}

	#[test]
	fn a_certificate_without_exactly_one_well_formed_delegation_is_rejected() {
		let (node_key, transport_key) = (new_key(), new_key());
		let delegation =
			Delegation::issue(&node_key, &transport_key.verifying_key().to_bytes(), NOT_AFTER)
				.encode();
		let is_malformed = |extensions: &[Vec<u8>]| {
			matches!(
				identify(&cert_with_extensions(&transport_key, extensions), NOW),
				Err(CertificateRejected::Malformed(_))
			)
		};

		assert!(is_malformed(&[]), "none");
		assert!(is_malformed(&[delegation.clone(), delegation.clone()]), "duplicated");
		assert!(is_malformed(&[delegation[..DELEGATION_LEN - 1].to_vec()]), "too short");
		assert!(is_malformed(&[[delegation.clone(), vec![0]].concat()]), "too long");
		assert!(is_malformed(&[vec![]]), "empty");
		assert!(!is_malformed(&[delegation]));
	}

	/// A node key only identifies a peer through a delegation, never as a certificate's own key.
	#[test]
	fn a_certificate_keyed_by_the_node_key_itself_is_rejected() {
		let node_key = new_key();

		assert!(matches!(
			identify(&cert_with_extensions(&node_key, &[]), NOW),
			Err(CertificateRejected::Malformed(_))
		));
	}

	#[test]
	fn non_ed25519_certificate_is_rejected() {
		let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
		let cert = CertificateParams::default().self_signed(&key).unwrap();

		assert!(matches!(identify(cert.der(), NOW), Err(CertificateRejected::Malformed(_))));
		assert!(transport_key(cert.der()).is_err());
	}

	#[test]
	fn trailing_data_is_rejected() {
		let mut cert = delegated_cert(&new_key(), &new_key(), NOT_AFTER);
		cert.push(0);

		assert!(matches!(identify(&cert, NOW), Err(CertificateRejected::Malformed(_))));
	}

	#[test]
	fn the_signed_statement_has_a_fixed_form() {
		let statement = Delegation::statement(&[7; KEY_LEN], 0x0102030405060708);

		assert_eq!(
			statement,
			[&b"chainflip-p2p-tls-delegation-v1:"[..], &[7; 32], &[1, 2, 3, 4, 5, 6, 7, 8]]
				.concat()
		);
		// Never the length of an account id, the other thing the node key signs.
		assert_ne!(statement.len(), 32);
	}
}
