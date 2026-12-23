use cf_core_definitions::{ProtocolVersion, Storage};

// TODO: make this a "bounded vec!"
pub struct ProtocolVersions<S: Storage>(S::MutableVec<ProtocolVersion>);

pub struct ProtocolVersionSupport<S: Storage> {
	pub statechain_multisigner: ProtocolVersions<S>,
	pub engine_multisigner: ProtocolVersions<S>,
	pub multisigner_multisigner: ProtocolVersions<S>,
}
