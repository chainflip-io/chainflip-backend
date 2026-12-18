use cf_core_definitions::{
	protocol::{Protocol, Wire, WireDataOf, WireIdentityOf},
	IsMutableVec, StateStoredIn, Storage,
};
use futures::StreamExt;

use crate::port::ClientPort;

pub async fn start_protocol_client<P: Protocol, S: Storage>(
	in_identity: &WireIdentityOf<P::ToClient>,
	out_identity: &WireIdentityOf<P::ToServer>,
	shared: &mut StateStoredIn<P::SharedState, S>,
	client: &StateStoredIn<P::ClientState, S>,
	port: ClientPort<P>,
) where
	WireDataOf<P::ToServer>: Clone,
{
	port.incoming
		.fold((shared, client), async |(shared, client), message| {
			let message = message.map_err(|_| ()).unwrap();

			// ingress message
			<P::ToClient as Wire>::process(in_identity, message, shared)
				.map_err(|_| ())
				.unwrap();

			// collect messages to server
			let mut messages_to_server = S::MutableTempVec::new();

			// produce and send messages as long as possible
			while let Some(message) = P::client(out_identity, shared, client) {
				messages_to_server.push(message.clone());
				<P::ToServer as Wire>::process(out_identity, message, shared)
					.map_err(|_| ())
					.unwrap();
			}

			(shared, client)
		})
		.await;
}
