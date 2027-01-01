// SPDX-License-Identifier: Apache-2.0
//! A struct literal under `#[lower]` is packed as the struct declares
//! its fields, whatever order the literal names them in (issue 1541).
//! Rust builds the same value from `S { b: x, a: y }` as from
//! `S { a: y, b: x }`, so the two netlists must be the same.
use txhdl::comp::{mux, until, Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace, Transaction, Value};

#[derive(Transaction, Value, Clone, Copy, Default, Debug)]
pub struct S {
    pub a: U<4>,
    pub b: U<8>,
}

#[lower]
fn in_order(x: U<8>, y: U<4>) -> S {
    S { a: y, b: x }
}

#[lower]
fn out_of_order(x: U<8>, y: U<4>) -> S {
    S { b: x, a: y }
}

#[derive(Trace, Default)]
pub struct Declared {}

#[lower]
impl Unit for Declared {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<S>) {
        loop {
            until(DefaultClock::rising, || {
                inp.peek().is_some() && out.ready().to_bool()
            })
            .await;
            let x = inp.recv().unwrap_or_default();
            out.send(in_order(x, U::from(5u8)));
        }
    }
}

#[derive(Trace, Default)]
pub struct Swapped {}

#[lower]
impl Unit for Swapped {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<S>) {
        loop {
            until(DefaultClock::rising, || {
                inp.peek().is_some() && out.ready().to_bool()
            })
            .await;
            let x = inp.recv().unwrap_or_default();
            out.send(out_of_order(x, U::from(5u8)));
        }
    }
}

#[test]
fn a_literal_out_of_order_lowers_as_one_in_order() {
    let declared = Declared::lowered("m").verilog();
    let swapped = Swapped::lowered("m").verilog();
    assert_eq!(swapped, declared, "the literal's order changed the netlist");
}

/// A constant field is sized to its field: an unsized decimal inside a
/// Verilog concatenation is not allowed, and a tool that takes it reads
/// it as thirty-two bits wide (issue 1574).
#[test]
fn a_constant_field_is_sized_to_its_field() {
    let v = Declared::lowered("m").verilog();
    assert!(v.contains("{4'b0101, inp_data}"), "a sized constant: {v}");
}

/// Its variants of one capital letter are taken for constants, and lowered
/// as numbers.
#[derive(Value, Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Address,
    R,
    B,
}

#[derive(Transaction, Value, Clone, Copy, Default, Debug)]
pub struct Tagged {
    pub a: U<4>,
    pub kind: Kind,
    pub b: U<8>,
}

#[derive(Trace, Default)]
pub struct Chosen {}

#[lower]
impl Unit for Chosen {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<Tagged>) {
        loop {
            until(DefaultClock::rising, || {
                inp.peek().is_some() && out.ready().to_bool()
            })
            .await;
            let x = inp.recv().unwrap_or_default();
            out.send(Tagged {
                a: U::from(5u8),
                kind: mux(x == 1u8, Kind::R, Kind::B),
                b: x,
            });
        }
    }
}

/// So is each constant of a choice (issue 2310).
#[test]
fn a_choice_of_constants_is_sized_to_its_field() {
    let l = Chosen::lowered("m");
    let v = l.verilog();
    assert!(v.contains(" ? 2'b01 : 2'b10)"), "sized constants: {v}");
    let _ = l.vhdl();
}
