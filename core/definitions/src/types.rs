// Wire definitions of types that are required to communicate with the chainflip protocol

use cf_proc_macros::derive_common_traits;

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

use codec::{DecodeWithMemTracking, Encode};
use scale_info::TypeInfo;

pub trait CommonTraits = core::fmt::Debug
	+ Clone
	+ PartialEq
	+ Send
	+ Encode
	+ DecodeWithMemTracking
	+ TypeInfo
	+ 'static;

pub trait StatechainTypes: 'static {
	type AccountId: CommonTraits;
	type ValidatorId: CommonTraits;
	type BlockNumber: CommonTraits;
}
