// Wire definitions of types that are required to communicate with the chainflip protocol

pub mod ceremony;
pub mod crypto;

use crate::imports::*;

#[derive_common_traits]
#[derive(Copy)]
pub struct SemVer {
	pub major: u8,
	pub minor: u8,
	pub patch: u8,
}

#[derive_common_traits]
pub struct ProtocolVersion(pub u16);

#[derive_common_traits]
pub struct ProtocolVersionRange {
	min: ProtocolVersion,
	max: ProtocolVersion,
}

// --------------- the types on the statechain -------------------

pub trait CommonTraits = core::fmt::Debug
	+ Clone
	+ PartialEq
	+ Send
	+ Encode
	+ DecodeWithMemTracking
	+ TypeInfo
	+ Serialize
	+ for<'d> Deserialize<'d>
	+ 'static;

pub trait BasicTypes: 'static {
	type AccountId: CommonTraits;
	type ValidatorId: CommonTraits + Ord;
	type BlockNumber: CommonTraits;
	type BTreeSet<A: CommonTraits>: CommonTraits;
}
