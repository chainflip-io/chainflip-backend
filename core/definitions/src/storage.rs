pub trait Storage: Sized {
	type Single<A>: LikeSingle<A>;
	type Vec<A>;
	type BTreeMap<A: Clone, B>: LikeBTreeMap<A, B>;

	type ConstSingle<A>: LikeConstSingle<A>;

	type TempSingle<A>: LikeSingle<A> = Self::Single<A>;
	type TempVec<A>: LikeVec<A>;
}

pub trait LikeConstSingle<A> {
	fn get(&self) -> A;
}
impl<A> LikeConstSingle<A> for ! {
	fn get(&self) -> A {
		todo!()
	}
}

pub trait LikeSingle<A> {
	fn get(&self) -> A;
	fn set(&self, val: &A);
}
impl<A> LikeSingle<A> for ! {
	fn get(&self) -> A {
		todo!()
	}

	fn set(&self, val: &A) {
		todo!()
	}
}
pub struct SingleValue<A>(pub A);
impl<A> LikeSingle<A> for SingleValue<A> {
	fn get(&self) -> A {
		todo!()
	}

	fn set(&self, val: &A) {
		todo!()
	}
}

pub trait LikeBTreeMap<A, B> {
	fn get(&self, key: &A) -> Option<B>;
	fn insert(&mut self, key: &A, value: &B);
}
impl<A, B> LikeBTreeMap<A, B> for ! {
	fn insert(&mut self, key: &A, value: &B) {
		todo!()
	}

	fn get(&self, key: &A) -> Option<B> {
		todo!()
	}
}

pub trait LikeVec<A> {
	fn new() -> Self;
	fn push(&mut self, val: A);
}
impl<A> LikeVec<A> for ! {
	fn new() -> Self {
		todo!()
	}

	fn push(&mut self, val: A) {
		todo!()
	}
}

impl AbstractState for () {
	type State<S: Storage> = ();
}

pub trait AbstractState {
	type State<S: Storage>;
}
pub type AbstractStateWith<A: AbstractState, S: Storage> = A::State<S>;

impl Storage for ! {
	type Single<A> = !;
	type Vec<A> = !;
	type BTreeMap<A: Clone, B> = !;

	type TempSingle<A> = Self::Single<A>;

	type TempVec<A> = !;

	type ConstSingle<A> = !;
}
