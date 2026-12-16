pub trait Storage: Sized {
	type MutableValue<A>: IsMutableValue<A>;
	type MutableVec<A>: IsMutableVec<A>;
	type MutableMap<A: Clone, B>: IsMutableMap<A, B>;

	type ReadableValue<A>: IsReadableValue<A>;

	type MutableTempValue<A>: IsMutableValue<A> = Self::MutableValue<A>;
	type MutableTempVec<A>: IsMutableVec<A> = Self::MutableVec<A>;
}

pub trait StoredState {
	type State<S: Storage>;
}
pub type StateStoredIn<A: StoredState, S: Storage> = A::State<S>;

impl StoredState for () {
	type State<S: Storage> = ();
}

// /////////////////////////////////////////
//         invidividual traits            //
// /////////////////////////////////////////

pub trait IsReadableValue<A> {
	fn get(&self) -> A;
}

// /////////////////////////////////////////
//            mutable types               //
// /////////////////////////////////////////

pub trait IsMutableValue<A> {
	fn get(&self) -> A;
	fn set(&self, val: &A);
}

pub trait IsMutableMap<A, B> {
	fn get(&self, key: &A) -> Option<B>;
	fn insert(&mut self, key: &A, value: &B);
}

pub trait IsMutableVec<A> {
	fn new() -> Self;
	fn push(&mut self, val: A);
}

// /////////////////////////////////////////
//           instances for !              //
// /////////////////////////////////////////

impl<A> IsReadableValue<A> for ! {
	fn get(&self) -> A {
		todo!()
	}
}

impl<A> IsMutableValue<A> for ! {
	fn get(&self) -> A {
		todo!()
	}

	fn set(&self, val: &A) {
		todo!()
	}
}

impl<A, B> IsMutableMap<A, B> for ! {
	fn insert(&mut self, key: &A, value: &B) {
		todo!()
	}

	fn get(&self, key: &A) -> Option<B> {
		todo!()
	}
}

impl<A> IsMutableVec<A> for ! {
	fn new() -> Self {
		todo!()
	}

	fn push(&mut self, val: A) {
		todo!()
	}
}

impl Storage for ! {
	type MutableValue<A> = !;
	type MutableVec<A> = !;
	type MutableMap<A: Clone, B> = !;

	type MutableTempValue<A> = Self::MutableValue<A>;

	type MutableTempVec<A> = !;

	type ReadableValue<A> = !;
}

// /////////////////////////////////////////
//     rust value backed instances        //
// /////////////////////////////////////////

pub struct SingleValue<A>(pub A);
impl<A> IsMutableValue<A> for SingleValue<A> {
	fn get(&self) -> A {
		todo!()
	}

	fn set(&self, val: &A) {
		todo!()
	}
}
