//! Minimal point-to-point TCP link between two fixed peers, e.g. over an OS-managed WireGuard
//! tunnel.
//!
//! Frames with plain `ByteVec` and tokio's read/write helpers, so peer-controlled bytes never
//! pass through `bytes` or `tokio-util` codecs.
//!
//! The client connects out with [`client::run`], so it has no listening socket. The server
//! listens with [`server::serve`]. Both sides share the framing, relay loop and socket
//! configuration below.
//!
//! The link only frames bytes: it adds no cryptography and does no verification, so inbound
//! frames are opaque, unverified bytes. Access control (WireGuard peer, firewall) and liveness
//! (TCP keepalive, `TCP_USER_TIMEOUT`) are left to the kernel.
//!
//! Wire format, both directions: u32 big-endian length, then the body. Bodies are opaque to
//! this module; any routing header is part of the body chosen by the caller.
//!
//! Delivery is best effort with no replay: frames still queued when a connection ends, or
//! enqueued while disconnected, are dropped. Callers must tolerate lost messages.
//!
//! There are no application-level rate limits or read deadlines. Memory is bounded by the two
//! channel capacities times the maximum frame size; reads wait on the inbound channel, which
//! pushes back on the peer via TCP.
//!
//! The inbound channel carries `Result<ByteVec, E>` so that it can feed a port whose wire has
//! an error type; the link itself only ever sends `Ok`.

#![forbid(unsafe_code)]

pub mod client;
pub mod server;

use std::{io, time::Duration};

use cf_core_definitions::protocol2::{Interface, Role};
use cf_core_std_protocols::{
	byte_wire::{ByteInterface, ByteVec, ByteVecError},
	port::AsyncPort,
};
use futures::{future, SinkExt, StreamExt};
use socket2::{SockRef, TcpKeepalive};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
	net::TcpStream,
	sync::mpsc,
};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::PollSender;

/// Maximum body length in either direction: 2 MiB of payload plus room for a 32-byte routing
/// header.
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024 + 32;

// Illustrative values; choose them alongside the deadlines of the protocol running on top.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const RECONNECT_DELAY: Duration = Duration::from_secs(1);
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
pub const USER_TIMEOUT: Duration = Duration::from_secs(30);

/// Applies the shared socket options, then relays until either direction ends.
pub async fn relay_tcp<E>(
	stream: TcpStream,
	outbound: &mut mpsc::Receiver<ByteVec>,
	inbound: &mpsc::Sender<Result<ByteVec, E>>,
) -> io::Result<()> {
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
async fn relay<E>(
	stream: impl AsyncRead + AsyncWrite,
	outbound: &mut mpsc::Receiver<ByteVec>,
	inbound: &mpsc::Sender<Result<ByteVec, E>>,
) -> io::Result<()> {
	let (mut reader, mut writer) = tokio::io::split(stream);

	// Reading and writing run concurrently: if a single loop blocked on a full inbound channel,
	// the consumer could block on a full outbound channel and stop draining inbound (deadlock).
	let read = async {
		while let Some(frame) = read_frame(&mut reader).await? {
			if inbound.send(Ok(frame)).await.is_err() {
				break;
			}
		}
		Ok(())
	};
	let write = async {
		while let Some(body) = outbound.recv().await {
			if body.data.len() > MAX_FRAME_BYTES {
				// The peer would reject it anyway; don't tear down the link for it.
				continue;
			}
			write_frame(&mut writer, &body.data).await?;
		}
		Ok(())
	};
	tokio::select! {
		result = read => result,
		result = write => result,
	}
}

/// Returns `None` on a clean end of stream between frames.
pub async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<ByteVec>> {
	let length = match reader.read_u32().await {
		Ok(length) => length,
		Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
		Err(error) => return Err(error),
	};
	let length = usize::try_from(length).map_err(|_| oversized())?;
	if length > MAX_FRAME_BYTES {
		// Checked before allocating anything for the body.
		return Err(oversized());
	}
	let mut frame = vec![0; length];
	reader.read_exact(&mut frame).await?;
	Ok(Some(ByteVec { data: frame }))
}

pub async fn write_frame(writer: &mut (impl AsyncWrite + Unpin), body: &[u8]) -> io::Result<()> {
	let length = u32::try_from(body.len()).map_err(|_| oversized())?;
	writer.write_all(&length.to_be_bytes()).await?;
	writer.write_all(body).await
}

pub fn oversized() -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, "frame exceeds maximum length")
}

pub fn drain(outbound: &mut mpsc::Receiver<ByteVec>) {
	while outbound.try_recv().is_ok() {}
}

/// The link's ends of an inbound and an outbound channel, each with capacity `limit`, and an
/// [`AsyncPort`] over the opposite ends.
fn byte_port<R: Role>(
	limit: usize,
) -> (
	mpsc::Sender<Result<ByteVec, ByteVecError>>,
	mpsc::Receiver<ByteVec>,
	AsyncPort<R, ByteInterface>,
)
where
	ByteInterface: Interface<R, Incoming = ByteVec, Outgoing = ByteVec>,
{
	let (inbound_sender, inbound_receiver) = mpsc::channel(limit);
	let (outbound_sender, outbound_receiver) = mpsc::channel(limit);

	let port = AsyncPort {
		incoming: Box::pin(
			ReceiverStream::new(inbound_receiver), /* .map(|frame: Result<ByteVec,
			                                        * ByteVecError>| frame.map(|data| ByteVec {
			                                        * data })), */
		),
		outgoing: Box::pin(
			PollSender::new(outbound_sender)
				.sink_map_err(|_| ByteVecError::Closed)
				.with(|wire: ByteVec| future::ready(Ok::<_, ByteVecError>(wire))),
		),
	};

	(inbound_sender, outbound_receiver, port)
}
