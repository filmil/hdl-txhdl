// SPDX-License-Identifier: Apache-2.0
//! The `.raw()` of a signed value is refused in a unit, since it has a sign in
//! Rust and none in a netlist (issue 2390). Two things do that, and each has a
//! test here: `#[lower]` makes `.raw_of_unsigned()` of a `.raw()`, and that of
//! an `I<N>` asks for `NoSign`, which an `I<N>` has not. The refusal itself
//! is seen by `//experiments/rust_embedding:probe_sign_ports` and the others
//! beside it, which do not build.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Running, Unit};
use txhdl::types::{Bit, NoSign, I, U};
use txhdl::{lower, Trace, Value};

/// A value that tells the two apart.
#[derive(Clone, Copy, Default, PartialEq, Debug, Value)]
pub struct Told {
    pub v: U<4>,
}

impl Told {
    pub fn raw(self) -> u128 {
        panic!("`.raw()` is still one in the body of a unit")
    }
    pub fn raw_of_unsigned(self) -> u128 {
        self.v.raw()
    }
}

/// A function of that name is no `.raw()`.
fn raw() -> usize {
    2
}

#[lower]
fn six(w: Told) -> Bit {
    Bit::from(w.raw() == 6)
}

#[derive(Trace, Default)]
pub struct Reads {}
#[lower]
impl Unit for Reads {
    async fn run(
        &mut self,
        t: In<Told>,
        (port, bound, closure, called): (
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            port.set(Bit::from(t.get().raw() == 6));
            let v = t.get();
            bound.set(Bit::from(v.raw() == 6));
            let part = |w: Told| Bit::from(w.raw() == 6);
            closure.set(part(t.get()));
            called.set(six(t.get()));
        }
    }
}

#[test]
fn a_raw_in_a_unit_is_that_of_an_unsigned_value() {
    let (t_out, t) = signal::<Told, DefaultClock>();
    let (a_out, a) = signal::<Bit, DefaultClock>();
    let (b_out, b) = signal::<Bit, DefaultClock>();
    let (c_out, c) = signal::<Bit, DefaultClock>();
    let (d_out, d) = signal::<Bit, DefaultClock>();
    let mut unit = Reads::default();
    let mut sim = Running::new(unit.run(t, (a_out, b_out, c_out, d_out)));
    t_out.set(Told { v: U::from(6u8) });
    sim.cycle();
    sim.cycle();
    stop();
    assert_eq!([a, b, c, d].map(|q| q.get()), [Bit::One; 4]);
}

/// Has no lowering, for its loop. Rust compiles it as `#[lower]` writes it.
#[lower]
fn up_to(v: U<4>) -> U<4> {
    let mut out = v;
    for _ in 0..raw() {
        out = out + 1;
    }
    out
}

#[test]
fn a_range_up_to_a_function_of_that_name_stays() {
    assert_eq!(up_to(U::from(3u8)).raw(), 5);
}

/// Has one answer for a type without `NoSign`, and two for one with it, which
/// Rust does not choose from.
trait Answers<A> {
    fn none() -> bool {
        true
    }
}
impl<T> Answers<()> for T {}
impl<T: NoSign> Answers<u8> for T {}

#[test]
fn a_signed_value_has_no_unsigned_raw() {
    assert!(<I<4> as Answers<_>>::none());
}
