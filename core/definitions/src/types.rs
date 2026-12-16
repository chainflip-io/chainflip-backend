// Wire definitions of types that are required to communicate with the chainflip protocol

use cf_proc_macros::derive_common_traits;

pub mod wire_types {
	use cf_proc_macros::derive_common_traits;

	#[derive_common_traits]
	pub struct AccountId32(pub [u8; 32]);
}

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
