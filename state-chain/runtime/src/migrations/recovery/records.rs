// Copyright 2026 Chainflip Labs GmbH
// SPDX-License-Identifier: Apache-2.0

//! Recovery records, reconciled against State Chain data, shared by the migration and its tests.

use cf_chains::{
	evm::{Address, EvmFetchId},
	Ethereum, FetchAssetParams, Tron,
};
use cf_primitives::{
	chains::assets::{eth, tron},
	BroadcastId, ForeignChain,
};
use hex_literal::hex;
use pallet_cf_asset_balances::{RecoveryReference, RecoverySource};
use sp_std::{vec, vec::Vec};

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct RecoveredTransfer {
	pub(super) amount: cf_primitives::AssetAmount,
	pub(super) asset: cf_primitives::Asset,
	pub(super) destination: cf_chains::ForeignChainAddress,
	pub(super) source: RecoverySource<crate::AccountId>,
	pub(super) reference: RecoveryReference,
}

// Reconciled through State Chain block 15,849,223, including the 25 expired Ethereum fallbacks.
// Amounts are in each asset's smallest unit; entries are grouped by original broadcast.
pub(super) fn recovery_transfers() -> Vec<RecoveredTransfer> {
	use cf_chains::ForeignChainAddress;
	use cf_primitives::Asset;
	vec![
		RecoveredTransfer {
			amount: 892_937_405_851_014_323,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("d8de160f8f6bab495b8a250b5708ca7af56c20cb").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_636),
				egress_id: (ForeignChain::Ethereum, 267_481),
				refund_address: ForeignChainAddress::Sol(
					hex!("d54903ec3ddf7ff330a05b74591c45c4b029247859bfe0004e4c17fbb90a49b5").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_635,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_636),
				block_number: 15_788_275,
				event_index: 526,
			},
		},
		RecoveredTransfer {
			amount: 57_857_544_681,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("311fcceee90f87f8b037e5e7bd851a6efe4d9947").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"d2da68c05abc48968a261becb6c85e4a0882ed9b73b3590e634c084271758e48"
				)),
				egress_id: (ForeignChain::Ethereum, 267_484),
				extrinsic_index: 153,
			},
			reference: RecoveryReference {
				broadcast_id: 299_639,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_641),
				block_number: 15_788_340,
				event_index: 365,
			},
		},
		RecoveredTransfer {
			amount: 228_609_133_533_542_958,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("a09f086994a4f8dc993fe8ca2cbbfe64add9e678").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_689),
				egress_id: (ForeignChain::Ethereum, 267_486),
				refund_address: ForeignChainAddress::Arb(
					hex!("a09f086994a4f8dc993fe8ca2cbbfe64add9e678").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_644,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_647),
				block_number: 15_788_370,
				event_index: 562,
			},
		},
		RecoveredTransfer {
			amount: 59_178_626_719_672_000,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("2fd039131810fcdecd69339a880d742d197052c5").into(),
			),
			source: RecoverySource::RejectedDeposit {
				deposit_transaction_hash: hex!(
					"b9c44e612db8bbdf0b993bf4163efc021e35991530de4ba3977a842af403a54d"
				),
			},
			reference: RecoveryReference {
				broadcast_id: 299_646,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_648),
				block_number: 15_788_380,
				event_index: 444,
			},
		},
		RecoveredTransfer {
			amount: 129_575_304_284,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("d779323c662146279d39a829c4db9c7de567e3c8").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"728ba9b5ff76b807a1b5833f43ec01be7112dd114e2e1ee0be32aa106e7b1431"
				)),
				egress_id: (ForeignChain::Ethereum, 267_489),
				extrinsic_index: 162,
			},
			reference: RecoveryReference {
				broadcast_id: 299_650,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_652),
				block_number: 15_788_459,
				event_index: 433,
			},
		},
		RecoveredTransfer {
			amount: 9_373_544_755,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("c5633027c65c402557c38d4e52c051be1773f872").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_774),
				egress_id: (ForeignChain::Ethereum, 267_493),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("1f25442227a2d2fc05b8ecad4237e09ca66ecef278c984365f0968ed3fe1e705"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_659,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_665),
				block_number: 15_788_624,
				event_index: 647,
			},
		},
		RecoveredTransfer {
			amount: 7_037_081_722,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("6276bcbd3102568dc50027ae65661a34cb781528").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_776),
				egress_id: (ForeignChain::Ethereum, 267_494),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(
					hex!("d957e6103c3d935498b747eedf5ae4bd2d615124"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_660,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_663),
				block_number: 15_788_625,
				event_index: 566,
			},
		},
		RecoveredTransfer {
			amount: 5_583_359_948,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("382b00aa8760fcba428359c9228625574b8b76ad").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_793),
				egress_id: (ForeignChain::Ethereum, 267_496),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("ddaefa1c8280ad943138a54ba904eacba255a26968fcd6d33ed0cefe6025827d"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_666),
				block_number: 15_788_637,
				event_index: 567,
			},
		},
		RecoveredTransfer {
			amount: 6_004_663_212,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("658c8f1ee07f51d676191479ac2646db04cd6b84").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_794),
				egress_id: (ForeignChain::Ethereum, 267_497),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("7eb95c06632f691e7776743eb47741ad1e24b845cf4ea758bbdcd6104cb604b4"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 1,
				fallback_broadcast_id: Some(299_667),
				block_number: 15_788_637,
				event_index: 572,
			},
		},
		RecoveredTransfer {
			amount: 8_195_178_928,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("14cc58c3599d9a2817f20fbac1221691bfab689c").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_795),
				egress_id: (ForeignChain::Ethereum, 267_498),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("f299934f28600d0baa516386fb62de31e5c5734132385fc37abfc855afcf2d39"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 2,
				fallback_broadcast_id: Some(299_668),
				block_number: 15_788_637,
				event_index: 577,
			},
		},
		RecoveredTransfer {
			amount: 8_435_946_656,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("f339e1cd79d5818bc6f84cbf9824a4f89dbb0846").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_796),
				egress_id: (ForeignChain::Ethereum, 267_499),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("16a8fa5727155ee761059468f969654a11329163abe0ab2fb76e20ece93100d0"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 3,
				fallback_broadcast_id: Some(299_669),
				block_number: 15_788_637,
				event_index: 582,
			},
		},
		RecoveredTransfer {
			amount: 8_899_426_588,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("01c4bf75e1e703abe71fcabc0da638dd5f2874a5").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_797),
				egress_id: (ForeignChain::Ethereum, 267_500),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("f4626814774a614d53a8e7795c9506c22060460caa2ef39e90fc6a9c15f12e86"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 4,
				fallback_broadcast_id: Some(299_670),
				block_number: 15_788_637,
				event_index: 587,
			},
		},
		RecoveredTransfer {
			amount: 9_353_519_895,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("163b55237e7d54b3a9ec0b1a97ecd39820b8fc05").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_798),
				egress_id: (ForeignChain::Ethereum, 267_501),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("b5b86d4b7774e2c7339ba459735ec469bb58bec3a2b6b079aa9f26e5304ae3dd"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 5,
				fallback_broadcast_id: Some(299_671),
				block_number: 15_788_637,
				event_index: 592,
			},
		},
		RecoveredTransfer {
			amount: 9_430_521_612,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("40dec3619a7103da627ab17c9f6cfc6fa74b14d6").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_799),
				egress_id: (ForeignChain::Ethereum, 267_502),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("53a077f8e93540c77ce8ada334cb95cf2b5b3228c4e55b460f42e24bcc34405a"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 6,
				fallback_broadcast_id: Some(299_672),
				block_number: 15_788_637,
				event_index: 597,
			},
		},
		RecoveredTransfer {
			amount: 9_755_760_271,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("f74e7f17052330ed4feb1a4f54682e8b780673f7").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_800),
				egress_id: (ForeignChain::Ethereum, 267_503),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("fa55c351c80af1189a24ea21effaf0a490a6d4e8096ea45cf32ef532cc1726e9"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_662,
				transfer_index: 7,
				fallback_broadcast_id: Some(299_673),
				block_number: 15_788_637,
				event_index: 602,
			},
		},
		RecoveredTransfer {
			amount: 84_627_179_799,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("d779323c662146279d39a829c4db9c7de567e3c8").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"728ba9b5ff76b807a1b5833f43ec01be7112dd114e2e1ee0be32aa106e7b1431"
				)),
				egress_id: (ForeignChain::Ethereum, 267_504),
				extrinsic_index: 155,
			},
			reference: RecoveryReference {
				broadcast_id: 299_674,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_680),
				block_number: 15_788_654,
				event_index: 442,
			},
		},
		RecoveredTransfer {
			amount: 2_237_937_094,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("7ce4de25d9b100f983e29c0d980da05a54bfd2c7").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"b8bbf5af5be9fc2d99700e8636d39985611febc8b7418932639804c820dd9032"
				)),
				egress_id: (ForeignChain::Ethereum, 267_510),
				extrinsic_index: 152,
			},
			reference: RecoveryReference {
				broadcast_id: 299_681,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_683),
				block_number: 15_788_687,
				event_index: 446,
			},
		},
		RecoveredTransfer {
			amount: 9_161_031_070,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_916),
				egress_id: (ForeignChain::Ethereum, 267_529),
				refund_address: ForeignChainAddress::Eth(
					hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_707,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_710),
				block_number: 15_788_838,
				event_index: 468,
			},
		},
		RecoveredTransfer {
			amount: 20_002_705_977,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_921),
				egress_id: (ForeignChain::Ethereum, 267_531),
				refund_address: ForeignChainAddress::Eth(
					hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_709,
				transfer_index: 1,
				fallback_broadcast_id: Some(299_713),
				block_number: 15_788_846,
				event_index: 413,
			},
		},
		RecoveredTransfer {
			amount: 46_296_338_240,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("700a468d472e6deeef260d972fe2ef7bc4728c85").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"aaf13c53f04d040d5f301a316a153f8ec865d97c065a432e356e1dbfb37e0412"
				)),
				egress_id: (ForeignChain::Ethereum, 267_532),
				extrinsic_index: 153,
			},
			reference: RecoveryReference {
				broadcast_id: 299_711,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_714),
				block_number: 15_788_854,
				event_index: 403,
			},
		},
		RecoveredTransfer {
			amount: 14_236_920_271,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_935),
				egress_id: (ForeignChain::Ethereum, 267_534),
				refund_address: ForeignChainAddress::Eth(
					hex!("954b1caca6c2ecba8932fe43bf0e58907a605995").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_716,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_718),
				block_number: 15_788_886,
				event_index: 457,
			},
		},
		RecoveredTransfer {
			amount: 4_367_008_437,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("24fd7efeba3944fa772e96c929278bfb6b1f496e").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_941),
				egress_id: (ForeignChain::Ethereum, 267_536),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("db7b539f669af5ef9d9dd1d4cfe52edb6b4fa1f0c14cd3d3a5f16884d258ce51"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_719,
				transfer_index: 0,
				fallback_broadcast_id: Some(299_720),
				block_number: 15_788_916,
				event_index: 486,
			},
		},
		RecoveredTransfer {
			amount: 4_539_172_258,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("abae2285c6b8dd33a6b7a757cab9c7d9b1618ff7").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_942),
				egress_id: (ForeignChain::Ethereum, 267_537),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("ad40f45a7f847296253a5176f7803db607d13e4ad7c626aada1bb24d58725729"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_719,
				transfer_index: 1,
				fallback_broadcast_id: Some(299_721),
				block_number: 15_788_916,
				event_index: 491,
			},
		},
		RecoveredTransfer {
			amount: 6_284_787_914,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("232f727fa6a5bef5606416540094a534e2dfc780").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_943),
				egress_id: (ForeignChain::Ethereum, 267_538),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("fa7942bb42919efeca5906206b2f98f21ba64f92e694200a4bad9aa9e0adc955"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_719,
				transfer_index: 2,
				fallback_broadcast_id: Some(299_722),
				block_number: 15_788_916,
				event_index: 496,
			},
		},
		RecoveredTransfer {
			amount: 8_006_175_564,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("95996a4eb4fd7c76032cc423d75e64212ba0ebd0").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_944),
				egress_id: (ForeignChain::Ethereum, 267_539),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(
					hex!("c15661eb2079f72c51f3562e66993f865b32f4443e6d6c9c3c06cfdb222b89c5"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_719,
				transfer_index: 3,
				fallback_broadcast_id: Some(299_723),
				block_number: 15_788_916,
				event_index: 501,
			},
		},
		RecoveredTransfer {
			amount: 56_648_528_472,
			asset: Asset::Usdt,
			destination: ForeignChainAddress::Eth(
				hex!("1410a272aabbae784c06d755c5696bab9c62d1ec").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_708),
				egress_id: (ForeignChain::Ethereum, 267_490),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(
					hex!("1a2cb132656a68342e8b6b89cd398f874d73cc50"),
				)),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_651,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_460,
				event_index: 618,
			},
		},
		RecoveredTransfer {
			amount: 35_507_486_056,
			asset: Asset::Usdt,
			destination: ForeignChainAddress::Eth(
				hex!("a6fdee3e31bb246c2c0a9f24bf85477b453e57e8").into(),
			),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_860),
				egress_id: (ForeignChain::Ethereum, 267_514),
				refund_address: ForeignChainAddress::Eth(
					hex!("a6fdee3e31bb246c2c0a9f24bf85477b453e57e8").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 299_686,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_710,
				event_index: 453,
			},
		},
		RecoveredTransfer {
			amount: 61_587_494_172_327_430,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("66c1ef322e20bfcbaa994d8e34621b20c4161681").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_540),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 444,
			},
		},
		RecoveredTransfer {
			amount: 49_502_662_538_315_652,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("20161dd5a8486ede75382cf379d041a26513ca47").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_541),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 445,
			},
		},
		RecoveredTransfer {
			amount: 41_930_629_331_365_870,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("f6cac53def0cb1d65c8ac30dcd82d3c390392589").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_542),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 2,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 446,
			},
		},
		RecoveredTransfer {
			amount: 37_892_639_722_791_609,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("bc80c045ea5db4be8552c8a7ed2da0996793106d").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_543),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 3,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 447,
			},
		},
		RecoveredTransfer {
			amount: 34_440_340_084_861_236,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("9268d230b0f1323a4eae91386e33a0d82705634a").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_544),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 4,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 448,
			},
		},
		RecoveredTransfer {
			amount: 16_900_845_547_968_456,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("d8deffa6e3ffba6302c5f894861b1a0ea96eb466").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_545),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 5,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 449,
			},
		},
		RecoveredTransfer {
			amount: 6_045_303_793_627_742,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("5e38bfa5aea2bc9b10cc2450583ada95c358e037").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_546),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 6,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 450,
			},
		},
		RecoveredTransfer {
			amount: 6_044_501_758_821_884,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("ee27b16061404ae7d0f78c23dd0540e9058d0ae3").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_547),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 7,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 451,
			},
		},
		RecoveredTransfer {
			amount: 5_888_799_479_181_240,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("6de8809ecf5480372635a11beb4430372358ccc9").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_548),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 8,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 452,
			},
		},
		RecoveredTransfer {
			amount: 5_769_362_139_810_887,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("d0b108995911377d8d32b652c5dd1c233a6afc87").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_549),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 9,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 453,
			},
		},
		RecoveredTransfer {
			amount: 5_447_833_174_115_235,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("c309517c011c40196efdc9042e5e34819f8eb125").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_550),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 10,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 454,
			},
		},
		RecoveredTransfer {
			amount: 5_356_372_901_789_226,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("3cad6c41b15c258bb63e5eb43fef3ffef6c7eae0").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_551),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 11,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 455,
			},
		},
		RecoveredTransfer {
			amount: 5_193_158_024_723_870,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("931a9724821daa89317058ce3c533c003e3c90bc").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_552),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 12,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 456,
			},
		},
		RecoveredTransfer {
			amount: 4_967_946_356_179_964,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("471c341974342b0230a7f5d1b1e210021ec6ff22").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_553),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 13,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 457,
			},
		},
		RecoveredTransfer {
			amount: 4_272_353_893_055_250,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("1d0a5b3809335b4a03c45616f24c08334107ba45").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_554),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 14,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 458,
			},
		},
		RecoveredTransfer {
			amount: 4_098_117_227_619_639,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("9b8314676ad28605e912b72f4a1c368cfa61b422").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_555),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 15,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 459,
			},
		},
		RecoveredTransfer {
			amount: 3_958_856_552_619_002,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("9c1bc912afa4eb8a516ed50378e6163360264e84").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_556),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 16,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 460,
			},
		},
		RecoveredTransfer {
			amount: 3_953_565_821_286_761,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("9f51b916e2bea1cf13d41e8a9ecaf00c1f37c81d").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_557),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 17,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 461,
			},
		},
		RecoveredTransfer {
			amount: 3_430_268_400_348_487,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("ac0baf6204d5f62ac5ac27d28465bc524b5bd609").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_558),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 18,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 462,
			},
		},
		RecoveredTransfer {
			amount: 3_345_993_259_706_456,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("b41a01f11782d980444f2ba8e07ea096b4955d33").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_559),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 19,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 463,
			},
		},
		RecoveredTransfer {
			amount: 3_330_991_727_622_448,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("ae8430c01e252ab276ae430068180ced7f3cb8da").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_560),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 20,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 464,
			},
		},
		RecoveredTransfer {
			amount: 3_291_467_199_398_702,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("20b605f30d4ff27828b4f611831675543bd3704a").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_561),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 21,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 465,
			},
		},
		RecoveredTransfer {
			amount: 3_273_026_653_566_742,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("0cb6f56ccefd56fbefca4146ca1dd9949100eb62").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_562),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 22,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 466,
			},
		},
		RecoveredTransfer {
			amount: 3_055_482_638_317_355,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("c1bfe6cd182c4dd57f3a212a738189af6169cd2b").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_563),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 23,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 467,
			},
		},
		RecoveredTransfer {
			amount: 3_011_336_398_382_669,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("36d1d13a419f07aeccf704cfa1382ff480a1dee0").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_564),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 24,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 468,
			},
		},
		RecoveredTransfer {
			amount: 2_793_562_895_867_506,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("f7bc74ba0b2293d38af105a084df4523ceadb21e").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_565),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 25,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 469,
			},
		},
		RecoveredTransfer {
			amount: 2_780_067_222_576_854,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("4c6d6a3aa31f14bf44dc00386aeb298ae57edcbf").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_566),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 26,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 470,
			},
		},
		RecoveredTransfer {
			amount: 2_729_162_248_525_151,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("a88e7609bf7cf039d038fd0cfe76255634486a56").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_567),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 27,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 471,
			},
		},
		RecoveredTransfer {
			amount: 2_715_127_006_552_397,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("44a5d7701d4a4b7e6137de168194b840a2980fbb").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_568),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 28,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 472,
			},
		},
		RecoveredTransfer {
			amount: 2_593_256_917_339_154,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("729cc383e343dfb9805bfaf9d72d5d352624f6b8").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_569),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 29,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 473,
			},
		},
		RecoveredTransfer {
			amount: 2_587_112_604_550_477,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("538312885c11b91d52710144a39183d2926e7c75").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_570),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 30,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 474,
			},
		},
		RecoveredTransfer {
			amount: 2_586_172_851_814_945,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("aef4f4bbf7e98107a3f0309dca41cccd8d8b0c16").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_571),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 31,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 475,
			},
		},
		RecoveredTransfer {
			amount: 2_303_106_319_849_596,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("f0eb5e2655eb94ee44ba55a6eaa25a5f9d763bf2").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_572),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 32,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 476,
			},
		},
		RecoveredTransfer {
			amount: 2_302_985_104_662_500,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("945f1f24dddbbed7deb88771f6c7a42266623af9").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_573),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 33,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 477,
			},
		},
		RecoveredTransfer {
			amount: 2_235_919_386_542_302,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("7f36f3b6ef7e2f8b053c5b5b2a7b200f30813487").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_574),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 34,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 478,
			},
		},
		RecoveredTransfer {
			amount: 2_159_467_652_090_691,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("261b48bb9c493b31a5a00cc235d014095c50b96b").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_575),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 35,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 479,
			},
		},
		RecoveredTransfer {
			amount: 2_013_609_760_826_458,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("428c84096d857bf7e92b3e41819c12b0e9aa9e4e").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_576),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 36,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 480,
			},
		},
		RecoveredTransfer {
			amount: 1_721_706_025_818_440,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("046bba052512f3bdc1d4f6cf64c7ae0f5a1cd582").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_577),
			},
			reference: RecoveryReference {
				broadcast_id: 299_725,
				transfer_index: 37,
				fallback_broadcast_id: None,
				block_number: 15_788_982,
				event_index: 481,
			},
		},
		RecoveredTransfer {
			amount: 1_999_966_296,
			asset: Asset::Usdc,
			destination: ForeignChainAddress::Eth(
				hex!("8b5bd91f14e0ca5ac3ee28f61eb4605833e996b8").into(),
			),
			source: RecoverySource::LpWithdrawal {
				account_id: crate::AccountId::new(hex!(
					"0000000000000000000000008b5bd91f14e0ca5ac3ee28f61eb4605833e996b8"
				)),
				egress_id: (ForeignChain::Ethereum, 267_578),
				extrinsic_index: 153,
			},
			reference: RecoveryReference {
				broadcast_id: 299_727,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_789_013,
				event_index: 348,
			},
		},
		RecoveredTransfer {
			amount: 1_365_109_619_091_343,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("99a015083ff58cdb3fbece805999aa6fa23d8564").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_579),
			},
			reference: RecoveryReference {
				broadcast_id: 299_729,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_805_207,
				event_index: 442,
			},
		},
		RecoveredTransfer {
			amount: 1_305_129_726_590_267,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("5c0320addeb2e4e35bc025711a81ab9eada4d169").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_580),
			},
			reference: RecoveryReference {
				broadcast_id: 299_729,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_805_207,
				event_index: 443,
			},
		},
		RecoveredTransfer {
			amount: 1_207_846_538_297_182,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("b65bc329b707e974502366545e5650546fc3556d").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_581),
			},
			reference: RecoveryReference {
				broadcast_id: 299_729,
				transfer_index: 2,
				fallback_broadcast_id: None,
				block_number: 15_805_207,
				event_index: 444,
			},
		},
		RecoveredTransfer {
			amount: 1_073_333_207_746_487,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("e8d91be46fd753ea07b720e4ebb90e71a63dbc49").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_582),
			},
			reference: RecoveryReference {
				broadcast_id: 299_732,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_825_244,
				event_index: 388,
			},
		},
		RecoveredTransfer {
			amount: 1_030_386_028_427_701,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("ea4a38127f116541cc7aa87d92a3348b987928e2").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_583),
			},
			reference: RecoveryReference {
				broadcast_id: 299_732,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_825_244,
				event_index: 389,
			},
		},
		RecoveredTransfer {
			amount: 997_564_087_050_590,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("48b2f2d55fec7b3fcfd5468f21b9e075de57da1c").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_584),
			},
			reference: RecoveryReference {
				broadcast_id: 299_735,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_830_166,
				event_index: 381,
			},
		},
		RecoveredTransfer {
			amount: 909_668_827_132_644,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("2720f824ada9c2ab12909b42dcc09322231334bd").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_585),
			},
			reference: RecoveryReference {
				broadcast_id: 299_735,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_830_166,
				event_index: 382,
			},
		},
		RecoveredTransfer {
			amount: 690_043_493_394_521,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("5d529ade2a13fc908194149d9d708e0a7ab4763d").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_586),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 377,
			},
		},
		RecoveredTransfer {
			amount: 563_276_554_762_615,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("eecdb131a60229c2d0ca4fd81367cc26ab952505").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_587),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 378,
			},
		},
		RecoveredTransfer {
			amount: 538_362_790_289_896,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("78fecbf8f30aa220a81e692ec8b3e00344eaf0e1").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_588),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 2,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 379,
			},
		},
		RecoveredTransfer {
			amount: 509_561_332_594_415,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("e6ab9c20af449956c7d37eb626a35c9d87e342e0").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_589),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 3,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 380,
			},
		},
		RecoveredTransfer {
			amount: 501_469_388_111_321,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("2b9d512a6a34882f65ec46229e6ddc32a41ea3e3").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_590),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 4,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 381,
			},
		},
		RecoveredTransfer {
			amount: 499_089_660_677_467,
			asset: Asset::Eth,
			destination: ForeignChainAddress::Eth(
				hex!("388a23d12240045fade0f18bf44c225c3535e422").into(),
			),
			source: RecoverySource::ValidatorReimbursement {
				egress_id: (ForeignChain::Ethereum, 267_591),
			},
			reference: RecoveryReference {
				broadcast_id: 299_742,
				transfer_index: 5,
				fallback_broadcast_id: None,
				block_number: 15_844_968,
				event_index: 382,
			},
		},
		RecoveredTransfer {
			amount: 175_888_225,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"2e17418e98cd98dc06722cf30e491efa98b1e30a"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_339),
				egress_id: (ForeignChain::Bitcoin, 191_905),
				refund_address: ForeignChainAddress::Tron(
					hex!("23846ef6beebf6e8b48e57aa7d06ecbefc72a3dc").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_913,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_909,
				event_index: 700,
			},
		},
		RecoveredTransfer {
			amount: 1_105_208,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(hex!(
				"b5b59936748053462909d7072a5ad998caea276bbb553f3a1356e8431fb8d469"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_384),
				egress_id: (ForeignChain::Bitcoin, 191_906),
				refund_address: ForeignChainAddress::Sol(
					hex!("f8fbd2f4be44583f4febf189a2a18ab3d6b594fb84cc24f16dd83cbae1b7c4e7").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_914,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_916,
				event_index: 564,
			},
		},
		RecoveredTransfer {
			amount: 857_699,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"326899a169e2a20058fd8e58e4fd4895990a236e"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_404),
				egress_id: (ForeignChain::Bitcoin, 191_907),
				refund_address: ForeignChainAddress::Eth(
					hex!("c0d1564ca9ddfbb9922a6594ae94eb5713626618").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_915,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_943,
				event_index: 675,
			},
		},
		RecoveredTransfer {
			amount: 876_344,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"e55f671ca2571b7228a0ac34ec3f2f0fa6a70901"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_414),
				egress_id: (ForeignChain::Bitcoin, 191_908),
				refund_address: ForeignChainAddress::Sol(
					hex!("7c9768df8839010daae895a6a6df1d2ac729f636a9697a38abaedf7349515be3").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_916,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_946,
				event_index: 546,
			},
		},
		RecoveredTransfer {
			amount: 240_763,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"8648aedaff2ac0d0b0b86ed740aec0ee359cbe6f"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_415),
				egress_id: (ForeignChain::Bitcoin, 191_909),
				refund_address: ForeignChainAddress::Eth(
					hex!("434b44e435f43d83cfb7f9c441de1c16bf27c157").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_916,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_787_946,
				event_index: 549,
			},
		},
		RecoveredTransfer {
			amount: 1_007_321,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"89fee846873b60e496ed98598c4212050d99d543"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_435),
				egress_id: (ForeignChain::Bitcoin, 191_910),
				refund_address: ForeignChainAddress::Arb(
					hex!("82e2e07658907b6aa03eca51edf358f3bd9298d8").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_917,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_985,
				event_index: 583,
			},
		},
		RecoveredTransfer {
			amount: 866_112,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"bc2265c2d67c3a908b6bb922f6718d3b52346683"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_430),
				egress_id: (ForeignChain::Bitcoin, 191_911),
				refund_address: ForeignChainAddress::Eth(
					hex!("1e00f8ceadc9c633ebe2293d9687d63911ce06fb").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_918,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_987,
				event_index: 608,
			},
		},
		RecoveredTransfer {
			amount: 107_930,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(hex!(
				"0875c9e155eb34e12e9b04872698d579a2566c5d4efd6d1b37c1a4d7e5a1c51d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_441),
				egress_id: (ForeignChain::Bitcoin, 191_912),
				refund_address: ForeignChainAddress::Sol(
					hex!("9b5592ec150c5d2249045817d1af5d5a31b9b6e3df1390a9bed2b7c945c03ebb").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_919,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_787_990,
				event_index: 492,
			},
		},
		RecoveredTransfer {
			amount: 1_723_443,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"161585012d3319d2014d6165b3f6fa4a4e699b18"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_448),
				egress_id: (ForeignChain::Bitcoin, 191_913),
				refund_address: ForeignChainAddress::Eth(
					hex!("f8272a8134c9ba223d4b34a93f6c82c4b91eacb3").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_920,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_001,
				event_index: 672,
			},
		},
		RecoveredTransfer {
			amount: 3_254_566,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"3d5a767e981c77b809800e33c656730cd17ebea2"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_461),
				egress_id: (ForeignChain::Bitcoin, 191_914),
				refund_address: ForeignChainAddress::Eth(
					hex!("eaf0164b2730663d008ffff10bdcda69b927d665").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_921,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_042,
				event_index: 504,
			},
		},
		RecoveredTransfer {
			amount: 97_662,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"c21bcf907b66fe677ef3e0f20892a51ec355e222"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_464),
				egress_id: (ForeignChain::Bitcoin, 191_915),
				refund_address: ForeignChainAddress::Sol(
					hex!("9cd131b3df0ed6baf68615f1408f398ecb7d62441d5cbbbe21533fcde99c6b64").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_922,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_049,
				event_index: 472,
			},
		},
		RecoveredTransfer {
			amount: 24_835,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"98b609b5ce410dc1c8c40243834c7ca69b6d2c52"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_469),
				egress_id: (ForeignChain::Bitcoin, 191_916),
				refund_address: ForeignChainAddress::Sol(
					hex!("8579081c1be5aec1f2963a34fdf1d3bc3a7d61094edbe7f372d03750616c6ab8").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_923,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_055,
				event_index: 546,
			},
		},
		RecoveredTransfer {
			amount: 169_738,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"9360c63676935a4de1d48cab5080601d96995aec"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_471),
				egress_id: (ForeignChain::Bitcoin, 191_917),
				refund_address: ForeignChainAddress::Sol(
					hex!("fc0d2a04412347f9f01ec847d567e4535668a7a3146aed5f3a8b2e1c6cd80e37").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_924,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_056,
				event_index: 650,
			},
		},
		RecoveredTransfer {
			amount: 118_483,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"3e601c4eebab104e61fccc584b38c49254402f6f"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_476),
				egress_id: (ForeignChain::Bitcoin, 191_918),
				refund_address: ForeignChainAddress::Sol(
					hex!("40d436e8cfa91264f248383acba4effc577055b3c169e6369421893651346a70").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_925,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_065,
				event_index: 474,
			},
		},
		RecoveredTransfer {
			amount: 8_485_559,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"6f6deb75f859737e1c1b0968f87dacdb5bf72b61"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_477),
				egress_id: (ForeignChain::Bitcoin, 191_919),
				refund_address: ForeignChainAddress::Eth(
					hex!("70f878b3684af8946ed03084d40bb016d6034891").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_926,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_066,
				event_index: 648,
			},
		},
		RecoveredTransfer {
			amount: 856_827,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"995f1fd88ddad929cc999181fc2f6c30a7f79341"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_478),
				egress_id: (ForeignChain::Bitcoin, 191_920),
				refund_address: ForeignChainAddress::Eth(
					hex!("4d44f20751c4807079abb2486b9479a69b0e1213").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_926,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_788_066,
				event_index: 651,
			},
		},
		RecoveredTransfer {
			amount: 227_378,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"c9a0b9e03394985c807ab52a5faa8fc9ee924bcf"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_486),
				egress_id: (ForeignChain::Bitcoin, 191_921),
				refund_address: ForeignChainAddress::Arb(
					hex!("ef00ba99f1bbdb68153804865e894875c66f90fa").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_927,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_082,
				event_index: 630,
			},
		},
		RecoveredTransfer {
			amount: 68_465,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"e55f671ca2571b7228a0ac34ec3f2f0fa6a70901"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_499),
				egress_id: (ForeignChain::Bitcoin, 191_922),
				refund_address: ForeignChainAddress::Sol(
					hex!("7c9768df8839010daae895a6a6df1d2ac729f636a9697a38abaedf7349515be3").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_928,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_101,
				event_index: 704,
			},
		},
		RecoveredTransfer {
			amount: 44_975_945,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"73c72684922b556268f0104d6a796135acc75a2d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_426),
				egress_id: (ForeignChain::Bitcoin, 191_923),
				refund_address: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(
					hex!("73c72684922b556268f0104d6a796135acc75a2d"),
				)),
				is_refund: true,
			},
			reference: RecoveryReference {
				broadcast_id: 185_928,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_788_101,
				event_index: 712,
			},
		},
		RecoveredTransfer {
			amount: 909_789_057,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"1c8828439173f3e18501e4cbfd5e27c224688281"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_212),
				egress_id: (ForeignChain::Bitcoin, 191_924),
				refund_address: ForeignChainAddress::Bsc(
					hex!("3489d06b5dbe63a5a9a6b38474f07b3c4f3fb4ee").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_929,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_116,
				event_index: 507,
			},
		},
		RecoveredTransfer {
			amount: 1_715_721,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"ba8d6ed2c1dbd5aa29d5ec72550efb693b40856a"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_503),
				egress_id: (ForeignChain::Bitcoin, 191_925),
				refund_address: ForeignChainAddress::Eth(
					hex!("76d997e2fb0408f8fb28575172e64370e30d9f1f").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_930,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_118,
				event_index: 829,
			},
		},
		RecoveredTransfer {
			amount: 6_816_801,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"a9b89f83872eae6f6cb3f62787a64b9cf9a1bdc1"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_529),
				egress_id: (ForeignChain::Bitcoin, 191_926),
				refund_address: ForeignChainAddress::Sol(
					hex!("acabb0626f8e470adeb71d7e71a87a6ae4be6f989700320c9930f9c1ae4be25d").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_931,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_150,
				event_index: 549,
			},
		},
		RecoveredTransfer {
			amount: 849_355,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"5ec2a289b0d3ff55d4e7bc0cbe8d9c01f46b3b1e"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_531),
				egress_id: (ForeignChain::Bitcoin, 191_927),
				refund_address: ForeignChainAddress::Eth(
					hex!("512412620263db818d7115526c85f3b2c3a0b401").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_932,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_155,
				event_index: 412,
			},
		},
		RecoveredTransfer {
			amount: 299_477,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"4cc555cfc80a60a7eda37eb32f52a5ae0f382d72"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_535),
				egress_id: (ForeignChain::Bitcoin, 191_928),
				refund_address: ForeignChainAddress::Sol(
					hex!("0197f2be04f3c0a93bffb5cdc653a249a674b5cc35224d06638956dd0d846af2").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_933,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_158,
				event_index: 492,
			},
		},
		RecoveredTransfer {
			amount: 372_479,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"1ecfc2c76f37067bdb607c3ca1e66f8bb8492cea"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_538),
				egress_id: (ForeignChain::Bitcoin, 191_929),
				refund_address: ForeignChainAddress::Sol(
					hex!("4b9ae457e78ed604941b27d2b3095a05ced84fa2b6009741904b54278cd68511").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_934,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_160,
				event_index: 476,
			},
		},
		RecoveredTransfer {
			amount: 4_626_470,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"982cc179f41a4b9cfe94553b7b36bf93c296c9bb"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_625),
				egress_id: (ForeignChain::Bitcoin, 191_941),
				refund_address: ForeignChainAddress::Eth(
					hex!("cb894b471412ae230f027f1280c1df75adafceb5").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_950,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_236,
				event_index: 530,
			},
		},
		RecoveredTransfer {
			amount: 17_106_642,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"8c1b28fc647cc383db0a4e60142f58c9b7bb6424"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_631),
				egress_id: (ForeignChain::Bitcoin, 191_943),
				refund_address: ForeignChainAddress::Eth(
					hex!("fd8111ad70b22f02cc3d27fca850447e7a7e22db").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_952,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_249,
				event_index: 446,
			},
		},
		RecoveredTransfer {
			amount: 1_713_526,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"0591b86f21cf8c55eeae91bd0545bccff359c568"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_639),
				egress_id: (ForeignChain::Bitcoin, 191_944),
				refund_address: ForeignChainAddress::Arb(
					hex!("4b42c8acd8dfc5b530d1711fe99a7b23b93116ed").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_953,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_300,
				event_index: 534,
			},
		},
		RecoveredTransfer {
			amount: 2_720_317,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"b83d4ab65cf8b512ffd4c5164d4c81633f780dfe"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_645),
				egress_id: (ForeignChain::Bitcoin, 191_945),
				refund_address: ForeignChainAddress::Sol(
					hex!("caacd4b9c50888e582021c7088139a392f2bc03e9aeadb2d756b80dd4857a6b3").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_954,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_308,
				event_index: 533,
			},
		},
		RecoveredTransfer {
			amount: 18_929,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"370acbcfb0bac9b4893eadaba5bd1b4a83f40021"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_651),
				egress_id: (ForeignChain::Bitcoin, 191_946),
				refund_address: ForeignChainAddress::Sol(
					hex!("49db0cedf94694d1a5488fdb579928f9207060c3a6156b58afca9cf8baa57beb").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_955,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_310,
				event_index: 494,
			},
		},
		RecoveredTransfer {
			amount: 141_649,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"fab430185d35ca8c9b233a1a9f781f8496999271"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_656),
				egress_id: (ForeignChain::Bitcoin, 191_947),
				refund_address: ForeignChainAddress::Eth(
					hex!("98ca65f3d7c1d5a92502f71d62599a5b2aaedec0").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_956,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_314,
				event_index: 464,
			},
		},
		RecoveredTransfer {
			amount: 85_418_968,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::Taproot(hex!(
				"33819ad4cca9d89b569a8eb919c5c27f20f9b5b4ec47d7c3fcd35e1bd38c9a76"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_661),
				egress_id: (ForeignChain::Bitcoin, 191_948),
				refund_address: ForeignChainAddress::Tron(
					hex!("4562633e0dd390bc423d356bbebbf5ea3776ebeb").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_957,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_330,
				event_index: 560,
			},
		},
		RecoveredTransfer {
			amount: 339_467,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"70dc3baf4f358bfbe52072449fdc8b23b34c7d5d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_674),
				egress_id: (ForeignChain::Bitcoin, 191_949),
				refund_address: ForeignChainAddress::Sol(
					hex!("9d21dd9a766627b3724849b385e49db142818b7934c2e4e3ff4c22250e0460f0").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_958,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_349,
				event_index: 446,
			},
		},
		RecoveredTransfer {
			amount: 1_640_566,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"da01ef0e750e53788332e39b7a9af22b900dd475"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_675),
				egress_id: (ForeignChain::Bitcoin, 191_950),
				refund_address: ForeignChainAddress::Eth(
					hex!("92ba1e6b2750f4d9ce0933228a7d3f6e4b862953").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_959,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_350,
				event_index: 436,
			},
		},
		RecoveredTransfer {
			amount: 5_308_200,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"9c15f02f0d062675c83be36aa804a0da8815f5b5"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_682),
				egress_id: (ForeignChain::Bitcoin, 191_951),
				refund_address: ForeignChainAddress::Eth(
					hex!("30c3bea711213218df0a8e9beb19b520e39e9d3e").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_960,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_366,
				event_index: 622,
			},
		},
		RecoveredTransfer {
			amount: 617_331,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"53028f80c09fcf7bab220c28d38b36e191f31d9a"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_684),
				egress_id: (ForeignChain::Bitcoin, 191_952),
				refund_address: ForeignChainAddress::Sol(
					hex!("025f59b60b521cf05b032b9367aa7e96e332d447d374673f596af0d8672f3148").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_961,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_367,
				event_index: 666,
			},
		},
		RecoveredTransfer {
			amount: 123_034,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"39932216a05cc96bc271f624ae7a028125d523fe"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_724),
				egress_id: (ForeignChain::Bitcoin, 191_956),
				refund_address: ForeignChainAddress::Eth(
					hex!("52a8131a797e42e32487384d69a771bee8a69f75").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_965,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_494,
				event_index: 517,
			},
		},
		RecoveredTransfer {
			amount: 88_352,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"476db7ce18ead1d177a19cb7b159dd907b2ea630"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_728),
				egress_id: (ForeignChain::Bitcoin, 191_958),
				refund_address: ForeignChainAddress::Eth(
					hex!("927c6aaefbe58e29bbaa84c3ccb6f577a0ac369a").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_967,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_507,
				event_index: 432,
			},
		},
		RecoveredTransfer {
			amount: 20_020_334,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"ff6f4bf5135842ca81e017cff73050fd17557ad8"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_731),
				egress_id: (ForeignChain::Bitcoin, 191_959),
				refund_address: ForeignChainAddress::Eth(
					hex!("3b25e79105ddb81c268cee11454d71b67e7f4ffc").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_968,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_512,
				event_index: 507,
			},
		},
		RecoveredTransfer {
			amount: 169_357,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"1309f4c419cc382e801ec68787eeabbedcd89829"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_732),
				egress_id: (ForeignChain::Bitcoin, 191_960),
				refund_address: ForeignChainAddress::Eth(
					hex!("8690f9431f7415d1f03c46c039192bc338398c62").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_969,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_514,
				event_index: 501,
			},
		},
		RecoveredTransfer {
			amount: 191_570,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"c915b9a69b0a81640b76e6a2240c8ebbe1251256"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_736),
				egress_id: (ForeignChain::Bitcoin, 191_961),
				refund_address: ForeignChainAddress::Eth(
					hex!("2769a6b737cbec526838ba9940dfaa0d6082322f").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_970,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_524,
				event_index: 487,
			},
		},
		RecoveredTransfer {
			amount: 207_382,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"7b7a83c53d54348e20ebad62fab9bdda56070a46"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_739),
				egress_id: (ForeignChain::Bitcoin, 191_962),
				refund_address: ForeignChainAddress::Eth(
					hex!("0b20577a953e7a59a2b8726bcb11aaa3d74a1520").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_971,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_534,
				event_index: 482,
			},
		},
		RecoveredTransfer {
			amount: 780_419,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"f32294f493d6fcaf4e8c123fbf6c7529988aa8d8"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_741),
				egress_id: (ForeignChain::Bitcoin, 191_963),
				refund_address: ForeignChainAddress::Arb(
					hex!("a4dcf811b8725f50aab7ddbebf82471d91d3f8cc").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_972,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_536,
				event_index: 598,
			},
		},
		RecoveredTransfer {
			amount: 1_708_674,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"56f0864df4e716c6eb35e721e7556994ff0cdaa9"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_742),
				egress_id: (ForeignChain::Bitcoin, 191_964),
				refund_address: ForeignChainAddress::Arb(
					hex!("a44ade587da6f1c4eb9aea65018a05e230389b66").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_972,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_788_536,
				event_index: 601,
			},
		},
		RecoveredTransfer {
			amount: 338_943,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"4198fd9caf98b7b8f36c080c0430680dcbde96ef"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_744),
				egress_id: (ForeignChain::Bitcoin, 191_965),
				refund_address: ForeignChainAddress::Eth(
					hex!("62c915b73c9048bdbaf07a2e24e2466c0899c527").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_973,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_538,
				event_index: 503,
			},
		},
		RecoveredTransfer {
			amount: 1_699_727,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"ba72115892d54c2c840800469a514934bb466037"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_751),
				egress_id: (ForeignChain::Bitcoin, 191_966),
				refund_address: ForeignChainAddress::Eth(
					hex!("864c020ade8d36b37cc4c2dea1d4731c012d8535").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_974,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_554,
				event_index: 505,
			},
		},
		RecoveredTransfer {
			amount: 16_997_463,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"99acf2a85db8f99f6ec091e30d4d2224afcbe29d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_753),
				egress_id: (ForeignChain::Bitcoin, 191_967),
				refund_address: ForeignChainAddress::Eth(
					hex!("27744eefdd3755ba8f0393876f91cc104c5b0cb8").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_975,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_575,
				event_index: 536,
			},
		},
		RecoveredTransfer {
			amount: 4_110_969,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"61a967dbbf789aaa32aef51f6b3a39865996642d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_755),
				egress_id: (ForeignChain::Bitcoin, 191_968),
				refund_address: ForeignChainAddress::Tron(
					hex!("d18eaa3a9aaae6c4abb9ca17ada4798a0720bef6").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_975,
				transfer_index: 1,
				fallback_broadcast_id: None,
				block_number: 15_788_575,
				event_index: 541,
			},
		},
		RecoveredTransfer {
			amount: 34_146_791,
			asset: Asset::Btc,
			destination: ForeignChainAddress::Btc(cf_chains::btc::ScriptPubkey::P2WPKH(hex!(
				"80bbe3562bb766d0ef4d8b8d0daa7f636c52609d"
			))),
			source: RecoverySource::Swap {
				swap_request_id: cf_primitives::SwapRequestId(2_131_769),
				egress_id: (ForeignChain::Bitcoin, 191_969),
				refund_address: ForeignChainAddress::Eth(
					hex!("c0f4ba38470e0eaa00eb284e2f9f4db2f21740f6").into(),
				),
				is_refund: false,
			},
			reference: RecoveryReference {
				broadcast_id: 185_976,
				transfer_index: 0,
				fallback_broadcast_id: None,
				block_number: 15_788_604,
				event_index: 632,
			},
		},
	]
}

/// Native FLIP reserved for the unregistered Ethereum redemption.
pub(super) struct Redemption {
	pub(super) account_id: crate::AccountId,
	pub(super) amount: cf_primitives::AssetAmount,
	pub(super) redeem_address: Address,
	pub(super) reference: RecoveryReference,
}

pub(super) fn redemption() -> Redemption {
	Redemption {
		account_id: crate::AccountId::new(hex!(
			"000000000000000000000000702445856ce5fff8ae4229f4732fbabe63d12730"
		)),
		amount: 14_540_529_729_207_517_833_998,
		redeem_address: Address::from(hex!("702445856ce5fff8ae4229f4732fbabe63d12730")),
		reference: RecoveryReference {
			broadcast_id: 299_726,
			transfer_index: 0,
			fallback_broadcast_id: None,
			block_number: 15_789_008,
			event_index: 385,
		},
	}
}

/// Unfetched deposits in deployed Ethereum channels.
pub(super) fn ethereum_fetches() -> [FetchAssetParams<Ethereum>; 1] {
	[
		// USDT deposited to channel 2041 while it was configured for USDC.
		FetchAssetParams {
			asset: eth::Asset::Usdt,
			deposit_fetch_id: EvmFetchId::Fetch(Address::from(hex!(
				"cecc278e2ec0edba38d5e4d29b61f26fe9de96da"
			))),
		},
	]
}

/// Already-attributed deposits in deployed Tron channels.
pub(super) fn tron_fetches() -> [(BroadcastId, FetchAssetParams<Tron>); 2] {
	[
		(
			15_123,
			FetchAssetParams {
				asset: tron::Asset::TrxUsdt,
				deposit_fetch_id: EvmFetchId::Fetch(Address::from(hex!(
					"dd0b6b9d73511410f4489bcc8c1c28eeedec95a5"
				))),
			},
		),
		(
			15_165,
			FetchAssetParams {
				asset: tron::Asset::TrxUsdt,
				deposit_fetch_id: EvmFetchId::Fetch(Address::from(hex!(
					"1d4d4d95063e86ce2189fcdb4358dbec6b0fdfe6"
				))),
			},
		),
	]
}

/// Validator wallets replaced at the request of an EIP-191 signature from the old wallet.
/// EVM chains and Tron derive the same 20-byte address from a key, so each pair covers them all.
pub(super) fn wallet_replacements() -> [(Address, Address); 16] {
	[
		(
			Address::from(hex!("c309517c011c40196efdc9042e5e34819f8eb125")),
			Address::from(hex!("0156021be29417c2fb39480c0e528439915d451c")),
		),
		(
			Address::from(hex!("ea4a38127f116541cc7aa87d92a3348b987928e2")),
			Address::from(hex!("25af4e2a20afe67d63d8ff883c0d24d01b75d630")),
		),
		(
			Address::from(hex!("a88e7609bf7cf039d038fd0cfe76255634486a56")),
			Address::from(hex!("85164492f95ed1f7746300fb4fb30c9dc64bca9e")),
		),
		(
			Address::from(hex!("f7bc74ba0b2293d38af105a084df4523ceadb21e")),
			Address::from(hex!("1a8b4a677cd3f295a6e9fd35321cb5253ecabe78")),
		),
		(
			Address::from(hex!("c1bfe6cd182c4dd57f3a212a738189af6169cd2b")),
			Address::from(hex!("dea2c850662033d40aa9ed8552fd3c1f318bac5f")),
		),
		(
			Address::from(hex!("f0eb5e2655eb94ee44ba55a6eaa25a5f9d763bf2")),
			Address::from(hex!("e35fa46077654d335b238b7a0e778374c88468b9")),
		),
		(
			Address::from(hex!("e8d91be46fd753ea07b720e4ebb90e71a63dbc49")),
			Address::from(hex!("44542f03129e58b511733b49eeb8fd1a57fb4c07")),
		),
		(
			Address::from(hex!("7f36f3b6ef7e2f8b053c5b5b2a7b200f30813487")),
			Address::from(hex!("d2e71cd81291488afbe7d22c435e1be4d3a4d068")),
		),
		(
			Address::from(hex!("ee27b16061404ae7d0f78c23dd0540e9058d0ae3")),
			Address::from(hex!("498051978d4ffa016f15eda950f0702e1eee8039")),
		),
		(
			Address::from(hex!("428c84096d857bf7e92b3e41819c12b0e9aa9e4e")),
			Address::from(hex!("8428a2199279a2534a6f827b98e16664cd1c596f")),
		),
		(
			Address::from(hex!("1f7a3e120e4961de89113b4ea6b1277195a6f6a8")),
			Address::from(hex!("de66b1ee9ea21a4ee492fd6ef796503ffdffa292")),
		),
		(
			Address::from(hex!("18e1e1c73ab1a893f1737c68139effd61c03b69b")),
			Address::from(hex!("068b48f3e6fe88af02fbf400fb7a134d2cc48c69")),
		),
		(
			Address::from(hex!("66c1ef322e20bfcbaa994d8e34621b20c4161681")),
			Address::from(hex!("eb7273cb221c7a99ea3fe176b43cafb714006b95")),
		),
		(
			Address::from(hex!("f6cac53def0cb1d65c8ac30dcd82d3c390392589")),
			Address::from(hex!("787e3b5c21969b5a956954c83de431429a347feb")),
		),
		(
			Address::from(hex!("9268d230b0f1323a4eae91386e33a0d82705634a")),
			Address::from(hex!("03b3b784bac0a4dbc9340c49f9e33ef61298d8b4")),
		),
		(
			Address::from(hex!("d8deffa6e3ffba6302c5f894861b1a0ea96eb466")),
			Address::from(hex!("3cba527b017c0337340f17e94775e6cb8edb6bce")),
		),
	]
}

#[cfg(test)]
#[test]
fn hardcoded_addresses_match_human_readable_addresses() {
	use cf_chains::{address::ToHumanreadableAddress, ForeignChainAddress};
	use cf_primitives::{NetworkEnvironment, CHAINFLIP_SS58_PREFIX};
	use sp_core::crypto::Ss58Codec;
	use sp_std::collections::btree_map::BTreeMap;

	let mut actual = BTreeMap::new();
	let prefix = CHAINFLIP_SS58_PREFIX.into();
	for transfer in recovery_transfers() {
		let reference = transfer.reference;
		let (swap_request_id, refund_address) = match &transfer.source {
			RecoverySource::Swap { swap_request_id, refund_address, .. } =>
				(Some(swap_request_id.0), Some(refund_address)),
			_ => (None, None),
		};
		for (role, address) in [("to", Some(&transfer.destination)), ("refund", refund_address)] {
			let Some(address) = address else { continue };
			if matches!(
				address,
				ForeignChainAddress::Eth(_) |
					ForeignChainAddress::Arb(_) |
					ForeignChainAddress::Bsc(_)
			) {
				continue
			}
			actual.insert(
				(reference.broadcast_id, reference.transfer_index, swap_request_id, role),
				address.to_humanreadable(NetworkEnvironment::Mainnet).to_string(),
			);
		}
		if let RecoverySource::LpWithdrawal { account_id, .. } = transfer.source {
			actual.insert(
				(reference.broadcast_id, reference.transfer_index, None, "owner"),
				account_id.to_ss58check_with_version(prefix),
			);
		}
	}
	let redemption = redemption();
	actual.insert(
		(redemption.reference.broadcast_id, redemption.reference.transfer_index, None, "owner"),
		redemption.account_id.to_ss58check_with_version(prefix),
	);
	for (broadcast_id, fetch) in tron_fetches() {
		let EvmFetchId::Fetch(address) = fetch.deposit_fetch_id else {
			panic!("Expected a deployed Tron channel")
		};
		actual.insert(
			(broadcast_id, 0, None, "fetch"),
			ForeignChainAddress::Tron(address)
				.to_humanreadable(NetworkEnvironment::Mainnet)
				.to_string(),
		);
	}

	// Key: (original broadcast, transfer index, optional swap_request_id, address role).
	let expected = [
		((15123, 0, None, "fetch"), "TW7z1xLJ2abzJxoMsATdJ1SL4wFXswYvzv"),
		((15165, 0, None, "fetch"), "TCe9CjSScVDhaTjQm81yGAEhqqU8Wcmqq1"),
		((185913, 0, Some(2131339), "refund"), "TDD1JQminto8Y2GGYiKzBcpQfSh8QTWKzX"),
		((185913, 0, Some(2131339), "to"), "bc1q9ct5rr5cekvdcpnj9nesujg7l2vtrcc2pj2j8n"),
		((185914, 0, Some(2131384), "refund"), "HkvpmHQ3YdhnriT7Qn79iBged4xiQQSEdwVVZikY8Dze"),
		(
			(185914, 0, Some(2131384), "to"),
			"bc1pkk6ejdn5spf5v2gf6urj5kkenr9w5fmthd2n7wsn2m5yx8ac635s3u5jac",
		),
		((185915, 0, Some(2131404), "to"), "bc1qxf5fngtfu23qqk8a3evwfl2gjkvs5gmwuqu8hf"),
		((185916, 0, Some(2131414), "refund"), "9PMTo9a68B4NN9bUFVV6tKS4D5r5K4vceWET9hudUqAa"),
		((185916, 0, Some(2131414), "to"), "bc1qu40kw89z2udhy29q4s6wc0e0p7n2wzgp0vgxqn"),
		((185916, 1, Some(2131415), "to"), "bc1qsey2akhl9tqdpv9cdmt5ptkqac6ee0n0jesdhh"),
		((185917, 0, Some(2131435), "to"), "bc1q38lws3588dswf9hdnpvccssjq5xen42r8j6cps"),
		((185918, 0, Some(2131430), "to"), "bc1qhs3xtskk0safpzmthy30vuvd8dfrge5rpqxzmu"),
		((185919, 0, Some(2131441), "refund"), "BTMsm2eY59L8ZnYScYGeGqsad3f7jnAA9JpQPGJEwGTU"),
		(
			(185919, 0, Some(2131441), "to"),
			"bc1ppp6unc24av6wzt5mqjrjdxx40x39vmzafm7k6xehcxjd0edpc5ws75pt07",
		),
		((185920, 0, Some(2131448), "to"), "bc1qzc2c2qfdxvvayq2dv9jm8ah6ff8xnxccy2cqgl"),
		((185921, 0, Some(2131461), "to"), "bc1q84d8vl5cr3mmszvqpceuv4nnpngha04ze5eyv5"),
		((185922, 0, Some(2131464), "refund"), "BZ9cZsF57pAdYatdMEhtEL1aSVMLPFUwkniHviAvKwQP"),
		((185922, 0, Some(2131464), "to"), "bc1qcgdulyrmvmlxwlhnureq3y49rmp4tc3zf7l3da"),
		((185923, 0, Some(2131469), "refund"), "9z2GMu2PAopCdFYb5FxtiQ5zDehrq3fgA5XSDSktycD5"),
		((185923, 0, Some(2131469), "to"), "bc1qnzmqndwwgyxurjxyqfpcxnru56dk6tzjl9a8u0"),
		((185924, 0, Some(2131471), "refund"), "HxuPAuuC1piEnckzGXtuMHGhePWYW6XC83af2Q1xHKVg"),
		((185924, 0, Some(2131471), "to"), "bc1qjdsvvdnkjddymcw53j44pqrqrktfjkhvqjrdfk"),
		((185925, 0, Some(2131476), "refund"), "5N4n2EHFB3JdYQQdFHLvuDvPcpNWrvdqxY75njUhZNvT"),
		((185925, 0, Some(2131476), "to"), "bc1q8espcnht4vgyuc0ue3vykwxyjf2yqtm04jn6z8"),
		((185926, 0, Some(2131477), "to"), "bc1qdak7ka0ct9ehu8qmp950sldvmddlw2mpe8473w"),
		((185926, 1, Some(2131478), "to"), "bc1qn903lkydmtvjnnyejxqlctmvxznl0y6pdp2qma"),
		((185927, 0, Some(2131486), "to"), "bc1qexstncpnjjv9eqr6k549l250e8hfyj702h2xx2"),
		((185928, 0, Some(2131499), "refund"), "9PMTo9a68B4NN9bUFVV6tKS4D5r5K4vceWET9hudUqAa"),
		((185928, 0, Some(2131499), "to"), "bc1qu40kw89z2udhy29q4s6wc0e0p7n2wzgp0vgxqn"),
		((185928, 1, Some(2131426), "refund"), "bc1qw0rjdpyj9d2ky68szpxk57tpxkkvwk3d770rnx"),
		((185928, 1, Some(2131426), "to"), "bc1qw0rjdpyj9d2ky68szpxk57tpxkkvwk3d770rnx"),
		((185929, 0, Some(2131212), "to"), "bc1qrjyzssu3w0e7rpgpun9l6h38cgjx3q5pc4a40s"),
		((185930, 0, Some(2131503), "to"), "bc1qh2xka5kpm02652w4a3e92rhmdya5ppt2zps9vl"),
		((185931, 0, Some(2131529), "refund"), "Cd2y4moe1m9PUs3WqThTFCnvmY5TEjbyy3Ug2Yr8SLBv"),
		((185931, 0, Some(2131529), "to"), "bc1q4xuflqu896hx7m9n7cnc0fjtnnu6r0wprfe4je"),
		((185932, 0, Some(2131531), "to"), "bc1qtmp29zds60l4t488hsxtarvuq86xkwc7trh7sn"),
		((185933, 0, Some(2131535), "refund"), "7DnuVepPBJm5ZyvNhwYRSPokqUGztZia5X3xpW5C3wP"),
		((185933, 0, Some(2131535), "to"), "bc1qfnz4tn7gpfs20mdr06ej75494c8nsttjgnf9vc"),
		((185934, 0, Some(2131538), "refund"), "668ZkDqHqULeiA5iaeL6Cuo6R2vgAa7eDa3RNKzE8omS"),
		((185934, 0, Some(2131538), "to"), "bc1qrm8u93m0xur8hkmq0s72ren03wuyjt82flhsnz"),
		((185950, 0, Some(2131625), "to"), "bc1qnqkvz705rf9eel5525ahkd4lj0pfdjdm4npzp2"),
		((185952, 0, Some(2131631), "to"), "bc1q3sdj3lry0npc8kc2fespgt6cexmmkepyfm8je4"),
		((185953, 0, Some(2131639), "to"), "bc1qqkgmsmepe7x9tm4wjx7s23duele4n3tgnl2dmg"),
		((185954, 0, Some(2131645), "refund"), "EeAD37YNdSh8tAgmMiEiAFst5hquL7ddP3H5E4d27d9L"),
		((185954, 0, Some(2131645), "to"), "bc1qhq754djulz639l75c5ty6nypvvlhsr07z8rmn2"),
		((185955, 0, Some(2131651), "refund"), "5yJVVnPoNnLkjp3zrH3UVEF1tBdFwB3ATrhv6Ld7ycmg"),
		((185955, 0, Some(2131651), "to"), "bc1qxu9vhnashtymfzf74k46t0gmf2plgqpp4xtcyc"),
		((185956, 0, Some(2131656), "to"), "bc1ql26rqxzaxh9gexer8gdf77qlsjtfnyn3wxz53v"),
		((185957, 0, Some(2131661), "refund"), "TGJ5VPaigEK8d7CtdTtCzEi2T8k7e1GUQq"),
		(
			(185957, 0, Some(2131661), "to"),
			"bc1pxwqe44xv48vfk45636u3n3wz0us0ndd5a3ra0slu6d0ph5uvnfmqfrsn5v",
		),
		((185958, 0, Some(2131674), "refund"), "BaNxej8M1R7sniU2NZ3qDtK98pE4xYBnoecjgLAhNcV5"),
		((185958, 0, Some(2131674), "to"), "bc1qwrwrht60xk9lhefqwfzflhytywe5cl2aewagw6"),
		((185959, 0, Some(2131675), "to"), "bc1qmgq77rn4pefh3qejuwdh4xhj9wgqm4r4m0sawh"),
		((185960, 0, Some(2131682), "to"), "bc1qns2lqtcdqcn8tjpmud42sp9qm2yptad4frsmtc"),
		((185961, 0, Some(2131684), "refund"), "AG9Lke9TpFxDQak6bLDUjdQzLQBfKwEaam3R4d2y5ao"),
		((185961, 0, Some(2131684), "to"), "bc1q2vpglqxqnl8hh2ezps5d8zekuxglx8v6zgvyn8"),
		((185965, 0, Some(2131724), "to"), "bc1q8xfjy94qtnykhsn37cj2u7szsyja2gl7s2mwsd"),
		((185967, 0, Some(2131728), "to"), "bc1qgakm0nscatgazaapnjmmzkwajpajaf3sgkdkrz"),
		((185968, 0, Some(2131731), "to"), "bc1qlah5hagntppv4q0qzl8lwvzsl5t427kcd7a32w"),
		((185969, 0, Some(2131732), "to"), "bc1qzvylf3qeesuzaqq7c6rc0m4thmwd3xpfl6vd3c"),
		((185970, 0, Some(2131736), "to"), "bc1qey2mnf5mp2qkgzmku63zgrywh0sj2yjk8jrjjs"),
		((185971, 0, Some(2131739), "to"), "bc1q0dag83fa2s6gug8t44304wdamftqwzjx5f9w6k"),
		((185972, 0, Some(2131741), "to"), "bc1q7v3ffayn6m727n5vzglm7mr49xvg42xc6mzt4l"),
		((185972, 1, Some(2131742), "to"), "bc1q2mcgvn05uutvd6e4uus7w4tfjnlsek4fyfjd99"),
		((185973, 0, Some(2131744), "to"), "bc1qgxv0m890nzmm3umvpqxqgvrgph9aa9h09rl35h"),
		((185974, 0, Some(2131751), "to"), "bc1qhfepzkyj64xzepqgqprf552fxja5vcph6w2hag"),
		((185975, 0, Some(2131753), "to"), "bc1qnxk092zahrue7mkqj83s6nfzyjhuhc5ae425qa"),
		((185975, 1, Some(2131755), "refund"), "TV5F8gmjiCa8uuBJQLrEFVTLQA22eCgC46"),
		((185975, 1, Some(2131755), "to"), "bc1qvx5k0kal0zd25v4w750kkw3esevevepdxgr8n9"),
		((185976, 0, Some(2131769), "to"), "bc1qsza7x43tkandpm6d3wxsm2nlvdk9ycyafmvahf"),
		((299635, 0, Some(2131636), "refund"), "FMaR4CogsqB9hGQ5j8ygHSq5bWafe5SMAu9HpAyLhLg4"),
		((299639, 0, None, "owner"), "cFNdwmMXXhWUwDyQUjyjxEYkZK1o63tW7pihTriXCvT5i7R91"),
		((299650, 0, None, "owner"), "cFLTfmy14kAMbKgFjGNKeJ9P9NqmcoveQ1WdgsqRq3RxUu9Wu"),
		((299651, 0, Some(2131708), "refund"), "bc1qrgktzvn9df5rgt5tdwyu6wv0saxh8nzs07xeuh"),
		(
			(299659, 0, Some(2131774), "refund"),
			"bc1pruj5gg385tf0cpdcajk5ydlqnjnxanhj0rycgdjlp95w60lpuuzs03vmgh",
		),
		((299660, 0, Some(2131776), "refund"), "bc1qm9t7vypu8kf4fx9hglhd7khyh5kkz5fy86m92z"),
		(
			(299662, 0, Some(2131793), "refund"),
			"bc1pmkh058yzszkegvfc5496jp82ew39tgnfdr7dd5e76r80ucp9sf7s2uvzfx",
		),
		(
			(299662, 1, Some(2131794), "refund"),
			"bc1p06u4cpnr9a53uamkwsltga6p450zfwz9ea82wk9mmntpqn9kqj6qdtum50",
		),
		(
			(299662, 2, Some(2131795), "refund"),
			"bc1p72vexnegvqxsh2j3vwr0kck7x8ju2u6pxgu9lsm6hly9tt7095us39w9f5",
		),
		(
			(299662, 3, Some(2131796), "refund"),
			"bc1pz65054e8z40wwcg9j350j6t9fggn9ytr40s2ktahdcswe6f3qrgq70dedj",
		),
		(
			(299662, 4, Some(2131797), "refund"),
			"bc1p733xs9rhffs565aguau4e9gxcgsxq3sv4gh0885sl34fc90396rql3jmpp",
		),
		(
			(299662, 5, Some(2131798), "refund"),
			"bc1pkkux6jmhwn3vwvum53vhxhkydxa430kr52mtq7d2nunw2vz2u0wsjp803n",
		),
		(
			(299662, 6, Some(2131799), "refund"),
			"bc1p2ws8078fx4qvwl8g4k3nfju4eu44kv3gcnj4k3s0gt3yhnp5gpdqcpgc4j",
		),
		(
			(299662, 7, Some(2131800), "refund"),
			"bc1plf2ux5wgptc33x3yags7l7hs5jg2d48gp9h2gh8n9m6n9nqhym5sgkucyp",
		),
		((299674, 0, None, "owner"), "cFLTfmy14kAMbKgFjGNKeJ9P9NqmcoveQ1WdgsqRq3RxUu9Wu"),
		((299681, 0, None, "owner"), "cFN3hUWfbuphYBExuBZncddcDAf5Dsn5gcvzMu2nqKEsdgxxL"),
		((299711, 0, None, "owner"), "cFMjcdZ31iPu7jk7ypBEX3hUwEMMVBD7MA46f3eN3r4SzTLjU"),
		(
			(299719, 0, Some(2131941), "refund"),
			"bc1pmda488mxnt67l8va682vlefwmd45lg0sc9xd85a9795gf5jceegs4zpy8x",
		),
		(
			(299719, 1, Some(2131942), "refund"),
			"bc1p44q0gknls3efvff629m00qpakcraz0j26lrzd2k6rwey6krj2u5sjxvppg",
		),
		(
			(299719, 2, Some(2131943), "refund"),
			"bc1plfu59w6zjx00ajjeqcsxktuc7gd6vnuju62zqzjt4kd2nc9de92snnyfcd",
		),
		(
			(299719, 3, Some(2131944), "refund"),
			"bc1pc9txr6eq08mjc50n2chxdxflsedn9azy8ekke8puqm8akg3t38zsx96klf",
		),
		((299726, 0, None, "owner"), "cFHsUq1uK5opJudRDd1E4hqmpMhBKsmHPgiBn5Xt1DCyxM2cD"),
		((299727, 0, None, "owner"), "cFHsUq1uK5opJudRDd1MT9mutNDycCVQz2F9L2VUipF9peQiT"),
	];
	for (key, expected) in expected {
		assert_eq!(actual.remove(&key).as_deref(), Some(expected), "Address mismatch: {key:?}");
	}
	assert!(actual.is_empty(), "Missing readable address expectations: {actual:?}");
}

#[cfg(test)]
#[test]
fn tron_wallet_replacement_matches_signed_addresses() {
	use cf_chains::{address::ToHumanreadableAddress, ForeignChainAddress};
	use cf_primitives::NetworkEnvironment;

	let readable = |address| {
		ForeignChainAddress::Tron(address)
			.to_humanreadable(NetworkEnvironment::Mainnet)
			.to_string()
	};
	let (old, new) = wallet_replacements()[11];
	assert_eq!(readable(old), "TCEmpDTs59a9BNvywFjY6BMR2EiYoAunxi");
	assert_eq!(readable(new), "TAZouu85nCBY1vjy7rSru5nz45q5x8DA91");
}
