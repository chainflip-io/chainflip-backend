use std::pin::Pin;

use cf_core_definitions::protocol2::{Interface, Role, WireCodec, WireError};
use futures::{future, Sink, SinkExt, Stream, StreamExt};
use tokio::sync;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::PollSender;

pub struct AsyncPort<R: Role, I: Interface<R>> {
	pub incoming: Pin<Box<dyn Stream<Item = Result<I::Incoming, WireError<I::Incoming>>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<I::Outgoing, Error = WireError<I::Outgoing>> + Send>>,
}

impl<R: Role, I: Interface<R>> AsyncPort<R, I> {
	pub fn new_bounded(
		limit: usize,
	) -> (
		sync::mpsc::Sender<Result<I::Incoming, WireError<I::Incoming>>>,
		sync::mpsc::Receiver<I::Outgoing>,
		Self,
	) {
		let (raw_incoming_s, raw_incoming_r) = tokio::sync::mpsc::channel(limit);
		let (raw_outgoing_s, raw_outgoing_r) = tokio::sync::mpsc::channel(limit);

		(
			raw_incoming_s,
			raw_outgoing_r,
			AsyncPort {
				incoming: Box::pin(ReceiverStream::new(raw_incoming_r)),
				outgoing: Box::pin(PollSender::new(raw_outgoing_s).sink_map_err(|_| todo!())),
			},
		)
	}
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
