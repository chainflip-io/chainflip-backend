//! Standalone role-projection experiments; deliberately not included in `lib.rs`.
//!
//! Run from the repository root (no dependencies or workspace build required):
//! ```sh
//! rustc --edition=2021 --test core/statechain-protocols/src/roles_experiments.rs -o /tmp/roles-tests
//! /tmp/roles-tests
//! ```
//! Add `--cfg specialization_experiment` or `--cfg const_bridge` to the rustc command for nightly
//! experiments. The default configuration also works with `rustc +stable`.
//!
//! Expected compile failures, each enabled separately:
//! - `--cfg specialization_experiment --cfg fail_default_type`: E0308, opaque fallback type.
//! - `--cfg min_specialization_experiment`: E0658 and repeated specialization parameter.
//! - `--cfg fail_negative_equality`: E0366, negative impl cannot specialize a pair to `(T, T)`.
//! - `--cfg fail_inference`: E0283, cannot infer the sender backwards from projected fields.
//! - `--cfg fail_wrong_shape`: E0308, a statechain response requires a result.
//!
//! Verified with repository nightly-2026-01-06 (rustc 1.94.0-nightly, 4fa80a5e7), and stable 1.97.1
//! for the default configuration. These are type-system sketches, not wire-format changes.
//!
//! Findings:
//! - The `Participant` GATs in roles.rs already work for a finite set of roles. A protocol-specific
//!   selector below avoids adding a named GAT to a global trait for every new role.
//! - `()` erases a field's payload, but the field/variant remains constructible. `Infallible` makes
//!   the containing variant uninhabited. Neither implies removal of a serialized enum discriminant.
//! - Generic functions are checked using their bounds, not re-typechecked for each
//!   monomorphization. Projections work forwards from a known role; they are not generally
//!   invertible for inference.
//! - Full specialization resolves the equal associated type, but leaves the default unequal type
//!   opaque. `default impl` is not a fallback implementation for every otherwise-unmatched type.
//! - A specialized associated constant plus `generic_const_exprs` does work in these examples. Both
//!   features are incomplete; this is an experiment, not a recommendation for runtime code.
//! - Auto traits are structural: excluding Statechain also excludes wrappers containing Statechain.
//!   They do not mean nominal type inequality. Autoref dispatch and runtime TypeId checks likewise
//!   do not provide a general type-level projection in a generic message definition.
//!
//! References:
//! https://rust-lang.github.io/rfcs/1210-impl-specialization.html
//! https://github.com/rust-lang/rust/issues/31844
//! https://doc.rust-lang.org/nightly/unstable-book/language-features/generic-const-exprs.html
//! https://doc.rust-lang.org/unstable-book/language-features/auto-traits.html

#![no_std]
#![allow(dead_code)]
#![cfg_attr(any(specialization_experiment, const_bridge), feature(specialization))]
#![cfg_attr(min_specialization_experiment, feature(min_specialization))]
#![cfg_attr(const_bridge, feature(generic_const_exprs))]
#![cfg_attr(fail_negative_equality, feature(auto_traits, negative_impls))]

use core::{convert::Infallible, marker::PhantomData};

// Identity values can live separately; protocol shapes depend only on these role markers.
pub struct Statechain;
pub struct Multisigner;
pub struct Engine;

pub struct True;
pub struct False;

pub trait Boolean {
	type Choose<Yes, No>;
}
impl Boolean for True {
	type Choose<Yes, No> = Yes;
}
impl Boolean for False {
	type Choose<Yes, No> = No;
}

// 1. Protocol-specific GAT selector: the smallest version of Participant for two senders.
pub mod direction {
	use super::*;

	pub trait Sender {
		type Select<Client, Server>;
	}
	impl Sender for Multisigner {
		type Select<Client, Server> = Client;
	}
	impl Sender for Statechain {
		type Select<Client, Server> = Server;
	}

	#[derive(Debug, PartialEq)]
	pub struct Request(pub u32);
	// Metadata only: the request is already carried in the shared field below.
	pub struct Envelope(pub u64);

	pub enum Message<R: Sender> {
		Update {
			request: Request,
			envelope: R::Select<Envelope, ()>,
			result: R::Select<(), Result<(), u8>>,
		},
		Notification {
			event: R::Select<Infallible, u32>,
		},
	}

	pub fn respond(message: Message<Multisigner>, result: Result<(), u8>) -> Message<Statechain> {
		match message {
			Message::Update { request, envelope: _, result: () } =>
				Message::Update { request, envelope: (), result },
			Message::Notification { event } => match event {},
		}
	}

	// Generic access needs no knowledge of the selected fields.
	pub fn request<R: Sender>(message: &Message<R>) -> Option<&Request> {
		match message {
			Message::Update { request, .. } => Some(request),
			Message::Notification { .. } => None,
		}
	}

	#[cfg(fail_inference)]
	fn cannot_infer_sender() {
		let _message = Message::Update { request: Request(7), envelope: Envelope(9), result: () };
	}

	#[cfg(fail_wrong_shape)]
	fn missing_response_result() {
		let _message =
			Message::<Statechain>::Update { request: Request(7), envelope: (), result: () };
	}

	#[test]
	fn request_and_response_have_different_shapes() {
		let message = Message::<Multisigner>::Update {
			request: Request(7),
			envelope: Envelope(9),
			result: (),
		};
		assert_eq!(request(&message), Some(&Request(7)));
		let response = respond(message, Err(3));
		assert_eq!(request(&response), Some(&Request(7)));
		assert!(matches!(response, Message::Update { envelope: (), result: Err(3), .. }));
		let notification = Message::<Statechain>::Notification { event: 42 };
		assert_eq!(request(&notification), None);
	}
}

// 2. Explicit finite equality table: arbitrary field owners, without overlapping implementations.
// A macro can generate this table from a closed list of roles. New roles require new entries.
pub mod finite_equality {
	use super::*;

	pub trait Equals<Rhs> {
		type Output: Boolean;
	}
	macro_rules! row {
		($role:ty; $($other:ty => $answer:ty),+ $(,)?) => {
			$(impl Equals<$other> for $role { type Output = $answer; })+
		};
	}
	row!(Statechain; Statechain => True, Multisigner => False, Engine => False);
	row!(Multisigner; Statechain => False, Multisigner => True, Engine => False);
	row!(Engine; Statechain => False, Multisigner => False, Engine => True);

	pub type Only<Sender, Owner, T> = <<Sender as Equals<Owner>>::Output as Boolean>::Choose<T, ()>;

	// The bounds declare which entries the message needs; the table supplies their concrete shapes.
	pub struct Message<R: Equals<Statechain> + Equals<Multisigner>> {
		pub request: u32,
		pub envelope: Only<R, Multisigner, u64>,
		pub result: Only<R, Statechain, Result<(), u8>>,
	}

	#[test]
	fn both_boolean_types_and_fields_normalize() {
		let _: <Statechain as Equals<Statechain>>::Output = True;
		let _: <Statechain as Equals<Multisigner>>::Output = False;
		let _: Only<Engine, Statechain, u32> = ();
		let _ = Message::<Multisigner> { request: 7, envelope: 9, result: () };
		let _ = Message::<Statechain> { request: 7, envelope: (), result: Ok(()) };
	}
}

// 3. Structural role IDs: four disjoint impls handle any number of Peano-number IDs on stable.
// This compares assigned IDs, not arbitrary Rust types. IDs must be unique if nominal equality is
// intended; roles sharing an ID intentionally project alike. Binary IDs can reduce recursion depth.
pub mod structural_ids {
	use super::*;

	pub struct Zero;
	pub struct Next<N>(PhantomData<N>);
	pub trait Equals<Rhs> {
		type Output: Boolean;
	}
	impl Equals<Zero> for Zero {
		type Output = True;
	}
	impl<N> Equals<Next<N>> for Zero {
		type Output = False;
	}
	impl<N> Equals<Zero> for Next<N> {
		type Output = False;
	}
	impl<A: Equals<B>, B> Equals<Next<B>> for Next<A> {
		type Output = A::Output;
	}

	pub trait RoleId {
		type Id;
	}
	impl RoleId for Statechain {
		type Id = Zero;
	}
	impl RoleId for Multisigner {
		type Id = Next<Zero>;
	}
	impl RoleId for Engine {
		type Id = Next<Next<Zero>>;
	}
	pub type EqualRoles<A, B> = <<A as RoleId>::Id as Equals<<B as RoleId>::Id>>::Output;
	pub type Only<A, B, T> = <EqualRoles<A, B> as Boolean>::Choose<T, ()>;

	#[test]
	fn role_ids_reduce_recursively() {
		let _: EqualRoles<Statechain, Statechain> = True;
		let _: EqualRoles<Multisigner, Multisigner> = True;
		let _: EqualRoles<Engine, Engine> = True;
		let _: EqualRoles<Multisigner, Engine> = False;
		let _: EqualRoles<Engine, Multisigner> = False;
		let _: Only<Statechain, Statechain, u32> = 42;
		let _: Only<Multisigner, Statechain, u32> = ();
	}
}

// 4. The direct overlapping-impl attempt. Keep the failing use independently reproducible.
#[cfg(any(specialization_experiment, min_specialization_experiment, const_bridge))]
pub mod overlapping {
	use super::*;

	pub trait Equals<Rhs> {
		type Output: Boolean;
		const VALUE: bool;
	}
	impl<A, B> Equals<B> for A {
		default type Output = False;
		default const VALUE: bool = false;
	}
	impl<A> Equals<A> for A {
		type Output = True;
		const VALUE: bool = true;
	}

	pub fn same<T>() -> <T as Equals<T>>::Output {
		True
	}

	#[cfg(fail_default_type)]
	fn different() -> <Statechain as Equals<Multisigner>>::Output {
		False
	}

	#[test]
	fn equal_type_and_both_constant_values_work() {
		let _: True = same::<Statechain>();
		assert!(<Statechain as Equals<Statechain>>::VALUE);
		assert!(!<Statechain as Equals<Multisigner>>::VALUE);
	}
}

// 5. Working nightly bridge: a value-level specialization feeds a const-generic type selector.
#[cfg(const_bridge)]
pub mod constant_projection {
	use super::{overlapping::Equals, *};

	pub struct Flag<const VALUE: bool>;
	pub trait Select<Yes, No> {
		type Output;
	}
	impl<Yes, No> Select<Yes, No> for Flag<true> {
		type Output = Yes;
	}
	impl<Yes, No> Select<Yes, No> for Flag<false> {
		type Output = No;
	}
	pub type IfSame<A, B, Yes, No> = <Flag<{ <A as Equals<B>>::VALUE }> as Select<Yes, No>>::Output;

	// Generic code must carry these evaluatability/selection bounds. The known concrete role at the
	// call site resolves each constant. There is still no reverse inference from the chosen fields.
	pub struct Message<R>
	where
		Flag<{ <R as Equals<Multisigner>>::VALUE }>: Select<u64, ()>,
		Flag<{ <R as Equals<Statechain>>::VALUE }>: Select<Result<(), u8>, ()>,
	{
		pub request: u32,
		pub envelope: IfSame<R, Multisigner, u64, ()>,
		pub result: IfSame<R, Statechain, Result<(), u8>, ()>,
	}

	pub fn request<R>(message: &Message<R>) -> u32
	where
		Flag<{ <R as Equals<Multisigner>>::VALUE }>: Select<u64, ()>,
		Flag<{ <R as Equals<Statechain>>::VALUE }>: Select<Result<(), u8>, ()>,
	{
		message.request
	}

	#[test]
	fn constants_can_drive_types_with_generic_const_exprs() {
		let _: IfSame<Statechain, Statechain, True, False> = True;
		let _: IfSame<Statechain, Multisigner, True, False> = False;
		let _: IfSame<Statechain, u8, True, False> = False;
		let client = Message::<Multisigner> { request: 7, envelope: 9, result: () };
		let server = Message::<Statechain> { request: 7, envelope: (), result: Ok(()) };
		assert_eq!(request::<Multisigner>(&client), 7);
		assert_eq!(request::<Statechain>(&server), 7);
	}
}

// The tempting negative equality encoding is rejected before it can provide a complement bound.
#[cfg(fail_negative_equality)]
mod negative_equality {
	use super::*;
	auto trait Different {}
	struct Pair<A, B>(PhantomData<(A, B)>);
	impl<T> !Different for Pair<T, T> {}
}
