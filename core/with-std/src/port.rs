use std::pin::Pin;

use cf_core_definitions::protocol::{Protocol, Wire};
use futures::{Sink, Stream};

pub struct Port<Incoming: Wire, Outgoing: Wire> {
	pub incoming:
		Pin<Box<dyn Stream<Item = Result<Incoming::Message, Incoming::RecvError>> + Send>>,
	pub outgoing: Pin<Box<dyn Sink<Outgoing::Message, Error = Outgoing::SendError> + Send>>,
}

pub type ClientPort<P: Protocol> = Port<P::ToClient, P::ToServer>;
