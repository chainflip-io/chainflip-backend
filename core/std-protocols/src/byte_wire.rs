use cf_core_definitions::protocol2::Wire;

pub struct ByteWire {
	pub data: Vec<u8>,
}

pub enum ByteWireError {
	Oversized,
}

impl Wire for ByteWire {
	type Error = ByteWireError;
}
