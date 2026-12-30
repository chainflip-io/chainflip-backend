use cf_core_definitions::protocol2::ProtocolInterface;

use futures::{future, Sink, SinkExt, Stream, StreamExt};
use std::pin::Pin;

pub struct AsyncPort<I: ProtocolInterface> {
	pub incoming: Pin<Box<dyn Stream<Item = Result<I::Incoming, ()>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<I::Outgoing, Error = ()> + Send>>,
}
