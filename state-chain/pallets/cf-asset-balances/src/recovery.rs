// Copyright 2026 Chainflip Labs GmbH
// SPDX-License-Identifier: Apache-2.0

use cf_chains::ForeignChainAddress;
use cf_primitives::{Asset, AssetAmount, BroadcastId, EgressId, SwapRequestId};
use codec::{Decode, DecodeWithMemTracking, Encode};
use frame_support::pallet_prelude::RuntimeDebug;
use scale_info::TypeInfo;

/// Outputs to external addresses only.
#[derive(Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, RuntimeDebug, TypeInfo)]
pub struct InFlightPayout {
	pub amount: AssetAmount,
	pub asset: Asset,
	/// Original source-chain refund address
	pub refund_address: ForeignChainAddress,
	pub destination: ForeignChainAddress,
}

/// Original State Chain action, emitted with each recorded payout or restored balance.
#[derive(Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, RuntimeDebug, TypeInfo)]
pub enum RecoverySource<AccountId> {
	Swap {
		swap_request_id: SwapRequestId,
		egress_id: EgressId,
		refund_address: ForeignChainAddress,
		is_refund: bool,
	},
	RejectedDeposit {
		deposit_transaction_hash: [u8; 32],
	},
	LpWithdrawal {
		account_id: AccountId,
		egress_id: EgressId,
		extrinsic_index: u32,
	},
	ValidatorReimbursement {
		egress_id: EgressId,
	},
}

#[derive(Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, RuntimeDebug, TypeInfo)]
pub struct RecoveryReference {
	pub broadcast_id: BroadcastId,
	pub transfer_index: u32,
	pub fallback_broadcast_id: Option<BroadcastId>,
	pub block_number: u32,
	pub event_index: u32,
}
