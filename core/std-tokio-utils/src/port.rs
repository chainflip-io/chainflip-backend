use cf_core_definitions::protocol2::{Interface, Role, WireError};
use cf_core_std_protocols::port::AsyncPort;
use futures::SinkExt;
use tokio::sync;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::PollSender;

pub fn new_bounded_async_port<R: Role, I: Interface<R>>(
	limit: usize,
) -> (
	sync::mpsc::Sender<Result<I::Incoming, WireError<I::Incoming>>>,
	sync::mpsc::Receiver<I::Outgoing>,
	AsyncPort<R, I>,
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
