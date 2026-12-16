use cf_core_definitions::{LikeBTreeMap, LikeConstSingle, SingleValue, Storage};
use codec::FullCodec;
use frame_support::StorageMap;

pub struct FrameStorage;

impl Storage for FrameStorage {
	type Single<A> = !;

	type ConstSingle<A> = ConstValueFunctions<A>;

	type Vec<A> = !;

	type BTreeMap<A: Clone, B> = StorageMapFunctions<A, B>;

	type TempSingle<A> = SingleValue<A>;

	type TempVec<A> = !;
}

// ------------- const references ----------------

pub struct ConstReference<Ref>(Ref, !);

impl<X> ConstReference<X> {
	pub const fn as_single<A>() -> ConstValueFunctions<A>
	where
		X: sp_core::Get<A>,
	{
		ConstValueFunctions { fn_get: X::get }
	}
}

pub struct ConstValueFunctions<A> {
	fn_get: fn() -> A,
}

impl<A> LikeConstSingle<A> for ConstValueFunctions<A> {
	fn get(&self) -> A {
		(self.fn_get)()
	}
}

// ------------- storage references ----------------

pub struct StorageReference<Ref>(Ref, !);

impl<M> StorageReference<M> {
	pub const fn as_map<A, B>() -> StorageMapFunctions<A, B>
	where
		A: FullCodec,
		B: FullCodec,
		M: StorageMap<A, B, Query = Option<B>>,
	{
		StorageMapFunctions { fn_get: M::get::<A> }
	}
}

pub struct StorageMapFunctions<A, B> {
	fn_get: fn(A) -> Option<B>,
}

impl<A: Clone, B> LikeBTreeMap<A, B> for StorageMapFunctions<A, B> {
	fn get(&self, key: &A) -> Option<B> {
		(self.fn_get)(key.clone())
	}

	fn insert(&mut self, key: &A, value: &B) {
		todo!()
	}
}
