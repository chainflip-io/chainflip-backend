use cf_core_definitions::protocol2::{Actor, Protocol, ProtocolInterface};
use futures::{SinkExt, StreamExt};

use crate::port2::AsyncPort;

pub async fn run_actor_async<I: ProtocolInterface, A: Actor<I>>(
	a: A,
	state: I::State,
	identity: I::Identity,
	port: AsyncPort<I>,
) where
	I::Outgoing: Clone,
{
	let _ = port
		.incoming
		.fold(
			(a, state, identity, port.outgoing),
			|(a, mut state, identity, mut outport), message| async {
				let Ok(message) = message else {
					panic!("bad message");
				};

				let Ok(_) = I::process_in(&mut state, &identity, message) else {
					panic!("error!");
				};

				while let Some(out_message) = a.next(&state) {
					outport.send(out_message.clone()).await.unwrap();
					let Ok(_) = I::process_out(&mut state, &identity, out_message) else {
						panic!("bad out message");
					};
				}

				(a, state, identity, outport)
			},
		)
		.await;
}
