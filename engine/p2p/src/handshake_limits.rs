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

//! What a listener takes on from sources that are not yet authenticated: how many handshakes
//! each may have in progress, and how long it is blocked for once its failed handshakes have
//! held slots for too long.

use std::{
	collections::HashMap,
	net::{IpAddr, Ipv6Addr},
	sync::{Arc, Mutex},
};

/// How many inbound connections a listener holds at once, counting handshakes in progress.
/// Comfortably above one connection per authority.
pub(crate) const MAX_CONNECTIONS: usize = 1024;

/// Bounds on what the listener takes on from peers that are not yet authenticated.
#[derive(Clone, Copy)]
pub(crate) struct ListenerLimits {
	/// How many inbound connections, counting handshakes in progress, the listener holds before
	/// refusing new ones.
	pub max_connections: usize,
	/// How many inbound handshakes may be in progress at once. Attempts past this are ignored.
	pub max_concurrent_handshakes: usize,
	/// How many of those may come from one source (see [`HandshakeSources`]), so that a single
	/// source can't take every slot. Attempts past this are ignored.
	pub max_handshakes_per_source: usize,
	/// How long an inbound handshake may take, including proving the peer's identity.
	pub handshake_timeout: std::time::Duration,
	/// How much slot time a source's unsuccessful handshakes may use before the source is
	/// blocked (see [`SourcePenalties`]).
	pub failed_handshake_budget: std::time::Duration,
	/// How long a source is first blocked for. Each further block, until the source has gone
	/// [`FORGET_PENALTIES_AFTER`] without one, is twice as long, up to `max_block`.
	pub first_block: std::time::Duration,
	pub max_block: std::time::Duration,
}

pub(crate) const LISTENER_LIMITS: ListenerLimits = ListenerLimits {
	max_connections: MAX_CONNECTIONS,
	max_concurrent_handshakes: 64,
	// Leaves room for several validators sharing an address, e.g. behind NAT.
	max_handshakes_per_source: 8,
	handshake_timeout: std::time::Duration::from_secs(5),
	// Two stalled handshakes, or hundreds of quick honest failures (e.g. a peer whose
	// registration we haven't seen yet).
	failed_handshake_budget: std::time::Duration::from_secs(10),
	first_block: std::time::Duration::from_secs(10),
	max_block: std::time::Duration::from_secs(60),
};

/// How fast a source's charge for failed handshakes drains away: one second of slot time
/// every `FAILED_HANDSHAKE_DRAIN` seconds.
const FAILED_HANDSHAKE_DRAIN: u32 = 10;

/// How long after its last block a source is treated as never having been blocked.
const FORGET_PENALTIES_AFTER: std::time::Duration = std::time::Duration::from_secs(600);

/// The least a failed handshake is charged, however quickly it failed, so that the number of
/// failures from one source is bounded too.
const MIN_FAILED_HANDSHAKE_CHARGE: std::time::Duration = std::time::Duration::from_millis(20);

/// How many sources [`SourcePenalties`] tracks at most.
const MAX_PENALISED_SOURCES: usize = 4096;

/// The source a handshake is attributed to: an IPv4 address or an IPv6 /64, the smallest block
/// a host is usually assigned.
pub(crate) fn handshake_source(address: IpAddr) -> IpAddr {
	// The socket is dual-stack, so IPv4 peers show up as IPv4-mapped IPv6 addresses.
	match address.to_canonical() {
		IpAddr::V6(address) => {
			let [a, b, c, d, ..] = address.segments();
			IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
		},
		address => address,
	}
}

/// The inbound handshakes in progress from each source (see [`handshake_source`]).
#[derive(Clone, Default)]
pub(crate) struct HandshakeSources(Arc<Mutex<HashMap<IpAddr, usize>>>);

impl HandshakeSources {
	/// Take one of `source`'s `limit` slots, if one is free.
	pub(crate) fn try_acquire(
		&self,
		source: IpAddr,
		limit: usize,
	) -> Option<HandshakeSourcePermit> {
		let mut counts = self.0.lock().unwrap();
		let count = counts.get(&source).copied().unwrap_or(0);
		if count >= limit {
			return None;
		}
		counts.insert(source, count + 1);
		Some(HandshakeSourcePermit { sources: self.clone(), source })
	}
}

/// A handshake slot held by one source, released on drop.
pub(crate) struct HandshakeSourcePermit {
	sources: HandshakeSources,
	source: IpAddr,
}

impl Drop for HandshakeSourcePermit {
	fn drop(&mut self) {
		let mut counts = self.sources.0.lock().unwrap();
		if let Some(count) = counts.get_mut(&self.source) {
			*count = count.saturating_sub(1);
			if *count == 0 {
				counts.remove(&self.source);
			}
		}
	}
}

/// Blocks sources whose unsuccessful handshakes hold handshake slots for too long.
///
/// A source is charged the time each unsuccessful handshake held its slot, and the charge drains
/// slowly. Once the charge passes the budget, the source is blocked. Charging time rather than
/// counting failures catches a source that stalls its handshakes, or fails them just before the
/// timeout, while leaving room for honest failures, which are quick.
#[derive(Clone)]
pub(crate) struct SourcePenalties(Arc<Mutex<HashMap<IpAddr, Penalty>>>, ListenerLimits);

struct Penalty {
	/// Slot time charged, as of `charged_at`.
	charge: std::time::Duration,
	charged_at: tokio::time::Instant,
	blocked_until: tokio::time::Instant,
	/// How long the last block lasted; zero if the source hasn't been blocked.
	last_block: std::time::Duration,
}

impl Penalty {
	fn charge_at(&self, now: tokio::time::Instant) -> std::time::Duration {
		self.charge
			.saturating_sub(now.saturating_duration_since(self.charged_at) / FAILED_HANDSHAKE_DRAIN)
	}

	/// Whether nothing would be lost by no longer tracking the source: its charge has drained, and
	/// it was never blocked or not for a while.
	fn is_forgotten(&self, now: tokio::time::Instant) -> bool {
		self.charge_at(now).is_zero() &&
			(self.last_block.is_zero() ||
				now.saturating_duration_since(self.blocked_until) >= FORGET_PENALTIES_AFTER)
	}
}

impl SourcePenalties {
	pub(crate) fn new(limits: ListenerLimits) -> Self {
		SourcePenalties(Default::default(), limits)
	}

	pub(crate) fn is_blocked(&self, source: IpAddr, now: tokio::time::Instant) -> bool {
		self.0
			.lock()
			.unwrap()
			.get(&source)
			.is_some_and(|penalty| now < penalty.blocked_until)
	}

	/// Charge `source` for an unsuccessful handshake that held a slot for `held`.
	pub(crate) fn charge(
		&self,
		source: IpAddr,
		held: std::time::Duration,
		now: tokio::time::Instant,
	) {
		let limits = &self.1;
		let mut penalties = self.0.lock().unwrap();
		// A failure that ends while the source is blocked started before it was: it is already
		// accounted for.
		if penalties.get(&source).is_some_and(|penalty| now < penalty.blocked_until) {
			return;
		}
		if penalties.len() >= MAX_PENALISED_SOURCES && !penalties.contains_key(&source) {
			penalties.retain(|_, penalty| !penalty.is_forgotten(now));
			if penalties.len() >= MAX_PENALISED_SOURCES {
				// Make room by forgetting the unblocked source with the least charge.
				let Some(least) = penalties
					.iter()
					.filter(|(_, penalty)| now >= penalty.blocked_until)
					.min_by_key(|(_, penalty)| penalty.charge_at(now))
					.map(|(source, _)| *source)
				else {
					// Every tracked source is blocked. The new one still faces the per-source
					// limit.
					return;
				};
				penalties.remove(&least);
			}
		}
		let penalty = penalties.entry(source).or_insert(Penalty {
			charge: Default::default(),
			charged_at: now,
			blocked_until: now,
			last_block: Default::default(),
		});
		if penalty.is_forgotten(now) {
			penalty.last_block = Default::default();
		}
		penalty.charge = penalty.charge_at(now) + held.max(MIN_FAILED_HANDSHAKE_CHARGE);
		penalty.charged_at = now;
		if penalty.charge > limits.failed_handshake_budget {
			let block = if penalty.last_block.is_zero() {
				limits.first_block
			} else {
				(penalty.last_block * 2).min(limits.max_block)
			};
			penalty.charge = Default::default();
			penalty.blocked_until = now + block;
			penalty.last_block = block;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn handshake_slots_are_limited_per_source() {
		use std::net::IpAddr;

		let sources = HandshakeSources::default();
		let ip = |s: &str| handshake_source(s.parse::<IpAddr>().unwrap());

		let first = sources.try_acquire(ip("192.0.2.1"), 2).unwrap();
		// IPv4 peers can arrive as IPv4-mapped addresses on the dual-stack socket.
		let _second = sources.try_acquire(ip("::ffff:192.0.2.1"), 2).unwrap();
		assert!(sources.try_acquire(ip("192.0.2.1"), 2).is_none());
		assert!(
			sources.try_acquire(ip("192.0.2.2"), 2).is_some(),
			"other addresses are unaffected"
		);

		// An IPv6 /64 is one source.
		let _v6 = sources.try_acquire(ip("2001:db8::1"), 1).unwrap();
		assert!(sources.try_acquire(ip("2001:db8::ffff:2"), 1).is_none());
		assert!(sources.try_acquire(ip("2001:db8:0:1::1"), 1).is_some());

		drop(first);
		assert!(sources.try_acquire(ip("192.0.2.1"), 2).is_some(), "a released slot is free again");
	}

	#[test]
	pub(crate) fn handshake_sources_are_forgotten_once_idle() {
		let sources = HandshakeSources::default();
		for i in 0..100u8 {
			drop(sources.try_acquire([192, 0, 2, i].into(), 1).unwrap());
		}
		assert!(sources.0.lock().unwrap().is_empty());
	}

	mod source_penalties {
		use std::net::IpAddr;

		use super::super::{
			SourcePenalties, FORGET_PENALTIES_AFTER, LISTENER_LIMITS, MAX_PENALISED_SOURCES,
			MIN_FAILED_HANDSHAKE_CHARGE,
		};
		use tokio::time::{Duration, Instant};

		const SOURCE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
		const STALL: Duration = LISTENER_LIMITS.handshake_timeout;

		#[test]
		fn quick_failures_block_only_in_large_numbers() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			let limit = (LISTENER_LIMITS.failed_handshake_budget.as_millis() /
				MIN_FAILED_HANDSHAKE_CHARGE.as_millis()) as usize;
			for _ in 0..limit {
				penalties.charge(SOURCE, Duration::from_millis(1), now);
			}
			assert!(!penalties.is_blocked(SOURCE, now));
			penalties.charge(SOURCE, Duration::from_millis(1), now);
			assert!(penalties.is_blocked(SOURCE, now));
		}

		#[test]
		fn failures_that_end_while_blocked_do_not_lengthen_the_block() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, now);
			// Handshakes that started before the block, from other hosts behind the same address.
			for _ in 0..8 {
				penalties.charge(SOURCE, STALL, now);
			}
			assert!(!penalties.is_blocked(SOURCE, now + LISTENER_LIMITS.first_block));
		}

		#[test]
		fn sources_never_blocked_are_forgotten_once_their_charge_drains() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			for i in 0..MAX_PENALISED_SOURCES as u32 {
				penalties.charge(IpAddr::V4(i.into()), Duration::from_millis(1), now);
			}

			let later = now + Duration::from_secs(1);
			penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, later);
			assert!(penalties.is_blocked(SOURCE, later));
			assert_eq!(penalties.0.lock().unwrap().len(), 1);
		}

		#[test]
		fn a_full_table_makes_room_for_a_new_source() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			// Charged, but neither blocked nor drained yet.
			for i in 0..MAX_PENALISED_SOURCES as u32 {
				penalties.charge(IpAddr::V4(i.into()), Duration::from_secs(1), now);
			}

			penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, now);
			assert!(penalties.is_blocked(SOURCE, now));
			assert_eq!(penalties.0.lock().unwrap().len(), MAX_PENALISED_SOURCES);
		}

		#[test]
		fn stalling_past_the_budget_blocks_for_longer_each_time() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let mut now = Instant::now();

			for expected_block in [10, 20, 40, 60, 60].map(Duration::from_secs) {
				penalties.charge(SOURCE, STALL, now);
				penalties.charge(SOURCE, STALL, now);
				assert!(!penalties.is_blocked(SOURCE, now), "exactly the budget is allowed");
				penalties.charge(SOURCE, Duration::from_millis(1), now);
				assert!(penalties.is_blocked(SOURCE, now));
				assert!(
					penalties.is_blocked(SOURCE, now + expected_block - Duration::from_millis(1))
				);
				now += expected_block;
				assert!(!penalties.is_blocked(SOURCE, now));
			}
			assert!(
				!penalties.is_blocked([192, 0, 2, 2].into(), now),
				"other sources are unaffected"
			);
		}

		#[test]
		fn the_charge_drains_over_time() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			penalties.charge(SOURCE, Duration::from_secs(9), now);
			// 100s drains 10s of charge.
			penalties.charge(SOURCE, Duration::from_secs(9), now + Duration::from_secs(100));
			assert!(!penalties.is_blocked(SOURCE, now + Duration::from_secs(100)));
		}

		#[test]
		fn blocks_are_forgotten_after_a_quiet_period() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let block = |at: Instant| {
				penalties.charge(SOURCE, LISTENER_LIMITS.failed_handshake_budget * 2, at);
				assert!(penalties.is_blocked(SOURCE, at));
				assert!(!penalties.is_blocked(SOURCE, at + LISTENER_LIMITS.first_block));
			};
			let now = Instant::now();
			block(now);
			block(now + LISTENER_LIMITS.first_block + FORGET_PENALTIES_AFTER);
		}

		#[test]
		fn the_number_of_tracked_sources_is_bounded() {
			let penalties = SourcePenalties::new(LISTENER_LIMITS);
			let now = Instant::now();
			let over_budget = LISTENER_LIMITS.failed_handshake_budget * 2;
			for i in 0..MAX_PENALISED_SOURCES as u32 {
				penalties.charge(IpAddr::V4(i.into()), over_budget, now);
			}

			// Full of sources that are still blocked: a new one isn't tracked.
			penalties.charge(SOURCE, over_budget, now);
			assert!(!penalties.is_blocked(SOURCE, now));
			assert_eq!(penalties.0.lock().unwrap().len(), MAX_PENALISED_SOURCES);

			// Once the others are forgotten, it is.
			let later = now + LISTENER_LIMITS.first_block + FORGET_PENALTIES_AFTER;
			penalties.charge(SOURCE, over_budget, later);
			assert!(penalties.is_blocked(SOURCE, later));
			assert_eq!(penalties.0.lock().unwrap().len(), 1);
		}
	}
}
