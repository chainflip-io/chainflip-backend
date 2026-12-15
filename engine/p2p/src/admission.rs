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

//! Which peers we exchange messages with.

use std::collections::{BTreeMap, BTreeSet};

use tracing::{info, warn};

use crate::{
	message::AccountId,
	peer::{PeerInfo, PeerUpdate},
};

/// A decision to admit or evict a peer, for a transport to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::large_enum_variant, reason = "a few per block, so boxing would buy nothing")]
pub enum PeerAdmission {
	/// Admit a peer, or update the info of one already admitted.
	Admit(PeerInfo),
	/// Stop exchanging messages with a peer.
	Evict(AccountId),
}

/// The peers we exchange messages with: those that are both registered and allowed, other than
/// ourselves. It is kept apart from the transports, so that each only admits and evicts peers, and
/// a transport started in place of another is handed the current set.
#[derive(Debug, Clone)]
pub struct PeerSet {
	our_account_id: AccountId,
	/// Every registered peer, whether or not it is allowed, so that it can be admitted as soon as
	/// it becomes allowed.
	registered: BTreeMap<AccountId, PeerInfo>,
	/// The allowed accounts, excluding our own. Empty unless we are allowed ourselves: no other
	/// engine would admit us, and we have no ceremonies to take part in.
	allowed: BTreeSet<AccountId>,
}

impl PeerSet {
	pub fn new(
		our_account_id: AccountId,
		registered: BTreeMap<AccountId, PeerInfo>,
		allowed: BTreeSet<AccountId>,
	) -> Self {
		let mut peers =
			PeerSet { our_account_id, registered: Default::default(), allowed: Default::default() };
		peers.update(PeerUpdate::RegisteredPeers(registered));
		peers.update(PeerUpdate::AllowedAccounts(allowed));
		peers
	}

	pub fn admitted(&self) -> impl Iterator<Item = &PeerInfo> {
		self.allowed.iter().filter_map(|account_id| self.registered.get(account_id))
	}

	/// Applies an update, and returns the admissions and evictions it causes: evictions first,
	/// then admissions of new peers and of admitted peers whose info changed. An admitted
	/// peer whose info is unchanged is left alone, so it keeps its connection.
	pub fn update(&mut self, update: PeerUpdate) -> Vec<PeerAdmission> {
		let before: BTreeMap<_, _> =
			self.admitted().map(|peer| (peer.account_id.clone(), peer.clone())).collect();

		match update {
			PeerUpdate::Registered(peer) => {
				self.registered.insert(peer.account_id.clone(), peer);
			},
			PeerUpdate::Deregistered(account_id) => {
				if account_id == self.our_account_id {
					warn!("Received peer info deregistration of our own node!");
				}
				self.registered.remove(&account_id);
			},
			PeerUpdate::RegisteredPeers(peers) => self.registered = peers,
			PeerUpdate::AllowedAccounts(mut allowed) => {
				if !allowed.remove(&self.our_account_id) {
					allowed.clear();
				}
				if allowed != self.allowed {
					info!(
						allowed = allowed.len(),
						added = ?allowed.difference(&self.allowed).collect::<Vec<_>>(),
						removed = ?self.allowed.difference(&allowed).collect::<Vec<_>>(),
						"Updating the set of p2p peers"
					);
					self.allowed = allowed;
				}
			},
		}

		let after: BTreeMap<_, _> = self.admitted().map(|peer| (&peer.account_id, peer)).collect();
		before
			.keys()
			.filter(|account_id| !after.contains_key(account_id))
			.map(|account_id| PeerAdmission::Evict(account_id.clone()))
			.chain(
				after
					.iter()
					.filter(|(account_id, peer)| before.get(**account_id) != Some(**peer))
					.map(|(_, peer)| PeerAdmission::Admit((*peer).clone())),
			)
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use std::net::Ipv6Addr;

	use proptest::prelude::*;

	use super::*;
	use crate::EdPublicKey;

	const US: u8 = 0;

	fn account(id: u8) -> AccountId {
		AccountId::new([id; 32])
	}

	fn accounts(ids: &[u8]) -> BTreeSet<AccountId> {
		ids.iter().copied().map(account).collect()
	}

	/// Peer `id`'s registration; `variant` tells apart re-registrations with other details.
	fn peer_info(id: u8, variant: u8) -> PeerInfo {
		PeerInfo::new(
			account(id),
			EdPublicKey::from_raw(
				ed25519_dalek::SigningKey::from_bytes(&[id; 32]).verifying_key().to_bytes(),
			),
			Ipv6Addr::LOCALHOST,
			8100 + variant as u16,
		)
		.unwrap()
	}

	fn registered(ids: &[u8]) -> BTreeMap<AccountId, PeerInfo> {
		ids.iter().map(|&id| (account(id), peer_info(id, 0))).collect()
	}

	fn admitted(peers: &PeerSet) -> BTreeSet<AccountId> {
		peers.admitted().map(|peer| peer.account_id.clone()).collect()
	}

	#[test]
	fn admits_only_peers_that_are_registered_and_allowed() {
		// 3 is allowed but has no peer id, 4 has a peer id but isn't allowed, and we never admit
		// ourselves.
		let mut peers =
			PeerSet::new(account(US), registered(&[US, 1, 2, 4]), accounts(&[US, 1, 2, 3]));
		assert_eq!(admitted(&peers), accounts(&[1, 2]));

		// An allowed account is admitted once it registers. One that isn't allowed is kept for
		// later.
		assert_eq!(
			peers.update(PeerUpdate::Registered(peer_info(3, 0))),
			vec![PeerAdmission::Admit(peer_info(3, 0))]
		);
		assert_eq!(peers.update(PeerUpdate::Registered(peer_info(5, 0))), vec![]);

		// Deregistering removes the peer, whether or not it was admitted.
		assert_eq!(
			peers.update(PeerUpdate::Deregistered(account(1))),
			vec![PeerAdmission::Evict(account(1))]
		);
		assert_eq!(peers.update(PeerUpdate::Deregistered(account(4))), vec![]);
		assert_eq!(peers.update(PeerUpdate::AllowedAccounts(accounts(&[US, 1, 2, 3, 4]))), vec![]);
		assert_eq!(admitted(&peers), accounts(&[2, 3]));
	}

	#[test]
	fn an_unchanged_peer_is_left_alone() {
		let mut peers =
			PeerSet::new(account(US), registered(&[US, 1, 2, 3]), accounts(&[US, 1, 2]));

		// A rotation candidate that registered earlier is admitted with the info we already have,
		// and 2, still allowed, is untouched.
		assert_eq!(
			peers.update(PeerUpdate::AllowedAccounts(accounts(&[US, 2, 3]))),
			vec![PeerAdmission::Evict(account(1)), PeerAdmission::Admit(peer_info(3, 0))]
		);

		// Re-reading the registrations changes only what changed.
		assert_eq!(
			peers.update(PeerUpdate::RegisteredPeers(BTreeMap::from([
				(account(2), peer_info(2, 0)),
				(account(3), peer_info(3, 1)),
			]))),
			vec![PeerAdmission::Admit(peer_info(3, 1))]
		);
		assert_eq!(peers.update(PeerUpdate::Registered(peer_info(2, 0))), vec![]);
	}

	#[test]
	fn admits_nobody_unless_we_are_allowed() {
		let mut peers = PeerSet::new(account(US), registered(&[US, 1, 2]), accounts(&[1, 2]));
		assert!(admitted(&peers).is_empty());

		// Once we are allowed, the same peers are admitted.
		peers.update(PeerUpdate::AllowedAccounts(accounts(&[US, 1, 2])));
		assert_eq!(admitted(&peers), accounts(&[1, 2]));

		// Leaving the set drops everyone.
		assert_eq!(
			peers.update(PeerUpdate::AllowedAccounts(accounts(&[1, 2]))),
			vec![PeerAdmission::Evict(account(1)), PeerAdmission::Evict(account(2))]
		);
	}

	const PEERS: u8 = 5;

	fn update() -> impl Strategy<Value = PeerUpdate> {
		let peer = || (0..PEERS, 0..2u8).prop_map(|(id, variant)| peer_info(id, variant));
		let ids = || proptest::collection::btree_set(0..PEERS, 0..=PEERS as usize);
		prop_oneof![
			peer().prop_map(PeerUpdate::Registered),
			(0..PEERS).prop_map(|id| PeerUpdate::Deregistered(account(id))),
			proptest::collection::vec(peer(), 0..=PEERS as usize).prop_map(|peers| {
				PeerUpdate::RegisteredPeers(
					peers.into_iter().map(|peer| (peer.account_id.clone(), peer)).collect(),
				)
			}),
			ids().prop_map(|ids| PeerUpdate::AllowedAccounts(
				ids.into_iter().map(account).collect()
			)),
		]
	}

	proptest! {
		/// A transport that applies the admissions always holds exactly the registered, allowed
		/// peers other than us (or no one, if we aren't allowed), with their latest info.
		#[test]
		fn admissions_keep_a_transport_in_line_with_the_registered_and_allowed_peers(
			updates in proptest::collection::vec(update(), 0..40),
		) {
			let mut peers = PeerSet::new(account(US), BTreeMap::new(), BTreeSet::new());
			let mut transport = BTreeMap::<AccountId, PeerInfo>::new();
			let mut registered = BTreeMap::<AccountId, PeerInfo>::new();
			let mut allowed = BTreeSet::<AccountId>::new();

			for update in updates {
				match &update {
					PeerUpdate::Registered(peer) => {
						registered.insert(peer.account_id.clone(), peer.clone());
					},
					PeerUpdate::Deregistered(account_id) => {
						registered.remove(account_id);
					},
					PeerUpdate::RegisteredPeers(peers) => registered = peers.clone(),
					PeerUpdate::AllowedAccounts(set) => allowed = set.clone(),
				}
				for admission in peers.update(update) {
					match admission {
						PeerAdmission::Admit(peer) => {
							prop_assert_ne!(transport.get(&peer.account_id), Some(&peer));
							transport.insert(peer.account_id.clone(), peer);
						},
						PeerAdmission::Evict(account_id) => {
							prop_assert!(transport.remove(&account_id).is_some());
						},
					}
				}

				let expected: BTreeMap<_, _> = if allowed.contains(&account(US)) {
					registered
						.iter()
						.filter(|(account_id, _)| {
							**account_id != account(US) && allowed.contains(*account_id)
						})
						.map(|(account_id, peer)| (account_id.clone(), peer.clone()))
						.collect()
				} else {
					BTreeMap::new()
				};
				prop_assert_eq!(&transport, &expected);
				prop_assert_eq!(
					peers.admitted().cloned().collect::<Vec<_>>(),
					expected.into_values().collect::<Vec<_>>()
				);
			}
		}
	}
}
