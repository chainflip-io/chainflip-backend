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

#![cfg_attr(not(feature = "std"), no_std)]
#![doc = include_str!("../README.md")]
#![doc = include_str!("../../cf-doc-head.md")]
#![allow(clippy::allow_attributes)]

use crate::submit_runtime_call::{
	batch_all, weight_and_dispatch_class, ChainflipExtrinsic, SignatureData,
};
pub use crate::submit_runtime_call::{
	build_domain_data, is_valid_signature, BatchedCalls, EthEncodingType, SolEncodingType,
	TransactionMetadata, DOMAIN_OFFCHAIN_PREFIX, MAX_BATCHED_CALLS, MAX_NON_NATIVE_CALL_SIZE,
};
use cf_chains::{
	btc::{
		api::{SelectedUtxosAndChangeAmount, UtxoSelectionType},
		deposit_address::DepositAddress,
		utxo_selection::{self, select_utxos_for_consolidation, select_utxos_from_pool},
		AggKey, Bitcoin, BitcoinUtxoDiscardReason, BtcAmount, DiscardedBitcoinUtxo, Utxo, UtxoId,
		BITCOIN_DUST_LIMIT, CHANGE_ADDRESS_SALT,
	},
	dot::{Polkadot, PolkadotAccountId, PolkadotHash, PolkadotIndex},
	evm::{verify_evm_signature, Address as EvmAddress, Signature as EthereumSignature},
	hub::{Assethub, OutputAccountId},
	sol::{
		api::{DurableNonceAndAccount, SolanaApi, SolanaEnvironment, SolanaGovCall},
		verify_sol_signature, SolAddress, SolApiEnvironment, SolHash, SolSignature, Solana,
		NONCE_NUMBER_CRITICAL_NONCES,
	},
	tron::Tron,
	Chain,
};
use cf_primitives::{
	chains::assets::{
		arb::Asset as ArbAsset, bsc::Asset as BscAsset, eth::Asset as EthAsset,
		tron::Asset as TrxAsset,
	},
	Asset, AssetAmount, BlockNumber, BroadcastId, ChainflipNetwork, ForeignChain,
	NetworkEnvironment, P2pTransport, SemVer,
};
use cf_traits::{
	elections::{authorise_voter, ElectionInstance, ElectionInstancesVoting},
	Broadcaster, ChainflipNetworkInfo, CompatibleCfeVersions, FailedDepositRecovery,
	FailedDepositRecoveryOutcome, FailedDepositReference, GetBitcoinFeeInfo, KeyProvider,
	NetworkEnvironmentProvider, SafeMode, SolanaNonceWatch,
};
use codec::{Decode, Encode};
use frame_support::{
	dispatch::{DispatchResult, GetDispatchInfo},
	pallet_prelude::{InvalidTransaction, *},
	sp_runtime::{traits::Get, AccountId32, DispatchError},
	traits::{IsSubType, StorageVersion, UnfilteredDispatchable},
	unsigned::{TransactionValidity, ValidateUnsigned},
};
use frame_system::{pallet_prelude::*, WeightInfo as SystemWeightInfo};
pub use pallet::*;
use sp_std::{boxed::Box, collections::btree_set::BTreeSet, vec, vec::Vec};

mod benchmarking;
mod benchmarking_types;
mod mock;
mod tests;

pub mod weights;
pub use weights::WeightInfo;
pub mod migrations;
pub mod submit_runtime_call;

pub const STORAGE_VERSION_U16: u16 = 25;
pub const STORAGE_VERSION: StorageVersion = StorageVersion::new(STORAGE_VERSION_U16);

const INITIAL_CONSOLIDATION_PARAMETERS: utxo_selection::ConsolidationParameters =
	utxo_selection::ConsolidationParameters {
		consolidation_threshold: 200,
		consolidation_size: 100,
	};

type SignatureNonce = u64;

/// The maximum number of failed deposits that can be recovered in one call.
pub const MAX_FAILED_DEPOSIT_RECOVERIES: u32 = 50;

#[derive(
	Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, TypeInfo, Clone, Debug, PartialEq, Eq,
)]
pub struct FailedDepositRecoveryRequest<AccountId> {
	/// The broker the failed deposit is attributed to.
	pub broker: AccountId,
	pub asset: Asset,
	pub amount: AssetAmount,
	/// Identifies the failed deposit on its chain, e.g. its transaction id.
	pub reference: FailedDepositReference,
}

#[derive(
	Encode,
	Decode,
	DecodeWithMemTracking,
	MaxEncodedLen,
	TypeInfo,
	Clone,
	DebugNoBound,
	PartialEq,
	Eq,
	Default,
)]
#[scale_info(skip_type_params(T))]
pub enum SafeModeUpdate<T: Config> {
	/// Sh*t, meet Fan. Stop everything.
	CodeRed,
	/// Sunshine, meet Rainbows. Regular operation.
	#[default]
	CodeGreen,
	/// Schrödinger, meet Cat. It's complicated.
	CodeAmber(T::RuntimeSafeMode),
}

#[derive(
	Clone, Debug, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub enum PalletConfigUpdate {
	/// Stop validators batching their election votes into one extrinsic, or let them resume.
	/// See [`ElectionVoteBatchingDisabled`].
	ElectionVoteBatching { disabled: bool },
}

#[frame_support::pallet]
// The `#[pallet::validate_unsigned]` deprecation warning expands to a unit `let` binding.
#[expect(clippy::let_unit_value)]
pub mod pallet {
	use crate::submit_runtime_call::ChainflipExtrinsic;

	use super::*;
	use cf_chains::{btc::Utxo, sol::api::DurableNonceAndAccount, Arbitrum, Bsc};
	use cf_primitives::TxId;
	use cf_traits::VaultKeyWitnessedHandler;
	use frame_support::{
		dispatch::{DispatchInfo, PostDispatchInfo},
		sp_runtime::traits::{Dispatchable, TransactionExtension, TxBaseImplication},
		traits::OriginTrait,
		DefaultNoBound,
	};

	#[pallet::config]
	#[pallet::disable_frame_system_supertrait_check]
	pub trait Config: cf_traits::Chainflip {
		/// On new key witnessed handler for Polkadot
		type PolkadotVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Polkadot>;
		/// On new key witnessed handler for Bitcoin
		type BitcoinVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Bitcoin>;
		/// On new key witnessed handler for Arbitrum
		type ArbitrumVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Arbitrum>;
		/// On new key witnessed handler for BSC
		type BscVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Bsc>;
		/// On new key witnessed handler for Solana
		type SolanaVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Solana>;
		/// On new key witnessed handler for Assethub
		type AssethubVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Assethub>;
		/// On new key witnessed handler for Tron
		type TronVaultKeyWitnessedHandler: VaultKeyWitnessedHandler<Tron>;

		/// For getting the current active AggKey. Used for rotating Utxos from previous vault.
		type BitcoinKeyProvider: KeyProvider<<Bitcoin as Chain>::ChainCrypto>;

		/// The `pallet-cf-elections` instances that a validator votes in, so that
		/// [`Call::submit_elections_votes`] can carry votes for all of them at once.
		type ElectionInstances: ElectionInstancesVoting<Self>;

		/// The runtime's safe mode is stored in this pallet.
		type RuntimeSafeMode: cf_traits::SafeMode + Member + Parameter + Default;

		/// Get Bitcoin Fee info from chain tracking
		type BitcoinFeeInfo: cf_traits::GetBitcoinFeeInfo;

		type SolanaNonceWatch: SolanaNonceWatch;

		/// Used to access the current Chainflip runtime's release version (distinct from the
		/// substrate RuntimeVersion)
		#[pallet::constant]
		type CurrentReleaseVersion: Get<SemVer>;

		type SolEnvironment: SolanaEnvironment;

		/// Solana broadcaster.
		type SolanaBroadcaster: Broadcaster<Solana, ApiCall = SolanaApi<Self::SolEnvironment>>;

		type RuntimeOrigin: From<frame_system::RawOrigin<<Self as frame_system::Config>::AccountId>>
			+ OriginTrait<AccountId = <Self as frame_system::Config>::AccountId>;

		/// The overarching call type.
		type RuntimeCall: Member
			+ Parameter
			+ Dispatchable<
				RuntimeOrigin = <Self as Config>::RuntimeOrigin,
				Info = DispatchInfo,
				PostInfo = PostDispatchInfo,
			> + UnfilteredDispatchable<RuntimeOrigin = <Self as Config>::RuntimeOrigin>
			+ From<frame_system::Call<Self>>
			+ From<Call<Self>>
			+ GetDispatchInfo
			+ IsSubType<Call<Self>>
			+ IsType<<Self as frame_system::Config>::RuntimeCall>;

		/// Handles fee processing.
		type TransactionPayments: TransactionExtension<<Self as Config>::RuntimeCall, Implicit = ()>;

		/// Required as a workaround because TransactionPayments doesn't implement Default.
		type GetTransactionPayments: Get<Self::TransactionPayments>;

		/// Pays out failed deposits to the recovery accounts of the brokers they are attributed to.
		type FailedDepositRecovery: FailedDepositRecovery<
			AccountId = <Self as frame_system::Config>::AccountId,
		>;

		/// Weight information
		type WeightInfo: WeightInfo;
	}

	#[pallet::error]
	pub enum Error<T> {
		/// Eth is not an Erc20 token, so its address can't be updated.
		EthAddressNotUpdateable,
		/// The nonce account is currently not being used or does not exist.
		NonceAccountNotBeingUsedOrDoesNotExist,
		/// The given UTXO parameters are invalid.
		InvalidUtxoParameters,
		/// Failed to build Solana Api call. See logs for more details
		FailedToBuildSolanaApiCall,
		/// Signer cannot be decoded
		FailedToDecodeSigner,
		/// Nested batches not allowed
		InvalidNestedBatch,
		/// Signer is unable to pay fee.
		FailedToProcessFee,
		/// The caller is not in the current authority set, so cannot vote in elections.
		NotAnAuthority,
		/// Vote batching is disabled; vote through the per-instance
		/// `pallet_cf_elections::Call::vote` extrinsic instead.
		VoteBatchingDisabled,
		/// The same failed deposit appears more than once in the batch.
		DuplicateFailedDeposit,
	}

	#[pallet::pallet]
	#[pallet::storage_version(STORAGE_VERSION)]
	#[pallet::without_storage_info]
	pub struct Pallet<T>(PhantomData<T>);

	// ETHEREUM CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn supported_eth_assets)]
	/// Map of supported assets for ETH
	pub type EthereumSupportedAssets<T: Config> =
		StorageMap<_, Blake2_128Concat, EthAsset, EvmAddress>;

	#[pallet::storage]
	#[pallet::getter(fn state_chain_gateway_address)]
	/// The address of the ETH state chain gatweay contract
	pub type EthereumStateChainGatewayAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn key_manager_address)]
	/// The address of the ETH key manager contract
	pub type EthereumKeyManagerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn eth_vault_address)]
	/// The address of the ETH vault contract
	pub type EthereumVaultAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn eth_address_checker_address)]
	/// The address of the Address Checker contract on ETH
	pub type EthereumAddressCheckerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn eth_sc_utils_address)]
	/// The address of the Sc Utils contract on ETH
	pub type EthereumScUtilsAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn ethereum_chain_id)]
	/// The ETH chain id
	pub type EthereumChainId<T> = StorageValue<_, cf_chains::evm::api::EvmChainId, ValueQuery>;

	#[pallet::storage]
	pub type EthereumSignatureNonce<T> = StorageValue<_, SignatureNonce, ValueQuery>;

	// POLKADOT CHAIN RELATED ENVIRONMENT ITEMS

	#[pallet::storage]
	#[pallet::getter(fn polkadot_genesis_hash)]
	pub type PolkadotGenesisHash<T> = StorageValue<_, PolkadotHash, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn polkadot_vault_account)]
	/// The Polkadot Vault Anonymous Account
	pub type PolkadotVaultAccountId<T> = StorageValue<_, PolkadotAccountId, OptionQuery>;

	#[pallet::storage]
	/// Current Nonce of the current Polkadot Proxy Account
	pub type PolkadotProxyAccountNonce<T> = StorageValue<_, PolkadotIndex, ValueQuery>;

	// BITCOIN CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	/// The set of available UTXOs available in our Bitcoin Vault.
	pub type BitcoinAvailableUtxos<T> = StorageValue<_, Vec<Utxo>, ValueQuery>;

	#[pallet::storage]
	/// UTXOs removed from the available pool, retained for inspection and possible recovery.
	pub type BitcoinDiscardedUtxos<T: Config> =
		StorageMap<_, Twox64Concat, UtxoId, DiscardedBitcoinUtxo<BlockNumberFor<T>>, OptionQuery>;

	#[pallet::storage]
	#[pallet::getter(fn consolidation_parameters)]
	pub type ConsolidationParameters<T> =
		StorageValue<_, utxo_selection::ConsolidationParameters, ValueQuery>;

	// ARBITRUM CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn supported_arb_assets)]
	/// Map of supported assets for ARB
	pub type ArbitrumSupportedAssets<T: Config> =
		StorageMap<_, Blake2_128Concat, ArbAsset, EvmAddress>;

	#[pallet::storage]
	#[pallet::getter(fn arb_key_manager_address)]
	/// The address of the ARB key manager contract
	pub type ArbitrumKeyManagerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn arb_vault_address)]
	/// The address of the ARB vault contract
	pub type ArbitrumVaultAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn arb_address_checker_address)]
	/// The address of the Address Checker contract on Arbitrum.
	pub type ArbitrumAddressCheckerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn arbitrum_chain_id)]
	/// The ARB chain id
	pub type ArbitrumChainId<T> = StorageValue<_, cf_chains::evm::api::EvmChainId, ValueQuery>;

	#[pallet::storage]
	pub type ArbitrumSignatureNonce<T> = StorageValue<_, SignatureNonce, ValueQuery>;

	// BSC CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn supported_bsc_assets)]
	/// Map of supported assets for BSC
	pub type BscSupportedAssets<T: Config> = StorageMap<_, Blake2_128Concat, BscAsset, EvmAddress>;

	#[pallet::storage]
	#[pallet::getter(fn bsc_key_manager_address)]
	/// The address of the BSC key manager contract
	pub type BscKeyManagerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn bsc_vault_address)]
	/// The address of the BSC vault contract
	pub type BscVaultAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn bsc_address_checker_address)]
	/// The address of the Address Checker contract on BSC.
	pub type BscAddressCheckerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn bsc_chain_id)]
	/// The BSC chain id
	pub type BscChainId<T> = StorageValue<_, cf_chains::evm::api::EvmChainId, ValueQuery>;

	#[pallet::storage]
	pub type BscSignatureNonce<T> = StorageValue<_, SignatureNonce, ValueQuery>;

	// SOLANA CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn solana_available_nonce_accounts)]
	pub type SolanaAvailableNonceAccounts<T> =
		StorageValue<_, Vec<DurableNonceAndAccount>, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn solana_unavailable_nonce_accounts)]
	pub type SolanaUnavailableNonceAccounts<T> =
		StorageMap<_, Blake2_128Concat, SolAddress, SolHash>;

	#[pallet::storage]
	#[pallet::getter(fn sol_genesis_hash)]
	pub type SolanaGenesisHash<T> = StorageValue<_, SolHash, OptionQuery>;

	#[pallet::storage]
	#[pallet::getter(fn solana_api_environment)]
	pub type SolanaApiEnvironment<T> = StorageValue<_, SolApiEnvironment, ValueQuery>;

	// ASSETHUB CHAIN RELATED ENVIRONMENT ITEMS

	#[pallet::storage]
	#[pallet::getter(fn assethub_genesis_hash)]
	pub type AssethubGenesisHash<T> = StorageValue<_, PolkadotHash, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn assethub_vault_account)]
	/// The Assethub Vault Anonymous Account
	pub type AssethubVaultAccountId<T> = StorageValue<_, PolkadotAccountId, OptionQuery>;

	#[pallet::storage]
	/// Current Nonce of the current Assethub Proxy Account
	pub type AssethubProxyAccountNonce<T> = StorageValue<_, PolkadotIndex, ValueQuery>;

	#[pallet::storage]
	/// Current id used in "as_derivative" calls for CCM calls into Assethub
	pub type AssethubOutputAccountId<T> = StorageValue<_, OutputAccountId, ValueQuery>;

	// TRON CHAIN RELATED ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn supported_tron_assets)]
	/// Map of supported assets for TRON
	pub type TronSupportedAssets<T: Config> = StorageMap<_, Blake2_128Concat, TrxAsset, EvmAddress>;

	#[pallet::storage]
	#[pallet::getter(fn tron_key_manager_address)]
	/// The address of the TRON key manager contract
	pub type TronKeyManagerAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn tron_vault_address)]
	/// The address of the TRON vault contract
	pub type TronVaultAddress<T> = StorageValue<_, EvmAddress, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn tron_chain_id)]
	/// The TRON chain id
	pub type TronChainId<T> = StorageValue<_, cf_chains::evm::api::EvmChainId, ValueQuery>;

	#[pallet::storage]
	pub type TronSignatureNonce<T> = StorageValue<_, SignatureNonce, ValueQuery>;

	// OTHER ENVIRONMENT ITEMS
	#[pallet::storage]
	#[pallet::getter(fn safe_mode)]
	/// Stores the current safe mode state for the runtime.
	pub type RuntimeSafeMode<T> = StorageValue<_, <T as Config>::RuntimeSafeMode, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn current_release_version)]
	/// Always set to the current release version. We duplicate the `CurrentReleaseVersion` pallet
	/// constant to allow querying the value by block hash.
	pub type CurrentReleaseVersion<T> = StorageValue<_, SemVer, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn network_environment)]
	/// Contains the network environment for this runtime.
	pub type ChainflipNetworkEnvironment<T> = StorageValue<_, NetworkEnvironment, ValueQuery>;

	#[pallet::storage]
	/// Current Chainflip's network name
	pub type ChainflipNetworkName<T> = StorageValue<_, ChainflipNetwork, ValueQuery>;

	#[pallet::storage]
	/// Whether validators should stop batching their all election instances votes or not
	pub type ElectionVoteBatchingDisabled<T> = StorageValue<_, bool, ValueQuery>;

	#[pallet::storage]
	#[pallet::getter(fn p2p_transport)]
	/// The P2P transport the validator engines should use. Coordinated network-wide via
	/// governance; defaults to ZMQ. The two transports are not wire-compatible, so this must
	/// be the same across the whole set. Engines switch to a new selection in-process.
	pub type P2pTransportValue<T> = StorageValue<_, P2pTransport, ValueQuery>;

	#[pallet::event]
	#[pallet::generate_deposit(pub(super) fn deposit_event)]
	pub enum Event<T: Config> {
		/// A new supported ETH asset was added
		AddedNewEthAsset(EthAsset, EvmAddress),
		/// The address of an supported ETH asset was updated
		UpdatedEthAsset(EthAsset, EvmAddress),
		/// A new supported ARB asset was added
		AddedNewArbAsset(ArbAsset, EvmAddress),
		/// The address of an supported ARB asset was updated
		UpdatedArbAsset(ArbAsset, EvmAddress),
		/// Polkadot Vault Account is successfully set
		PolkadotVaultAccountSet {
			polkadot_vault_account_id: PolkadotAccountId,
		},
		/// The starting block number for the new Bitcoin vault was set
		BitcoinBlockNumberSetForVault {
			block_number: cf_chains::btc::BlockNumber,
		},
		/// The Safe Mode settings for the chain has been updated
		RuntimeSafeModeUpdated {
			safe_mode: SafeModeUpdate<T>,
		},
		/// The network-wide P2P transport selection has been updated. Engines switch to the new
		/// transport in-process.
		P2pTransportUpdated {
			transport: P2pTransport,
		},
		/// Utxo consolidation parameters has been updated
		UtxoConsolidationParametersUpdated {
			params: utxo_selection::ConsolidationParameters,
		},
		/// Arbitrum Initialized: contract addresses have been set, first key activated
		ArbitrumInitialized,
		/// Solana Initialized: contract addresses have been set, first key activated
		SolanaInitialized,
		/// Some unspendable Utxos are discarded from storage.
		StaleUtxosDiscarded {
			utxos: Vec<Utxo>,
		},
		/// Solana durable nonce is updated to a new nonce for the corresponding nonce account.
		DurableNonceSetForAccount {
			nonce_account: SolAddress,
			durable_nonce: SolHash,
		},
		/// An Governance transaction was dispatched to a Solana Program.
		SolanaGovCallDispatched {
			gov_call: SolanaGovCall,
			broadcast_id: BroadcastId,
		},
		/// Assethub Vault Account is successfully set
		AssethubVaultAccountSet {
			assethub_vault_account_id: PolkadotAccountId,
		},
		/// Unsigned Runtime Call was dispatched
		NonNativeSignedCall,
		// Runtime Call Batch was dispatched
		BatchCompleted,
		/// Tron Initialized: contract addresses have been set, first key activated
		TronInitialized,
		/// BSC Initialized: contract addresses have been set, first key activated
		BscInitialized,
		/// Votes submitted via [`Call::submit_elections_votes`] were rejected by one election
		/// instance. The other instances in the same call are unaffected.
		ElectionInstanceVotesRejected {
			instance: ElectionInstance,
			error: DispatchError,
		},
		/// A configuration item for this pallet was updated by governance.
		PalletConfigUpdated {
			update: PalletConfigUpdate,
		},
		/// A failed deposit was paid out to the broker's recovery account.
		FailedDepositRecovered {
			broker: T::AccountId,
			recovery_account: T::AccountId,
			asset: Asset,
			amount: AssetAmount,
			outcome: FailedDepositRecoveryOutcome,
			reference: FailedDepositReference,
		},
		/// A failed deposit could not be recovered. It can be retried.
		FailedDepositRecoveryFailed {
			broker: T::AccountId,
			asset: Asset,
			amount: AssetAmount,
			reference: FailedDepositReference,
			error: DispatchError,
		},
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// Manually initiates Polkadot vault key rotation completion steps so Epoch rotation can be
		/// continued and sets the Polkadot Pure Proxy Vault in environment pallet. The extrinsic
		/// takes in the dot_pure_proxy_vault_key, which is obtained from the Polkadot blockchain as
		/// a result of creating a polkadot vault which is done by executing the extrinsic
		/// create_polkadot_vault(), dot_witnessed_aggkey, the aggkey which initiated the polkadot
		/// creation transaction and the tx hash and block number of the Polkadot block the
		/// vault creation transaction was witnessed in. This extrinsic should complete the Polkadot
		/// initiation process and the vault should rotate successfully.
		#[pallet::call_index(1)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_polkadot_vault_creation())]
		pub fn witness_polkadot_vault_creation(
			origin: OriginFor<T>,
			dot_pure_proxy_vault_key: PolkadotAccountId,
			tx_id: TxId,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Set Polkadot Pure Proxy Vault Account
			PolkadotVaultAccountId::<T>::put(dot_pure_proxy_vault_key);
			Self::deposit_event(Event::<T>::PolkadotVaultAccountSet {
				polkadot_vault_account_id: dot_pure_proxy_vault_key,
			});

			// Witness the agg_key rotation manually in the vaults pallet for polkadot
			T::PolkadotVaultKeyWitnessedHandler::on_first_key_activated(tx_id.block_number)
		}

		/// Manually witnesses the current Bitcoin block number to complete the pending vault
		/// rotation.
		#[expect(unused_variables)]
		#[pallet::call_index(2)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_current_bitcoin_block_number_for_key())]
		pub fn witness_current_bitcoin_block_number_for_key(
			origin: OriginFor<T>,
			block_number: cf_chains::btc::BlockNumber,
			new_public_key: cf_chains::btc::AggKey,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Witness the agg_key rotation manually in the vaults pallet for bitcoin
			T::BitcoinVaultKeyWitnessedHandler::on_first_key_activated(block_number)?;

			Self::deposit_event(Event::<T>::BitcoinBlockNumberSetForVault { block_number });

			Ok(())
		}

		/// Update the current safe mode status.
		///
		/// Can only be dispatched from the governance origin.
		///
		/// See [SafeModeUpdate] for the different options.
		#[pallet::call_index(3)]
		#[pallet::weight(T::WeightInfo::update_safe_mode())]
		pub fn update_safe_mode(origin: OriginFor<T>, update: SafeModeUpdate<T>) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			RuntimeSafeMode::<T>::put(match update.clone() {
				SafeModeUpdate::CodeGreen => SafeMode::code_green(),
				SafeModeUpdate::CodeRed => SafeMode::code_red(),
				SafeModeUpdate::CodeAmber(safe_mode) => safe_mode,
			});

			Self::deposit_event(Event::<T>::RuntimeSafeModeUpdated { safe_mode: update });

			Ok(())
		}

		#[pallet::call_index(4)]
		#[pallet::weight(T::WeightInfo::update_consolidation_parameters())]
		pub fn update_consolidation_parameters(
			origin: OriginFor<T>,
			params: utxo_selection::ConsolidationParameters,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			ensure!(params.are_valid(), Error::<T>::InvalidUtxoParameters);

			ConsolidationParameters::<T>::set(params);

			Self::deposit_event(Event::<T>::UtxoConsolidationParametersUpdated { params });

			Ok(())
		}

		/// Manually witnesses the current Arbitrum block number to complete the pending vault
		/// rotation.
		#[pallet::call_index(5)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_initialize_arbitrum_vault())]
		pub fn witness_initialize_arbitrum_vault(
			origin: OriginFor<T>,
			block_number: u64,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Witness the agg_key rotation manually in the vaults pallet for Arbitrum
			T::ArbitrumVaultKeyWitnessedHandler::on_first_key_activated(block_number)?;

			Self::deposit_event(Event::<T>::ArbitrumInitialized);

			Ok(())
		}

		#[pallet::call_index(6)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_initialize_solana_vault())]
		pub fn witness_initialize_solana_vault(
			origin: OriginFor<T>,
			block_number: u64,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Witness the agg_key rotation manually in the vaults pallet for Solana
			T::SolanaVaultKeyWitnessedHandler::on_first_key_activated(block_number)?;

			Self::deposit_event(Event::<T>::SolanaInitialized);

			Ok(())
		}

		/// Allows Governance to recover a used Nonce.
		/// If a Hash is supplied as well, update the associated Durable Hash as well.
		/// Requires Governance Origin.
		#[pallet::call_index(7)]
		#[pallet::weight(T::WeightInfo::force_recover_sol_nonce())]
		pub fn force_recover_sol_nonce(
			origin: OriginFor<T>,
			nonce_account: SolAddress,
			durable_nonce: Option<SolHash>,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			let new_hash =
				// If Nonce account is currently Unavailable - reset it as Available again.
				if let Some(current_hash) = SolanaUnavailableNonceAccounts::<T>::take(nonce_account) {
					let new_hash = durable_nonce.unwrap_or(current_hash);
					SolanaAvailableNonceAccounts::<T>::append((nonce_account, new_hash));
					Ok(new_hash)
				} else if let Some(new_hash) = durable_nonce {
					// If the Nonce account is currently Available, update its Hash (therefore the Hash must be passed in)
					SolanaAvailableNonceAccounts::<T>::try_mutate(|durable_nonces|{
						durable_nonces
							.iter()
							.position(|(account, _)|*account == nonce_account)
							.map(|idx| {
								durable_nonces[idx] = (nonce_account, new_hash);
								new_hash
							})
							.ok_or::<DispatchError>(Error::<T>::NonceAccountNotBeingUsedOrDoesNotExist.into())
					})
				} else {
					// The Nonce account currently isn't being used, or no Hash is given when it's required.
					Err(Error::<T>::NonceAccountNotBeingUsedOrDoesNotExist.into())
				}?;

			Self::deposit_event(Event::<T>::DurableNonceSetForAccount {
				nonce_account,
				durable_nonce: new_hash,
			});

			Ok(())
		}

		/// **READ WARNINGS BEFORE USING THIS**
		///
		/// Allows Governance to dispatch calls to the Solana Contracts.
		///
		/// Note this will only work as long as the Solana GovKey is the current AggKey, which might
		/// change in the future.
		///
		/// Requires Governance Origin. This action is allowed to consume any nonce account because
		/// it's a high priority action. Therefore, **DO NOT** execute this governance function
		/// around a rotation as it could consume the nonce saved for rotations.
		#[pallet::call_index(8)]
		#[pallet::weight(T::WeightInfo::dispatch_solana_gov_call())]
		pub fn dispatch_solana_gov_call(
			origin: OriginFor<T>,
			gov_call: SolanaGovCall,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			let (broadcast_id, _) =
				T::SolanaBroadcaster::threshold_sign_and_broadcast(gov_call.to_api_call().map_err(|e| {
				// If we fail here, most likely some Solana Environment variables were not set.
				log::error!("Failed to build Solana Api call to update Solana Vault Swap settings. Error: {:?}", e);
				Error::<T>::FailedToBuildSolanaApiCall
			})?);

			Self::deposit_event(Event::<T>::SolanaGovCallDispatched { gov_call, broadcast_id });

			Ok(())
		}

		/// /// Manually initiates Assethub vault key rotation completion steps so Epoch rotation
		/// can be continued and sets the Assethub Pure Proxy Vault in environment pallet. The
		/// extrinsic takes in the hub_pure_proxy_vault_key, which is obtained from the Assethub
		/// blockchain as a result of creating an assethub vault which is done by executing the
		/// extrinsic create_assethub_vault(), hub_witnessed_aggkey, the aggkey which initiated
		/// the assethub creation transaction and the tx hash and block number of the Assethub
		/// block the vault creation transaction was witnessed in. This extrinsic should complete
		/// the Assethub initiation process and the vault should rotate successfully.
		#[pallet::call_index(9)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_assethub_vault_creation())]
		pub fn witness_assethub_vault_creation(
			origin: OriginFor<T>,
			hub_pure_proxy_vault_key: PolkadotAccountId,
			tx_id: TxId,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Set Assethub Pure Proxy Vault Account
			AssethubVaultAccountId::<T>::put(hub_pure_proxy_vault_key);
			Self::deposit_event(Event::<T>::AssethubVaultAccountSet {
				assethub_vault_account_id: hub_pure_proxy_vault_key,
			});

			// Witness the agg_key rotation manually in the vaults pallet for assethub
			T::AssethubVaultKeyWitnessedHandler::on_first_key_activated(tx_id.block_number)
		}

		/// Allows for submitting unsigned runtime calls where validation is done on
		/// the `signature_data` instead. This adds off-chain signing support
		/// for non-native wallets, such as EVM and Solana wallets.
		///
		/// A note on fees: Fees are processed in the extrinsic itself because we need access
		/// to pre_dispatch_info for post_dispatch processing. The unsigned version of pre_dispatch
		/// in ValidateUnsigned does not return this info. It should be possible to move this
		/// processing into the transaction extensions after upgrading Polkadot SDK to a version
		/// that supports new-style generic transaction extensions.
		#[allow(clippy::useless_conversion)]
		#[pallet::call_index(10)]
		#[pallet::weight({
			let di = chainflip_extrinsic.call.get_dispatch_info();
			let dispatch_weight = di.call_weight.saturating_add(T::WeightInfo::non_native_signed_call());
			(dispatch_weight, di.class)
		})]
		pub fn non_native_signed_call(
			origin: OriginFor<T>,
			chainflip_extrinsic: ChainflipExtrinsic<Box<<T as Config>::RuntimeCall>>,
			signature_data: SignatureData,
		) -> DispatchResultWithPostInfo {
			// unsigned extrinsic - validation happens in ValidateUnsigned
			frame_system::ensure_none(origin)?;

			let signer_account: T::AccountId =
				signature_data.signer_account().map_err(|_| Error::<T>::FailedToDecodeSigner)?;

			// Pre-dispatch fee processing
			let fee_processor = T::GetTransactionPayments::get();
			let dispatch_info = chainflip_extrinsic.call.get_dispatch_info();
			let len = chainflip_extrinsic.call.encoded_size();
			// TODO: move this and unsigned validation into transaction extension and/or new
			// AuthorizeCall extension.
			// `prepare` only withdraws the fee that `validate` computed, so both must run here.
			let (_, val, signer_origin) = fee_processor
				.validate(
					<T as Config>::RuntimeOrigin::signed(signer_account.clone()),
					&chainflip_extrinsic.call,
					&dispatch_info,
					len,
					(),
					&TxBaseImplication(()),
					TransactionSource::InBlock,
				)
				.map_err(|_e| Error::<T>::FailedToProcessFee)?;
			let pre_dispatch_info = fee_processor
				.prepare(val, &signer_origin, &chainflip_extrinsic.call, &dispatch_info, len)
				.map_err(|_e| Error::<T>::FailedToProcessFee)?;

			// Dispatch the inner call
			let dispatch_result =
				chainflip_extrinsic.call.dispatch(OriginTrait::signed(signer_account));

			// Post dispatch fee processing
			let mut post_dispatch_info = match dispatch_result {
				Ok(info) => info,
				Err(e) => e.post_info,
			};
			// Note: the post_dispatch documentation states it should never fail.
			let _ = T::TransactionPayments::post_dispatch(
				pre_dispatch_info,
				&dispatch_info,
				&mut post_dispatch_info,
				len,
				&dispatch_result.map(|_| ()).map_err(|e| e.error),
			);

			Self::deposit_event(Event::<T>::NonNativeSignedCall);
			dispatch_result.map(|info| info.into())
		}

		/// Executes an atomic batch of runtime calls. It will execute as an all-or-nothing.
		#[allow(clippy::useless_conversion)]
		#[pallet::call_index(11)]
		#[pallet::weight({
			let (dispatch_weight, dispatch_class) = weight_and_dispatch_class::<T>(calls);
			let dispatch_weight = dispatch_weight.saturating_add(T::WeightInfo::batch(calls.len() as u32));
			(dispatch_weight, dispatch_class)
		})]
		pub fn batch(origin: OriginFor<T>, calls: BatchedCalls<T>) -> DispatchResultWithPostInfo {
			let account_id = ensure_signed(origin)?;

			batch_all::<T>(account_id.clone(), calls.clone(), T::WeightInfo::batch)?;

			Self::deposit_event(Event::<T>::BatchCompleted);

			Ok(().into())
		}

		/// Benchmark-only call with a deliberately complex nested type parameter.
		/// This call does nothing at runtime but allows benchmarking EIP-712 encoding
		/// with a realistic type embedded in the RuntimeCall type tree.
		#[cfg(feature = "runtime-benchmarks")]
		#[pallet::call_index(255)]
		#[pallet::weight(Weight::zero())]
		pub fn benchmark_realistic_call(
			_origin: OriginFor<T>,
			#[cfg(feature = "runtime-benchmarks")]
			_params: crate::benchmarking_types::RealisticCallParams,
		) -> DispatchResult {
			Ok(())
		}

		/// Manually witnesses the current Tron block number to complete the pending vault
		/// rotation.
		#[pallet::call_index(12)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_initialize_tron_vault())]
		pub fn witness_initialize_tron_vault(
			origin: OriginFor<T>,
			block_number: u64,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Witness the agg_key rotation manually in the vaults pallet for Tron
			T::TronVaultKeyWitnessedHandler::on_first_key_activated(block_number)?;

			Self::deposit_event(Event::<T>::TronInitialized);

			Ok(())
		}

		#[pallet::call_index(13)]
		// This weight is not strictly correct but since it's a governance call, weight is
		// irrelevant.
		#[pallet::weight(T::WeightInfo::witness_initialize_bsc_vault())]
		pub fn witness_initialize_bsc_vault(
			origin: OriginFor<T>,
			block_number: u64,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			use cf_traits::VaultKeyWitnessedHandler;

			// Witness the agg_key rotation manually in the vaults pallet for BSC
			T::BscVaultKeyWitnessedHandler::on_first_key_activated(block_number)?;

			Self::deposit_event(Event::<T>::BscInitialized);

			Ok(())
		}

		/// Record a validator's election votes across every `pallet-cf-elections` instance in
		/// one extrinsic.
		#[pallet::call_index(14)]
		#[pallet::weight((
			T::ElectionInstances::authorise_voter_weight()
				.saturating_add(T::ElectionInstances::vote_all_weight(votes)),
			DispatchClass::Operational,
		))]
		pub fn submit_elections_votes(
			origin: OriginFor<T>,
			// Boxed to keep `RuntimeCall` small.
			votes: Box<<T::ElectionInstances as ElectionInstancesVoting<T>>::Votes>,
		) -> DispatchResult {
			ensure!(!ElectionVoteBatchingDisabled::<T>::get(), Error::<T>::VoteBatchingDisabled);

			let context = authorise_voter::<T>(origin)?.ok_or(Error::<T>::NotAnAuthority)?;

			for (instance, error) in T::ElectionInstances::vote_all(&context, *votes) {
				Self::deposit_event(Event::<T>::ElectionInstanceVotesRejected { instance, error });
			}

			Ok(())
		}

		/// Apply a list of configuration updates to the pallet.
		///
		/// Requires Governance.
		#[pallet::call_index(15)]
		#[pallet::weight(<T as frame_system::Config>::SystemWeightInfo::set_storage(updates.len() as u32))]
		pub fn update_pallet_config(
			origin: OriginFor<T>,
			updates: BoundedVec<PalletConfigUpdate, ConstU32<10>>,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			for update in updates {
				match update {
					PalletConfigUpdate::ElectionVoteBatching { disabled } => {
						ElectionVoteBatchingDisabled::<T>::set(disabled);
					},
				}
				Self::deposit_event(Event::<T>::PalletConfigUpdated { update });
			}

			Ok(())
		}

		/// Pays out failed deposits to the recovery accounts of the brokers they are attributed
		/// to: an egress to the recovery account's refund address if it has one and the amount
		/// covers the egress fee, otherwise a credit to its free balance.
		///
		/// Each deposit is recovered independently. One that fails, e.g. because its broker has
		/// no recovery account, doesn't affect the others, and can be retried.
		///
		/// Recoveries are not recorded, so Governance must not resubmit a deposit that has been
		/// recovered. The batch is rejected if it contains the same deposit twice.
		///
		/// Requires Governance.
		#[pallet::call_index(16)]
		#[pallet::weight(T::WeightInfo::recover_failed_deposits(requests.len() as u32))]
		pub fn recover_failed_deposits(
			origin: OriginFor<T>,
			requests: BoundedVec<
				FailedDepositRecoveryRequest<T::AccountId>,
				ConstU32<MAX_FAILED_DEPOSIT_RECOVERIES>,
			>,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			let mut deposits = BTreeSet::new();
			ensure!(
				requests.iter().all(|FailedDepositRecoveryRequest { asset, reference, .. }| {
					deposits.insert((ForeignChain::from(*asset), reference))
				}),
				Error::<T>::DuplicateFailedDeposit
			);

			for FailedDepositRecoveryRequest { broker, asset, amount, reference } in requests {
				match T::FailedDepositRecovery::route_failed_deposit(&broker, asset, amount) {
					Ok((recovery_account, outcome)) =>
						Self::deposit_event(Event::<T>::FailedDepositRecovered {
							broker,
							recovery_account,
							asset,
							amount,
							outcome,
							reference,
						}),
					Err(error) => Self::deposit_event(Event::<T>::FailedDepositRecoveryFailed {
						broker,
						asset,
						amount,
						reference,
						error,
					}),
				}
			}

			Ok(())
		}

		/// Set the network-wide P2P transport. Engines read this at startup and switch to a new
		/// selection in-process, so the whole validator set converges on the chosen transport.
		/// The two transports are not wire-compatible, so changing it is a coordinated cutover.
		///
		/// Can only be dispatched from the governance origin.
		#[pallet::call_index(17)]
		// Governance call, so the exact weight is irrelevant; reuse an existing benchmark.
		#[pallet::weight(T::WeightInfo::update_safe_mode())]
		pub fn update_p2p_transport(
			origin: OriginFor<T>,
			transport: P2pTransport,
		) -> DispatchResult {
			T::EnsureGovernance::ensure_origin(origin)?;

			P2pTransportValue::<T>::put(transport);

			Self::deposit_event(Event::<T>::P2pTransportUpdated { transport });

			Ok(())
		}
	}

	#[pallet::validate_unsigned]
	impl<T: Config> ValidateUnsigned for Pallet<T> {
		type Call = Call<T>;

		fn validate_unsigned(source: TransactionSource, call: &Self::Call) -> TransactionValidity {
			let (_, valid_tx) = Self::validate_unsigned_call(source, call)?;
			Ok(valid_tx)
		}

		fn pre_dispatch(call: &Self::Call) -> Result<(), TransactionValidityError> {
			let (signer_account, _valid_tx) =
				Self::validate_unsigned_call(TransactionSource::InBlock, call)?;
			frame_system::Pallet::<T>::inc_account_nonce(&signer_account);
			Ok(())
		}
	}

	#[pallet::genesis_config]
	#[derive(DefaultNoBound)]
	pub struct GenesisConfig<T> {
		pub flip_token_address: EvmAddress,
		pub eth_usdc_address: EvmAddress,
		pub eth_usdt_address: EvmAddress,
		pub eth_wbtc_address: EvmAddress,
		pub eth_cbbtc_address: EvmAddress,
		pub state_chain_gateway_address: EvmAddress,
		pub eth_key_manager_address: EvmAddress,
		pub eth_vault_address: EvmAddress,
		pub eth_address_checker_address: EvmAddress,
		pub eth_sc_utils_address: EvmAddress,
		pub ethereum_chain_id: u64,
		pub polkadot_genesis_hash: PolkadotHash,
		pub polkadot_vault_account_id: Option<PolkadotAccountId>,
		pub arb_usdc_address: EvmAddress,
		pub arb_usdt_address: EvmAddress,
		pub arb_key_manager_address: EvmAddress,
		pub arb_vault_address: EvmAddress,
		pub arb_address_checker_address: EvmAddress,
		pub arbitrum_chain_id: u64,
		pub trx_usdt_address: EvmAddress,
		pub tron_key_manager_address: EvmAddress,
		pub tron_vault_address: EvmAddress,
		pub tron_chain_id: u64,
		pub bsc_usdt_address: EvmAddress,
		pub bsc_key_manager_address: EvmAddress,
		pub bsc_vault_address: EvmAddress,
		pub bsc_address_checker_address: EvmAddress,
		pub bsc_chain_id: u64,
		pub network_environment: NetworkEnvironment,
		pub chainflip_network: ChainflipNetwork,
		pub sol_genesis_hash: Option<SolHash>,
		pub sol_api_env: SolApiEnvironment,
		pub sol_durable_nonces_and_accounts: Vec<DurableNonceAndAccount>,
		pub assethub_genesis_hash: PolkadotHash,
		pub assethub_vault_account_id: Option<PolkadotAccountId>,
		pub _config: PhantomData<T>,
	}

	/// Sets the genesis config
	#[pallet::genesis_build]
	impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
		fn build(&self) {
			EthereumStateChainGatewayAddress::<T>::set(self.state_chain_gateway_address);
			EthereumKeyManagerAddress::<T>::set(self.eth_key_manager_address);
			EthereumVaultAddress::<T>::set(self.eth_vault_address);
			EthereumAddressCheckerAddress::<T>::set(self.eth_address_checker_address);
			EthereumScUtilsAddress::<T>::set(self.eth_sc_utils_address);

			EthereumChainId::<T>::set(self.ethereum_chain_id);
			EthereumSupportedAssets::<T>::insert(EthAsset::Flip, self.flip_token_address);
			EthereumSupportedAssets::<T>::insert(EthAsset::Usdc, self.eth_usdc_address);
			EthereumSupportedAssets::<T>::insert(EthAsset::Usdt, self.eth_usdt_address);
			EthereumSupportedAssets::<T>::insert(EthAsset::Wbtc, self.eth_wbtc_address);
			EthereumSupportedAssets::<T>::insert(EthAsset::Cbbtc, self.eth_cbbtc_address);

			PolkadotGenesisHash::<T>::set(self.polkadot_genesis_hash);
			PolkadotVaultAccountId::<T>::set(self.polkadot_vault_account_id);
			PolkadotProxyAccountNonce::<T>::set(0);

			BitcoinAvailableUtxos::<T>::set(vec![]);
			ConsolidationParameters::<T>::set(INITIAL_CONSOLIDATION_PARAMETERS);

			ArbitrumKeyManagerAddress::<T>::set(self.arb_key_manager_address);
			ArbitrumVaultAddress::<T>::set(self.arb_vault_address);
			ArbitrumChainId::<T>::set(self.arbitrum_chain_id);
			ArbitrumSupportedAssets::<T>::insert(ArbAsset::ArbUsdc, self.arb_usdc_address);
			ArbitrumSupportedAssets::<T>::insert(ArbAsset::ArbUsdt, self.arb_usdt_address);
			ArbitrumAddressCheckerAddress::<T>::set(self.arb_address_checker_address);

			TronKeyManagerAddress::<T>::set(self.tron_key_manager_address);
			TronVaultAddress::<T>::set(self.tron_vault_address);
			TronChainId::<T>::set(self.tron_chain_id);
			TronSupportedAssets::<T>::insert(TrxAsset::TrxUsdt, self.trx_usdt_address);

			BscKeyManagerAddress::<T>::set(self.bsc_key_manager_address);
			BscVaultAddress::<T>::set(self.bsc_vault_address);
			BscAddressCheckerAddress::<T>::set(self.bsc_address_checker_address);
			BscSupportedAssets::<T>::insert(BscAsset::BscUsdt, self.bsc_usdt_address);
			BscChainId::<T>::set(self.bsc_chain_id);

			SolanaGenesisHash::<T>::set(self.sol_genesis_hash);
			SolanaApiEnvironment::<T>::set(self.sol_api_env.clone());
			SolanaAvailableNonceAccounts::<T>::set(self.sol_durable_nonces_and_accounts.clone());

			AssethubGenesisHash::<T>::set(self.assethub_genesis_hash);
			AssethubVaultAccountId::<T>::set(self.assethub_vault_account_id);
			AssethubProxyAccountNonce::<T>::set(0);

			AssethubOutputAccountId::<T>::set(1);

			ChainflipNetworkEnvironment::<T>::set(self.network_environment);
			ChainflipNetworkName::<T>::set(self.chainflip_network);

			Pallet::<T>::update_current_release_version();
		}
	}
}

impl<T: Config> Pallet<T> {
	pub fn update_current_release_version() {
		CurrentReleaseVersion::<T>::set(T::CurrentReleaseVersion::get());
	}

	pub fn next_ethereum_signature_nonce() -> SignatureNonce {
		EthereumSignatureNonce::<T>::mutate(|nonce| {
			*nonce += 1;
			*nonce
		})
	}

	pub fn next_arbitrum_signature_nonce() -> SignatureNonce {
		ArbitrumSignatureNonce::<T>::mutate(|nonce| {
			*nonce += 1;
			*nonce
		})
	}

	pub fn next_tron_signature_nonce() -> SignatureNonce {
		TronSignatureNonce::<T>::mutate(|nonce| {
			*nonce += 1;
			*nonce
		})
	}

	pub fn next_bsc_signature_nonce() -> SignatureNonce {
		BscSignatureNonce::<T>::mutate(|nonce| {
			*nonce += 1;
			*nonce
		})
	}

	pub fn next_polkadot_proxy_account_nonce(reset_nonce: bool) -> PolkadotIndex {
		PolkadotProxyAccountNonce::<T>::mutate(|nonce| {
			let current_nonce = *nonce;

			if reset_nonce {
				*nonce = 0;
			} else {
				*nonce += 1;
			}
			current_nonce
		})
	}

	pub fn add_bitcoin_utxo_to_list(utxo: Utxo) {
		BitcoinAvailableUtxos::<T>::append(utxo);
	}

	pub fn add_bitcoin_change_utxo(amount: BtcAmount, utxo_id: UtxoId, pubkey_x: [u8; 32]) {
		BitcoinAvailableUtxos::<T>::append(Utxo {
			amount,
			id: utxo_id,
			deposit_address: DepositAddress::new(pubkey_x, CHANGE_ADDRESS_SALT),
		});
	}

	fn filter_unusable_utxos(available_utxos: &mut Vec<Utxo>, aggkey: &AggKey) {
		let discarded_at = frame_system::Pallet::<T>::block_number();
		let mut stale_utxos = Vec::new();
		available_utxos.retain(|utxo| {
			let reason = if utxo.deposit_address.pubkey_x != aggkey.current &&
				Some(utxo.deposit_address.pubkey_x) != aggkey.previous
			{
				BitcoinUtxoDiscardReason::StaleKey
			} else if utxo.amount < BITCOIN_DUST_LIMIT {
				BitcoinUtxoDiscardReason::BelowDustLimit
			} else {
				return true
			};

			log::warn!("Discarding Bitcoin UTXO {:?} (reason: {:?})", utxo, reason);
			stale_utxos.push(utxo.clone());
			BitcoinDiscardedUtxos::<T>::insert(
				&utxo.id,
				DiscardedBitcoinUtxo { utxo: utxo.clone(), reason, discarded_at },
			);
			false
		});

		if !stale_utxos.is_empty() {
			Self::deposit_event(Event::<T>::StaleUtxosDiscarded { utxos: stale_utxos });
		}
	}

	// Calculate the selection of utxos, return them and remove them from the list. The fee required
	// to spend the input utxos are accounted for while selection. The fee required to include
	// outputs and the minimum constant tx fee is incorporated by adding to the output amount. The
	// function returns the selected Utxos and the change amount that remains from the selected
	// input Utxo list once outputs and the tx fees have been taken into account.
	pub fn select_and_take_bitcoin_utxos(
		utxo_selection_type: UtxoSelectionType,
	) -> Option<SelectedUtxosAndChangeAmount> {
		let bitcoin_fee_info = T::BitcoinFeeInfo::bitcoin_fee_info();
		let min_fee_required_per_tx = bitcoin_fee_info.min_fee_required_per_tx();
		let fee_per_output_utxo = bitcoin_fee_info.fee_per_output_utxo();
		let aggkey = T::BitcoinKeyProvider::active_epoch_key().map(|epoch_key| epoch_key.key)?;

		// Selection failures preserve all remaining inputs. Cleanup persists unless an outer
		// transaction (such as AllBatch) rolls it back.
		BitcoinAvailableUtxos::<T>::mutate(|available_utxos| {
			Self::filter_unusable_utxos(available_utxos, &aggkey);

			match utxo_selection_type {
				UtxoSelectionType::SelectForConsolidation => select_utxos_for_consolidation(
					aggkey.previous,
					available_utxos,
					&bitcoin_fee_info,
					Self::consolidation_parameters(),
				),
				UtxoSelectionType::Some { output_amount, number_of_outputs } =>
					select_utxos_from_pool(
						available_utxos,
						&bitcoin_fee_info,
						output_amount +
							number_of_outputs * fee_per_output_utxo +
							min_fee_required_per_tx,
						Some(Self::consolidation_parameters().consolidation_threshold),
					)
					.inspect_err(|error| {
						log::warn!(
							"Unable to select desired amount from available utxos. Error: {:?}",
							error
						);
					})
					.ok(),
			}
		})
	}

	pub fn get_sol_nonce_and_account() -> Option<DurableNonceAndAccount> {
		let nonce_and_account = SolanaAvailableNonceAccounts::<T>::mutate(|nonce_and_accounts| {
			nonce_and_accounts.pop()
		});
		nonce_and_account.map(|(account, nonce)| {
			SolanaUnavailableNonceAccounts::<T>::insert(account, nonce);
			if let Err(err) = T::SolanaNonceWatch::watch_for_nonce_change(account, nonce) {
				log::error!("Error initiating watch for nonce change: {:?}", err);
			}
			(account, nonce)
		})
	}

	/// IMPORTANT: This fn is used to recover an un-used DurableNonce so it's available again.
	/// ONLY use this if this nonce is un-used.
	pub fn recover_sol_durable_nonce(nonce_account: SolAddress) {
		if let Some(hash) = SolanaUnavailableNonceAccounts::<T>::take(nonce_account) {
			SolanaAvailableNonceAccounts::<T>::append((nonce_account, hash));
		}
	}

	pub fn get_all_sol_nonce_accounts() -> Vec<DurableNonceAndAccount> {
		let mut nonce_accounts = SolanaAvailableNonceAccounts::<T>::get();
		nonce_accounts.extend(&mut SolanaUnavailableNonceAccounts::<T>::iter());
		nonce_accounts
	}

	// Get the number of available nonce accounts. We want to leave a number of available nonces
	// at all time for critical operations such as vault rotations or governance actions.
	pub fn get_number_of_available_sol_nonce_accounts(critical: bool) -> usize {
		let number_nonces = SolanaAvailableNonceAccounts::<T>::decode_len().unwrap_or(0);
		if !critical {
			number_nonces.saturating_sub(NONCE_NUMBER_CRITICAL_NONCES)
		} else {
			number_nonces
		}
	}

	pub fn update_sol_nonce(nonce_account: SolAddress, durable_nonce: SolHash) {
		if let Some(_nonce) = SolanaUnavailableNonceAccounts::<T>::take(nonce_account) {
			SolanaAvailableNonceAccounts::<T>::append((nonce_account, durable_nonce));
			Self::deposit_event(Event::<T>::DurableNonceSetForAccount {
				nonce_account,
				durable_nonce,
			});
		} else {
			log::error!("Nonce account {nonce_account} not found in unavailable nonce accounts");
		}
	}

	pub fn next_assethub_proxy_account_nonce(reset_nonce: bool) -> PolkadotIndex {
		AssethubProxyAccountNonce::<T>::mutate(|nonce| {
			let current_nonce = *nonce;

			if reset_nonce {
				*nonce = 0;
			} else {
				*nonce += 1;
			}
			current_nonce
		})
	}

	pub fn next_assethub_output_account_id() -> OutputAccountId {
		AssethubOutputAccountId::<T>::mutate(|id| {
			let current_id = *id;
			*id += 1;
			current_id
		})
	}

	fn validate_unsigned_call(
		source: TransactionSource,
		call: &Call<T>,
	) -> Result<(T::AccountId, ValidTransaction), TransactionValidityError> {
		use frame_support::sp_runtime::traits::{TransactionExtension, TxBaseImplication};

		if let Call::non_native_signed_call {
			chainflip_extrinsic: ChainflipExtrinsic { call: inner_call, transaction_metadata },
			signature_data,
		} = call
		{
			let call_size = inner_call.encoded_size();
			ensure!(call_size <= MAX_NON_NATIVE_CALL_SIZE, InvalidTransaction::ExhaustsResources);
			let Ok(signer_account) = signature_data.signer_account::<T::AccountId>() else {
				return Err(InvalidTransaction::BadSigner.into());
			};
			ensure!(
				frame_system::Account::<T>::contains_key(&signer_account),
				InvalidTransaction::BadSigner
			);
			T::GetTransactionPayments::get().validate(
				OriginTrait::signed(signer_account.clone()),
				inner_call,
				&inner_call.get_dispatch_info(),
				call_size,
				(),
				&TxBaseImplication(()),
				source,
			)?;
			let valid_tx = submit_runtime_call::validate_metadata::<T>(
				source,
				transaction_metadata,
				&signer_account,
			)?;

			let runtime_version = <T as frame_system::Config>::Version::get();

			match is_valid_signature(
				(*inner_call).clone(),
				&ChainflipNetworkName::<T>::get(),
				transaction_metadata,
				signature_data,
				runtime_version.spec_version,
			) {
				Ok(is_valid) => ensure!(is_valid, InvalidTransaction::BadProof),
				Err(_) => return Err(InvalidTransaction::Custom(0).into()),
			}
			Ok((signer_account, valid_tx))
		} else {
			Err(InvalidTransaction::Call.into())
		}
	}
}

impl<T: Config> CompatibleCfeVersions for Pallet<T> {
	fn current_release_version() -> SemVer {
		Self::current_release_version()
	}
}

impl<T: Config> NetworkEnvironmentProvider for Pallet<T> {
	fn get_network_environment() -> NetworkEnvironment {
		Self::network_environment()
	}
}

impl<T: Config> ChainflipNetworkInfo for Pallet<T> {
	fn chainflip_network() -> ChainflipNetwork {
		ChainflipNetworkName::<T>::get()
	}
}
