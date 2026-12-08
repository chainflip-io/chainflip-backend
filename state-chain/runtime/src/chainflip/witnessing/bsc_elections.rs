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
	BscChainTracking, BscIngressEgress, Runtime,
};
use cf_chains::{
	bsc::BscTrackedData,
	evm,
	instances::BscInstance,
	witness_period::{BlockWitnessRange, SaturatingStep},
	Bsc, Chain, DepositChannel,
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

pub type BscElectoralSystemRunner = CompositeRunner<
	(
		BscBlockHeightWitnesserES,
		BscDepositChannelWitnessingES,
		BscVaultDepositWitnessingES,
		BscKeyManagerWitnessingES,
		BscFeeTracking,
		BscLiveness,
	),
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
	RunnerStorageAccess<Runtime, BscInstance>,
	BscElectionHooks,
>;

define_empty_struct! { pub struct BscChain; }

impl ChainTypes for BscChain {
	type ChainBlockNumber = BlockWitnessRange<Bsc>;
	type ChainBlockHash = evm::H256;
	const NAME: &'static str = "Bsc";
}

impl evm::EvmWitnessingConfig for BscChain {
	const WITNESS_FINALIZED_BLOCKS: bool = BSC_WITNESS_FINALIZED_BLOCKS;
}

// BSC's fast finality means the finalized head only lags latest by 1-2 blocks.
pub const BSC_WITNESS_FINALIZED_BLOCKS: bool = true;
/// The block witnessers step over `BlockWitnessRange`s, so this is a number of ranges.
pub const BSC_MAINNET_SAFETY_BUFFER_RANGES: u32 = 4;
/// [`BSC_MAINNET_SAFETY_BUFFER_RANGES`] converted to blocks.
pub const BSC_MAINNET_SAFETY_BUFFER_BLOCKS: u64 =
	BSC_MAINNET_SAFETY_BUFFER_RANGES as u64 * <Bsc as Chain>::WITNESS_PERIOD;
pub const BSC_MAX_SUBMIT_HEADERS_IN_BHW_VOTER: u32 = 8;

#[derive(Clone, Eq, PartialEq, Encode, Decode, DecodeWithMemTracking, Debug, TypeInfo)]
pub enum BscElectoralEvents {
	ReorgDetected { reorged_blocks: RangeInclusive<<BscChain as ChainTypes>::ChainBlockNumber> },
}

// ------------------------ block height tracking ---------------------------
// The electoral system for block height tracking

define_empty_struct! { pub struct BscBlockHeightWitnesser; }

impls! {
	for BscBlockHeightWitnesser:

	// Associating the SM related types to the struct
	BHWTypes {
		type BlockHeightChangeHook = Self;
		type Chain = BscChain;
		type ReorgHook = Self;
		// Engine votes carry up to `MAX_SUBMIT_HEADERS + 2` headers.
		type MaxVoteHeaders = ConstU32<{ BSC_MAX_SUBMIT_HEADERS_IN_BHW_VOTER + 2 }>;
	}

	/// Associating the state machine and consensus mechanism to the struct
	StatemachineElectoralSystemTypes {
		type ValidatorId = <Runtime as Chainflip>::ValidatorId;
		type StateChainBlockNumber = BlockNumberFor<Runtime>;
		type VoteStorage = vote_storage::bitmap::Bitmap<BHWVote<Self>>;

		type OnFinalizeReturnItem = Option<ChainProgress<BscChain>>;

		// the actual state machine and consensus mechanisms of this ES
		type ConsensusMechanism = BlockHeightWitnesserConsensus<Self>;
		type Statemachine = BlockHeightWitnesser<Self>;
	}

	Hook<HookTypeFor<Self, BlockHeightChangeHook>> {
		fn run(&mut self, block_height: <BscChain as ChainTypes>::ChainBlockNumber) {
			if let Err(err) = BscChainTracking::inner_update_chain_height(*block_height.root()) {
				log::error!("Failed to update BSC chain height to {block_height:?}: {:?}", err);
			}
		}
	}

	Hook<HookTypeFor<Self, ReorgHook>> {
		fn run(&mut self, reorged_blocks: RangeInclusive<<BscChain as ChainTypes>::ChainBlockNumber>) {
			pallet_cf_elections::Pallet::<Runtime, BscInstance>::deposit_event(
				pallet_cf_elections::Event::ElectoralEvent(BscElectoralEvents::ReorgDetected {
					reorged_blocks
				})
			);
		}
	}
}

/// Generating the state machine-based electoral system
pub type BscBlockHeightWitnesserES = StatemachineElectoralSystem<BscBlockHeightWitnesser>;

// ------------------------ deposit channel witnessing ---------------------------
// The electoral system for deposit channel witnessing
define_empty_struct! { pub struct BscDepositChannelWitnessing; }

impl BlockWitnesserInstance for BscDepositChannelWitnessing {
	const BWNAME: &'static str = "DepositChannel";
	type Runtime = Runtime;
	type Chain = BscChain;
	type BlockEntry = DepositWitness<Bsc>;
	type ElectionProperties = Vec<DepositChannel<Bsc>>;
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, BscInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_ingress_egress::Config<BscInstance>>::SafeMode as Get<
			pallet_cf_ingress_egress::PalletSafeMode<BscInstance>,
		>>::get()
		.deposit_channel_witnessing_enabled
	}

	fn election_properties(
		block_heights: &[ChainBlockNumberOf<Self::Chain>],
	) -> Vec<Self::ElectionProperties> {
		// One pass over the deposit channels for the whole batch, rather than one per height.
		let channels = BscIngressEgress::all_deposit_channels();
		block_heights
			.iter()
			.map(|height| {
				// Look ahead by the safety buffer so deposits reorged into blocks before a
				// channel's `opened_at` are still witnessed (see `bitcoin_elections.rs`).
				BscIngressEgress::filter_active_deposit_channels(
					&channels,
					*height.saturating_forward(BSC_MAINNET_SAFETY_BUFFER_RANGES as usize).root(),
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
		ProcessedUpTo::<Runtime, BscInstance>::set(
			*up_to.saturating_backward(BSC_MAINNET_SAFETY_BUFFER_RANGES as usize).root(),
		);
	}
}

/// Generating the state machine-based electoral system
pub type BscDepositChannelWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<BscDepositChannelWitnessing>>;

// ------------------------ vault deposit witnessing ---------------------------
// The electoral system for vault deposit witnessing
define_empty_struct! { pub struct BscVaultDepositWitnessing; }

impl BlockWitnesserInstance for BscVaultDepositWitnessing {
	const BWNAME: &'static str = "VaultDeposit";
	type Runtime = Runtime;
	type Chain = BscChain;
	type BlockEntry = EvmVaultContractEvent<Runtime, BscInstance>;
	type ElectionProperties = ();
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, BscInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_ingress_egress::Config<BscInstance>>::SafeMode as Get<
			pallet_cf_ingress_egress::PalletSafeMode<BscInstance>,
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
pub type BscVaultDepositWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<BscVaultDepositWitnessing>>;

// ------------------------ Key Manager witnessing ---------------------------
define_empty_struct! { pub struct BscKeyManagerWitnessing; }

impl BlockWitnesserInstance for BscKeyManagerWitnessing {
	const BWNAME: &'static str = "KeyManager";
	type Runtime = Runtime;
	type Chain = BscChain;
	type BlockEntry = EvmKeyManagerEvent<Runtime, BscInstance>;
	type ElectionProperties = ();
	type ExecutionTarget = pallet_hooks::PalletHooks<Runtime, BscInstance>;
	type WitnessRules = JustWitnessAtSafetyMargin<Self::BlockEntry>;

	fn is_enabled() -> bool {
		<<Runtime as pallet_cf_elections::Config<BscInstance>>::SafeMode as Get<
			BscElectionsSafeMode,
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
pub type BscKeyManagerWitnessingES =
	StatemachineElectoralSystem<GenericBlockWitnesser<BscKeyManagerWitnessing>>;

// ------------------------ liveness ---------------------------
pub type BscLiveness = Liveness<
	<Bsc as Chain>::ChainBlockNumber,
	evm::H256,
	ReportFailedLivenessCheck<Bsc>,
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
>;

// ------------------------ fee tracking ---------------------------
pub const FEE_HISTORY_WINDOW: u64 = 5;
pub const PRIORITY_FEE_PERCENTILE: u64 = 50;

pub struct BscFeeUpdateHook;
impl UpdateFeeHook<BscTrackedData> for BscFeeUpdateHook {
	fn update_fee(fee: BscTrackedData) {
		if let Err(err) = BscChainTracking::inner_update_fee(fee) {
			log::error!("Failed to update BSC fees to {fee:#?}: {err:?}");
		}
	}
}

pub type BscFeeTracking = UnsafeMedian<
	BscTrackedData,
	(u64, u64),
	BscFeeUpdateHook,
	<Runtime as Chainflip>::ValidatorId,
	BlockNumberFor<Runtime>,
>;

pub struct BscElectionHooks;

impl
	Hooks<
		BscBlockHeightWitnesserES,
		BscDepositChannelWitnessingES,
		BscVaultDepositWitnessingES,
		BscKeyManagerWitnessingES,
		BscFeeTracking,
		BscLiveness,
	> for BscElectionHooks
{
	fn on_finalize(
		(block_height_witnesser_identifiers, deposit_channel_witnessing_identifiers, vault_deposits_identifiers, key_manager_identifiers, fee_identifiers, liveness_identifiers): (
			Vec<
				ElectionIdentifier<
					<BscBlockHeightWitnesserES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<BscDepositChannelWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<BscVaultDepositWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<BscKeyManagerWitnessingES as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<BscLiveness as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
			Vec<
				ElectionIdentifier<
					<BscFeeTracking as ElectoralSystemTypes>::ElectionIdentifierExtra,
				>,
			>,
		),
	) -> Result<(), CorruptStorageError> {
		let current_sc_block_number = crate::System::block_number();

		if let Some(ingress_safety_margin) =
			pallet_cf_ingress_egress::WitnessSafetyMargin::<Runtime, BscInstance>::get()
		{
			pallet_cf_elections::ElectoralUnsynchronisedSettings::<Runtime, BscInstance>::mutate_extant(|settings|  {
				// We apply the safety margin to *all* BlockWitnessers. On EVM chains we have the same safety margin for
				// ingresses and egresses since egresses are entangled with other other stuff in the KeyManager BW.
				settings.1.safety_margin = ingress_safety_margin as u32;
				settings.2.safety_margin = ingress_safety_margin as u32;
				settings.3.safety_margin = ingress_safety_margin as u32;
			});
		}

		let chain_progress = BscBlockHeightWitnesserES::on_finalize::<
			DerivedElectoralAccess<
				_,
				BscBlockHeightWitnesserES,
				RunnerStorageAccess<Runtime, BscInstance>,
			>,
		>(block_height_witnesser_identifiers, &Vec::from([()]))?;

		BscDepositChannelWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				BscDepositChannelWitnessingES,
				RunnerStorageAccess<Runtime, BscInstance>,
			>,
		>(deposit_channel_witnessing_identifiers, &chain_progress.clone())?;

		BscVaultDepositWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				BscVaultDepositWitnessingES,
				RunnerStorageAccess<Runtime, BscInstance>,
			>,
		>(vault_deposits_identifiers, &chain_progress.clone())?;

		BscKeyManagerWitnessingES::on_finalize::<
			DerivedElectoralAccess<
				_,
				BscKeyManagerWitnessingES,
				RunnerStorageAccess<Runtime, BscInstance>,
			>,
		>(key_manager_identifiers, &chain_progress.clone())?;

		BscFeeTracking::on_finalize::<
			DerivedElectoralAccess<_, BscFeeTracking, RunnerStorageAccess<Runtime, BscInstance>>,
		>(fee_identifiers, &current_sc_block_number)?;

		BscLiveness::on_finalize::<
			DerivedElectoralAccess<_, BscLiveness, RunnerStorageAccess<Runtime, BscInstance>>,
		>(
			liveness_identifiers,
			&(
				crate::System::block_number(),
				pallet_cf_chain_tracking::CurrentChainState::<Runtime, BscInstance>::get()
					.unwrap()
					.block_height
					// We subtract the safety buffer so we don't ask for liveness for blocks that
					// could be reorged out.
					.saturating_sub(BSC_MAINNET_SAFETY_BUFFER_BLOCKS),
				crate::Validator::current_epoch(),
			),
		)?;

		Ok(())
	}
}

pub fn initial_state() -> InitialStateOf<Runtime, BscInstance> {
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
			BlockHeightWitnesserSettings { safety_buffer: BSC_MAINNET_SAFETY_BUFFER_RANGES },
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 2,
				safety_buffer: BSC_MAINNET_SAFETY_BUFFER_RANGES,
			},
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 2,
				safety_buffer: BSC_MAINNET_SAFETY_BUFFER_RANGES,
			},
			BlockWitnesserSettings {
				max_ongoing_elections: 15,
				max_optimistic_elections: 1,
				safety_margin: 2,
				safety_buffer: BSC_MAINNET_SAFETY_BUFFER_RANGES,
			},
			Default::default(),
			(),
		),
		settings: (
			Default::default(),
			Default::default(),
			Default::default(),
			Default::default(),
			(FEE_HISTORY_WINDOW, PRIORITY_FEE_PERCENTILE),
			LIVENESS_CHECK_DURATION,
		),
		shared_data_reference_lifetime: 8,
	}
}

impl_pallet_safe_mode! {
	BscElectionsSafeMode;

	key_manager_witnessing,
}

#[derive(Clone, PartialEq, Eq, Debug, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub enum ElectionTypes {
	DepositChannels(<BscDepositChannelWitnessing as BlockWitnesserInstance>::ElectionProperties),
	Vaults(()),
	KeyManager(()),
}

pub struct ElectoralSystemConfiguration;
impl pallet_cf_elections::ElectoralSystemConfiguration for ElectoralSystemConfiguration {
	type SafeMode = BscElectionsSafeMode;

	type ElectoralEvents = BscElectoralEvents;

	type Properties = (<BscChain as ChainTypes>::ChainBlockNumber, ElectionTypes);

	fn start(properties: Self::Properties) {
		let (block_height, election_type) = properties.clone();
		match election_type {
			ElectionTypes::DepositChannels(channels) => {
				if let Err(e) =
					RunnerStorageAccess::<Runtime, BscInstance>::mutate_unsynchronised_state(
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
					RunnerStorageAccess::<Runtime, BscInstance>::mutate_unsynchronised_state(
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
					RunnerStorageAccess::<Runtime, BscInstance>::mutate_unsynchronised_state(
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
	use cf_chains::{assets::bsc, evm::DeploymentStatus};
	use pallet_cf_ingress_egress::{
		BoostStatus, ChannelAction, DepositChannelDetails, DepositChannelLookup,
	};

	const PERIOD: u64 = <Bsc as Chain>::WITNESS_PERIOD;

	fn range(root: u64) -> BlockWitnessRange<Bsc> {
		BlockWitnessRange::try_new(root).unwrap()
	}

	#[test]
	fn election_properties_look_ahead_is_measured_in_witness_ranges() {
		sp_io::TestExternalities::new_empty().execute_with(|| {
			let buffer = BSC_MAINNET_SAFETY_BUFFER_RANGES as u64;
			let opened_at = 100 * PERIOD;
			let address = Default::default();
			DepositChannelLookup::<Runtime, BscInstance>::insert(
				address,
				DepositChannelDetails {
					owner: AccountId::new([0; 32]),
					deposit_channel: DepositChannel {
						channel_id: 1,
						address,
						asset: bsc::Asset::Bnb,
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

			let properties = BscDepositChannelWitnessing::election_properties(&[
				range(opened_at - (buffer + 1) * PERIOD),
				range(opened_at - buffer * PERIOD),
				range(opened_at),
			]);

			assert_eq!(properties.iter().map(Vec::len).collect::<Vec<_>>(), vec![0, 1, 1]);
		});
	}
}
