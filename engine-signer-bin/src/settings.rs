use std::{net::IpAddr, path::PathBuf};

use crate::AccountId;

#[derive(Clone)]
pub struct Settings {
	pub engine: Engine,
	pub state_chain: StateChain,
	pub secrets: Secrets,
}

#[derive(Clone)]
pub struct Engine {
	// - AccoundId of the validator for which it signs
	pub account_id: AccountId,
	// - engine IP address (connection goes through wireguard)
	pub ip_address: IpAddr,
	pub port: u16,
}

#[derive(Clone)]
pub struct StateChain {
	// - Statechain node ws_endpoint (possibly multiple)
	pub ws_endpoint: String,

	// TODO: do we want to specify this?
	pub genesis_hash: String,
}

#[derive(Clone)]
pub struct Secrets {
	// - A database with past and current vault shares
	pub db_file: PathBuf,

	// - It's own signing and encryption private keys
	pub signer_p2p_key_file: PathBuf,
}
