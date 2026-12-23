use cf_core_definitions::protocol2::{Client, Interface, Server, Wire};

pub struct ByteWire {
	pub data: Vec<u8>,
}

pub enum ByteWireError {
	Oversized,
	/// The task driving the underlying connection has stopped.
	Closed,
}

impl Wire for ByteWire {
	type Error = ByteWireError;
}

pub struct ByteInterface;
impl Interface<Client> for ByteInterface {
	type Incoming = ByteWire;
	type Outgoing = ByteWire;
}
impl Interface<Server> for ByteInterface {
	type Incoming = ByteWire;
	type Outgoing = ByteWire;
}
