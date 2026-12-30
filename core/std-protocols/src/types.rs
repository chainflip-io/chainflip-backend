// --------------- the types on the statechain -------------------

use cf_core_definitions::BasicTypes;
use cf_proc_macros::derive_common_traits;

#[derive(Eq, PartialOrd, Ord)]
#[derive_common_traits]
pub struct AccountId(pub [u8; 32]);

pub type ValidatorId = AccountId;

pub struct StdStatechainTypes;
impl BasicTypes for StdStatechainTypes {
	type AccountId = AccountId;
	type ValidatorId = AccountId;
	type BlockNumber = u32;
	type BlockHash = [u8; 64];
}
