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

//! A ZMTP PING carries a mandatory 2-byte TTL and an optional context of up to 16 bytes
//! that is echoed in the PONG (RFC 37). The bundled libzmq must ignore a PING that is too
//! short to hold the TTL.
//!
//! The peer is a raw TCP socket speaking ZMTP 3.1 with the NULL mechanism, because a
//! libzmq socket cannot be made to send a malformed command.

use std::{
	io::{Read, Write},
	net::TcpStream,
	time::Duration,
};

const COMMAND: u8 = 0x04;
const LONG: u8 = 0x02;

fn frame(flags: u8, body: &[u8]) -> Vec<u8> {
	[&[flags, u8::try_from(body.len()).unwrap()], body].concat()
}

fn ping(ttl_and_context: &[u8]) -> Vec<u8> {
	frame(COMMAND, &[b"\x04PING", ttl_and_context].concat())
}

fn read_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
	let mut flags = [0u8; 1];
	stream.read_exact(&mut flags).expect("no frame received");
	let size = if flags[0] & LONG != 0 {
		let mut size = [0u8; 8];
		stream.read_exact(&mut size).unwrap();
		u64::from_be_bytes(size)
	} else {
		let mut size = [0u8; 1];
		stream.read_exact(&mut size).unwrap();
		u64::from(size[0])
	};
	let mut body = vec![0u8; usize::try_from(size).unwrap()];
	stream.read_exact(&mut body).unwrap();
	(flags[0], body)
}

/// Skips anything that is not a PONG.
fn next_pong(stream: &mut TcpStream) -> Vec<u8> {
	loop {
		let (flags, body) = read_frame(stream);
		if flags & COMMAND != 0 && body.starts_with(b"\x04PONG") {
			return body;
		}
	}
}

/// A handshaken connection to a ROUTER, which is returned to keep it alive.
fn connect_raw_peer() -> (zmq::Context, zmq::Socket, TcpStream) {
	let context = zmq::Context::new();
	let router = context.socket(zmq::ROUTER).unwrap();
	router.set_linger(0).unwrap();
	router.bind("tcp://127.0.0.1:*").unwrap();
	let endpoint = router.get_last_endpoint().unwrap().unwrap();

	let mut stream = TcpStream::connect(endpoint.trim_start_matches("tcp://")).unwrap();
	stream.set_nodelay(true).unwrap();
	stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();

	// Greeting: signature, version 3.1, mechanism, as-server, filler.
	let mut greeting = vec![0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0x7F, 3, 1];
	greeting.extend_from_slice(b"NULL");
	greeting.resize(64, 0);
	stream.write_all(&greeting).unwrap();
	stream.read_exact(&mut [0u8; 64]).unwrap();

	stream
		.write_all(&frame(COMMAND, b"\x05READY\x0bSocket-Type\x00\x00\x00\x06DEALER"))
		.unwrap();
	let (flags, ready) = read_frame(&mut stream);
	assert!(flags & COMMAND != 0 && ready.starts_with(b"\x05READY"));

	(context, router, stream)
}

#[test]
fn ping_context_is_echoed() {
	let (_context, _router, mut stream) = connect_raw_peer();

	for (ttl_and_context, pong) in [
		(&b"\x00\x00"[..], &b"\x04PONG"[..]),
		(b"\x00\x00context", b"\x04PONGcontext"),
		// Longer contexts are truncated to the 16 bytes the protocol allows.
		(b"\x00\x000123456789abcdefXYZ", b"\x04PONG0123456789abcdef"),
	] {
		stream.write_all(&ping(ttl_and_context)).unwrap();
		assert_eq!(next_pong(&mut stream), pong);
	}
}

#[test]
fn ping_without_a_complete_ttl_is_ignored() {
	for partial_ttl in [&b""[..], &b"\x00"[..]] {
		let (_context, _router, mut stream) = connect_raw_peer();

		stream.write_all(&ping(partial_ttl)).unwrap();
		// The connection stays up, and the first PONG answers this well-formed PING.
		stream.write_all(&ping(b"\x00\x00well-formed")).unwrap();

		assert_eq!(next_pong(&mut stream), b"\x04PONGwell-formed");
	}
}
