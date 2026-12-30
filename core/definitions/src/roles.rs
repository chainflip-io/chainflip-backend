use crate::{
	protocol2::{Interface, Role},
	BasicTypes,
};

pub struct Statechain<T: BasicTypes> {
	pub identity: T::BlockHash, // genesis hash
}

impl<T: BasicTypes> Role for Statechain<T> {}

pub struct Multisigner<T: BasicTypes> {
	pub identity: T::ValidatorId,
}
impl<T: BasicTypes> Role for Multisigner<T> {}

pub trait Member<R: Role> {
	type This: List;

	type Is<Other: Member<R>>: Boolean = FoldOr<ListAnd<Self::This, Other::This>>;
}

pub type ConditionalField<X, B: Boolean> = B::Get<X, ()>;
pub type ConditionalVariant<B: Boolean> = B::Get<(), !>;

pub type ListAnd<AS: List, BS: List> = AS::MapBinary<And<!, !>, BS>;
pub type FoldOr<AS: List> = AS::Fold<Or<!, !>>;

pub trait List {
	type Fold<Op: BooleanBinaryOperator>: Boolean;
	type MapBinary<Op: BooleanBinaryOperator, Other: List>: List;
	type Head: Boolean;
	type Tail: List;
}

pub trait BooleanBinaryOperator {
	type Default: Boolean;
	type Get<A: Boolean, B: Boolean>: Boolean;
}

pub struct And<A, B>(A, B);

impl BooleanBinaryOperator for And<!, !> {
	type Get<A: Boolean, B: Boolean> = And<A, B>;
	type Default = Yes;
}

impl<A: Boolean, B: Boolean> Boolean for And<A, B> {
	type Get<Yes, No> = A::Get<B::Get<Yes, No>, No>;
}

pub struct Or<A, B>(A, B);

impl<A: Boolean, B: Boolean> Boolean for Or<A, B> {
	type Get<Yes, No> = A::Get<Yes, B::Get<Yes, No>>;
}

impl BooleanBinaryOperator for Or<!, !> {
	type Get<A: Boolean, B: Boolean> = Or<A, B>;
	type Default = No;
}

pub struct Yes;
pub struct No;

pub trait Boolean {
	type Get<Yes, No>;
}

impl Boolean for Yes {
	type Get<Yes, No> = Yes;
}

impl Boolean for No {
	type Get<Yes, No> = No;
}

impl List for () {
	type Fold<Op: BooleanBinaryOperator> = Op::Default;
	type MapBinary<Op: BooleanBinaryOperator, Other: List> = ();

	type Head = No;
	type Tail = ();
}

impl<A: Boolean, AS: List> List for (A, AS) {
	type Fold<Op: BooleanBinaryOperator> = Op::Get<A, AS::Fold<Op>>;
	type MapBinary<Op: BooleanBinaryOperator, Other: List> =
		(Op::Get<A, Other::Head>, AS::MapBinary<Op, Other::Tail>);

	type Head = A;
	type Tail = AS;
}

impl<T: BasicTypes> Member<(Statechain<T>, Multisigner<T>)> for Statechain<T> {
	type This = (Yes, (No, ()));
}

impl<T: BasicTypes> Member<(Statechain<T>, Multisigner<T>)> for Multisigner<T> {
	type This = (No, (Yes, ()));
}

// type Eval<R: Role, A: Member<R>, X> =;

// pub trait Participant {
// 	type Statechain<X>;
// 	type Multisigner<X>;
// 	// type Engine<X>;
// }

// impl<T: BasicTypes> Participant for Statechain<T> {
// 	type Statechain<X> = X;
// 	type Multisigner<X> = ();
// 	// type Engine<X> = !;
// }

// impl<. Participant for Multisigner<T> {
// 	type Statechain<X> = ();
// 	type Multisigner<X> = X;
// 	// type Engine<X> = !;
// }

// pub enum ByParticipant<R: Role, P: Projectable<R>>
// where
// 	Statechain: Participant<R>,
// 	Multisigner<T>: Participant<R>,
// {
// 	Statechain(P::Project<Statechain>),
// 	Multisigner(P::Project<Multisigner<T>>),
// }

// pub trait Projectable<R: Role> {
// 	type Project<P: Participant<R>>;
// }

// struct Project<X: ByParticipant>(X);

// impl Interface<>

// enum MyTest<X, Y> {
// 	MyVal(X),
// 	Other(Y),
// }

// pub fn thistest(x: MyTest<!, ()>) {
// 	match x {
// 		MyTest::MyVal(_) => todo!(),
// 		MyTest::Other(_) => todo!(),
// 	}
// }
