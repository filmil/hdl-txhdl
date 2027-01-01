// SPDX-License-Identifier: Apache-2.0
//! A plain number takes the width of the value it meets, also the 1 of
//! `x & !1` and what is computed from `mux(c, 2, 3)`, with no width written
//! (issue 2392). What has a type of its own in Rust is refused where that
//! makes a difference. `//lib/numbers` runs such netlists beside Rust.
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, NumberWithoutWidth, U};
use txhdl::{lower, with, Trace};

const K: u8 = 1;
const A: u8 = 2;
const B: u8 = 3;

/// The forms that are taken.
#[derive(Trace, Default)]
pub struct Taken {
    pub all: Reg<U<8>>,
}
#[lower]
impl Unit for Taken {
    async fn run(
        &mut self,
        (x, y, c): (In<U<8>>, In<U<16>>, In<Bit>),
        (bare, raw, from, own, konst, sum, typed, place): (
            Out<U<8>>,
            Out<Bit>,
            Out<U<16>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            bare.set(x.get() & !1);
            raw.set(Bit::from((x.get().raw() & !1) == 0));
            from.set(y.get() & !U::from(K));
            own.set(x.get() & !1u8);
            konst.set(x.get() & !K);
            sum.set(x.get() + (mux(c.get(), 2, 3) + 1));
            typed.set(x.get() + (mux(c.get(), U::from(A), U::from(B)) + 1));
            place.set(x.get().bit(mux(c.get(), 4, 5)));
            // Driven, it takes the width of the register.
            with!(self <= { all: !0 });
        }
    }
}

#[test]
fn a_number_takes_the_width_of_the_value_it_meets() {
    let l = Taken::lowered("taken");
    let v = l.verilog();
    for want in [
        "assign bare = (x & (~8'b00000001));",
        "assign raw = ((x & (~8'b00000001)) == 8'h0);",
        "assign from = (y & (~16'b0000000000000001));",
        "assign own = (x & (~8'b00000001));",
        "assign konst = (x & (~8'b00000001));",
        "assign sum = (x + ((c ? 8'b00000010 : 8'b00000011) + 8'b00000001));",
        "assign typed = (x + ((c ? 8'b00000010 : 8'b00000011) + 8'b00000001));",
        "x[(c ? 3'b100 : 3'b101)]",
        "all_rw <= (~8'b00000000);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let _ = l.vhdl();
}

/// A unit with one line, which is refused with the words of its test.
macro_rules! refused {
    ($unit:ident, $test:ident, $want:literal, $x:ident, $c:ident => $e:expr) => {
        #[derive(Trace, Default)]
        pub struct $unit {}
        #[lower]
        impl Unit for $unit {
            async fn run(
                &mut self,
                (x, c): (In<U<16>>, In<Bit>),
                q: Out<U<16>>,
            ) {
                loop {
                    DefaultClock::rising().await;
                    let ($x, $c) = (x.get(), c.get());
                    q.set($e);
                }
            }
        }
        #[test]
        #[should_panic(expected = $want)]
        fn $test() {
            let _ = $unit::lowered("u").verilog();
        }
    };
}

refused!(OwnNot, a_not_in_eight_bits_is_refused_beside_sixteen,
    "it without a type, `!1`", v, _on => v & !1u8);
refused!(ConstNot, and_one_of_a_constant,
    "`!U::from(K)` for a constant", v, _on => v & !K);
refused!(Suffixed, numbers_with_a_type_are_not_computed_with,
    "Leave out the suffixes", v, on => v + (mux(on, 2u8, 3u8) + 1));
refused!(Constants, nor_are_constants,
    "`U::from(K)` for a constant", v, on => v + (mux(on, A, B) + 1));
// These have words of their own only as the numbers' type has the operators:
// without them Rust would speak first.
refused!(Shifted, a_shift_right_needs_a_width,
    "Give them one", v, on => v + ((mux(on, 4, 5) + 1) >> 1));
refused!(Divided, and_so_does_a_division,
    "Give them one", v, on => v + ((mux(on, 4, 5) + 1) / 2));
refused!(Left, and_a_remainder,
    "Give them one", v, on => v + ((mux(on, 4, 5) + 1) % 2));
refused!(Added, a_suffix_beside_a_choice_is_a_type,
    "Leave out the suffixes", v, on => v + (mux(on, 2, 3) + 1u8));
refused!(Paren, a_not_of_a_number_in_parentheses,
    "it without a type, `!1`", v, _on => v & !(1u8));

/// Of this one the netlist speaks, and not Rust of a type it does not know.
#[derive(Trace, Default)]
pub struct Lone {}
#[lower]
impl Unit for Lone {
    async fn run(&mut self, x: In<U<16>>, q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            let m = !1;
            q.set(x.get() & m);
        }
    }
}
#[test]
#[should_panic(expected = "width")]
fn a_not_that_meets_no_value_stays_an_integer() {
    let _ = Lone::lowered("u").verilog();
}

/// What is computed with a number of `k`, in the 130 bits of a value.
fn wide(k: NumberWithoutWidth) -> U<130, 2> {
    U::from(k)
}

#[test]
fn a_number_is_exact_or_the_run_stops() {
    let one = || NumberWithoutWidth(1);
    let ones = U::<130, 2>::from(0u8) - 1;
    assert_eq!(wide(!NumberWithoutWidth(0)), ones);
    assert_eq!(wide(one() << 126), U::<130, 2>::from(1u128 << 126));
    // Of 2^127 an `i128` has the sign alone.
    for by in [127u64, 128, 1 << 32] {
        let stops = std::panic::catch_unwind(|| one() << by);
        assert!(stops.is_err(), "1 << {by} is taken");
    }
    let big = || NumberWithoutWidth::from(1u128 << 127);
    assert!(std::panic::catch_unwind(big).is_err());
}
