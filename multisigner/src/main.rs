#![feature(never_type)]

use std::{
	net::Ipv4Addr,
	path::PathBuf,
	sync::{atomic::AtomicBool, Arc},
};

use sp_core::crypto::Ss58Codec;

use anyhow::Context;
use cf_utilities::{cached_stream::CachedStream, task_scope::task_scope};
use chainflip_engine::{
	db::{KeyStore, PersistentKeyDB},
	state_chain_observer,
};
use engine_p2p::muxer::P2PMuxer;
use futures_util::FutureExt;
use multisig::{
	bitcoin::BtcSigning, ed25519::SolSigning, eth::EthSigning, polkadot::PolkadotSigning,
};

use crate::{
	engine_communicator::start_engine_communicator, settings::Settings,
	statechain_communicator::start_statechain_communicator,
};

mod auth_processor;
mod engine_communicator;
mod engine_connection;
mod settings;
mod statechain_communicator;

pub type AccountId = sp_core::crypto::AccountId32;

fn main() {
	// Localnet values for `bashful` (see `localnet/init/scripts/start-engine.sh`).
	// TODO: load these from config / CLI args.
	let settings = Settings {
		engine: settings::Engine {
			// `testnet::BASHFUL_ACCOUNT_ID`, which the localnet dev chain spec uses.
			// Unchecked variant because the Chainflip ss58 prefix isn't the default.
			account_id: AccountId::from_ss58check_with_version(
				"cFK7GTahm9qeX5Jjct3yfSvV4qLb8LJaArHL2SL6m9HAzc2sq",
			)
			.expect("valid ss58 address")
			.0,
			ip_address: Ipv4Addr::LOCALHOST.into(),
			// Must match the port the engine binds its signer listener to.
			port: 3200,
		},
		state_chain: settings::StateChain {
			ws_endpoint: "ws://localhost:9944".to_string(),
			// Unused: the genesis hash is queried from the node.
			genesis_hash: String::new(),
		},
		secrets: settings::Secrets {
			db_file: PathBuf::from("/tmp/chainflip/bashful/bashful.db"),
			signer_p2p_key_file: PathBuf::from("./localnet/init/keys/bashful/node_key_file"),
		},
	};

	// run(engine, outbound, inbound);
	tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.build()
		.unwrap()
		.block_on(async {
			// Note: the greeting should only be printed in normal mode (i.e. not for short-lived
			// commands like `--version`), so we execute it only after the settings have been
			// parsed.
			cf_utilities::print_start_and_end!(async run_main(settings))
		})
		.expect("done")
}

/*
Current dependencies on existing code:
- cf-utilities: {task_scope}
- engine-sc-client: {engine_sc_client}
- chainflip-engine: {PersistentKeyDB}
-
 */

async fn run_main(settings: Settings) -> anyhow::Result<()> {
	task_scope(|scope| {
		async move {
			let has_completed_initialising = Arc::new(AtomicBool::new(false));

			let (state_chain_stream, _unfinalised_state_chain_stream, state_chain_client) =
				engine_sc_client::StateChainClient::connect_without_account(
					scope,
					&settings.state_chain.ws_endpoint,
					// &settings.state_chain.signing_key_file,
					// AccountRole::Validator,
					// true,
					// true,
					// start_from,
				)
				.await?;

			// ------------ get version support and compare -----------------

			let supported_protocol_versions =
				statechain_communicator::supported_statechain_multisigner_protocol_versions(
					state_chain_client.as_ref(),
					state_chain_stream.cache().hash,
				)
				.await?;
			tracing::debug!(
				?supported_protocol_versions,
				"Statechain multisigner protocol versions"
			);

			// if we don't support the required versions, exit

			// ----------- get version support and compare ------------------

			/*
			if let Some(health_check_settings) = &settings.health_check {
				cf_utilities::health::start(
					scope,
					health_check_settings,
					has_completed_initialising.clone(),
				)
				.await?;
			}

			if let Some(prometheus_settings) = &settings.prometheus {
				metrics::start(scope, prometheus_settings).await?;
			}
			 */

			let db = Arc::new(
				PersistentKeyDB::open_and_migrate_to_latest(
					&settings.secrets.db_file,
					Some(state_chain_client.genesis_hash()),
				)
				.context("Failed to open database")?,
			);

			/*
			let (
				eth_outgoing_sender,
				eth_incoming_receiver,
				dot_outgoing_sender,
				dot_incoming_receiver,
				btc_outgoing_sender,
				btc_incoming_receiver,
				sol_outgoing_sender,
				sol_incoming_receiver,
				p2p_ready_receiver,
				p2p_fut,
			) = p2p::start(
				state_chain_client.clone(),
				state_chain_stream.clone(),
				settings.node_p2p.clone(),
				state_chain_stream.cache().hash,
			)
			.await
			.context("Failed to start p2p")?;
			 */

			// ---- start engine connection ----
			let (incoming_message_receiver, outgoing_message_sender, to_engine_sender) =
				start_engine_communicator(scope, settings.clone());

			// ---- start statechain connection ----
			scope.spawn(start_statechain_communicator(state_chain_client.clone()));

			// ---- start muxer proces ----
			let (
				eth_outgoing_sender,
				eth_incoming_receiver,
				dot_outgoing_sender,
				dot_incoming_receiver,
				btc_outgoing_sender,
				btc_incoming_receiver,
				sol_outgoing_sender,
				sol_incoming_receiver,
				muxer_future,
			) = P2PMuxer::start(incoming_message_receiver, outgoing_message_sender);

			// ----------
			// TODO double check this replacement is valid
			// old: scope.spawn(p2p_fut);
			// new:
			scope.spawn(muxer_future.map(|_| Ok(())));
			// ----------

			// Use the ceremony id counters from before the initial block so the SCO can process the
			// events from the initial block.
			let ceremony_id_counters = state_chain_observer::get_ceremony_id_counters_before_block(
				state_chain_stream.cache().hash,
				state_chain_client.clone(),
			)
			.await?;

			let (eth_multisig_client, eth_multisig_client_backend_future) =
				chainflip_engine::multisig::start_client::<EthSigning>(
					settings.engine.account_id.clone(),
					KeyStore::new(db.clone()),
					eth_incoming_receiver,
					eth_outgoing_sender,
					ceremony_id_counters.ethereum,
				);

			scope.spawn(eth_multisig_client_backend_future);

			let (dot_multisig_client, dot_multisig_client_backend_future) =
				chainflip_engine::multisig::start_client::<PolkadotSigning>(
					settings.engine.account_id.clone(),
					KeyStore::new(db.clone()),
					dot_incoming_receiver,
					dot_outgoing_sender,
					ceremony_id_counters.polkadot,
				);

			scope.spawn(dot_multisig_client_backend_future);

			let (btc_multisig_client, btc_multisig_client_backend_future) =
				chainflip_engine::multisig::start_client::<BtcSigning>(
					settings.engine.account_id.clone(),
					KeyStore::new(db.clone()),
					btc_incoming_receiver,
					btc_outgoing_sender,
					ceremony_id_counters.bitcoin,
				);

			scope.spawn(btc_multisig_client_backend_future);

			let (sol_multisig_client, sol_multisig_client_backend_future) =
				chainflip_engine::multisig::start_client::<SolSigning>(
					settings.engine.account_id.clone(),
					KeyStore::new(db.clone()),
					sol_incoming_receiver,
					sol_outgoing_sender,
					ceremony_id_counters.solana,
				);

			scope.spawn(sol_multisig_client_backend_future);

			scope.spawn(state_chain_observer::start_sc_observer_for_signer(
				settings.engine.account_id.clone(),
				state_chain_client.clone(),
				state_chain_stream,
				// eth_client,
				// arb_client,
				// btc_client,
				// sol_client,
				// hub_caching_client,
				// tron_client,
				// bsc_client,
				eth_multisig_client,
				dot_multisig_client,
				btc_multisig_client,
				sol_multisig_client,
				to_engine_sender,
			));

			// p2p_ready_receiver.await.unwrap();

			has_completed_initialising.store(true, std::sync::atomic::Ordering::Relaxed);

			tracing::info!("Engine finished initialising");

			Ok(())
		}
		.boxed()
	})
	.await
}
