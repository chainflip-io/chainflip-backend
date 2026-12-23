use std::pin::Pin;

use cf_core_definitions::protocol2::{Interface, Role, WireCodec, WireError};
use futures::{future, Sink, SinkExt, Stream, StreamExt};

pub struct AsyncPort<R: Role, I: Interface<R>> {
	pub incoming: Pin<Box<dyn Stream<Item = Result<I::Incoming, WireError<I::Incoming>>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<I::Outgoing, Error = WireError<I::Outgoing>> + Send>>,
}

pub fn lift_port<
	R: Role,
	Plain: Interface<R>,
	Coded: Interface<R>,
	IncomingCodec: WireCodec<Plain::Incoming, Coded::Incoming>,
	OutgoingCodec: WireCodec<Plain::Outgoing, Coded::Outgoing>,
>(
	_incoming_codec: IncomingCodec,
	_outgoing_codec: OutgoingCodec,
	p: AsyncPort<R, Coded>,
) -> AsyncPort<R, Plain> {
	let incoming = p.incoming.map(|message| {
		message.map_err(IncomingCodec::decode_error).and_then(IncomingCodec::decode)
	});
	let outgoing = p
		.outgoing
		.sink_map_err(OutgoingCodec::decode_error)
		.with(|message| future::ready(OutgoingCodec::encode(message)));
	AsyncPort { incoming: Box::pin(incoming), outgoing: Box::pin(outgoing) }
}
