use std::sync::Arc;

use anyhow::{anyhow, Context};
use cf_core_definitions::{
	protocol2::{Actor, AsRole},
	roles::{Multisigner, Statechain},
	ProtocolVersionRange,
};
use cf_core_statechain_protocols::{
	keyset_auth_protocol::KeysetAuthV1,
	statechain_multisigner_protocol2::statechain_multisigner_protocol_v1::ScmsV1,
	statechain_multisigner_protocol_v1::StatechainMultisignerProtocolV1,
};
use cf_core_std_protocols::types::StdStatechainTypes;
use cf_core_std_tokio_utils::port::new_bounded_async_port;
use engine_sc_client::{chain_api::ChainApi, storage_api::StorageApi};
use frame_support::{
	storage::{storage_prefix, types::OptionQuery},
	traits::GetDefault,
};
use sp_core::{storage::StorageKey, H256};

pub async fn supported_statechain_multisigner_protocol_versions(
	storage: &impl StorageApi,
	block_hash: H256,
) -> anyhow::Result<Option<ProtocolVersionRange>> {
	// The pallet prefix is its name in the runtime, not the crate name.
	let key = StorageKey(
		storage_prefix(b"MultisignerInterface", b"SupportedStatechainMultisignerProtocolVersions")
			.to_vec(),
	);

	storage
		.storage_item::<ProtocolVersionRange, GetDefault, OptionQuery>(key, block_hash)
		.await
		.context("Failed to read supported statechain multisigner protocol versions")
}

struct StatechainCommunicator {}

type T = StdStatechainTypes;

type Protocol = (
	// it's
	AsRole<Multisigner<T>, ScmsV1<T>>,
	// it mirrors the statechain behaviour to the communicator
	AsRole<Statechain<T>, KeysetAuthV1<T>>,
);

impl Actor<Protocol> for StatechainCommunicator {
	fn next(&self, state: &Protocol::State) -> Option<Protocol::Outgoing> {
		None
	}
}

pub async fn start_statechain_communicator(
	sc_client: Arc<impl StorageApi + ChainApi>,
) -> anyhow::Result<()> {
	let block = sc_client.latest_finalized_block();

	let supported_protocol_versions =
		supported_statechain_multisigner_protocol_versions(sc_client.as_ref(), block.hash)
			.await
			.unwrap();

	println!("supported versions are : {supported_protocol_versions:?}");

	/*
	   let (s, r, coded_port) = new_bounded_async_port::<
		   Client,
		   StatechainMultisignerProtocolV1<StdStatechainTypes>,
	   >(10000);

	   loop {
		   r.fold
	   }
	*/

	Err(anyhow!("an error happened"))
}
