use cf_core_definitions::protocol2::{Client, Interface, Server, Wire};

#[derive(PartialEq, Debug)]
pub struct ByteVec {
	pub data: Vec<u8>,
}

pub enum ByteVecError {
	Oversized,
	/// The task driving the underlying connection has stopped.
	Closed,
}

impl Wire for ByteVec {
	type Error = ByteVecError;
}

pub struct ByteInterface;
impl Interface<Client> for ByteInterface {
	type Incoming = ByteVec;
	type Outgoing = ByteVec;
}
impl Interface<Server> for ByteInterface {
	type Incoming = ByteVec;
	type Outgoing = ByteVec;
}
