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

//! Property test of the transport's connection state machine: random sequences of peer
//! updates, sends, failed handshakes, reconnect timers and activity checks, applied to a
//! transport context directly. Successful handshakes need real connections, so they are
//! covered by the example tests instead.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use proptest::prelude::*;

use super::{create_node_info, driven_context, DrivenContext};
use crate::{
	message::AccountId,
	quic::{
		connection::{ConnectionState, MAX_INACTIVITY_THRESHOLD, MAX_PENDING_MESSAGES},
		ConnectResult, PeerInfo, PeerUpdate,
	},
};

/// Peer 0 is the node itself; the transport ignores updates about it.
const PEERS: u8 = 4;
/// How many registrations (keys and ports) each peer can switch between.
const VARIANTS: u8 = 2;

#[derive(Debug, Clone)]
enum Op {
	Register {
		peer: u8,
		variant: u8,
	},
	Deregister {
		peer: u8,
	},
	/// A burst of messages to one peer.
	Send {
		peer: u8,
		count: usize,
	},
	/// A handshake reports failure, for the peer's current registration or an older one.
	ConnectFailed {
		peer: u8,
		variant: u8,
	},
	ReconnectDue {
		peer: u8,
	},
	CheckActivity {
		after_threshold: bool,
	},
}

fn op() -> impl Strategy<Value = Op> {
	prop_oneof![
		1 => (0..PEERS, 0..VARIANTS).prop_map(|(peer, variant)| Op::Register { peer, variant }),
		1 => (0..PEERS).prop_map(|peer| Op::Deregister { peer }),
		// Sends are weighted up, and come in bursts, so pending queues reach their limit.
		4 => (0..PEERS, 1..40usize).prop_map(|(peer, count)| Op::Send { peer, count }),
		1 => (0..PEERS, 0..VARIANTS).prop_map(|(peer, variant)| Op::ConnectFailed { peer, variant }),
		1 => (0..PEERS).prop_map(|peer| Op::ReconnectDue { peer }),
		1 => any::<bool>().prop_map(|after_threshold| Op::CheckActivity { after_threshold }),
	]
}

fn account(peer: u8) -> AccountId {
	AccountId::new([peer + 1; 32])
}

fn peer_info(peer: u8, variant: u8) -> PeerInfo {
	let key = SigningKey::from_bytes(&[peer * VARIANTS + variant + 1; 32]);
	create_node_info(account(peer), &key, 20_000 + (peer * VARIANTS + variant) as u16)
}

/// The parts of a peer's state the properties are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
	Connected,
	Connecting(usize),
	ReconnectionScheduled(usize),
	Stale,
}

fn kind(state: &ConnectionState) -> Kind {
	match state {
		ConnectionState::Connected(_) => Kind::Connected,
		ConnectionState::Connecting { pending } => Kind::Connecting(pending.len()),
		ConnectionState::ReconnectionScheduled { pending } =>
			Kind::ReconnectionScheduled(pending.len()),
		ConnectionState::Stale => Kind::Stale,
	}
}

fn kinds(node: &DrivenContext) -> BTreeMap<AccountId, Kind> {
	node.context
		.active_connections
		.map
		.iter()
		.map(|(account_id, info)| (account_id.clone(), kind(&info.state)))
		.collect()
}

fn run(ops: Vec<Op>) -> Result<(), TestCaseError> {
	let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
	// Everything runs synchronously inside the runtime, so the handshakes and reconnect timers
	// the transport spawns never run: their outcomes are injected as operations instead.
	let _guard = runtime.enter();

	let me = peer_info(0, 0);
	let mut node = driven_context(&SigningKey::from_bytes(&[1; 32]), &PeerInfo { port: 0, ..me });
	// The model: the registration in force for each peer.
	let mut registered = BTreeMap::<u8, u8>::new();

	for op in ops {
		let before = kinds(&node);
		match op {
			Op::Register { peer, variant } => {
				node.context.on_peer_update(PeerUpdate::Registered(peer_info(peer, variant)));
				if peer != 0 {
					registered.insert(peer, variant);
					prop_assert_eq!(kinds(&node).get(&account(peer)).copied(), Some(Kind::Stale));
				}
			},
			Op::Deregister { peer } => {
				let variant = registered.get(&peer).copied().unwrap_or(0);
				node.context.on_peer_update(PeerUpdate::Deregistered(
					account(peer),
					sp_core::ed25519::Public::from(peer_info(peer, variant).ed_pubkey),
				));
				if peer != 0 {
					registered.remove(&peer);
				}
			},
			Op::Send { peer, count } => {
				for _ in 0..count {
					node.context.send_message_to(account(peer), vec![peer]);
				}
				let capped = |n: usize| (n + count).min(MAX_PENDING_MESSAGES);
				let expected = match before.get(&account(peer)).copied() {
					None => None,
					Some(Kind::Stale) => Some(Kind::Connecting(capped(0))),
					Some(Kind::Connecting(n)) => Some(Kind::Connecting(capped(n))),
					Some(Kind::ReconnectionScheduled(n)) =>
						Some(Kind::ReconnectionScheduled(capped(n))),
					Some(Kind::Connected) => Some(Kind::Connected),
				};
				prop_assert_eq!(kinds(&node).get(&account(peer)).copied(), expected);
			},
			Op::ConnectFailed { peer, variant } => {
				let current = registered.get(&peer) == Some(&variant);
				node.context.on_connect_result(ConnectResult {
					peer_info: peer_info(peer, variant),
					previous_activity: tokio::time::Instant::now(),
					connection: Err(anyhow::anyhow!("handshake failed")),
				});
				let expected = match before.get(&account(peer)).copied() {
					// A failure for the handshake in flight schedules a reconnect, holding what
					// was waiting on it for that attempt.
					Some(Kind::Connecting(n)) if current => Some(Kind::ReconnectionScheduled(n)),
					// A failure for a superseded registration, or with no handshake in
					// flight, changes nothing.
					unchanged => unchanged,
				};
				prop_assert_eq!(kinds(&node).get(&account(peer)).copied(), expected);
			},
			Op::ReconnectDue { peer } => {
				node.context.reconnect_to_peer(&account(peer));
				let expected = match before.get(&account(peer)).copied() {
					Some(Kind::ReconnectionScheduled(n)) => Some(Kind::Connecting(n)),
					unchanged => unchanged,
				};
				prop_assert_eq!(kinds(&node).get(&account(peer)).copied(), expected);
			},
			Op::CheckActivity { after_threshold } => {
				let now = tokio::time::Instant::now();
				node.context.check_activity(if after_threshold {
					now + MAX_INACTIVITY_THRESHOLD + std::time::Duration::from_secs(60)
				} else {
					now
				});
				let expected: BTreeMap<_, _> = before
					.into_iter()
					.map(|(account_id, kind)| match kind {
						Kind::Connected | Kind::ReconnectionScheduled(_) if after_threshold =>
							(account_id, Kind::Stale),
						kind => (account_id, kind),
					})
					.collect();
				prop_assert_eq!(kinds(&node), expected);
			},
		}

		// Whatever happened, the transport tracks exactly the registered peers, under their
		// current registrations, and never holds more than the pending limit for any of them.
		let tracked: BTreeMap<_, _> = node
			.context
			.active_connections
			.map
			.iter()
			.map(|(account_id, info)| (account_id.clone(), info.info.clone()))
			.collect();
		let expected: BTreeMap<_, _> = registered
			.iter()
			.map(|(&peer, &variant)| (account(peer), peer_info(peer, variant)))
			.collect();
		prop_assert_eq!(tracked, expected);
		for kind in kinds(&node).values() {
			if let Kind::Connecting(n) | Kind::ReconnectionScheduled(n) = kind {
				prop_assert!(*n <= MAX_PENDING_MESSAGES);
			}
		}
	}
	Ok(())
}

proptest! {
	#![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

	#[test]
	fn connection_state_machine_holds_its_invariants(
		ops in proptest::collection::vec(op(), 1..200)
	) {
		run(ops)?;
	}
}
