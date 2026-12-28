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

//! Contains tests related to Accounts in the runtime

use crate::{genesis, network, network::register_refund_addresses};
use cf_chains::evm::Address as EvmAddress;
use cf_primitives::{AccountRole, AffiliateShortId, ForeignChain, FLIPPERINOS_PER_FLIP};
use cf_traits::{EpochInfo, FundAccount, FundingSource, RefundAddressRegistry};
use codec::{Decode, Encode};
use frame_support::{assert_noop, assert_ok};
use pallet_cf_account_roles::VanityNames;
use pallet_cf_asset_balances::{whitelist::PendingChange, PendingChanges};
use pallet_cf_funding::{MinimumFunding, RedemptionAmount};
use pallet_cf_reputation::Reputations;
use pallet_cf_swapping::{AffiliateAccountDetails, AffiliateIdMapping};
use pallet_cf_validator::{AccountPeerMapping, MappedPeers};
use sp_keystore::{testing::MemoryKeystore, KeystoreExt};
use sp_session::{runtime_decl_for_session_keys::SessionKeysV2, OpaqueGeneratedSessionKeys};
use state_chain_runtime::{
	opaque::SessionKeys, AccountId, AssetBalances, Block, Funding, LiquidityProvider, Reputation,
	Runtime, RuntimeOrigin, Swapping, System, Validator,
};

/// Keys and proof as the node's `author_rotateKeysWithOwner` RPC produces them for the CLI: via
/// the runtime API, with the SCALE-encoded account id as the owner.
#[test]
fn can_set_session_keys_generated_by_runtime_api() {
	let mut ext = super::genesis::with_test_defaults().build();
	ext.as_mut().register_extension(KeystoreExt::new(MemoryKeystore::new()));
	ext.execute_with(|| {
		let validator = AccountId::from([0xde; 32]);
		network::new_account(&validator, AccountRole::Validator);

		let generate = |owner: &AccountId| {
			let OpaqueGeneratedSessionKeys { keys, proof } =
				<Runtime as SessionKeysV2<Block>>::generate_session_keys(owner.encode(), None);
			(SessionKeys::decode(&mut &keys[..]).unwrap(), proof)
		};

		let (keys, proof) = generate(&AccountId::from(crate::BOB));
		assert_noop!(
			Validator::set_keys(RuntimeOrigin::signed(validator.clone()), keys, proof),
			pallet_session::Error::<Runtime>::InvalidProof
		);

		let (keys, proof) = generate(&validator);
		assert_ok!(Validator::set_keys(
			RuntimeOrigin::signed(validator.clone()),
			keys.clone(),
			proof
		));
		assert_eq!(pallet_session::NextKeys::<Runtime>::get(&validator), Some(keys));
	});
}

#[test]
fn account_deletion_removes_relevant_storage_items() {
	super::genesis::with_test_defaults().build().execute_with(|| {
		let genesis_nodes = Validator::current_authorities();

		// Create a single backup node which we will use to test deletion
		let (mut testnet, backup_nodes) = network::Network::create(1_u8, &genesis_nodes);

		let backup_node = backup_nodes.first().unwrap().clone();

		let min_funding = MinimumFunding::<Runtime>::get();

		testnet
			.state_chain_gateway_contract
			.fund_account(backup_node.clone(), min_funding);
		testnet.move_forward_blocks(1);

		network::Cli::register_as_validator(
			&backup_node,
			&network::register_operator_for(&backup_node),
		);

		network::setup_peer_mapping(&backup_node);
		let (peer_id, _, _) = AccountPeerMapping::<Runtime>::get(&backup_node).unwrap();
		assert!(MappedPeers::<Runtime>::contains_key(peer_id));

		network::Cli::start_bidding(&backup_node);
		Reputation::heartbeat(state_chain_runtime::RuntimeOrigin::signed(backup_node.clone()))
			.unwrap();
		assert!(Reputations::<Runtime>::contains_key(backup_node.clone()));
		network::Cli::rotate_keys(&backup_node);

		let elon_vanity_name = "ElonShibaMoonInu";
		network::Cli::set_vanity_name(&backup_node, elon_vanity_name);
		let vanity_names = VanityNames::<Runtime>::get();
		assert_eq!(*vanity_names.get(&backup_node).unwrap(), elon_vanity_name.as_bytes().to_vec());

		// Redeem all
		assert_noop!(
			Funding::redeem(
				state_chain_runtime::RuntimeOrigin::signed(backup_node.clone()),
				RedemptionAmount::Max,
				EvmAddress::repeat_byte(0x22),
				Default::default()
			),
			pallet_cf_funding::Error::<Runtime>::AccountMustBeUnregistered
		);

		network::Cli::stop_bidding(&backup_node);
		network::Cli::deregister_as_validator(&backup_node);

		network::Cli::redeem(&backup_node, RedemptionAmount::Max, EvmAddress::repeat_byte(0x22));

		// Sign the redemption request
		testnet.move_forward_blocks(1);

		testnet
			.state_chain_gateway_contract
			.execute_redemption(backup_node.clone(), min_funding);

		// Let witnesses be registered, completing the redeeming process. This should trigger an
		// account deletion.
		testnet.move_forward_blocks(1);

		assert_eq!(pallet_cf_flip::Account::<Runtime>::get(&backup_node), Default::default());
		assert!(AccountPeerMapping::<Runtime>::get(&backup_node).is_none());
		assert!(!MappedPeers::<Runtime>::contains_key(peer_id));
		let vanity_names = VanityNames::<Runtime>::get();
		assert!(!vanity_names.contains_key(&backup_node));
		assert_eq!(pallet_cf_account_roles::AccountRoles::<Runtime>::get(&backup_node), None);
		assert_eq!(Reputations::<Runtime>::get(backup_node).online_blocks, 0);
	});
}

// The cleanup below lives in `on_deregistered`, so it only runs if the hook is part of
// `RuntimeDeregistrationHooks`.
#[test]
fn broker_deregistration_reaps_affiliates() {
	const BROKER: AccountId = AccountId::new([0x41; 32]);

	genesis::with_test_defaults()
		.with_additional_accounts(&[(BROKER, AccountRole::Broker, 5 * FLIPPERINOS_PER_FLIP)])
		.build()
		.execute_with(|| {
			assert_ok!(Swapping::register_affiliate(
				RuntimeOrigin::signed(BROKER),
				Default::default()
			));
			let affiliate = AffiliateIdMapping::<Runtime>::get(&BROKER, AffiliateShortId(0))
				.expect("Affiliate must be registered");
			assert!(System::account_exists(&affiliate));

			assert_ok!(Swapping::deregister_as_broker(RuntimeOrigin::signed(BROKER)));

			assert!(!System::account_exists(&affiliate));
			assert_eq!(AffiliateAccountDetails::<Runtime>::iter_prefix(&BROKER).count(), 0);
			assert_eq!(AffiliateIdMapping::<Runtime>::iter_prefix(&BROKER).count(), 0);
		});
}

#[test]
fn lp_deregistration_keeps_refund_addresses_and_clears_pending_withdrawal_changes() {
	const LP: AccountId = AccountId::new([0x42; 32]);

	genesis::with_test_defaults()
		.with_additional_accounts(&[(LP, AccountRole::LiquidityProvider, 5 * FLIPPERINOS_PER_FLIP)])
		.build()
		.execute_with(|| {
			register_refund_addresses(&LP);
			assert!(AssetBalances::get_refund_address(&LP, ForeignChain::Ethereum).is_some());
			// A pending change that doesn't block deregistration, unlike an active whitelist.
			PendingChanges::<Runtime>::mutate(|pending| {
				pending.entry(u64::MAX).or_default().push((LP, PendingChange::Timelock(1)))
			});

			assert_ok!(LiquidityProvider::deregister_lp_account(RuntimeOrigin::signed(LP)));

			// Kept until the account is killed, so funds credited while closing can be refunded.
			assert!(AssetBalances::get_refund_address(&LP, ForeignChain::Ethereum).is_some());
			assert!(!PendingChanges::<Runtime>::get()
				.values()
				.flatten()
				.any(|(account_id, _)| *account_id == LP));
		});
}

#[test]
fn operator_deregistration_deregisters_validators_and_releases_delegators() {
	use pallet_cf_validator::{
		DelegationAcceptance, DelegationAmount, DelegationChoice, ManagedValidators,
		OperatorChoice, OperatorSettings, OperatorSettingsLookup,
	};

	const OPERATOR: AccountId = AccountId::new([0x43; 32]);
	const VALIDATOR: AccountId = AccountId::new([0x44; 32]);
	const DELEGATOR: AccountId = AccountId::new([0x45; 32]);

	genesis::with_test_defaults().build().execute_with(|| {
		crate::delegation::require_lp_role_for_delegation();
		network::new_account(&OPERATOR, AccountRole::Operator);
		assert_ok!(Validator::update_operator_settings(
			RuntimeOrigin::signed(OPERATOR),
			OperatorSettings { fee_bps: 2000, delegation_acceptance: DelegationAcceptance::Allow },
		));
		Funding::fund_account(
			VALIDATOR,
			genesis::GENESIS_BALANCE,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		network::Cli::register_as_validator(&VALIDATOR, &OPERATOR);
		Funding::fund_account(
			DELEGATOR,
			MinimumFunding::<Runtime>::get(),
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		assert_ok!(Validator::delegate(
			RuntimeOrigin::signed(DELEGATOR),
			OPERATOR,
			DelegationAmount::Max
		));

		assert_ok!(Validator::deregister_as_operator(RuntimeOrigin::signed(OPERATOR)));

		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&OPERATOR),
			Some(AccountRole::Unregistered)
		);
		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&VALIDATOR),
			Some(AccountRole::Unregistered)
		);
		assert_eq!(OperatorChoice::<Runtime>::get(&VALIDATOR), None);
		assert!(ManagedValidators::<Runtime>::get(&OPERATOR).is_empty());
		assert!(OperatorSettingsLookup::<Runtime>::get(&OPERATOR).is_none());
		assert!(DelegationChoice::<Runtime>::get(&DELEGATOR).is_none());
		// Losing the operator doesn't deregister the delegator.
		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&DELEGATOR),
			Some(AccountRole::LiquidityProvider)
		);
	});
}

#[test]
fn validator_deregistration_clears_peer_mapping_operator_and_max_bid() {
	use pallet_cf_validator::{ManagedValidators, OperatorChoice, ValidatorMaxBid};

	const OPERATOR: AccountId = AccountId::new([0x46; 32]);
	const VALIDATOR: AccountId = AccountId::new([0x47; 32]);

	genesis::with_test_defaults().build().execute_with(|| {
		network::new_account(&OPERATOR, AccountRole::Operator);
		Funding::fund_account(
			VALIDATOR,
			genesis::GENESIS_BALANCE,
			FundingSource::EthTransaction {
				tx_hash: Default::default(),
				funder: Default::default(),
			},
		);
		network::Cli::register_as_validator(&VALIDATOR, &OPERATOR);
		network::setup_peer_mapping(&VALIDATOR);
		let (peer_id, _, _) = AccountPeerMapping::<Runtime>::get(&VALIDATOR).unwrap();
		assert_ok!(Validator::set_validator_max_bid(
			RuntimeOrigin::signed(VALIDATOR),
			Some(u128::MAX),
		));

		assert_ok!(Validator::deregister_as_validator(RuntimeOrigin::signed(VALIDATOR)));

		assert_eq!(
			pallet_cf_account_roles::AccountRoles::<Runtime>::get(&VALIDATOR),
			Some(AccountRole::Unregistered)
		);
		assert!(AccountPeerMapping::<Runtime>::get(&VALIDATOR).is_none());
		assert!(!MappedPeers::<Runtime>::contains_key(peer_id));
		assert_eq!(OperatorChoice::<Runtime>::get(&VALIDATOR), None);
		assert!(!ManagedValidators::<Runtime>::get(&OPERATOR).contains(&VALIDATOR));
		assert_eq!(ValidatorMaxBid::<Runtime>::get(&VALIDATOR), None);
	});
}
