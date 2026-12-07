//! Minimal signer-initiated TCP link to the engine, e.g. over an OS-managed WireGuard tunnel.
//!
//! The link only frames bytes. Ceremony messages are already signed (and sealed where
//! required) by the signer, so the transport adds no cryptography and does no verification:
//! inbound frames are opaque, unverified bytes for the signer's verification stage.
//! Access control (WireGuard peer, firewall) and liveness (TCP keepalive, `TCP_USER_TIMEOUT`)
//! are left to the kernel.
//!
//! Wire format, both directions: u32 big-endian length, then the body.
//! - signer -> engine: [recipient:32, protected envelope...]
//! - engine -> signer: [protected envelope...]
//!
//! The recipient is a routing hint for the engine; the signed audience is authoritative.
//!
//! Delivery is best effort with no replay: frames still queued when a connection ends, or
//! enqueued while disconnected, are dropped. Lost messages make ceremonies fail under their
//! existing deadlines. Never regenerate signing material because the connection changed.
//!
//! The engine is the only peer, and it can always stop forwarding, so there are no
//! application-level rate limits or read deadlines: they would only protect availability the
//! engine controls anyway. Memory is bounded by the two channel capacities times the maximum
//! frame size; reads wait on the inbound channel, which pushes back on the engine via TCP.
//!
//! Run: cargo test --offline --manifest-path
//! engine-signer-bin/examples/transport-simple/Cargo.toml

#![forbid(unsafe_code)]

use std::{io, net::SocketAddr, time::Duration};

use bytes::{BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use socket2::{SockRef, TcpKeepalive};
use tokio::{
	io::{AsyncRead, AsyncWrite},
	net::TcpStream,
	sync::mpsc,
	time::{sleep, timeout},
};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

/// Matches the engine's current 2 MiB ZMQ message limit.
pub const MAX_ENVELOPE_BYTES: usize = 2 * 1024 * 1024;
const RECIPIENT_BYTES: usize = 32;

// Illustrative values; choose them alongside ceremony stage deadlines.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
const USER_TIMEOUT: Duration = Duration::from_secs(30);

/// An already signed/sealed envelope produced by the signer's protection layer.
pub struct Outgoing {
	pub recipient: [u8; RECIPIENT_BYTES],
	pub envelope: Bytes,
}

/// Runs until the inbound receiver is dropped. The engine address must be a fixed, protected
/// endpoint: `connect` cannot prove that the route actually traverses WireGuard.
pub async fn run(
	engine: SocketAddr,
	mut outbound: mpsc::Receiver<Outgoing>,
	inbound: mpsc::Sender<Bytes>,
) {
	while !inbound.is_closed() {
		// Drop anything queued for the previous connection or while disconnected.
		while outbound.try_recv().is_ok() {}
		if let Err(_error) = connection(engine, &mut outbound, &inbound).await {
			// Log/metric hook: the link is down.
		}
		sleep(RECONNECT_DELAY).await;
	}
}

async fn connection(
	engine: SocketAddr,
	outbound: &mut mpsc::Receiver<Outgoing>,
	inbound: &mpsc::Sender<Bytes>,
) -> io::Result<()> {
	let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(engine)).await??;
	stream.set_nodelay(true)?;
	let socket = SockRef::from(&stream);
	socket.set_tcp_keepalive(
		&TcpKeepalive::new().with_time(KEEPALIVE_IDLE).with_interval(KEEPALIVE_INTERVAL),
	)?;
	// Also fails writes that stay unacknowledged, which keepalive alone does not cover.
	#[cfg(target_os = "linux")]
	socket.set_tcp_user_timeout(Some(USER_TIMEOUT))?;
	#[cfg(not(target_os = "linux"))]
	let _ = USER_TIMEOUT;
	relay(stream, outbound, inbound).await
}

/// Returns when either direction ends; dropping the stream closes the connection.
async fn relay(
	stream: impl AsyncRead + AsyncWrite,
	outbound: &mut mpsc::Receiver<Outgoing>,
	inbound: &mpsc::Sender<Bytes>,
) -> io::Result<()> {
	let (r, w) = tokio::io::split(stream);
	let mut reader = FramedRead::new(r, codec());
	let mut writer = FramedWrite::new(w, codec());

	// Reading and writing run concurrently: if a single loop blocked on a full inbound channel,
	// the manager could block on a full outbound channel and stop draining inbound (deadlock).
	let read = async {
		while let Some(frame) = reader.next().await {
			if inbound.send(frame?.freeze()).await.is_err() {
				break;
			}
		}
		Ok(())
	};
	let write = async {
		while let Some(Outgoing { recipient, envelope }) = outbound.recv().await {
			if envelope.len() > MAX_ENVELOPE_BYTES {
				// The engine would reject it anyway; don't tear down the link for it.
				continue;
			}
			let mut frame = BytesMut::with_capacity(RECIPIENT_BYTES + envelope.len());
			frame.put_slice(&recipient);
			frame.put_slice(&envelope);
			writer.send(frame.freeze()).await?;
		}
		Ok(())
	};
	tokio::select! {
		result = read => result,
		result = write => result,
	}
}

fn codec() -> LengthDelimitedCodec {
	// Oversized length prefixes are rejected before the body is buffered.
	LengthDelimitedCodec::builder()
		.big_endian()
		.length_field_type::<u32>()
		.max_frame_length(MAX_ENVELOPE_BYTES + RECIPIENT_BYTES)
		.new_codec()
}
