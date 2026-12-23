use cf_core_definitions::protocol2::{Client, Interface, Wire};

pub struct ByteWire {
	pub data: Vec<u8>,
}

pub enum ByteWireError {
	Oversized,
}

impl Wire for ByteWire {
	type Error = ByteWireError;
}

pub struct ByteInterface;
impl Interface<Client> for ByteInterface {
	type Incoming = ByteWire;
	type Outgoing = ByteWire;
}
