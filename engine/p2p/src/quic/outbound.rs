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

//! The task that delivers our messages to one peer.
//!
//! Each admitted peer gets its own task, which owns the outgoing connection to it: it queues
//! messages, dials on demand, backs off after a failed attempt, sends in order, and closes the
//! connection once the peer has been idle for a while. Nothing it does can hold up messages to
//! other peers, and nothing about one peer's connection lives anywhere else.

use std::{collections::VecDeque, future::Future, time::Duration};

use cf_utilities::metrics::{P2P_MSG_DROPPED, P2P_MSG_SENT, P2P_RECONNECT_PEERS};
use quinn::{Connection, Endpoint};
use tokio::{sync::mpsc::UnboundedReceiver, time::Instant};
use tracing::{debug, warn};

use super::{
	connection::{connect_to_peer, send_message},
	PeerInfo,
};

/// The first wait before reconnecting to a peer we failed to reach. Each further failure doubles
/// it, up to [`RECONNECT_INTERVAL_MAX`].
pub const RECONNECT_INTERVAL: Duration = Duration::from_millis(250);
pub const RECONNECT_INTERVAL_MAX: Duration = Duration::from_secs(30);

/// How many messages to hold for a peer while we aren't connected to it, and how many bytes of
/// them in any case. Past either, the oldest are dropped: the newest are the ones a ceremony still
/// in progress needs, and a peer we can't reach shouldn't get a backlog of stale messages ahead of
/// them once we can.
pub const MAX_PENDING_MESSAGES: usize = 64;
pub const SEND_QUEUE_BYTES: usize = 16 * super::connection::MAX_MESSAGE_SIZE;

#[derive(Clone, Copy)]
pub(super) struct PeerLimits {
	/// How long a peer may go without a message from us before its connection is closed, and
	/// anything still queued for it dropped.
	pub max_inactivity: Duration,
	/// How long a single message may take to send before the connection is given up on.
	pub send_timeout: Duration,
}

pub(super) const PEER_LIMITS: PeerLimits = PeerLimits {
	max_inactivity: Duration::from_secs(60 * 60),
	send_timeout: Duration::from_secs(20),
};

pub(super) enum PeerCommand {
	Send(Vec<u8>),
	/// Stop, counting anything still queued as dropped for this reason.
	Stop(&'static str),
}

struct Outbound {
	payload: Vec<u8>,
	/// Whether a connection already failed while sending this message. Each message gets one
	/// retry on a fresh connection.
	retried: bool,
}

/// The task was told to stop, with the reason to count unsent messages under, or the control loop
/// has gone away (the transport is shutting down).
struct Stopped(Option<&'static str>);

/// The wait before the next connection attempt. A peer is counted in the reconnect gauge while it
/// has one.
struct Backoff(Duration);

impl Backoff {
	fn new() -> Self {
		P2P_RECONNECT_PEERS.inc();
		Backoff(RECONNECT_INTERVAL)
	}

	fn increase(&mut self) {
		self.0 = std::cmp::min(self.0 * 2, RECONNECT_INTERVAL_MAX);
	}
}

impl Drop for Backoff {
	fn drop(&mut self) {
		P2P_RECONNECT_PEERS.dec();
	}
}

pub(super) struct PeerTask {
	endpoint: Endpoint,
	peer: PeerInfo,
	commands: UnboundedReceiver<PeerCommand>,
	queue: VecDeque<Outbound>,
	queued_bytes: usize,
	connection: Option<Connection>,
	backoff: Option<Backoff>,
	last_activity: Instant,
	limits: PeerLimits,
}

impl PeerTask {
	pub(super) async fn run(
		endpoint: Endpoint,
		peer: PeerInfo,
		commands: UnboundedReceiver<PeerCommand>,
		limits: PeerLimits,
	) {
		let mut task = PeerTask {
			endpoint,
			peer,
			commands,
			queue: Default::default(),
			queued_bytes: 0,
			connection: None,
			backoff: None,
			last_activity: Instant::now(),
			limits,
		};
		let stopped = loop {
			if let Err(stopped) = task.step().await {
				break stopped;
			}
		};
		task.stop(stopped);
	}

	async fn step(&mut self) -> Result<(), Stopped> {
		if self.queue.is_empty() {
			return self.wait_for_messages().await;
		}
		if self.last_activity.elapsed() > self.limits.max_inactivity {
			// Only reachable if the peer has been unreachable all along.
			debug!("Dropping messages to {}: unreachable for too long", self.peer.account_id);
			self.drop_queue("inactive");
			self.backoff = None;
			return Ok(());
		}
		let connection = match self.connection.clone() {
			Some(connection) => connection,
			None => match self.connect().await? {
				Some(connection) => connection,
				None => return Ok(()),
			},
		};
		self.send_next(connection).await
	}

	/// With nothing to send, wait for a message, letting go of the connection if it closes or the
	/// peer goes quiet. A connection is only re-established once there is something to send.
	async fn wait_for_messages(&mut self) -> Result<(), Stopped> {
		let Some(connection) = self.connection.clone() else {
			let command = self.commands.recv().await;
			return self.on_command(command);
		};
		tokio::select! {
			command = self.commands.recv() => self.on_command(command),
			reason = connection.closed() => {
				debug!("Connection to {} closed: {reason}", self.peer.account_id);
				self.connection = None;
				Ok(())
			},
			_ = tokio::time::sleep_until(self.last_activity + self.limits.max_inactivity) => {
				debug!("Closing the connection to {}: inactive", self.peer.account_id);
				connection.close(0u32.into(), b"inactive");
				self.connection = None;
				Ok(())
			},
		}
	}

	/// Wait out any backoff and dial the peer. Returns `None` if the attempt failed.
	async fn connect(&mut self) -> Result<Option<Connection>, Stopped> {
		if let Some(Backoff(delay)) = self.backoff {
			debug!("Will reconnect to {} in {delay:?}", self.peer.account_id);
			self.handling_commands(tokio::time::sleep(delay)).await?;
		}
		let (endpoint, peer) = (self.endpoint.clone(), self.peer.clone());
		match self
			.handling_commands(async move { connect_to_peer(&endpoint, &peer).await })
			.await?
		{
			Ok(connection) => {
				self.backoff = None;
				self.connection = Some(connection.clone());
				Ok(Some(connection))
			},
			Err(e) => {
				warn!("Failed to connect to {}: {e}", self.peer.account_id);
				// Keep what is queued for the next attempt: a peer that is briefly unreachable
				// should still get the messages of a ceremony that outlasts the gap.
				match &mut self.backoff {
					Some(backoff) => backoff.increase(),
					None => self.backoff = Some(Backoff::new()),
				}
				Ok(None)
			},
		}
	}

	async fn send_next(&mut self, connection: Connection) -> Result<(), Stopped> {
		let outbound = self.pop_front();
		let send_timeout = self.limits.send_timeout;
		let sent = match self
			.handling_commands(tokio::time::timeout(
				send_timeout,
				send_message(&connection, &outbound.payload),
			))
			.await
		{
			Ok(sent) => sent,
			Err(stopped) => {
				self.push_front(outbound);
				return Err(stopped);
			},
		};
		let error = match sent {
			Ok(Ok(())) => {
				P2P_MSG_SENT.inc();
				return Ok(());
			},
			Ok(Err(e)) => e,
			Err(_) => anyhow::anyhow!("timed out after {send_timeout:?}"),
		};
		warn!("Failed to send a message to {}: {error}", self.peer.account_id);
		// Retry on a fresh connection, which is dialled straight away since the last attempt
		// succeeded. A message that fails twice is dropped, so a peer that accepts connections but
		// not messages can't keep us retrying forever.
		connection.close(0u32.into(), b"send failed");
		self.connection = None;
		if outbound.retried {
			P2P_MSG_DROPPED.inc(&["retry_failed"]);
		} else {
			self.push_front(Outbound { retried: true, ..outbound });
		}
		self.trim_queue();
		Ok(())
	}

	/// Run `future` to completion, queueing any messages that arrive meanwhile.
	async fn handling_commands<F: Future>(&mut self, future: F) -> Result<F::Output, Stopped> {
		tokio::pin!(future);
		loop {
			tokio::select! {
				biased;
				command = self.commands.recv() => self.on_command(command)?,
				output = &mut future => return Ok(output),
			}
		}
	}

	fn on_command(&mut self, command: Option<PeerCommand>) -> Result<(), Stopped> {
		match command {
			Some(PeerCommand::Send(payload)) => {
				self.enqueue(payload);
				Ok(())
			},
			Some(PeerCommand::Stop(reason)) => Err(Stopped(Some(reason))),
			None => Err(Stopped(None)),
		}
	}

	fn enqueue(&mut self, payload: Vec<u8>) {
		// Refused here: failing to send it would take down a healthy connection.
		if payload.len() > super::connection::MAX_MESSAGE_SIZE {
			warn!(
				"Dropping a {} byte message to {}: too large",
				payload.len(),
				self.peer.account_id
			);
			P2P_MSG_DROPPED.inc(&["too_large"]);
			return;
		}
		self.last_activity = Instant::now();
		self.queued_bytes += payload.len();
		self.queue.push_back(Outbound { payload, retried: false });
		self.trim_queue();
	}

	/// Drop the oldest messages past the queue's limit. A message is always accepted into an empty
	/// queue, so no message is too large to send.
	fn trim_queue(&mut self) {
		let (label, over_limit): (_, fn(&Self) -> bool) = if self.connection.is_some() {
			("send_queue_full", |task| task.queued_bytes > SEND_QUEUE_BYTES)
		} else {
			("pending_queue_full", |task| {
				task.queue.len() > MAX_PENDING_MESSAGES || task.queued_bytes > SEND_QUEUE_BYTES
			})
		};
		let mut dropped = 0;
		while over_limit(self) && self.queue.len() > 1 {
			self.pop_front();
			P2P_MSG_DROPPED.inc(&[label]);
			dropped += 1;
		}
		if dropped > 0 {
			warn!("Dropped {dropped} queued message(s) to {}: queue full", self.peer.account_id);
		}
	}

	fn pop_front(&mut self) -> Outbound {
		let outbound = self.queue.pop_front().expect("only called with a non-empty queue");
		self.queued_bytes -= outbound.payload.len();
		outbound
	}

	fn push_front(&mut self, outbound: Outbound) {
		self.queued_bytes += outbound.payload.len();
		self.queue.push_front(outbound);
	}

	fn drop_queue(&mut self, reason: &str) {
		for _ in self.queue.drain(..) {
			P2P_MSG_DROPPED.inc(&[reason]);
		}
		self.queued_bytes = 0;
	}

	fn stop(mut self, Stopped(reason): Stopped) {
		if let Some(reason) = reason {
			self.drop_queue(reason);
		}
		if let Some(connection) = self.connection {
			connection.close(0u32.into(), b"peer task stopped");
		}
	}
}
