use crate::{AbstractState, AbstractStateWith, Storage};

pub trait Wire: 'static {
	type Message: 'static + Send;
	type SendError: 'static + Send;
	type RecvError: 'static + Send;
	type WireIdentity: 'static + Send;

	// state management
	type State: AbstractState;
	fn process<S: Storage>(
		identity: &Self::WireIdentity,
		message: Self::Message,
		state: &mut AbstractStateWith<Self::State, S>,
	) -> Result<(), Self::RecvError>;
}

pub type WireDataOf<W: Wire> = W::Message;
pub type WireSendErrorOf<W: Wire> = W::SendError;
pub type WireRecvErrorOf<W: Wire> = W::RecvError;
pub type WireIdentityOf<W: Wire> = W::WireIdentity;

pub trait WireCodec<Coded: Wire, Plain: Wire> {
	fn encode(plain: Plain::Message) -> Result<Coded::Message, Plain::SendError>;
	fn decode(coded: Coded::Message) -> Result<Plain::Message, Plain::RecvError>;
	fn decode_recv_error(err: Coded::RecvError) -> Plain::RecvError;
	fn decode_send_error(err: Coded::SendError) -> Plain::SendError;
}

pub trait Protocol {
	type SharedState: AbstractState;
	type ServerState: AbstractState;
	type ClientState: AbstractState;
	type ToServer: Wire<State = Self::SharedState>;
	type ToClient: Wire<State = Self::SharedState>;

	fn server<S: Storage>(
		shared: &AbstractStateWith<Self::SharedState, S>,
		server: &AbstractStateWith<Self::ServerState, S>,
	) -> Option<WireDataOf<Self::ToClient>>;

	fn client<S: Storage>(
		identity: &WireIdentityOf<Self::ToServer>,
		shared: &AbstractStateWith<Self::SharedState, S>,
		client: &AbstractStateWith<Self::ClientState, S>,
	) -> Option<WireDataOf<Self::ToServer>>;
}
