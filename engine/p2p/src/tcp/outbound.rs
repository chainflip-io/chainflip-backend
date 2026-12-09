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

use cf_utilities::metrics::{
	P2P_MSG_DROPPED, P2P_MSG_SENT, P2P_RECONNECT_PEERS, P2P_SEND_DURATION,
};
use tokio::{io::AsyncReadExt, sync::mpsc::UnboundedReceiver, time::Instant};
use tracing::{debug, warn};

use super::{
	connection::{close_once_read, connect_to_peer, write_message, LocalIdentity, OutgoingStream},
	PeerInfo,
};
use crate::{dial::record_dial, message::MAX_MESSAGE_SIZE, tls::cert::unix_now, Transport};

/// The first wait before reconnecting to a peer we failed to reach. Each further failure doubles
/// it, up to [`RECONNECT_INTERVAL_MAX`].
pub const RECONNECT_INTERVAL: Duration = Duration::from_millis(250);
pub const RECONNECT_INTERVAL_MAX: Duration = Duration::from_secs(30);

/// How many messages to hold for a peer while we aren't connected to it, and how many bytes of
/// them in any case. Past either, the oldest are dropped: the newest are the ones a ceremony still
/// in progress needs, and a peer we can't reach shouldn't get a backlog of stale messages ahead of
/// them once we can.
pub const MAX_PENDING_MESSAGES: usize = 64;
pub const SEND_QUEUE_BYTES: usize = 16 * MAX_MESSAGE_SIZE;

#[derive(Clone, Copy)]
pub(super) struct PeerLimits {
	/// How long a peer may go without a message from us before its connection is closed, and
	/// anything still queued for it dropped.
	pub max_inactivity: Duration,
	/// How long a single message may take to send before the connection is given up on, and how
	/// long a closing connection is given for the peer to read what was sent on it.
	pub send_timeout: Duration,
	/// How long before the delegation we presented on a connection expires we stop sending on
	/// it, and dial again. The peer drops what arrives after the expiry by its own clock, so
	/// this is also the clock difference we tolerate.
	pub retire_margin: Duration,
}

pub(super) const PEER_LIMITS: PeerLimits = PeerLimits {
	max_inactivity: Duration::from_secs(60 * 60),
	send_timeout: Duration::from_secs(20),
	retire_margin: Duration::from_secs(60 * 60),
};

pub(super) enum PeerCommand {
	Send(Vec<u8>),
	/// Stop, counting anything still queued as dropped for this reason.
	Stop(&'static str),
}

struct Outbound {
	payload: Vec<u8>,
	/// When it was queued, kept across a retry.
	queued_at: Instant,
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

/// The messages waiting to be sent to the peer, and the commands that bring them.
struct Queue {
	commands: UnboundedReceiver<PeerCommand>,
	messages: VecDeque<Outbound>,
	bytes: usize,
	last_activity: Instant,
}

impl Queue {
	/// Run `future` to completion, queueing any messages that arrive meanwhile. `connected` says
	/// which limit applies to them.
	async fn handling_commands<F: Future>(
		&mut self,
		connected: bool,
		future: F,
	) -> Result<F::Output, Stopped> {
		tokio::pin!(future);
		loop {
			tokio::select! {
				biased;
				command = self.commands.recv() => self.on_command(command, connected)?,
				output = &mut future => return Ok(output),
			}
		}
	}

	fn on_command(&mut self, command: Option<PeerCommand>, connected: bool) -> Result<(), Stopped> {
		match command {
			// Refused here: failing to send it would take down a healthy connection.
			Some(PeerCommand::Send(payload)) if payload.len() > MAX_MESSAGE_SIZE => {
				warn!("Dropping a {} byte message: too large", payload.len());
				P2P_MSG_DROPPED.inc(&["too_large"]);
				Ok(())
			},
			Some(PeerCommand::Send(payload)) => {
				self.last_activity = Instant::now();
				self.bytes += payload.len();
				self.messages.push_back(Outbound {
					payload,
					queued_at: Instant::now(),
					retried: false,
				});
				self.trim(connected);
				Ok(())
			},
			Some(PeerCommand::Stop(reason)) => Err(Stopped(Some(reason))),
			None => Err(Stopped(None)),
		}
	}

	/// Drop the oldest messages past the queue's limit. A message is always accepted into an empty
	/// queue, so no message is too large to send.
	fn trim(&mut self, connected: bool) {
		let (label, over_limit): (_, fn(&Self) -> bool) = if connected {
			("send_queue_full", |queue| queue.bytes > SEND_QUEUE_BYTES)
		} else {
			("pending_queue_full", |queue| {
				queue.messages.len() > MAX_PENDING_MESSAGES || queue.bytes > SEND_QUEUE_BYTES
			})
		};
		let mut dropped = 0;
		while over_limit(self) && self.messages.len() > 1 {
			self.pop_front();
			P2P_MSG_DROPPED.inc(&[label]);
			dropped += 1;
		}
		if dropped > 0 {
			warn!("Dropped {dropped} queued message(s): queue full");
		}
	}

	fn pop_front(&mut self) -> Outbound {
		let outbound = self.messages.pop_front().expect("only called with a non-empty queue");
		self.bytes -= outbound.payload.len();
		outbound
	}

	fn push_front(&mut self, outbound: Outbound) {
		self.bytes += outbound.payload.len();
		self.messages.push_front(outbound);
	}

	fn drop_all(&mut self, reason: &str) {
		for _ in self.messages.drain(..) {
			P2P_MSG_DROPPED.inc(&[reason]);
		}
		self.bytes = 0;
	}
}

pub(super) struct PeerTask {
	local_identity: LocalIdentity,
	peer: PeerInfo,
	queue: Queue,
	connection: Option<OutgoingStream>,
	/// When to stop sending on `connection`, in seconds since the Unix epoch: once either
	/// side's delegation is about to expire. Both were current when it was dialled.
	retire_at: u64,
	backoff: Option<Backoff>,
	limits: PeerLimits,
}

impl PeerTask {
	pub(super) async fn run(
		local_identity: LocalIdentity,
		peer: PeerInfo,
		commands: UnboundedReceiver<PeerCommand>,
		limits: PeerLimits,
	) {
		let mut task = PeerTask {
			local_identity,
			peer,
			queue: Queue {
				commands,
				messages: Default::default(),
				bytes: 0,
				last_activity: Instant::now(),
			},
			connection: None,
			retire_at: 0,
			backoff: None,
			limits,
		};
		let stopped = loop {
			if let Err(stopped) = task.step().await {
				break stopped;
			}
		};
		if let Stopped(Some(reason)) = stopped {
			task.queue.drop_all(reason);
		}
	}

	async fn step(&mut self) -> Result<(), Stopped> {
		if self.queue.messages.is_empty() {
			return self.wait_for_messages().await;
		}
		if self.queue.last_activity.elapsed() > self.limits.max_inactivity {
			// Only reachable if the peer has been unreachable all along.
			debug!("Dropping messages to {}: unreachable for too long", self.peer.account_id);
			self.queue.drop_all("inactive");
			self.backoff = None;
			return Ok(());
		}
		// Only a connection that is being reused is retired, so each one carries at least one
		// message however little time its delegations had left.
		if unix_now() >= self.retire_at {
			if let Some(connection) = self.connection.take() {
				debug!("Redialling {}: a delegation is about to expire", self.peer.account_id);
				self.queue
					.handling_commands(true, close_once_read(connection, self.limits.send_timeout))
					.await?;
			}
		}
		if self.connection.is_none() && !self.connect().await? {
			return Ok(());
		}
		self.send_next().await
	}

	/// With nothing to send, wait for a message, letting go of the connection if the peer closes
	/// it or goes quiet. A connection is only re-established once there is something to send.
	async fn wait_for_messages(&mut self) -> Result<(), Stopped> {
		let Some(connection) = self.connection.as_mut() else {
			let command = self.queue.commands.recv().await;
			return self.queue.on_command(command, false);
		};
		// The peer never writes to a connection we dialled, so any read ends it.
		let mut byte = [0u8; 1];
		let idle = tokio::select! {
			command = self.queue.commands.recv() => return self.queue.on_command(command, true),
			read = connection.read(&mut byte) => {
				debug!("Connection to {} closed: {read:?}", self.peer.account_id);
				false
			},
			_ = tokio::time::sleep_until(self.queue.last_activity + self.limits.max_inactivity) => true,
		};
		if let Some(connection) = self.connection.take() {
			if idle {
				debug!("Closing the connection to {}: inactive", self.peer.account_id);
				self.queue
					.handling_commands(false, close_once_read(connection, self.limits.send_timeout))
					.await?;
			}
		}
		Ok(())
	}

	/// Wait out any backoff and dial the peer. Returns whether we are now connected.
	async fn connect(&mut self) -> Result<bool, Stopped> {
		if let Some(Backoff(delay)) = self.backoff {
			debug!("Will reconnect to {} in {delay:?}", self.peer.account_id);
			self.queue.handling_commands(false, tokio::time::sleep(delay)).await?;
		}
		let configs = self.local_identity.current();
		let started = Instant::now();
		let dialled = self
			.queue
			.handling_commands(false, connect_to_peer(configs.client, &self.peer))
			.await?;
		record_dial(Transport::Tcp, started.elapsed(), &dialled);
		match dialled {
			Ok((connection, peer_not_after)) => {
				self.backoff = None;
				// The peer judges our delegation by its clock, hence the margin. We judge the
				// peer's by our own.
				self.retire_at = configs
					.not_after
					.saturating_sub(self.limits.retire_margin.as_secs())
					.min(peer_not_after);
				self.connection = Some(connection);
				Ok(true)
			},
			Err(e) => {
				warn!("Failed to connect to {}: {e}", self.peer.account_id);
				// Keep what is queued for the next attempt: a peer that is briefly unreachable
				// should still get the messages of a ceremony that outlasts the gap.
				match &mut self.backoff {
					Some(backoff) => backoff.increase(),
					None => self.backoff = Some(Backoff::new()),
				}
				Ok(false)
			},
		}
	}

	async fn send_next(&mut self) -> Result<(), Stopped> {
		let outbound = self.queue.pop_front();
		let send_timeout = self.limits.send_timeout;
		let connection = self.connection.as_mut().expect("connected before sending");
		let sent = match self
			.queue
			.handling_commands(
				true,
				tokio::time::timeout(send_timeout, write_message(connection, &outbound.payload)),
			)
			.await
		{
			Ok(sent) => sent,
			Err(stopped) => {
				self.queue.push_front(outbound);
				return Err(stopped);
			},
		};
		let error = match sent {
			Ok(Ok(())) => {
				P2P_MSG_SENT.inc();
				P2P_SEND_DURATION.observe(&[Transport::Tcp.label()], outbound.queued_at.elapsed());
				return Ok(());
			},
			Ok(Err(e)) => e,
			Err(_) => anyhow::anyhow!("timed out after {send_timeout:?}"),
		};
		warn!("Failed to send a message to {}: {error}", self.peer.account_id);
		// Retry on a fresh connection, which is dialled straight away since the last attempt
		// succeeded. A message that fails twice is dropped, so a peer that accepts connections but
		// not messages can't keep us retrying forever.
		self.connection = None;
		if outbound.retried {
			P2P_MSG_DROPPED.inc(&["retry_failed"]);
		} else {
			self.queue.push_front(Outbound { retried: true, ..outbound });
		}
		self.queue.trim(false);
		Ok(())
	}
}
