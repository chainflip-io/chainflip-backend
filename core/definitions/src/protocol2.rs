pub trait Wire: 'static + Send {
	type Error: 'static + Send;
}

pub type WireError<W: Wire> = W::Error;

pub trait WireCodec<Plain: Wire, Coded: Wire>: 'static + Send {
	fn encode(plain: Plain) -> Result<Coded, Plain::Error>;
	fn decode(coded: Coded) -> Result<Plain, Plain::Error>;
	fn decode_error(error: Coded::Error) -> Plain::Error;
}

pub trait Role {}
pub struct Server;
pub struct Client;
impl Role for Server {}
impl Role for Client {}

pub trait Interface<R: Role> {
	type Incoming: Wire;
	type Outgoing: Wire;
}

/*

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

pub struct ClientView<I: ServerClientInterface>(I);
pub struct ServerView<I: ServerClientInterface>(I);

impl<I: ServerClientInterface> InterfaceTypes for ClientView<I> {
	type Incoming = I::ClientIncoming;
	type IncomingError = <I::ClientIncoming as Wire>::Error;
	type Outgoing = I::ClientOutgoing;
	type OutgoingError = <I::ClientOutgoing as Wire>::Error;
}

impl<I: ServerClientInterface> InterfaceTypes for ServerView<I> {
	type Incoming = I::ClientOutgoing;
	type IncomingError = <I::ClientOutgoing as Wire>::Error;
	type Outgoing = I::ClientIncoming;
	type OutgoingError = <I::ClientIncoming as Wire>::Error;
}

*/
