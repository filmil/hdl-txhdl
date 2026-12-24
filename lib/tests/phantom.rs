// SPDX-License-Identifier: Apache-2.0
//! A `PhantomData` field holds a type argument and no value, so it is in
//! no list of a unit's fields, and the Lean gate has nothing to refuse
//! (issue 2112). Every other field that is neither a register nor a
//! memory is still listed and still refused, by name.
use std::marker::PhantomData;
use txhdl::comp::trace::Kind;
use txhdl::comp::{Clock, DefaultClock, Out, Reg, Unit, Wire};
use txhdl::netlist::lean::lean;
use txhdl::netlist::{Fields, Port};
use txhdl::types::U;
use txhdl::{lower, Trace};

/// How far a counter steps, which is all its type argument says.
pub trait Pace: Default {
    const BY: u32;
}
#[derive(Default)]
pub struct Two;
impl Pace for Two {
    const BY: u32 = 2;
}

/// A counter told its pace by a type.
#[derive(Trace, Default)]
pub struct Paced<P: Pace> {
    pub count: Reg<U<4>>,
    pub pace: PhantomData<P>,
}

#[lower]
impl<P: Pace> Unit for Paced<P> {
    async fn run(&mut self, _i: (), value: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.count.set(self.count + P::BY);
            value.set(self.count.get());
        }
    }
}

#[test]
fn a_phantom_field_is_in_no_list() {
    let count = ("count", Some(Kind::Reg), 4, 0);
    assert_eq!(<Paced<Two> as Fields>::fields(), vec![count]);
    // Its name is still the unit's, for the checks on names.
    assert_eq!(<Paced<Two> as Fields>::NAMES, ["count", "pace"]);
    let model = lean(&Paced::<Two>::lowered("paced"));
    assert!(model.contains("«count»"), "the model: {model}");
    assert!(!model.contains("pace»"), "the model: {model}");
}

/// A `PhantomData` beside a register named like the first element of an
/// array of its name.
#[derive(Trace, Default)]
pub struct Beside<P: Pace> {
    pub r: PhantomData<P>,
    pub r_0: Reg<U<4>>,
}

#[lower]
impl<P: Pace> Unit for Beside<P> {
    async fn run(&mut self, _i: (), value: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r_0.set(self.r_0 + P::BY);
            value.set(self.r_0.get());
        }
    }
}

#[test]
fn a_phantom_field_is_no_array() {
    let net = Beside::<Two>::lowered("beside");
    assert!(net.arrays.is_empty(), "arrays: {:?}", net.arrays);
    assert!(net.verilog().contains("reg [3:0] r_0"), "the register");
    // An array's registers are refused by the gate, and these are not one.
    let model = lean(&net);
    assert!(model.contains("«r_0» : BitVec 4"), "the model: {model}");
}

/// A type argument need not have a size, as `PhantomData`'s need not.
#[test]
fn a_phantom_of_an_unsized_type_is_a_field_too() {
    let entries = <PhantomData<[u8]> as Port>::entries("p");
    assert!(entries.is_empty(), "entries: {entries:?}");
}

/// A wire of the unit's own, which the model does not cover.
#[derive(Trace, Default)]
pub struct Wired {
    pub count: Reg<U<4>>,
    pub ahead: Wire<U<4>>,
}

#[lower]
impl Unit for Wired {
    async fn run(&mut self, _i: (), value: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.ahead.set(self.count + 1);
            self.count.set(self.ahead.get());
            value.set(self.count.get());
        }
    }
}

#[test]
#[should_panic(expected = "that is neither a register nor a memory")]
fn a_wire_field_is_still_refused() {
    lean(&Wired::lowered("wired"));
}

/// A constant held in a field, which has no kind either.
#[derive(Trace, Default)]
pub struct Held {
    pub count: Reg<U<4>>,
    pub first: bool,
}

#[lower]
impl Unit for Held {
    async fn run(&mut self, _i: (), value: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.count.set(self.count + 1);
            value.set(self.count.get());
        }
    }
}

#[test]
#[should_panic(expected = "a field `first` that is neither a register nor")]
fn a_constant_field_is_still_refused() {
    lean(&Held::lowered("held"));
}
