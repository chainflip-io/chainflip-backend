use std::{io, net::SocketAddr, time::Duration};

use socket2::{SockRef, TcpKeepalive};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
	net::TcpStream,
	sync::mpsc,
	time::{sleep, timeout},
};

use crate::engine_signer_connection::engine_signer_protocol_v1::ByteWireError;

/// Maximum body length in either direction: the engine's current 2 MiB ZMQ message limit, plus
/// room for a 32-byte routing header.
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024 + 32;

// Illustrative values; choose them alongside ceremony stage deadlines.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const RECONNECT_DELAY: Duration = Duration::from_secs(1);
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
pub const USER_TIMEOUT: Duration = Duration::from_secs(30);

pub type CodedReceiveError = ByteWireError;

/// Applies the shared socket options, then relays until either direction ends.
pub async fn relay_tcp(
	stream: TcpStream,
	outbound: &mut mpsc::Receiver<Vec<u8>>,
	inbound: &mpsc::Sender<Result<Vec<u8>, CodedReceiveError>>,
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
async fn relay(
	stream: impl AsyncRead + AsyncWrite,
	outbound: &mut mpsc::Receiver<Vec<u8>>,
	inbound: &mpsc::Sender<Result<Vec<u8>, CodedReceiveError>>,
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
			if body.len() > MAX_FRAME_BYTES {
				// The peer would reject it anyway; don't tear down the link for it.
				continue;
			}
			write_frame(&mut writer, &body).await?;
		}
		Ok(())
	};
	tokio::select! {
		result = read => result,
		result = write => result,
	}
}

/// Returns `None` on a clean end of stream between frames.
pub async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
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
	Ok(Some(frame))
}

pub async fn write_frame(writer: &mut (impl AsyncWrite + Unpin), body: &[u8]) -> io::Result<()> {
	let length = u32::try_from(body.len()).map_err(|_| oversized())?;
	writer.write_all(&length.to_be_bytes()).await?;
	writer.write_all(body).await
}

pub fn oversized() -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, "frame exceeds maximum length")
}

pub fn drain(outbound: &mut mpsc::Receiver<Vec<u8>>) {
	while outbound.try_recv().is_ok() {}
}
