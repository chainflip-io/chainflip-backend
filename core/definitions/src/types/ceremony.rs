use crate::{
	crypto::{Evm, Polkadot, Solana},
	imports::*,
};

use crate::{
	crypto::{Bitcoin, ByCrypto, CryptoTypes, TypeForEachCrypto},
	BasicTypes,
};

#[derive_common_traits]
#[derive(Serialize, Deserialize)]
pub enum CeremonyOutcomeFor<Crypto: CryptoTypes, T: BasicTypes> {
	KeygenOutcome {
		ceremony_id: u64,
		reported_outcome: Result<Crypto::AggKey, BTreeSet<T::ValidatorId>>,
	},
	KeyHandoverOutcome {
		ceremony_id: u64,
		reported_outcome: Result<Crypto::AggKey, BTreeSet<T::ValidatorId>>,
	},
	SigningRequestOutcome {
		ceremony_id: u64,
		reported_outcome: Result<Crypto::ThresholdSignature, BTreeSet<T::ValidatorId>>,
	},
}

pub struct CeremonyOutcomeTypes<T: BasicTypes>(T, !);
impl<T: BasicTypes> TypeForEachCrypto for CeremonyOutcomeTypes<T> {
	type Bitcoin = CeremonyOutcomeFor<Bitcoin, T>;
	type Evm = CeremonyOutcomeFor<Evm, T>;
	type Polkadot = CeremonyOutcomeFor<Polkadot, T>;
	type Solana = CeremonyOutcomeFor<Solana, T>;
}

pub type CeremonyOutcome<T: BasicTypes> = ByCrypto<CeremonyOutcomeTypes<T>>;
