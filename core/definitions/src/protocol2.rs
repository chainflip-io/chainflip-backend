use alloc::vec::Vec;

use crate::{roles::Member, Either};

pub trait Wire: 'static + Send {
	type Error: 'static + Send;
}

pub type WireError<W: Wire> = W::Error;

pub trait WireCodec<Plain: Wire, Coded: Wire>: 'static {
	fn encode(plain: Plain) -> Result<Coded, Plain::Error>;
	fn decode(coded: Coded) -> Result<Plain, Plain::Error>;
	fn decode_error(error: Coded::Error) -> Plain::Error;
}

pub trait Role {}
pub struct Server;
pub struct Client;
impl Role for Server {}
impl Role for Client {}

pub struct AsRole<R: Role, X>(R, X, !);

pub trait Interface<R: Role> {
	type Incoming: Wire;
	type Outgoing: Wire;
}

pub trait Protocol {
	type Roles: Role;
	type Message;
	type Error;

	fn process(&mut self, identity: &Self::Roles, msg: Self::Message) -> Result<(), Self::Error>;
}

pub trait HasRole<R: Role>: Protocol {
	type Incoming;
	type Outgoing;
	fn translate_incoming(message: Self::Incoming) -> Self::Message;
	fn translate_outgoing(message: Self::Outgoing) -> Self::Message;
}

impl<R: Role, P: HasRole<R>> ProtocolInterface for AsRole<R, P> {
	type State = P;
	type Incoming = P::Incoming;
	type Outgoing = P::Outgoing;
	type Identity = P::Roles;
	type Error = P::Error;

	fn process_in(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Incoming,
	) -> Result<(), Self::Error> {
		state.process(identity, P::translate_incoming(msg))
	}

	fn process_out(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Outgoing,
	) -> Result<(), Self::Error> {
		state.process(identity, P::translate_outgoing(msg))
	}
}

pub trait ProtocolInterface {
	type State;
	type Incoming;
	type Outgoing;
	type Identity;
	type Error;

	fn process_in(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Incoming,
	) -> Result<(), Self::Error>;
	fn process_out(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Outgoing,
	) -> Result<(), Self::Error>;
}

impl<P: ProtocolInterface, Q: ProtocolInterface> ProtocolInterface for (P, Q) {
	type State = (P::State, Q::State);
	type Incoming = Either<P::Incoming, Q::Incoming>;
	type Outgoing = Either<P::Incoming, Q::Outgoing>;
	type Identity = (P::Identity, Q::Identity);
	type Error = Either<P::Error, Q::Error>;

	fn process_in(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Incoming,
	) -> Result<(), Self::Error> {
		match msg {
			Either::Left(msg) =>
				P::process_in(&mut state.0, &identity.0, msg).map_err(Either::Left),
			Either::Right(msg) =>
				Q::process_in(&mut state.1, &identity.1, msg).map_err(Either::Right),
		}
	}

	fn process_out(
		state: &mut Self::State,
		identity: &Self::Identity,
		msg: Self::Outgoing,
	) -> Result<(), Self::Error> {
		todo!()
	}
}

pub trait Actor<P: ProtocolInterface> {
	fn next(&self, state: &P::State) -> Option<P::Outgoing>;
}

// pub trait Actor<P: ProtocolPart> {
// 	fn send(&self, state: &P::State) -> P::
// }

// pub trait Actor<Roles: Role, R: Member<Roles> + Role, P: Protocol<Roles, R>> {
// 	fn send(&self, state: &P) -> Option<P::Outgoing>;
// }

// ------------ primitive definitions -------------

impl<V: Wire, W: Wire> Wire for Either<V, W> {
	type Error = Either<V::Error, W::Error>;
}

impl<R: Role, S: Role> Role for (R, S) {}

// impl<R: Role, S: Role, I: Interface<R>, J: Interface<S>> Interface<(R, S)> for (I, J) {
// 	type Incoming = Either<<I as Interface<R>>::Incoming, <J as Interface<S>>::Incoming>;
// 	type Outgoing = Either<<I as Interface<R>>::Incoming, <J as Interface<S>>::Incoming>;
// 	// Either<I::Outgoing, J::Outgoing>;
// }

impl<R: Role, S: Role, I: Interface<R> + Interface<S>> Interface<(R, S)> for I {
	type Incoming = Either<<I as Interface<R>>::Incoming, <I as Interface<S>>::Incoming>;
	type Outgoing = Either<<I as Interface<R>>::Incoming, <I as Interface<S>>::Incoming>;
}

// ------- merging of protocols --------

/*

impl<R: Role, P: Protocol<R>, Q: Protocol<R>> Protocol<R> for (P, Q) {
	fn process_in(
		&mut self,
		identity: R,
		msg: Self::Incoming,
	) -> Result<(), WireError<Self::Incoming>> {
		todo!()
	}

	fn process_out(
		&mut self,
		identity: R,
		msg: Self::Outgoing,
	) -> Result<(), WireError<Self::Outgoing>> {
		todo!()
	}
}
 */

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
