//! Engine side of the link: listens for its signer's outbound connection.
//!
//! Only the configured signer address is accepted. This is a cheap check on top of the
//! WireGuard peer and firewall configuration, not a replacement for them.
//!
//! At most one connection is active. A newer connection from the signer replaces the current
//! one: the signer only reconnects after it has given up on the old connection, which may
//! still look alive here until keepalive notices.

use std::{net::IpAddr, time::Duration};

use tokio::{
	net::{TcpListener, TcpStream},
	sync::mpsc,
	time::sleep,
};

use crate::engine_signer_connection::common::CodedReceiveError;

use super::common::{drain, relay_tcp};

// Avoid spinning when accept fails persistently, e.g. because file descriptors ran out.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Sends each `outbound` body to the signer as one frame and delivers each received frame's
/// body to `inbound`. Runs until the inbound receiver is dropped. Bind `listener` to the
/// engine's WireGuard address.
pub async fn serve(
	listener: TcpListener,
	signer: IpAddr,
	mut outbound: mpsc::Receiver<Vec<u8>>,
	inbound: mpsc::Sender<Result<Vec<u8>, CodedReceiveError>>,
) {
	let mut next = None;
	loop {
		let stream = match next.take() {
			Some(stream) => stream,
			None => tokio::select! {
				stream = accept_signer(&listener, signer) => stream,
				_ = inbound.closed() => return,
			},
		};
		// Drop anything queued while no signer was connected or for the previous connection.
		drain(&mut outbound);
		next = tokio::select! {
			result = relay_tcp(stream, &mut outbound, &inbound) => {
				let _ = result; // Log/metric hook: the link is down.
				None
			},
			newer = accept_signer(&listener, signer) => Some(newer),
		};
		if inbound.is_closed() {
			return;
		}
	}
}

async fn accept_signer(listener: &TcpListener, signer: IpAddr) -> TcpStream {
	loop {
		match listener.accept().await {
			// Other peers are dropped immediately, closing their connection.
			Ok((stream, peer)) if peer.ip() == signer => return stream,
			Ok(_) => {},
			Err(_error) => sleep(ACCEPT_RETRY_DELAY).await,
		}
	}
}

#[cfg(test)]
mod tests {
	use std::{net::Ipv4Addr, time::Duration};

	use tokio::{
		net::{TcpListener, TcpStream},
		sync::mpsc,
		time::timeout,
	};

	use crate::engine_signer_connection::{common::CodedReceiveError, signer::run};

	use super::{
		super::common::{read_frame, write_frame},
		serve,
	};

	const WAIT: Duration = Duration::from_secs(5);
	const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;

	struct Engine {
		address: std::net::SocketAddr,
		outbound: mpsc::Sender<Vec<u8>>,
		inbound: mpsc::Receiver<Result<Vec<u8>, CodedReceiveError>>,
	}

	async fn start_server(signer: Ipv4Addr) -> Engine {
		let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
		let address = listener.local_addr().unwrap();
		let (outbound, out_rx) = mpsc::channel(8);
		let (in_tx, inbound) = mpsc::channel(8);
		tokio::spawn(serve(listener, signer.into(), out_rx, in_tx));
		Engine { address, outbound, inbound }
	}

	async fn next(stream: &mut TcpStream) -> Option<Vec<u8>> {
		timeout(WAIT, read_frame(stream)).await.expect("frame or close").expect("valid")
	}

	async fn recv(channel: &mut mpsc::Receiver<Result<Vec<u8>, CodedReceiveError>>) -> Vec<u8> {
		timeout(WAIT, channel.recv())
			.await
			.expect("message")
			.expect("open")
			.unwrap_or_else(|_| panic!("frame, not a receive error"))
	}

	/// Connects a raw signer and waits until the server is relaying for it.
	async fn connect_signer(engine: &mut Engine) -> TcpStream {
		let mut stream = TcpStream::connect(engine.address).await.unwrap();
		write_frame(&mut stream, b"hello").await.unwrap();
		assert_eq!(recv(&mut engine.inbound).await, b"hello");
		stream
	}

	#[tokio::test]
	async fn signer_client_and_engine_server_exchange_frames() {
		let engine = start_server(LOCALHOST).await;
		let Engine { address, outbound: engine_tx, inbound: mut engine_rx } = engine;
		let (signer_tx, out_rx) = mpsc::channel(8);
		let (in_tx, mut signer_rx) = mpsc::channel(8);
		tokio::spawn(async move { run(address, out_rx, &in_tx).await });

		// Frames sent before the link is up are dropped by design, so retry until one arrives.
		let first = timeout(WAIT, async {
			loop {
				signer_tx.send(b"to engine".to_vec()).await.unwrap();
				if let Ok(Some(Ok(frame))) =
					timeout(Duration::from_millis(100), engine_rx.recv()).await
				{
					return frame;
				}
			}
		})
		.await
		.expect("link up");
		assert_eq!(first, b"to engine");

		engine_tx.send(b"to signer".to_vec()).await.unwrap();
		assert_eq!(recv(&mut signer_rx).await, b"to signer");
	}

	#[tokio::test]
	async fn connections_from_other_addresses_are_closed() {
		let engine = start_server(Ipv4Addr::new(127, 0, 0, 2)).await;
		let mut intruder = TcpStream::connect(engine.address).await.unwrap();
		assert_eq!(next(&mut intruder).await, None);
	}

	#[tokio::test]
	async fn newer_signer_connection_replaces_the_current_one() {
		let mut engine = start_server(LOCALHOST).await;
		let mut old = connect_signer(&mut engine).await;
		let mut new = connect_signer(&mut engine).await;

		assert_eq!(next(&mut old).await, None);
		engine.outbound.send(b"latest".to_vec()).await.unwrap();
		assert_eq!(next(&mut new).await.unwrap(), b"latest");
	}

	#[tokio::test]
	async fn frames_queued_without_a_signer_are_not_delivered() {
		let mut engine = start_server(LOCALHOST).await;
		engine.outbound.send(b"stale".to_vec()).await.unwrap();

		let mut signer = connect_signer(&mut engine).await;
		engine.outbound.send(b"fresh".to_vec()).await.unwrap();
		assert_eq!(next(&mut signer).await.unwrap(), b"fresh");
	}

	#[tokio::test]
	async fn server_stops_when_inbound_is_dropped() {
		let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
		let (_out_tx, out_rx) = mpsc::channel(1);
		let (in_tx, in_rx) = mpsc::channel(1);
		let server = tokio::spawn(serve(listener, LOCALHOST.into(), out_rx, in_tx));
		drop(in_rx);
		timeout(WAIT, server).await.unwrap().unwrap();
	}
}
