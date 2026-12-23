use std::pin::Pin;

use cf_core_definitions::protocol2::{InterfaceTypes, ServerClientInterface};
use futures::{Sink, Stream};

pub struct AsyncPort<I: InterfaceTypes> {
	pub incoming: Pin<Box<dyn Stream<Item = Result<I::Incoming, I::IncomingError>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<I::Outgoing, Error = I::OutgoingError> + Send>>,
}
