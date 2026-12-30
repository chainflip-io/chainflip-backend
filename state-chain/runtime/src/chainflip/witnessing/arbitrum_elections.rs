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
use core::ops::RangeInclusive;

use crate::{
	chainflip::{
		witnessing::pallet_hooks::{self, EvmKeyManagerEvent, EvmVaultContractEvent},
		ReportFailedLivenessCheck,
	},
	constants::common::LIVENESS_CHECK_DURATION,
	ArbitrumChainTracking, ArbitrumIngressEgress, Runtime,
};
use cf_chains::{
	arb::ArbitrumTrackedData,
	evm,
	instances::ArbitrumInstance,
	witness_period::{BlockWitnessRange, SaturatingStep},
	Arbitrum, Chain, DepositChannel,
};
use cf_traits::{impl_pallet_safe_mode, Chainflip, Hook};
use cf_utilities::{define_empty_struct, impls};
use codec::DecodeWithMemTracking;
use frame_system::pallet_prelude::BlockNumberFor;
use pallet_cf_elections::{
	electoral_system::ElectoralSystem,
	electoral_system_runner::RunnerStorageAccessTrait,
	electoral_systems::{
		block_height_witnesser::{
			consensus::BlockHeightWitnesserConsensus, primitives::BHWVote,
			state_machine::BlockHeightWitnesser, BHWTypes, BlockHeightChangeHook,
			BlockHeightWitnesserSettings, ChainBlockNumberOf, ChainProgress, ChainTypes, ReorgHook,
		},
		block_witnesser::{
			instance::{BlockWitnesserInstance, GenericBlockWitnesser, JustWitnessAtSafetyMargin},
			state_machine::{BWElectionType, BlockWitnesserSettings, HookTypeFor},
		},
		composite::{
			tuple_6_impls::{DerivedElectoralAccess, Hooks},
			CompositeRunner,
		},
		liveness::Liveness,
		state_machine::state_machine_es::{
			StatemachineElectoralSystem, StatemachineElectoralSystemTypes,
		},
		unsafe_median::{UnsafeMedian, UpdateFeeHook},
	},
	vote_storage, CorruptStorageError, ElectionIdentifier, ElectoralSystemTypes, InitialState,
	InitialStateOf, RunnerStorageAccess,
};
use pallet_cf_ingress_egress::{DepositWitness, ProcessedUpTo};
use scale_info::TypeInfo;
use sp_core::{ConstU32, Decode, Encode, Get};
use sp_std::vec::Vec;

pub type ArbitrumElectoralSystemRunner = CompositeRunner<
	(
		ArbitrumBlockHeightWitnesserES,
		ArbitrumDepositChannelWitnessingES,
		ArbitrumVaultDepositWitnessingES,
		ArbitrumKeyManagerWitnessingES,
		ArbitrumFeeTracking,
		ArbitrumLiveness,
	),
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
	RunnerStorageAccess<Runtime, ArbitrumInstance>,
	ArbitrumElectionHooks,
>;

define_empty_struct! { pub struct ArbitrumChain; }

impl ChainTypes for ArbitrumChain {
	type ChainBlockNumber = BlockWitnessRange<Arbitrum>;
	type ChainBlockHash = evm::H256;
	const NAME: &'static str = "Arbitrum";
}

impl evm::EvmWitnessingConfig for ArbitrumChain {
	const WITNESS_FINALIZED_BLOCKS: bool = ARBITRUM_WITNESS_FINALIZED_BLOCKS;
}

pub const ARBITRUM_WITNESS_FINALIZED_BLOCKS: bool = false;
/// The block witnessers step over `BlockWitnessRange`s, so this is a number of ranges.
pub const ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES: u32 = 8;
/// [`ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES`] converted to blocks.
pub const ARBITRUM_MAINNET_SAFETY_BUFFER_BLOCKS: u64 =
	ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES as u64 * <Arbitrum as Chain>::WITNESS_PERIOD;
pub const ARBITRUM_MAX_SUBMIT_HEADERS_IN_BHW_VOTER: u32 = 8;

#[derive(Clone, Eq, PartialEq, Encode, Decode, DecodeWithMemTracking, Debug, TypeInfo)]
pub enum ArbitrumElectoralEvents {
	ReorgDetected {
		reorged_blocks: RangeInclusive<<ArbitrumChain as ChainTypes>::ChainBlockNumber>,
	},
}

// ------------------------ block height tracking ---------------------------
// The electoral system for block height tracking

define_empty_struct! { pub struct ArbitrumBlockHeightWitnesser; }

impls! {
	for ArbitrumBlockHeightWitnesser:

	// Associating the SM related types to the struct
	BHWTypes {
		type BlockHeightChangeHook = Self;
		type Chain = ArbitrumChain;
		type ReorgHook = Self;
		// Engine votes carry up to `MAX_SUBMIT_HEADERS + 2` headers.
		type MaxVoteHeaders = ConstU32<{ ARBITRUM_MAX_SUBMIT_HEADERS_IN_BHW_VOTER + 2 }>;
	}

	/// Associating the state machine and consensus mechanism to the struct
	StatemachineElectoralSystemTypes {
		type ValidatorId = <Runtime as Chainflip>::ValidatorId;
		type StateChainBlockNumber = BlockNumberFor<Runtime>;
		type VoteStorage = vote_storage::bitmap::Bitmap<BHWVote<Self>>;

		type OnFinalizeReturnItem = Option<ChainProgress<ArbitrumChain>>;

		// the actual state machine and consensus mechanisms of this ES
		type ConsensusMechanism = BlockHeightWitnesserConsensus<Self>;
		type Statemachine = BlockHeightWitnesser<Self>;
	}

	Hook<HookTypeFor<Self, BlockHeightChangeHook>> {
		fn run(&mut self, block_height: <ArbitrumChain as ChainTypes>::ChainBlockNumber) {
			if let Err(err) = ArbitrumChainTracking::inner_update_chain_height(*block_height.root()) {
				log::error!("Failed to update arb chain height to {block_height:?}: {:?}", err);
			}
		}
	}

	Hook<HookTypeFor<Self, ReorgHook>> {
		fn run(&mut self, reorged_blocks: RangeInclusive<<ArbitrumChain as ChainTypes>::ChainBlockNumber>) {
			pallet_cf_elections::Pallet::<Runtime, ArbitrumInstance>::deposit_event(
				pallet_cf_elections::Event::ElectoralEvent(ArbitrumElectoralEvents::ReorgDetected {
					reorged_blocks
				})
			);
		}
	}
}

/// Generating the state machine-based electoral system
pub type ArbitrumBlockHeightWitnesserES = StatemachineElectoralSystem<ArbitrumBlockHeightWitnesser>;

// ------------------------ deposit channel witnessing ---------------------------
// The electoral system for deposit channel witnessing
define_empty_struct! { pub struct ArbitrumDepositChannelWitnessing; }

impl BlockWitnesserInstance for ArbitrumDepositChannelWitnessing {
	const BWNAME: &'static str = "DepositChannel";
	type Runtime = Runtime;
	type Chain = ArbitrumChain;
	type BlockEntry = DepositWitness<Arbitrum>;
	type ElectionProperties = Vec<DepositChannel<Arbitrum>>;
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, ArbitrumInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_ingress_egress::Config<ArbitrumInstance>>::SafeMode as Get<
			pallet_cf_ingress_egress::PalletSafeMode<ArbitrumInstance>,
		>>::get()
		.deposit_channel_witnessing_enabled
	}

	fn election_properties(
		block_heights: &[ChainBlockNumberOf<Self::Chain>],
	) -> Vec<Self::ElectionProperties> {
		// One pass over the deposit channels for the whole batch, rather than one per height.
		let channels = ArbitrumIngressEgress::all_deposit_channels();
		block_heights
			.iter()
			.map(|height| {
				// Look ahead by the safety buffer so deposits reorged into blocks before a
				// channel's `opened_at` are still witnessed (see `bitcoin_elections.rs`).
				ArbitrumIngressEgress::filter_active_deposit_channels(
					&channels,
					*height
						.saturating_forward(ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES as usize)
						.root(),
					*height.root(),
				)
				.into_iter()
				.map(|deposit_channel_details| deposit_channel_details.deposit_channel)
				.collect()
			})
			.collect()
	}

	fn processed_up_to(up_to: ChainBlockNumberOf<Self::Chain>) {
		// we go back SAFETY_BUFFER, such that we only actually expire once this many witness
		// ranges have been additionally processed.
		ProcessedUpTo::<Runtime, ArbitrumInstance>::set(
			*up_to.saturating_backward(ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES as usize).root(),
		);
	}
}

/// Generating the state machine-based electoral system
pub type ArbitrumDepositChannelWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<ArbitrumDepositChannelWitnessing>>;

// ------------------------ vault deposit witnessing ---------------------------
// The electoral system for vault deposit witnessing
define_empty_struct! { pub struct ArbitrumVaultDepositWitnessing; }

impl BlockWitnesserInstance for ArbitrumVaultDepositWitnessing {
	const BWNAME: &'static str = "VaultDeposit";
	type Runtime = Runtime;
	type Chain = ArbitrumChain;
	type BlockEntry = EvmVaultContractEvent<Runtime, ArbitrumInstance>;
	type ElectionProperties = ();
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, ArbitrumInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_ingress_egress::Config<ArbitrumInstance>>::SafeMode as Get<
			pallet_cf_ingress_egress::PalletSafeMode<ArbitrumInstance>,
		>>::get()
		.vault_deposit_witnessing_enabled
	}

	fn election_properties(
		block_heights: &[pallet_cf_elections::electoral_systems::block_height_witnesser::ChainBlockNumberOf<Self::Chain>],
	) -> Vec<Self::ElectionProperties> {
		// Vault address doesn't change, it is read by the engine on startup
		block_heights.iter().map(|_| ()).collect()
	}

	fn processed_up_to(
		_block_height: pallet_cf_elections::electoral_systems::block_height_witnesser::ChainBlockNumberOf<Self::Chain>,
	) {
		// NO-OP (processed_up_to is required only for deposit channels)
	}
}

/// Generating the state machine-based electoral system
pub type ArbitrumVaultDepositWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<ArbitrumVaultDepositWitnessing>>;

// ------------------------ Key Manager witnessing ---------------------------
define_empty_struct! { pub struct ArbitrumKeyManagerWitnessing; }

impl BlockWitnesserInstance for ArbitrumKeyManagerWitnessing {
	const BWNAME: &'static str = "KeyManager";
	type Runtime = Runtime;
	type Chain = ArbitrumChain;
	type BlockEntry = EvmKeyManagerEvent<Runtime, ArbitrumInstance>;
	type ElectionProperties = ();
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, ArbitrumInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_elections::Config<ArbitrumInstance>>::SafeMode as Get<
			ArbitrumElectionsSafeMode,
		>>::get()
		.key_manager_witnessing
	}

	fn election_properties(
		block_heights: &[ChainBlockNumberOf<Self::Chain>],
	) -> Vec<Self::ElectionProperties> {
		// KeyManager address doesn't change, it is read by the engine on startup
		block_heights.iter().map(|_| ()).collect()
	}

	fn processed_up_to(_block_height: ChainBlockNumberOf<Self::Chain>) {
		// NO-OP (processed_up_to is required only for deposit channels)
	}
}

/// Generating the state machine-based electoral system
pub type ArbitrumKeyManagerWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<ArbitrumKeyManagerWitnessing>>;

// ------------------------ liveness ---------------------------
pub type ArbitrumLiveness = Liveness<
	<Arbitrum as Chain>::ChainBlockNumber,
	evm::H256,
	ReportFailedLivenessCheck<Arbitrum>,
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
>;

// ------------------------ fee tracking ---------------------------
pub struct ArbitrumFeeUpdateHook;
impl UpdateFeeHook<ArbitrumTrackedData> for ArbitrumFeeUpdateHook {
	fn update_fee(fee: ArbitrumTrackedData) {
		if let Err(err) = ArbitrumChainTracking::inner_update_fee(fee) {
			log::error!("Failed to update arb fees to {fee:#?}: {err:?}");
		}
	}
}

pub type ArbitrumFeeTracking = UnsafeMedian<
	ArbitrumTrackedData,
	(),
	ArbitrumFeeUpdateHook,
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
>;

pub struct ArbitrumElectionHooks;

impl
	Hooks<
		ArbitrumBlockHeightWitnesserES,
		ArbitrumDepositChannelWitnessingES,
		ArbitrumVaultDepositWitnessingES,
		ArbitrumKeyManagerWitnessingES,
		ArbitrumFeeTracking,
		ArbitrumLiveness,
	> for ArbitrumElectionHooks
{
	fn on_finalize(
		(block_height_witnesser_identifiers, deposit_channel_witnessing_identifiers, vault_deposits_identifiers, key_manager_identifiers, fee_identifiers, liveness_identifiers): (
			Vec<
				ElectionIdentifier<
					<ArbitrumBlockHeightWitnesserES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<ArbitrumDepositChannelWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<ArbitrumVaultDepositWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<ArbitrumKeyManagerWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<ArbitrumFeeTracking as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<ArbitrumLiveness as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
		),
	) -> Result<(), CorruptStorageError> {
		let current_sc_block_number = crate::System::block_number();

		if let Some(ingress_safety_margin) =
			pallet_cf_ingress_egress::WitnessSafetyMargin::<Runtime, ArbitrumInstance>::get()
		{
			pallet_cf_elections::ElectoralUnsynchronisedSettings::<Runtime, ArbitrumInstance>::mutate_extant(|settings|  {
				// We apply the safety margin to *all* BlockWitnessers. On EVM chains we have the same safety margin for
				// ingresses and egresses since egresses are entangled with other other stuff in the KeyManager BW.
				settings.1.safety_margin = ingress_safety_margin as u32;
				settings.2.safety_margin = ingress_safety_margin as u32;
				settings.3.safety_margin = ingress_safety_margin as u32;
			});
		}

		let chain_progress = ArbitrumBlockHeightWitnesserES::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumBlockHeightWitnesserES,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(block_height_witnesser_identifiers, &Vec::from([()]))?;

		ArbitrumDepositChannelWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumDepositChannelWitnessingES,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(deposit_channel_witnessing_identifiers, &chain_progress.clone())?;

		ArbitrumVaultDepositWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumVaultDepositWitnessingES,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(vault_deposits_identifiers, &chain_progress.clone())?;

		ArbitrumKeyManagerWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumKeyManagerWitnessingES,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(key_manager_identifiers, &chain_progress.clone())?;

		ArbitrumFeeTracking::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumFeeTracking,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(fee_identifiers, &current_sc_block_number)?;

		ArbitrumLiveness::on_finalize::<
			DerivedElectoralAccess<
				_,
				ArbitrumLiveness,
				RunnerStorageAccess<Runtime, ArbitrumInstance>,
			>,
		>(
			liveness_identifiers,
			&(
				crate::System::block_number(),
				pallet_cf_chain_tracking::CurrentChainState::<Runtime, ArbitrumInstance>::get()
					.unwrap()
					.block_height
					// We subtract the safety buffer so we don't ask for liveness for blocks that
					// could be reorged out.
					.saturating_sub(ARBITRUM_MAINNET_SAFETY_BUFFER_BLOCKS),
				crate::Validator::current_epoch(),
			),
		)?;

		Ok(())
	}
}

pub fn initial_state() -> InitialStateOf<Runtime, ArbitrumInstance> {
	InitialState {
		unsynchronised_state: (
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
		),
		unsynchronised_settings: (
			BlockHeightWitnesserSettings { safety_buffer: ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES },
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 1,
				safety_buffer: ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES,
			},
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 1,
				safety_buffer: ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES,
			},
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 1,
				safety_buffer: ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES,
			},
			Default::default(),
			(),
		),
		settings: (
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
			LIVENESS_CHECK_DURATION,
		),
		shared_data_reference_lifetime: 8,
	}
}

impl_pallet_safe_mode! {
	ArbitrumElectionsSafeMode;

	key_manager_witnessing,
}

#[derive(Clone, PartialEq, Eq, Debug, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub enum ElectionTypes {
	DepositChannels(
		<ArbitrumDepositChannelWitnessing as BlockWitnesserInstance>::ElectionProperties,
	),
	Vaults(()),
	KeyManager(()),
}

pub struct ElectoralSystemConfiguration;
impl pallet_cf_elections::ElectoralSystemConfiguration for ElectoralSystemConfiguration {
	type SafeMode = ArbitrumElectionsSafeMode;

	type ElectoralEvents = ArbitrumElectoralEvents;

	type Properties = (<ArbitrumChain as ChainTypes>::ChainBlockNumber, ElectionTypes);

	fn start(properties: Self::Properties) {
		let (block_height, election_type) = properties.clone();
		match election_type {
			ElectionTypes::DepositChannels(channels) => {
				if let Err(e) =
					RunnerStorageAccess::<Runtime, ArbitrumInstance>::mutate_unsynchronised_state(
						|state: &mut (_, _, _, _, _, _)| {
							state
								.1
								.elections
								.ongoing
								.entry(block_height)
								.or_insert(BWElectionType::Governance(channels));
							Ok(())
						},
					) {
					log::error!("{e:?}: Failed to create governance election with properties: {properties:?}");
				}
			},
			ElectionTypes::Vaults(_) =>
				if let Err(e) =
					RunnerStorageAccess::<Runtime, ArbitrumInstance>::mutate_unsynchronised_state(
						|state: &mut (_, _, _, _, _, _)| {
							state
								.2
								.elections
								.ongoing
								.entry(block_height)
								.or_insert(BWElectionType::Governance(()));
							Ok(())
						},
					) {
					log::error!("{e:?}: Failed to create vault witnessing governance election with properties for block {block_height:?}");
				},
			ElectionTypes::KeyManager(_) =>
				if let Err(e) =
					RunnerStorageAccess::<Runtime, ArbitrumInstance>::mutate_unsynchronised_state(
						|state: &mut (_, _, _, _, _, _)| {
							state
								.3
								.elections
								.ongoing
								.entry(block_height)
								.or_insert(BWElectionType::Governance(()));
							Ok(())
						},
					) {
					log::error!("{e:?}: Failed to create key manager witnessing governance election with properties for block {block_height:?}");
				},
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::AccountId;
	use cf_chains::{assets::arb, evm::DeploymentStatus};
	use pallet_cf_ingress_egress::{
		BoostStatus, ChannelAction, DepositChannelDetails, DepositChannelLookup,
	};

	const PERIOD: u64 = <Arbitrum as Chain>::WITNESS_PERIOD;

	fn range(root: u64) -> BlockWitnessRange<Arbitrum> {
		BlockWitnessRange::try_new(root).unwrap()
	}

	#[test]
	fn election_properties_look_ahead_is_measured_in_witness_ranges() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			let buffer = ARBITRUM_MAINNET_SAFETY_BUFFER_RANGES as u64;
			let opened_at = 100 * PERIOD;
			let address = Default::default();
			DepositChannelLookup::<Runtime, ArbitrumInstance>::insert(
				address,
				DepositChannelDetails {
					owner: AccountId::new([0; 32]),
					deposit_channel: DepositChannel {
						channel_id: 1,
						address,
						asset: arb::Asset::ArbEth,
						state: DeploymentStatus::default(),
					},
					opened_at,
					expires_at: opened_at + 1000 * PERIOD,
					action: ChannelAction::Unrefundable,
					boost_fee: 0,
					boost_status: BoostStatus::NotBoosted,
					is_marked_for_rejection: false,
				},
			);

			let properties = ArbitrumDepositChannelWitnessing::election_properties(&[
				range(opened_at - (buffer + 1) * PERIOD),
				range(opened_at - buffer * PERIOD),
				range(opened_at),
			]);

			assert_eq!(properties.iter().map(Vec::len).collect::<Vec<_>>(), vec![0, 1, 1]);
		});
	}
}
