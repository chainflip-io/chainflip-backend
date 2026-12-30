//! Server side of the link: listens for its client's outbound connection.
//!
//! Only the configured client address is accepted. This is a cheap check on top of the
//! WireGuard peer and firewall configuration, not a replacement for them.
//!
//! At most one connection is active. A newer connection from the client replaces the current
//! one: the client only reconnects after it has given up on the old connection, which may
//! still look alive here until keepalive notices.

use std::{future::Future, net::IpAddr, time::Duration};

use cf_core_definitions::protocol2::Server;
use cf_core_std_protocols::{
	byte_wire::{ByteInterface, ByteVec},
	port::AsyncPort,
};
use tokio::{
	net::{TcpListener, TcpStream},
	sync::mpsc,
	time::sleep,
};

use super::{byte_port, drain, relay_tcp};

// Avoid spinning when accept fails persistently, e.g. because file descriptors ran out.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Sends each `outbound` body to the client as one frame and delivers each received frame's
/// body to `inbound`. Runs until the inbound receiver is dropped. Bind `listener` to the
/// server's WireGuard address.
pub async fn serve<E>(
	listener: TcpListener,
	client: IpAddr,
	mut outbound: mpsc::Receiver<ByteVec>,
	inbound: mpsc::Sender<Result<ByteVec, E>>,
) {
	let mut next = None;
	loop {
		let stream = match next.take() {
			Some(stream) => stream,
			None => tokio::select! {
				stream = accept_client(&listener, client) => stream,
				_ = inbound.closed() => return,
			},
		};
		// Drop anything queued while no client was connected or for the previous connection.
		drain(&mut outbound);
		next = tokio::select! {
			result = relay_tcp(stream, &mut outbound, &inbound) => {
				let _ = result; // Log/metric hook: the link is down.
				None
			},
			newer = accept_client(&listener, client) => Some(newer),
		};
		if inbound.is_closed() {
			return;
		}
	}
}

/// [`serve`] behind an [`AsyncPort`], with `limit` as the capacity of both channels. The
/// returned future drives the link; it ends once the port is dropped.
pub fn serve_with_port(
	listener: TcpListener,
	client: IpAddr,
	limit: usize,
) -> (impl Future<Output = ()> + Send, AsyncPort<Server, ByteInterface>) {
	let (inbound_sender, outbound_receiver, port) = byte_port(limit);
	(serve(listener, client, outbound_receiver, inbound_sender), port)
}

async fn accept_client(listener: &TcpListener, client: IpAddr) -> TcpStream {
	loop {
		match listener.accept().await {
			// Other peers are dropped immediately, closing their connection.
			Ok((stream, peer)) if peer.ip() == client => return stream,
			Ok(_) => {},
			Err(_error) => sleep(ACCEPT_RETRY_DELAY).await,
		}
	}
}

#[cfg(test)]
mod tests {
	use std::{net::Ipv4Addr, time::Duration};

	use cf_core_std_protocols::byte_wire::ByteVec;
	use tokio::{
		net::{TcpListener, TcpStream},
		sync::mpsc,
		time::timeout,
	};

	use super::{
		super::{client::run, read_frame, write_frame},
		serve,
	};

	/// The link never produces errors itself, so any type will do here.
	type ReceiveError = ();

	const WAIT: Duration = Duration::from_secs(5);
	const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;

	struct Server {
		address: std::net::SocketAddr,
		outbound: mpsc::Sender<ByteVec>,
		inbound: mpsc::Receiver<Result<ByteVec, ReceiveError>>,
	}

	async fn start_server(client: Ipv4Addr) -> Server {
		let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
		let address = listener.local_addr().unwrap();
		let (outbound, out_rx) = mpsc::channel(8);
		let (in_tx, inbound) = mpsc::channel(8);
		tokio::spawn(serve(listener, client.into(), out_rx, in_tx));
		Server { address, outbound, inbound }
	}

	async fn next(stream: &mut TcpStream) -> Option<ByteVec> {
		timeout(WAIT, read_frame(stream)).await.expect("frame or close").expect("valid")
	}

	async fn recv(channel: &mut mpsc::Receiver<Result<ByteVec, ReceiveError>>) -> ByteVec {
		timeout(WAIT, channel.recv())
			.await
			.expect("message")
			.expect("open")
			.unwrap_or_else(|_| panic!("frame, not a receive error"))
	}

	/// Connects a raw client and waits until the server is relaying for it.
	async fn connect_client(server: &mut Server) -> TcpStream {
		let mut stream = TcpStream::connect(server.address).await.unwrap();
		write_frame(&mut stream, b"hello").await.unwrap();
		assert_eq!(recv(&mut server.inbound).await.data, b"hello");
		stream
	}

	#[tokio::test]
	async fn client_and_server_exchange_frames() {
		let server = start_server(LOCALHOST).await;
		let Server { address, outbound: server_tx, inbound: mut server_rx } = server;
		let (client_tx, out_rx) = mpsc::channel(8);
		let (in_tx, mut client_rx) = mpsc::channel(8);
		tokio::spawn(async move { run(address, out_rx, &in_tx).await });

		// Frames sent before the link is up are dropped by design, so retry until one arrives.
		let first = timeout(WAIT, async {
			loop {
				client_tx.send(ByteVec { data: b"to server".to_vec() }).await.unwrap();
				if let Ok(Some(Ok(frame))) =
					timeout(Duration::from_millis(100), server_rx.recv()).await
				{
					return frame;
				}
			}
		})
		.await
		.expect("link up");
		assert_eq!(first.data, b"to server");

		server_tx.send(ByteVec { data: b"to client".to_vec() }).await.unwrap();
		assert_eq!(recv(&mut client_rx).await.data, b"to client");
	}

	#[tokio::test]
	async fn client_and_server_ports_exchange_frames() {
		use cf_core_std_protocols::byte_wire::ByteVec;
		use futures::{SinkExt, StreamExt};

		let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
		let address = listener.local_addr().unwrap();
		let (server_link, mut server_port) = super::serve_with_port(listener, LOCALHOST.into(), 8);
		let (client_link, mut client_port) = super::super::client::run_with_port(address, 8);
		tokio::spawn(server_link);
		tokio::spawn(client_link);

		// Frames sent before the link is up are dropped by design, so retry until one arrives.
		let first = timeout(WAIT, async {
			loop {
				client_port.outgoing.send(ByteVec { data: b"to server".to_vec() }).await.ok();
				if let Ok(Some(Ok(frame))) =
					timeout(Duration::from_millis(100), server_port.incoming.next()).await
				{
					return frame.data;
				}
			}
		})
		.await
		.expect("link up");
		assert_eq!(first, b"to server");

		server_port.outgoing.send(ByteVec { data: b"to client".to_vec() }).await.ok();
		let reply = timeout(WAIT, client_port.incoming.next()).await.expect("frame").expect("open");
		assert_eq!(reply.ok().expect("frame, not a receive error").data, b"to client");
	}

	#[tokio::test]
	async fn connections_from_other_addresses_are_closed() {
		let server = start_server(Ipv4Addr::new(127, 0, 0, 2)).await;
		let mut intruder = TcpStream::connect(server.address).await.unwrap();
		assert_eq!(next(&mut intruder).await, None);
	}

	#[tokio::test]
	async fn newer_client_connection_replaces_the_current_one() {
		let mut server = start_server(LOCALHOST).await;
		let mut old = connect_client(&mut server).await;
		let mut new = connect_client(&mut server).await;

		assert_eq!(next(&mut old).await, None);
		server.outbound.send(ByteVec { data: b"latest".to_vec() }).await.unwrap();
		assert_eq!(next(&mut new).await.unwrap().data, b"latest");
	}

	#[tokio::test]
	async fn frames_queued_without_a_client_are_not_delivered() {
		let mut server = start_server(LOCALHOST).await;
		server.outbound.send(ByteVec { data: b"stale".to_vec() }).await.unwrap();

		let mut client = connect_client(&mut server).await;
		server.outbound.send(ByteVec { data: b"fresh".to_vec() }).await.unwrap();
		assert_eq!(next(&mut client).await.unwrap().data, b"fresh");
	}

	#[tokio::test]
	async fn server_stops_when_inbound_is_dropped() {
		let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
		let (_out_tx, out_rx) = mpsc::channel(1);
		let (in_tx, in_rx) = mpsc::channel(1);
		let server = tokio::spawn(serve::<ReceiveError>(listener, LOCALHOST.into(), out_rx, in_tx));
		drop(in_rx);
		timeout(WAIT, server).await.unwrap().unwrap();
	}
}
