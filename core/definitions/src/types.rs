// Wire definitions of types that are required to communicate with the chainflip protocol

use codec::{Decode, DecodeWithMemTracking, Encode};
use scale_info::TypeInfo;

pub mod wire_types {
	use codec::{Decode, DecodeWithMemTracking, Encode};
	use scale_info::TypeInfo;

	#[derive(Clone, PartialEq, Encode, Decode, DecodeWithMemTracking, Debug, TypeInfo)]
	pub struct AccountId32(pub [u8; 32]);
}

#[derive(
	Copy,
	Clone,
	Debug,
	Default,
	PartialEq,
	Eq,
	PartialOrd,
	Ord,
	Encode,
	Decode,
	DecodeWithMemTracking,
	TypeInfo,
)]
// #[cfg_attr(feature = "std", derive(Serialize, Deserialize))]
pub struct SemVer {
	pub major: u8,
	pub minor: u8,
	pub patch: u8,
}
