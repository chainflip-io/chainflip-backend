//! Minimal TCP link between a signer and its engine, e.g. over an OS-managed WireGuard tunnel.
//!
//! Variant of `transport-simple` that frames with plain `Vec<u8>` and tokio's read/write
//! helpers, so engine-controlled bytes never pass through `bytes` or `tokio-util` codecs.
//!
//! The signer connects out with [`run`], so it has no listening socket. The engine listens
//! with [`server::serve`]. Both sides share the framing, relay loop and socket configuration
//! below.
//!
//! The link only frames bytes. Ceremony messages are already signed (and sealed where
//! required) by the signer, so the transport adds no cryptography and does no verification:
//! inbound frames are opaque, unverified bytes for the signer's verification stage.
//! Access control (WireGuard peer, firewall) and liveness (TCP keepalive, `TCP_USER_TIMEOUT`)
//! are left to the kernel.
//!
//! Wire format, both directions: u32 big-endian length, then the body. Bodies are opaque to
//! this module; any routing header for the engine (e.g. a recipient hint, which the signed
//! audience overrides) is part of the body chosen by the caller.
//!
//! Delivery is best effort with no replay: frames still queued when a connection ends, or
//! enqueued while disconnected, are dropped. Lost messages make ceremonies fail under their
//! existing deadlines. Never regenerate signing material because the connection changed.
//!
//! The engine is the only peer, and it can always stop forwarding, so there are no
//! application-level rate limits or read deadlines: they would only protect availability the
//! engine controls anyway. Memory is bounded by the two channel capacities times the maximum
//! frame size; reads wait on the inbound channel, which pushes back on the peer via TCP.

#![forbid(unsafe_code)]

use std::{io, net::SocketAddr, time::Duration};

use socket2::{SockRef, TcpKeepalive};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
	net::TcpStream,
	sync::mpsc,
	time::{sleep, timeout},
};

use crate::engine_signer_connection::common::{
	drain, relay_tcp, CodedReceiveError, CONNECT_TIMEOUT, RECONNECT_DELAY,
};

/// Signer side. Sends each `outbound` body as one frame and delivers each received frame's
/// body to `inbound`. Runs until the inbound receiver is dropped. The engine address must be a
/// fixed, protected endpoint: `connect` cannot prove that the route actually traverses
/// WireGuard.
pub async fn run(
	engine: SocketAddr,
	mut outbound: mpsc::Receiver<Vec<u8>>,
	inbound: &mpsc::Sender<Result<Vec<u8>, CodedReceiveError>>,
) {
	while !inbound.is_closed() {
		// Drop anything queued for the previous connection or while disconnected.
		drain(&mut outbound);
		if let Err(_error) = connection(engine, &mut outbound, &inbound).await {
			// Log/metric hook: the link is down.
		}
		sleep(RECONNECT_DELAY).await;
	}
}

async fn connection(
	engine: SocketAddr,
	outbound: &mut mpsc::Receiver<Vec<u8>>,
	inbound: &mpsc::Sender<Result<Vec<u8>, CodedReceiveError>>,
) -> io::Result<()> {
	let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(engine)).await??;
	relay_tcp(stream, outbound, inbound).await
}
