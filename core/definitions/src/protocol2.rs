pub trait Wire: 'static + Send {
	type Error: 'static + Send;
}

pub trait WireCodec<Plain: Wire, Coded: Wire>: 'static + Send {
	fn encode(plain: Plain) -> Result<Coded, Plain::Error>;
	fn decode(coded: Coded) -> Result<Plain, Plain::Error>;
}

pub trait ServerClientInterface {
	type ClientIncoming: Wire;
	type ClientOutgoing: Wire;
}

pub trait InterfaceTypes {
	type Incoming;
	type IncomingError;
	type Outgoing;
	type OutgoingError;
}
