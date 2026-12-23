use crate::imports::*;

use crate::CommonTraits;

pub trait TypeForEachCrypto {
	type Bitcoin: CommonTraits;
	type Evm: CommonTraits;
	type Polkadot: CommonTraits;
	type Solana: CommonTraits;
}

#[derive(Serialize, Deserialize)]
#[derive_common_traits]
pub enum ByCrypto<T: TypeForEachCrypto> {
	Bitcoin(T::Bitcoin),
	Evm(T::Evm),
	Polkadot(T::Polkadot),
	Solana(T::Solana),
}

pub trait CryptoTypes {
	type AggKey: CommonTraits;
	type ThresholdSignature: CommonTraits;
}

// Local mirrors of the `cf_chains` crypto types. The SCALE encoding of each must stay identical to
// its `cf_chains` counterpart, since these values are submitted to the State Chain. The serde
// encoding is only used between engine and multisigner, so it is free to differ.

pub struct Bitcoin(!);
pub struct Evm(!);
pub struct Polkadot(!);
pub struct Solana(!);

// ---------------------- Bitcoin ----------------------

/// Mirrors `cf_chains::btc::AggKey`.
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq, PartialOrd, Ord)]
pub struct BtcAggKey {
	pub previous: Option<[u8; 32]>,
	pub current: [u8; 32],
}

/// Mirrors `cf_chains::btc::Signature` (`[u8; 64]`). Newtype because serde doesn't support
/// arrays longer than 32.
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq)]
pub struct BtcSignature(#[serde(with = "serde_bytes")] pub [u8; 64]);

impl CryptoTypes for Bitcoin {
	type AggKey = BtcAggKey;
	type ThresholdSignature = alloc::vec::Vec<BtcSignature>;
}

// ---------------------- Evm ----------------------

/// Mirrors `cf_chains::evm::ParityBit`.
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq, PartialOrd, Ord)]
pub enum EvmParityBit {
	Odd,
	Even,
}

/// Mirrors `cf_chains::evm::AggKey`.
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq, PartialOrd, Ord)]
pub struct EvmAggKey {
	pub pub_key_x: [u8; 32],
	pub pub_key_y_parity: EvmParityBit,
}

/// Mirrors `cf_chains::evm::SchnorrVerificationComponents`.
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq)]
pub struct EvmSchnorrVerificationComponents {
	pub s: [u8; 32],
	pub k_times_g_address: [u8; 20],
}

impl CryptoTypes for Evm {
	type AggKey = EvmAggKey;
	type ThresholdSignature = EvmSchnorrVerificationComponents;
}

// ---------------------- Polkadot ----------------------

/// Mirrors `cf_chains::dot::PolkadotAccountId` (aliased as `PolkadotPublicKey`).
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq, PartialOrd, Ord)]
pub struct DotPublicKey(pub [u8; 32]);

/// Mirrors `cf_chains::dot::PolkadotSignature`, which wraps `sp_core::sr25519::Signature`
/// (64 bytes).
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq)]
pub struct DotSignature(#[serde(with = "serde_bytes")] pub [u8; 64]);

impl CryptoTypes for Polkadot {
	type AggKey = DotPublicKey;
	type ThresholdSignature = DotSignature;
}

// ---------------------- Solana ----------------------

/// Mirrors `sol_prim::Address` (re-exported as `cf_chains::sol::SolAddress`).
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq, PartialOrd, Ord)]
pub struct SolAddress(pub [u8; 32]);

/// Mirrors `sol_prim::Signature` (re-exported as `cf_chains::sol::SolSignature`).
#[derive(Serialize, Deserialize)]
#[derive_common_traits]
#[derive(Copy, Eq)]
pub struct SolSignature(#[serde(with = "serde_bytes")] pub [u8; 64]);

impl CryptoTypes for Solana {
	type AggKey = SolAddress;
	type ThresholdSignature = SolSignature;
}
