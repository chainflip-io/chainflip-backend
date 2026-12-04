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

//! Generic P2P networking layer.
//!
//! This crate provides protocol-agnostic peer-to-peer messaging infrastructure.
//! It handles:
//! - Peer discovery and connection management
//! - Encrypted communication using X25519 (ZMQ) or TLS 1.3 with Ed25519 (QUIC)
//!
//! Payloads are opaque: framing and routing them for multisig is the engine's job.

// Transport modules
pub mod quic;
pub mod zmq;

// Shared modules
pub mod admission;
pub mod fair_channel;
pub mod message;
pub mod peer;

// Re-export commonly used types
pub use admission::{PeerAdmission, PeerSet};
pub use fair_channel::{FairReceiver, FairSender};
pub use message::{AccountId, OutgoingMessage};
pub use peer::{PeerInfo, PeerUpdate};

/// Per-peer in-flight message limit for the incoming-path channels between the
/// listening thread, the control loop and the muxer. These stages have fast
/// consumers and stay near-empty in normal operation (~1 message per peer), so
/// this allowance comfortably absorbs bursts from concurrent ceremonies while
/// ensuring a single flooding peer can only ever fill its own slots and never
/// crowd out honest peers. Messages over the limit are dropped rather than
/// blocking.
pub const INCOMING_MESSAGE_PER_PEER_LIMIT: usize = 100;

/// Our node's P2P key: the Ed25519 key it registers on the State Chain. Transports derive any
/// other key material they need from it.
pub struct P2PKey {
	pub signing_key: ed25519_dalek::SigningKey,
}

impl P2PKey {
	pub fn new(ed25519_secret_key: &ed25519_dalek::SecretKey) -> Self {
		P2PKey { signing_key: ed25519_dalek::SigningKey::from_bytes(ed25519_secret_key) }
	}
}
