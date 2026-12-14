pub trait Storage: Sized {
	type Single<A>: LikeSingle<A>;
	type Vec<A>;
	type BTreeMap<A, B>: LikeBTreeMap<A, B>;

	type With<A: AbstractState> = A::State<Self>;
}

pub trait LikeSingle<A> {
	fn get(&self) -> &A;
	fn set(&self, val: &A);
}
impl<A> LikeSingle<A> for ! {
	fn get(&self) -> &A {
		todo!()
	}

	fn set(&self, val: &A) {
		todo!()
	}
}

pub trait LikeBTreeMap<A, B> {
	fn get(&self, key: &A) -> &B;
	fn insert(&mut self, key: &A, value: &B);
}
impl<A, B> LikeBTreeMap<A, B> for ! {
	fn insert(&mut self, key: &A, value: &B) {
		todo!()
	}

	fn get(&self, key: &A) -> &B {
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
	type BTreeMap<A, B> = !;
}
