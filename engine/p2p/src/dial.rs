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

//! How dialling a peer went, for the metrics that compare the transports.

use std::time::Duration;

use cf_utilities::metrics::{P2P_DIALS, P2P_DIAL_DURATION};

use crate::Transport;

/// Where an attempt to connect to a peer failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialFailure {
	/// It took too long, wherever it got to.
	Timeout,
	/// The peer's host refused the connection: nothing listens on its port.
	Refused,
	/// The connection couldn't be made for another reason, before any handshake.
	Connect,
	/// The TLS handshake failed, including the peer's certificate being refused.
	Handshake,
	/// The peer's certificate was accepted in the handshake, but doesn't identify it afterwards.
	Identity,
	/// The peer didn't accept us once the handshake was done.
	NotAccepted,
}

impl DialFailure {
	fn label(self) -> &'static str {
		match self {
			DialFailure::Timeout => "timeout",
			DialFailure::Refused => "refused",
			DialFailure::Connect => "connect",
			DialFailure::Handshake => "handshake",
			DialFailure::Identity => "identity",
			DialFailure::NotAccepted => "not_accepted",
		}
	}
}

#[derive(Debug)]
pub struct DialError {
	pub failure: DialFailure,
	pub error: anyhow::Error,
}

impl DialError {
	pub fn new(failure: DialFailure, error: impl Into<anyhow::Error>) -> Self {
		DialError { failure, error: error.into() }
	}
}

impl std::fmt::Display for DialError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.error)
	}
}

impl std::error::Error for DialError {}

/// Count a dial by how it ended, and time it if it succeeded.
pub fn record_dial<T>(transport: Transport, took: Duration, result: &Result<T, DialError>) {
	let outcome = match result {
		Ok(_) => {
			P2P_DIAL_DURATION.observe(&[transport.label()], took);
			"success"
		},
		Err(e) => e.failure.label(),
	};
	P2P_DIALS.inc(&[transport.label(), outcome]);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn dials_are_counted_by_outcome_and_successes_timed() {
		let dials = |outcome| P2P_DIALS.prom_metric.with_label_values(&["tcp", outcome]).get();
		let timed = || P2P_DIAL_DURATION.prom_metric.with_label_values(&["tcp"]).get_sample_count();
		// Other tests dial too, so only increases are checked.
		let (refused, succeeded, timed_before) = (dials("refused"), dials("success"), timed());

		record_dial::<()>(
			Transport::Tcp,
			Duration::from_millis(5),
			&Err(DialError::new(DialFailure::Refused, anyhow::anyhow!("refused"))),
		);
		assert!(dials("refused") > refused);
		record_dial(Transport::Tcp, Duration::from_millis(5), &Ok(()));
		assert!(dials("success") > succeeded);
		assert!(timed() > timed_before);
	}
}
