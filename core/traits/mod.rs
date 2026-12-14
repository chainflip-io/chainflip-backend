// ----------------------------------------------- //
// Abstract definitions of protocols (with 2 participants)
// ----------------------------------------------- //

pub trait Protocol {
	const NAME: &'static str;
	const VERSION: u16;
	type ToServer: Validate;
	type ToClient: Validate;
}

pub trait Wire: 'static {
	type Data: 'static + Send;
	type SendError: 'static + Send;
	type RecvError: 'static + Send;
}

pub trait WireCodec<Coded: Wire, Plain: Wire> {
	fn encode(plain: Plain::Data) -> Result<Coded::Data, Plain::SendError>;
	fn decode(coded: Coded::Data) -> Result<Plain::Data, Plain::RecvError>;
	fn decode_recv_error(err: Coded::RecvError) -> Plain::RecvError;
	fn decode_send_error(err: Coded::SendError) -> Plain::SendError;
}

// pub trait PortType {
// 	type Incoming: Wire;
// 	type Outgoing: Wire;
// }

// pub type PortFor<Ty: PortType> = Port<Ty::Incoming, Ty::Outgoing>;

// pub struct Port<Incoming: Wire, Outgoing: Wire> {
// 	pub incoming: Pin<Box<dyn Stream<Item = Result<Incoming::Data, Incoming::RecvError>> + Send>>,
// 	pub outgoing: Pin<Box<dyn Sink<Outgoing::Data, Error = Outgoing::SendError> + Send>>,
// }

// ----------------------------------------------- //
// Definition of the statechain-signer-protocol
// ----------------------------------------------- //

mod statechain_signer_protocol_v1 {

	pub enum ToStatechain {
		EnrollS2SCommKeys(),
		UpdateS2SCommKeys(),
	}

	pub enum ToSigner {
		S2SKeysUpdated(),
	}

	pub enum State {
		Unknown,
		Running { finalized_block: Hash, communication_keys: Keys, ceremony_ids: ids },
	}
}
