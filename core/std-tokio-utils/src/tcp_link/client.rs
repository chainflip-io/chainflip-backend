//! Client side of the link: connects out to the server and reconnects whenever the link drops.

use std::{future::Future, io, net::SocketAddr};

use cf_core_definitions::protocol2::Client;
use cf_core_std_protocols::{
	byte_wire::{ByteInterface, ByteVec},
	port::AsyncPort,
};
use tokio::{
	net::TcpStream,
	sync::mpsc,
	time::{sleep, timeout},
};

use super::{byte_port, drain, relay_tcp, CONNECT_TIMEOUT, RECONNECT_DELAY};

/// Sends each `outbound` body as one frame and delivers each received frame's body to
/// `inbound`. Runs until the inbound receiver is dropped. The server address must be a fixed,
/// protected endpoint: `connect` cannot prove that the route actually traverses WireGuard.
pub async fn run<E>(
	server: SocketAddr,
	mut outbound: mpsc::Receiver<ByteVec>,
	inbound: &mpsc::Sender<Result<ByteVec, E>>,
) {
	while !inbound.is_closed() {
		// Drop anything queued for the previous connection or while disconnected.
		drain(&mut outbound);
		if let Err(_error) = connection(server, &mut outbound, inbound).await {
			// Log/metric hook: the link is down.
		}
		sleep(RECONNECT_DELAY).await;
	}
}

/// [`run`] behind an [`AsyncPort`], with `limit` as the capacity of both channels. The returned
/// future drives the link; it ends once the port is dropped.
pub fn run_with_port(
	server: SocketAddr,
	limit: usize,
) -> (impl Future<Output = ()> + Send, AsyncPort<Client, ByteInterface>) {
	let (inbound_sender, outbound_receiver, port) = byte_port(limit);
	(async move { run(server, outbound_receiver, &inbound_sender).await }, port)
}

async fn connection<E>(
	server: SocketAddr,
	outbound: &mut mpsc::Receiver<ByteVec>,
	inbound: &mpsc::Sender<Result<ByteVec, E>>,
) -> io::Result<()> {
	let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(server)).await??;
	relay_tcp(stream, outbound, inbound).await
}
