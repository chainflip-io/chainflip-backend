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

use cf_primitives::FlipBalance;
use codec::Encode;
use sp_core::Pair;
use sp_runtime::{
	generic::Era,
	traits::{IdentifyAccount, Verify},
	MultiAddress,
};
use sp_version::RuntimeVersion;
use state_chain_runtime::{AccountId, Signature};

/// A wrapper around a substrate [`Pair`] that can be used for signing.
#[derive(Clone, Debug)]
pub struct PairSigner<P: Pair> {
	pub account_id: AccountId,
	signer: P,
	tip: FlipBalance,
}

impl<P> PairSigner<P>
where
	Signature: From<P::Signature>,
	<Signature as Verify>::Signer: From<P::Public> + IdentifyAccount<AccountId = AccountId>,
	P: Pair,
{
	/// Creates a new [`Signer`] from a [`Pair`].
	pub fn new(signer: P) -> Self {
		let account_id = <Signature as Verify>::Signer::from(signer.public()).into_account();
		Self { account_id, signer, tip: 0 }
	}

	/// A tip raises the priority of this signer's extrinsics in the transaction pool, so they
	/// replace a same-nonce extrinsic from another client signing for the same account.
	pub fn with_tip(self, tip: FlipBalance) -> Self {
		Self { tip, ..self }
	}

	/// Returns a signed extrinsic that matches the provided call
	pub fn new_signed_extrinsic(
		&self,
		call: state_chain_runtime::RuntimeCall,
		runtime_version: &RuntimeVersion,
		genesis_hash: state_chain_runtime::Hash,
		current_hash: state_chain_runtime::Hash,
		current_block_number: state_chain_runtime::BlockNumber,
		lifetime: state_chain_runtime::BlockNumber,
		nonce: state_chain_runtime::Nonce,
	) -> (
		state_chain_runtime::UncheckedExtrinsic,
		std::ops::RangeTo<state_chain_runtime::BlockNumber>,
	) {
		assert!(lifetime <= state_chain_runtime::BlockHashCount::get());

		let era = Era::mortal(lifetime as u64, current_block_number as u64);

		let lifetime = ..era.death(current_block_number as u64) as state_chain_runtime::BlockNumber;

		let ext: state_chain_runtime::TxExtension = (
			frame_system::AuthorizeCall::new(),
			frame_system::CheckNonZeroSender::new(),
			frame_system::CheckSpecVersion::new(),
			frame_system::CheckTxVersion::new(),
			frame_system::CheckGenesis::new(),
			frame_system::CheckEra::from(era),
			frame_system::CheckNonce::from(nonce),
			frame_system::CheckWeight::new(),
			// The tip is charged on top of the fee and raises the extrinsic's pool priority.
			state_chain_runtime::ChargeTransactionPayment::from(self.tip),
			frame_metadata_hash_extension::CheckMetadataHash::<state_chain_runtime::Runtime>::new(
				false,
			),
			frame_system::WeightReclaim::new(),
		);
		let implicit = (
			(),
			(),
			runtime_version.spec_version,
			runtime_version.transaction_version,
			genesis_hash,
			current_hash,
			(),
			(),
			(),
			None,
			(),
		);

		let signed_payload =
			state_chain_runtime::SignedPayload::from_raw(call.clone(), ext.clone(), implicit);
		let signature = signed_payload.using_encoded(|bytes| self.signer.sign(bytes).into());

		(
			state_chain_runtime::UncheckedExtrinsic::new_signed(
				call,
				MultiAddress::Id(self.account_id.clone()),
				signature,
				ext,
			),
			lifetime,
		)
	}
}
