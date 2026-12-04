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

//! Peer-identity types shared by all P2P transports.
//!
//! A [`PeerInfo`] is transport-agnostic: it carries the peer's Ed25519 public key as
//! registered on chain. Transports that need other key material (e.g. ZMQ's CURVE
//! x25519 key) derive it from `ed_pubkey`.

use std::{
	collections::{BTreeMap, BTreeSet},
	net::Ipv6Addr,
};

use cf_utilities::Port;

use crate::{message::AccountId, EdPublicKey};

/// Information about a peer, shared across all transports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
	pub account_id: AccountId,
	/// The peer's Ed25519 public key, as registered on chain.
	pub ed_pubkey: ed25519_dalek::VerifyingKey,
	pub ip: Ipv6Addr,
	pub port: Port,
}

impl PeerInfo {
	pub fn new(
		account_id: AccountId,
		ed_public_key: EdPublicKey,
		ip: Ipv6Addr,
		port: Port,
	) -> Result<Self, ed25519_dalek::SignatureError> {
		// The State Chain only registers a key that verifies a signature, so this is defensive:
		// it keeps an unusable key from ever reaching a transport.
		Ok(PeerInfo {
			account_id,
			ed_pubkey: ed25519_dalek::VerifyingKey::from_bytes(&ed_public_key.0)?,
			ip,
			port,
		})
	}
}

impl std::fmt::Display for PeerInfo {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		write!(
			f,
			"PeerInfo {{ account_id: {}, ed_pubkey: {}, ip: {}, port: {} }}",
			self.account_id,
			hex::encode(self.ed_pubkey.as_bytes()),
			self.ip,
			self.port,
		)
	}
}

/// What the State Chain tells us about peers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::large_enum_variant, reason = "a few per block, so boxing would buy nothing")]
pub enum PeerUpdate {
	/// A peer id was registered or updated.
	Registered(PeerInfo),
	/// A peer id was deregistered.
	Deregistered(AccountId),
	/// Every registered peer id, replacing the ones we have. Used when registration events may
	/// have been missed.
	RegisteredPeers(BTreeMap<AccountId, PeerInfo>),
	/// The accounts we take part in ceremonies with. Only registered peers in this set are
	/// admitted.
	AllowedAccounts(BTreeSet<AccountId>),
}
