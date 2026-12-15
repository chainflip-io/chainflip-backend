// Copyright 2025 Chainflip Labs GmbH
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// SPDX-License-Identifier: Apache-2.0

use super::*;

use crate::threshold_signing::{
	BtcThresholdSigner, DotThresholdSigner, EthThresholdSigner, SolThresholdSigner,
};

use cf_chains::{address::EncodedAddress, evm::TransactionFee, tron::TronTransactionFee};

use cf_primitives::{AccountRole, BlockNumber, FlipBalance, TxId, FLIPPERINOS_PER_FLIP};

use cf_test_utilities::assert_events_eq;
use cf_traits::{
	AccountRoleRegistry, Chainflip, EpochInfo, FundAccount, FundingSource, KeyRotator,
};
use cfe_events::{KeyHandoverRequest, ThresholdSignatureRequest, TxBroadcastRequest};
use codec::Encode;
use frame_support::{
	inherent::ProvideInherent,
	pallet_prelude::InherentData,
	traits::{
		IntegrityTest, OnFinalize, OnIdle, OnNewAccount, OriginTrait, UnfilteredDispatchable,
	},
	Hashable,
};
use pallet_cf_funding::{MinimumFunding, RedemptionAmount};

use sp_consensus_aura::SlotDuration;
use sp_std::collections::btree_set::BTreeSet;

use state_chain_runtime::{
	AccountRoles, AllPalletsWithSystem, ArbitrumInstance, AssethubInstance, AssethubVault,
	BitcoinInstance, BscInstance, Environment, EthereumInstance, Funding, LiquidityProvider,
	PalletExecutionOrder, PolkadotInstance, Runtime, RuntimeCall, RuntimeEvent, RuntimeOrigin,
	SolanaInstance, TronInstance, Validator, Weight,
};
use std::{
	cell::RefCell,
	collections::{HashMap, VecDeque},
	rc::Rc,
};

type CfeEvent = cfe_events::CfeEvent<<Runtime as Chainflip>::ValidatorId>;

// TODO: Can we use the actual events here?
// Events from ethereum contract

#[derive(Debug, Clone)]
pub enum ContractEvent {
	Funded { node_id: NodeId, amount: FlipBalance },

	Redeemed { node_id: NodeId, amount: FlipBalance },
}

pub const EVM_FEE: TransactionFee = TransactionFee { effective_gas_price: 1000000, gas_used: 100 };
pub const TRON_FEE: TronTransactionFee = TronTransactionFee {
	fee: 1000,
	energy_usage: None,
	energy_fee: Some(1000),
	origin_energy_usage: None,
	energy_usage_total: None,
	net_usage: None,
	net_fee: None,
	energy_penalty_total: None,
};

macro_rules! on_events {
	($events:expr, $($(#[$cfg_param:meta])? $p:pat => $b:block)+) => {
		for event in $events {
			$(
				$(#[$cfg_param])?
				if let $p = event { $b }
			)*
		}
	}
}

macro_rules! witness_broadcast {
	($chain_instance:ty, $broadcast_id:expr, $fee:expr$(,)?) => {{
		witness_broadcast!($chain_instance, $broadcast_id, $fee, {})
	}};

	($chain_instance:ty, $broadcast_id: expr, $fee:expr, $extra:block$(,)?) => {{
		let broadcast_data =
			pallet_cf_broadcast::AwaitingBroadcast::<Runtime, $chain_instance>::get($broadcast_id)
				.expect("Broadcast data must exists");

		// Witness broadcast success
		witness_call(
			pallet_cf_broadcast::Call::<Runtime, $chain_instance>::transaction_succeeded {
				tx_out_id: broadcast_data.transaction_out_id,
				signer_id: Default::default(),
				tx_fee: $fee,
				tx_metadata: Default::default(),
				transaction_ref: Default::default(),
			}
			.into(),
		);
		$extra
	}};
}

// An SC Gateway contract
#[derive(Default, Clone)]
pub struct ScGatewayContract {
	// List of balances
	pub balances: HashMap<NodeId, FlipBalance>,
	// Events to be processed
	pub events: Vec<ContractEvent>,
}

impl ScGatewayContract {
	pub fn fund_account(&mut self, node_id: NodeId, amount: FlipBalance) {
		assert!(amount >= MinimumFunding::<Runtime>::get());
		let current_amount = self.balances.get(&node_id).unwrap_or(&0);
		self.balances.insert(node_id.clone(), current_amount + amount);

		self.events.push(ContractEvent::Funded { node_id, amount });
	}

	// We don't really care about the process of "registering" and then "executing" redemption here.
	// The only thing the SC cares about is the *execution* of the redemption.
	pub fn execute_redemption(&mut self, node_id: NodeId, amount: FlipBalance) {
		self.events.push(ContractEvent::Redeemed { node_id, amount });
	}

	// Get events for this contract
	fn events(&self) -> Vec<ContractEvent> {
		self.events.clone()
	}
	// Clear events
	fn clear(&mut self) {
		self.events.clear();
	}
}

// Representation of the state-chain cmd tool
pub struct Cli;

impl Cli {
	#[track_caller]
	pub fn start_bidding(account: &NodeId) {
		assert_ok!(Validator::start_bidding(RuntimeOrigin::signed(account.clone())));
	}

	#[track_caller]
	pub fn stop_bidding(account: &NodeId) {
		assert_ok!(Validator::stop_bidding(RuntimeOrigin::signed(account.clone())));
	}

	#[track_caller]
	pub fn redeem(
		account: &NodeId,
		amount: RedemptionAmount<FlipBalance>,
		eth_address: EvmAddress,
	) {
		assert_ok!(Funding::redeem(
			RuntimeOrigin::signed(account.clone()),
			amount,
			eth_address,
			Default::default()
		));
	}

	#[track_caller]
	pub fn set_vanity_name(account: &NodeId, name: &str) {
		assert_ok!(AccountRoles::set_vanity_name(
			RuntimeOrigin::signed(account.clone()),
			name.as_bytes().to_vec().try_into().unwrap()
		));
	}

	/// Registers `account` as a validator managed by `operator`: the operator claims the account
	/// and the account accepts.
	#[track_caller]
	pub fn register_as_validator(account: &NodeId, operator: &NodeId) {
		assert_ok!(Validator::claim_validator(
			RuntimeOrigin::signed(operator.clone()),
			account.clone()
		));
		assert_ok!(Validator::accept_operator(
			RuntimeOrigin::signed(account.clone()),
			operator.clone()
		));
	}

	#[track_caller]
	pub fn rotate_keys(account: &NodeId) {
		let (keys, proof) = session_keys_and_proof(&format!("{account}-rotated"), account);
		assert_ok!(Validator::set_keys(RuntimeOrigin::signed(account.clone()), keys, proof));
	}

	#[track_caller]
	pub fn deregister_as_validator(account: &NodeId) {
		assert_ok!(Validator::deregister_as_validator(OriginTrait::signed(account.clone()),));
	}
}

// Engine monitoring contract
#[derive(Clone)]
pub struct Engine {
	pub node_id: NodeId,
	// Automatically responds to events and responds with "OK".
	pub live: bool,
	// Automatically submits heartbeat to keep alive.
	pub auto_submit_heartbeat: bool,
	pub last_heartbeat: BlockNumber,

	// conveniently creates a threshold "signature" (not really)
	// all engines have the same one, so they create the same sig
	pub eth_threshold_signer: Rc<RefCell<EthThresholdSigner>>,
	pub dot_threshold_signer: Rc<RefCell<DotThresholdSigner>>,
	pub btc_threshold_signer: Rc<RefCell<BtcThresholdSigner>>,
	pub sol_threshold_signer: Rc<RefCell<SolThresholdSigner>>,
}

impl core::fmt::Debug for Engine {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		// Don't print signing keys
		f.debug_struct("Engine")
			.field("node_id", &self.node_id)
			.field("live", &self.live)
			.field("auto_submit_heartbeat", &self.auto_submit_heartbeat)
			.field("last_heartbeat", &self.last_heartbeat)
			.finish()
	}
}

impl Engine {
	fn new(
		node_id: NodeId,
		eth_threshold_signer: Rc<RefCell<EthThresholdSigner>>,
		dot_threshold_signer: Rc<RefCell<DotThresholdSigner>>,
		btc_threshold_signer: Rc<RefCell<BtcThresholdSigner>>,
		sol_threshold_signer: Rc<RefCell<SolThresholdSigner>>,
	) -> Self {
		Engine {
			node_id,
			live: true,
			eth_threshold_signer,
			dot_threshold_signer,
			btc_threshold_signer,
			sol_threshold_signer,
			auto_submit_heartbeat: true,
			last_heartbeat: Default::default(),
		}
	}

	fn is_current_authority(&self) -> bool {
		super::is_current_authority(&self.node_id)
	}

	// Handle events coming in from the state chain
	// TODO have this abstracted out
	fn handle_state_chain_events(&mut self, events: &[RuntimeEvent], cfe_events: &[CfeEvent]) {
		if self.live {
			// Being a CurrentAuthority we would respond to certain events
			if self.is_current_authority() {
				// Note: these aren't events that the engine normally responds to, but
				// we process them here due to the way integration tests are set up
				on_events! {
					events,
					RuntimeEvent::Validator(
						pallet_cf_validator::Event::NewEpoch(_epoch_index)) => {
							self.eth_threshold_signer.borrow_mut().use_proposed_key();
							self.dot_threshold_signer.borrow_mut().use_proposed_key();
							self.btc_threshold_signer.borrow_mut().use_proposed_key();
							self.sol_threshold_signer.borrow_mut().use_proposed_key();
					}

					RuntimeEvent::PolkadotVault(pallet_cf_vaults::Event::<_, PolkadotInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(pallet_cf_environment::Call::witness_polkadot_vault_creation {
								dot_pure_proxy_vault_key: Default::default(),
								tx_id: TxId {
									block_number: 1,
									extrinsic_index: 0,
								},
							}),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::AssethubVault(pallet_cf_vaults::Event::<_, AssethubInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(pallet_cf_environment::Call::witness_assethub_vault_creation {
								hub_pure_proxy_vault_key: Default::default(),
								tx_id: TxId {
									block_number: 1,
									extrinsic_index: 0,
								},
							}),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::BitcoinVault(pallet_cf_vaults::Event::<_, BitcoinInstance>::AwaitingGovernanceActivation { new_public_key }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(pallet_cf_environment::Call::witness_current_bitcoin_block_number_for_key {
								block_number: 0,
								new_public_key: *new_public_key,
							}),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::ArbitrumVault(pallet_cf_vaults::Event::<_, ArbitrumInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(
								pallet_cf_environment::Call::witness_initialize_arbitrum_vault {
									block_number: 1,
								},
							),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::BscVault(pallet_cf_vaults::Event::<_, BscInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(
								pallet_cf_environment::Call::witness_initialize_bsc_vault {
									block_number: 1,
								},
							),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::SolanaVault(pallet_cf_vaults::Event::<_, SolanaInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(
								pallet_cf_environment::Call::witness_initialize_solana_vault {
									block_number: 1,
								},
							),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
					RuntimeEvent::TronVault(pallet_cf_vaults::Event::<_, TronInstance>::AwaitingGovernanceActivation { .. }) => {
						queue_dispatch_extrinsic(
							RuntimeCall::Environment(
								pallet_cf_environment::Call::witness_initialize_tron_vault {
									block_number: 1,
								},
							),
							pallet_cf_governance::RawOrigin::GovernanceApproval.into()
						);
					}
				};
			}

			use cfe_events::CfeEvent;

			for event in cfe_events {
				match event {
					CfeEvent::EvmThresholdSignatureRequest(ThresholdSignatureRequest {
						ceremony_id,
						key,
						signatories,
						payload,
						..
					}) =>
						if signatories.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::EvmThresholdSigner(
									pallet_cf_threshold_signature::Call::signature_success {
										ceremony_id: *ceremony_id,
										signature: self
											.eth_threshold_signer
											.borrow()
											.sign_with_key(*key, payload.as_fixed_bytes()),
									},
								),
								RuntimeOrigin::none(),
							);
						},
					CfeEvent::DotThresholdSignatureRequest(ThresholdSignatureRequest {
						ceremony_id,
						key,
						signatories,
						payload,
						..
					}) =>
						if signatories.contains(&self.node_id) {
							if self.dot_threshold_signer.borrow().is_key_valid(key) {
								queue_dispatch_extrinsic(
									RuntimeCall::PolkadotThresholdSigner(
										pallet_cf_threshold_signature::Call::signature_success {
											ceremony_id: *ceremony_id,
											signature: self
												.dot_threshold_signer
												.borrow()
												.sign_with_key(*key, payload),
										},
									),
									RuntimeOrigin::none(),
								);
							} else {
								let mut offenders = BTreeSet::new();
								offenders.insert(self.node_id.clone());
								queue_dispatch_extrinsic(
								RuntimeCall::PolkadotThresholdSigner(
									pallet_cf_threshold_signature::Call::report_signature_failed {
										ceremony_id: *ceremony_id,
										offenders,
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
							}
						},
					CfeEvent::BtcThresholdSignatureRequest(ThresholdSignatureRequest {
						ceremony_id,
						key,
						signatories,
						payload,
						..
					}) =>
						if signatories.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::BitcoinThresholdSigner(
									pallet_cf_threshold_signature::Call::signature_success {
										ceremony_id: *ceremony_id,
										signature: payload
											.iter()
											.map(|p| {
												self.btc_threshold_signer
													.borrow()
													.sign_with_key(*key, &(p.1))
											})
											.collect::<Vec<_>>(),
									},
								),
								RuntimeOrigin::none(),
							);
						},
					CfeEvent::SolThresholdSignatureRequest(ThresholdSignatureRequest {
						ceremony_id,
						key,
						signatories,
						payload,
						..
					}) =>
						if signatories.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::SolanaThresholdSigner(
									pallet_cf_threshold_signature::Call::signature_success {
										ceremony_id: *ceremony_id,
										signature: self
											.sol_threshold_signer
											.borrow()
											.sign_with_key(*key, payload),
									},
								),
								RuntimeOrigin::none(),
							);
						},
					CfeEvent::EvmKeygenRequest(req) =>
						if req.participants.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::EvmThresholdSigner(
									pallet_cf_threshold_signature::Call::report_keygen_outcome {
										ceremony_id: req.ceremony_id,
										reported_outcome: Ok(self
											.eth_threshold_signer
											.borrow_mut()
											.propose_new_key()),
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
						},
					CfeEvent::DotKeygenRequest(req) =>
						if req.participants.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::PolkadotThresholdSigner(
									pallet_cf_threshold_signature::Call::report_keygen_outcome {
										ceremony_id: req.ceremony_id,
										reported_outcome: Ok(self
											.dot_threshold_signer
											.borrow_mut()
											.propose_new_key()),
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
						},
					CfeEvent::BtcKeygenRequest(req) =>
						if req.participants.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::BitcoinThresholdSigner(
									pallet_cf_threshold_signature::Call::report_keygen_outcome {
										ceremony_id: req.ceremony_id,
										reported_outcome: Ok(self
											.btc_threshold_signer
											.borrow_mut()
											.propose_new_key()),
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
						},
					CfeEvent::SolKeygenRequest(req) =>
						if req.participants.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::SolanaThresholdSigner(
									pallet_cf_threshold_signature::Call::report_keygen_outcome {
										ceremony_id: req.ceremony_id,
										reported_outcome: Ok(self
											.sol_threshold_signer
											.borrow_mut()
											.propose_new_key()),
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
						},
					CfeEvent::BtcKeyHandoverRequest(KeyHandoverRequest {
						ceremony_id,
						sharing_participants,
						receiving_participants,
						..
					}) => {
						let all_participants = sharing_participants
							.union(receiving_participants)
							.cloned()
							.collect::<BTreeSet<_>>();
						if all_participants.contains(&self.node_id) {
							queue_dispatch_extrinsic(
								RuntimeCall::BitcoinThresholdSigner(
									pallet_cf_threshold_signature::Call::report_key_handover_outcome {
										ceremony_id: *ceremony_id,
										reported_outcome: Ok(self
											.btc_threshold_signer
											.borrow_mut()
											.propose_new_key()),
									},
								),
								RuntimeOrigin::signed(self.node_id.clone()),
							);
						}
					},
					_ => {
						// ignored
					},
				}
			}
		}
	}
}

/// Do this after funding.
pub(crate) fn setup_account_and_peer_mapping(node_id: &NodeId) {
	setup_account(node_id);
	setup_peer_mapping(node_id);
}

// Create an account, generate and register the session keys
pub(crate) fn setup_account(node_id: &NodeId) {
	let (keys, proof) = session_keys_and_proof(&node_id.to_string(), node_id);
	assert_ok!(state_chain_runtime::Session::set_keys(
		RuntimeOrigin::signed(node_id.clone()),
		keys,
		proof
	));
}

/// Session keys derived from `seed`, and a proof that `owner` holds their private keys.
pub(crate) fn session_keys_and_proof(seed: &str, owner: &NodeId) -> (SessionKeys, Vec<u8>) {
	use sp_core::{ed25519, proof_of_possession::ProofOfPossessionGenerator, sr25519, Pair};

	let mut aura = sr25519::Pair::from_string(&format!("//{seed}"), None).unwrap();
	let mut grandpa = ed25519::Pair::from_string(&format!("//{seed}"), None).unwrap();
	let owner = owner.encode();
	(
		SessionKeys { aura: aura.public().into(), grandpa: grandpa.public().into() },
		(aura.generate_proof_of_possession(&owner), grandpa.generate_proof_of_possession(&owner))
			.encode(),
	)
}

pub(crate) fn setup_peer_mapping(node_id: &NodeId) {
	let seed = &node_id.clone().to_string();
	let peer_keypair = sp_core::ed25519::Pair::from_legacy_string(seed, None);

	assert_ok!(state_chain_runtime::Validator::register_peer_id(
		RuntimeOrigin::signed(node_id.clone()),
		peer_keypair.public(),
		0,
		0,
		peer_keypair.sign(&node_id.encode()[..]),
	));
}

#[derive(Default, Clone)]
pub struct Network {
	engines: HashMap<NodeId, Engine>,
	pub auto_witness_broadcasts: bool,
	pub state_chain_gateway_contract: ScGatewayContract,

	// Used to initialised the threshold signers of the engines added
	pub eth_threshold_signer: Rc<RefCell<EthThresholdSigner>>,
	pub dot_threshold_signer: Rc<RefCell<DotThresholdSigner>>,
	pub btc_threshold_signer: Rc<RefCell<BtcThresholdSigner>>,
	pub sol_threshold_signer: Rc<RefCell<SolThresholdSigner>>,
}

thread_local! {
	static PENDING_EXTRINSICS: RefCell<VecDeque<(state_chain_runtime::RuntimeCall, RuntimeOrigin)>> = RefCell::default();
	static TIMESTAMP: RefCell<u64> = RefCell::new(SLOT_DURATION);
}

fn queue_dispatch_extrinsic(call: impl Into<RuntimeCall>, origin: RuntimeOrigin) {
	PENDING_EXTRINSICS.with_borrow_mut(|v| {
		v.push_back((call.into(), origin));
	});
}

/// Dispatch all pending extrinsics in the queue.
pub fn dispatch_all_pending_extrinsics() {
	PENDING_EXTRINSICS.with_borrow_mut(|v| {
		v.drain(..).for_each(|(call, origin)| {
			let expect_ok = match call {
				RuntimeCall::EvmThresholdSigner(..) |
				RuntimeCall::PolkadotThresholdSigner(..) |
				RuntimeCall::BitcoinThresholdSigner(..) |
				RuntimeCall::SolanaThresholdSigner(..) |
				RuntimeCall::Environment(..) => {
					// These are allowed to fail, since it is possible to sign things
					// that have already succeeded
					false
				},
				_ => true,
			};
			let res = call.clone().dispatch_bypass_filter(origin);
			if expect_ok && res.is_err() {
				// An extrinsic failed. Log as much info as needed to help debugging.
				match call {
					RuntimeCall::EthereumVault(..) => log::info!(
						"Validator status: {:?}\nVault Status: {:?}",
						Validator::current_rotation_phase(),
						EthereumVault::pending_vault_rotations()
					),
					RuntimeCall::PolkadotVault(..) => log::info!(
						"Validator status: {:?}\nVault Status: {:?}",
						Validator::current_rotation_phase(),
						PolkadotVault::pending_vault_rotations()
					),
					RuntimeCall::AssethubVault(..) => log::info!(
						"Validator status: {:?}\nVault Status: {:?}",
						Validator::current_rotation_phase(),
						AssethubVault::pending_vault_rotations()
					),
					RuntimeCall::BitcoinVault(..) => log::info!(
						"Validator status: {:?}\nVault Status: {:?}",
						Validator::current_rotation_phase(),
						BitcoinVault::pending_vault_rotations()
					),
					RuntimeCall::SolanaVault(..) => log::info!(
						"Validator status: {:?}\nVault Status: {:?}",
						Validator::current_rotation_phase(),
						SolanaVault::pending_vault_rotations()
					),
					RuntimeCall::Validator(..) => log::info!(
						"Validator status: {:?}\nAllVaults Status: {:?}",
						Validator::current_rotation_phase(),
						AllVaults::status()
					),
					_ => {},
				}
				panic!("Extrinsic Failed. Call: {:?} \n Result: {:?}", call, res);
			}
		});
	});
}

// Handle events from contract
pub fn on_contract_event(event: &ContractEvent) {
	match event {
		ContractEvent::Funded { node_id: validator_id, amount, .. } => {
			println!("Funding account {:?}", validator_id);
			pallet_cf_funding::Pallet::<Runtime>::fund_account(
				validator_id.clone(),
				*amount,
				FundingSource::EthTransaction { tx_hash: TX_HASH, funder: ETH_ZERO_ADDRESS },
			);
		},
		ContractEvent::Redeemed { node_id, amount } => {
			let _ =
				pallet_cf_funding::Pallet::<Runtime>::redeemed(node_id.clone(), *amount, TX_HASH);
		},
	}
}

impl Network {
	pub fn live_nodes(&self) -> Vec<NodeId> {
		self.engines
			.iter()
			.filter_map(|(node_id, engine)| if engine.live { Some(node_id.clone()) } else { None })
			.collect()
	}

	pub fn set_active_all_nodes(&mut self, active: bool) {
		self.engines.iter_mut().for_each(|(_, e)| e.live = active);
	}

	pub fn set_auto_heartbeat_all_nodes(&mut self, auto_heartbeat: bool) {
		self.engines
			.iter_mut()
			.for_each(|(_, e)| e.auto_submit_heartbeat = auto_heartbeat);
	}

	pub fn set_auto_witness_broadcasts(&mut self, active: bool) {
		self.auto_witness_broadcasts = active;
	}

	// Create a network which includes the authorities in genesis of number of nodes
	// and return a network and sorted list of nodes within
	pub fn create(num_extra_nodes: u8, existing_nodes: &Vec<NodeId>) -> (Self, Vec<NodeId>) {
		let mut network: Network = Network { auto_witness_broadcasts: true, ..Default::default() };

		// Include any nodes already *created* to the test network
		for node in existing_nodes {
			network.add_engine(node);
			setup_peer_mapping(node);
			assert_ok!(Reputation::heartbeat(RuntimeOrigin::signed(node.clone())));
		}

		// Create the backup nodes
		let mut extra_nodes = Vec::new();
		for _ in 0..num_extra_nodes {
			let node_id = network.create_engine();
			extra_nodes.push(node_id.clone());
		}

		(network, extra_nodes)
	}

	pub fn set_active(&mut self, node_id: &NodeId, active: bool) {
		self.engines.get_mut(node_id).expect("valid node_id").live = active;
	}

	pub fn set_auto_heartbeat(&mut self, node_id: &NodeId, active: bool) {
		self.engines.get_mut(node_id).expect("valid node_id").auto_submit_heartbeat = active;
	}

	pub fn create_engine(&mut self) -> NodeId {
		let node_id = NodeId::from([self.engines.len() as u8; 32]);
		self.add_engine(&node_id);
		node_id
	}

	// Adds an engine to the test network
	pub fn add_engine(&mut self, node_id: &NodeId) {
		self.engines.insert(
			node_id.clone(),
			Engine::new(
				node_id.clone(),
				self.eth_threshold_signer.clone(),
				self.dot_threshold_signer.clone(),
				self.btc_threshold_signer.clone(),
				self.sol_threshold_signer.clone(),
			),
		);
	}

	/// Move to the next epoch, to the block after the completion of Authority rotation.
	pub fn move_to_the_next_epoch(&mut self) {
		let epoch = Validator::epoch_index();
		self.move_to_the_end_of_epoch();
		self.move_forward_blocks(VAULT_ROTATION_BLOCKS);

		assert_eq!(epoch + 1, Validator::epoch_index());
	}

	/// Move to the last block of the epoch - next block will start Authority rotation
	pub fn move_to_the_end_of_epoch(&mut self) {
		let current_block = System::block_number();
		let target = Validator::current_epoch_started_at() + Validator::epoch_duration();
		if target > current_block {
			self.move_forward_blocks(target - current_block - 1)
		}
	}

	// Submits heartbeat for keep alive.
	// If `force_update`, submit heartbeat unconditionally.
	// else, submit according to auto-heartbeat setting and current block_number.
	pub fn submit_heartbeat_all_engines(&mut self, force_update: bool) {
		let current_block = System::block_number();
		self.engines.iter_mut().for_each(|(_, engine)| {
			// only validator roles are allowed to submit heartbeat.
			if AccountRoles::has_account_role(&engine.node_id, AccountRole::Validator) &&
				match force_update {
					true => true,
					false =>
						engine.auto_submit_heartbeat &&
							engine.last_heartbeat + HEARTBEAT_BLOCK_INTERVAL - 1 <= current_block,
				} {
				assert_ok!(Reputation::heartbeat(RuntimeOrigin::signed(engine.node_id.clone())));
				engine.last_heartbeat = current_block;
			}
		});
	}

	fn witnessing_broadcasts(&mut self, cfe_events: &[CfeEvent]) {
		for event in cfe_events {
			match event {
				CfeEvent::EthTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(EthereumInstance, broadcast_id, EVM_FEE,),
				CfeEvent::ArbTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(ArbitrumInstance, broadcast_id, EVM_FEE,),
				CfeEvent::BscTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(BscInstance, broadcast_id, EVM_FEE,),
				CfeEvent::SolTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(SolanaInstance, broadcast_id, 1_000u64, {
						// Manually recover the used Durable Nonces
						if let Some((nonce, hash)) =
							pallet_cf_environment::SolanaUnavailableNonceAccounts::<Runtime>::iter()
								.next()
						{
							Environment::update_sol_nonce(nonce, hash);
						}
					}),
				CfeEvent::DotTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(PolkadotInstance, broadcast_id, 1_000u128,),
				CfeEvent::HubTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(AssethubInstance, broadcast_id, 1_000u128,),
				CfeEvent::TronTxBroadcastRequest(TxBroadcastRequest { broadcast_id, .. }) =>
					witness_broadcast!(TronInstance, broadcast_id, TRON_FEE,),
				_ => {
					// ignored
				},
			}
		}
	}

	pub fn move_forward_blocks(&mut self, n: u32) {
		let start_block = System::block_number() + 1;
		for block_number in start_block..(start_block + n) {
			// Process any external events that have occurred.
			for event in self.state_chain_gateway_contract.events() {
				on_contract_event(&event);
			}
			self.state_chain_gateway_contract.clear();

			// Inherent data.
			let timestamp = TIMESTAMP.with_borrow_mut(|t| std::mem::replace(t, *t + SLOT_DURATION));
			let slot = sp_consensus_aura::Slot::from_timestamp(
				sp_timestamp::Timestamp::new(timestamp),
				SlotDuration::from_millis(SLOT_DURATION),
			);
			let mut inherent_data = InherentData::new();
			inherent_data.put_data(sp_timestamp::INHERENT_IDENTIFIER, &timestamp).unwrap();
			inherent_data
				.put_data(sp_consensus_aura::inherents::INHERENT_IDENTIFIER, &slot)
				.unwrap();

			// Header digest.
			let mut digest = sp_runtime::Digest::default();
			digest.push(sp_runtime::DigestItem::PreRuntime(
				sp_consensus_aura::AURA_ENGINE_ID,
				slot.encode(),
			));

			// Reset events before on_initialise, same as in frame_executive.
			System::reset_events();

			// Initialize
			System::initialize(&block_number, &System::block_hash(block_number), &digest);
			PalletExecutionOrder::on_initialize(block_number);

			// Inherents
			assert_ok!(state_chain_runtime::Timestamp::create_inherent(&inherent_data)
				.unwrap()
				.dispatch_bypass_filter(RuntimeOrigin::none()));

			self.submit_heartbeat_all_engines(false);
			dispatch_all_pending_extrinsics();

			// Provide very large weight to ensure all on_idle processing can occur
			AllPalletsWithSystem::on_idle(
				block_number,
				Weight::from_parts(2_000_000_000_000, u64::MAX),
			);

			// We must finalise this to clear the previous author which is otherwise cached
			PalletExecutionOrder::on_finalize(block_number);
			AllPalletsWithSystem::integrity_test();

			// Engine reacts to events from the State Chain.
			let events = frame_system::Pallet::<Runtime>::events()
				.into_iter()
				.map(|e| e.event)
				.collect::<Vec<RuntimeEvent>>();

			let cfe_events = state_chain_runtime::CfeInterface::get_cfe_events();

			for engine in self.engines.values_mut() {
				engine.handle_state_chain_events(&events, &cfe_events);
			}

			if self.auto_witness_broadcasts {
				self.witnessing_broadcasts(&cfe_events);
			}
		}
	}
}

// Helper function that creates a network, funds backup nodes, and have them join the auction.
pub fn fund_authorities_and_join_auction(
	max_authorities: AuthorityCount,
) -> (network::Network, Vec<NodeId>, Vec<NodeId>) {
	// Create MAX_AUTHORITIES backup nodes and fund them above our genesis
	// authorities The result will be our newly created nodes will be authorities
	// and the genesis authorities will become backup nodes
	let genesis_authorities: Vec<AccountId32> = Validator::current_authorities();
	let (mut testnet, init_backup_nodes) =
		network::Network::create(max_authorities as u8, &genesis_authorities);

	pallet_cf_flip::OffchainFunds::<Runtime>::set(u128::MAX);

	// An initial balance which is greater than the genesis balances
	// We intend for these initially backup nodes to win the auction
	const INITIAL_FUNDING: FlipBalance = genesis::GENESIS_BALANCE * 2;
	for node in &init_backup_nodes {
		testnet.state_chain_gateway_contract.fund_account(node.clone(), INITIAL_FUNDING);
	}

	// Allow the funds to be registered, initialise the account keys and peer
	// ids, register as a validator, then start bidding.
	testnet.move_forward_blocks(2);

	for node in &init_backup_nodes {
		network::Cli::register_as_validator(node, &network::register_operator_for(node));
		network::setup_account_and_peer_mapping(node);
		network::Cli::start_bidding(node);
	}

	testnet.submit_heartbeat_all_engines(true);

	(testnet, genesis_authorities, init_backup_nodes)
}

/// The account of the operator dedicated to `validator`.
pub fn operator_account_for(validator: &NodeId) -> NodeId {
	NodeId::from((*b"operator", validator.clone()).blake2_256())
}

/// Funds and registers, through governance, an operator dedicated to `validator`. With a single
/// validator and no delegators, the validator bids and earns as if it were independent.
#[track_caller]
pub fn register_operator_for(validator: &NodeId) -> NodeId {
	let operator = operator_account_for(validator);
	Funding::fund_account(
		operator.clone(),
		MinimumFunding::<Runtime>::get(),
		FundingSource::EthTransaction { tx_hash: Default::default(), funder: Default::default() },
	);
	assert_ok!(Validator::register_operator(
		pallet_cf_governance::RawOrigin::GovernanceApproval.into(),
		operator.clone(),
		pallet_cf_validator::OperatorSettings {
			fee_bps: pallet_cf_validator::MinimumOperatorFee::<Runtime>::get(),
			delegation_acceptance: pallet_cf_validator::DelegationAcceptance::Deny,
		},
		b"Operator".to_vec().try_into().unwrap(),
	));
	operator
}

pub fn new_account(account_id: &AccountId, role: AccountRole) {
	Funding::fund_account(
		account_id.clone(),
		FLIPPERINOS_PER_FLIP,
		FundingSource::EthTransaction { tx_hash: Default::default(), funder: Default::default() },
	);
	AccountRoles::on_new_account(account_id);
	assert_ok!(AccountRoles::register_account_role(account_id, role));
	assert_events_eq!(
		Runtime,
		RuntimeEvent::AccountRoles(pallet_cf_account_roles::Event::AccountRoleRegistered {
			account_id: account_id.clone(),
			role,
		})
	);
	if role == AccountRole::LiquidityProvider {
		register_refund_addresses(account_id);
	}
	System::reset_events();
}

pub fn register_refund_addresses(account_id: &AccountId) {
	for encoded_address in [
		EncodedAddress::Eth(Default::default()),
		EncodedAddress::Dot(Default::default()),
		EncodedAddress::Btc(
			"bcrt1qs758ursh4q9z627kt3pp5yysm78ddny6txaqgw"
				.as_bytes()
				.to_vec()
				.try_into()
				.unwrap(),
		),
		EncodedAddress::Sol(Default::default()),
	] {
		assert_ok!(LiquidityProvider::register_liquidity_refund_address(
			RuntimeOrigin::signed(account_id.clone()),
			encoded_address
		));
	}
}

pub fn witness_all_outstanding_broadcasts() {
	macro_rules! witness_all_broadcasts {
		($chain_instance:ty, $fee:expr$(,)?) => {{
			witness_all_broadcasts!($chain_instance, $fee, {})
		}};

		($chain_instance:ty, $fee:expr, $extra:block$(,)?$(,)?) => {{
			for (id, _) in
				pallet_cf_broadcast::AwaitingBroadcast::<Runtime, $chain_instance>::iter()
			{
				witness_broadcast!($chain_instance, id, $fee, $extra);
			}
		}};
	}

	witness_all_broadcasts!(EthereumInstance, EVM_FEE);
	witness_all_broadcasts!(ArbitrumInstance, EVM_FEE);
	witness_all_broadcasts!(BscInstance, EVM_FEE);
	witness_all_broadcasts!(SolanaInstance, 1_000u64, {
		// Manually recover the used Durable Nonces
		if let Some((nonce, hash)) =
			pallet_cf_environment::SolanaUnavailableNonceAccounts::<Runtime>::iter().next()
		{
			Environment::update_sol_nonce(nonce, hash);
		}
	});
	witness_all_broadcasts!(PolkadotInstance, 1_000u128);
	witness_all_broadcasts!(AssethubInstance, 1_000u128);
	witness_all_broadcasts!(TronInstance, TRON_FEE);
}
