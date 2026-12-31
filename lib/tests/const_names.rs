// SPDX-License-Identifier: Apache-2.0
//! A constant that a lowered function reads is the one of the function's own
//! place, also in a unit that has a parameter of that name (issue 2361). Each
//! unit adds the same in the run and in the netlist.
use txhdl::comp::trace::stop;
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::comp::{signal, Running};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace, Transaction, Value};

const W: usize = 7;
const LAST: usize = 40;

#[lower]
fn adds(a: U<8>) -> U<8> {
    a + U::from(W as u8)
}

/// By a `let`, and by another function that reads the constant.
#[lower]
fn adds_twice(a: U<8>) -> U<8> {
    let once = adds(a);
    adds(once)
}

/// One with a parameter of its own, beside the file's constant.
#[lower]
fn adds_both<const N: usize>(a: U<8>) -> U<8> {
    a + U::from((N + W) as u8)
}

/// One whose own parameter has the name.
#[lower]
fn adds_own<const W: usize>(a: U<8>) -> U<8> {
    a + U::from(W as u8)
}

/// One that reads a constant of a name that no unit has.
#[lower]
fn adds_last(a: U<8>) -> U<8> {
    a + U::from(LAST as u8)
}

/// Two values of one width.
#[derive(Transaction, Value, Clone, Copy, Default, PartialEq, Debug)]
pub struct Pair<const N: usize> {
    pub high: U<N>,
    pub low: U<N>,
}

/// Two bytes.
#[derive(Transaction, Value, Clone, Copy, Default, PartialEq, Debug)]
pub struct Bytes {
    pub high: U<8>,
    pub low: U<8>,
}

/// One that has the constant behind one colon, in a struct's field.
#[lower]
fn bytes(a: U<8>) -> Bytes {
    Bytes {
        high: a,
        low: U::from(W as u8),
    }
}

const WIDE: usize = 8;

/// One that has it in the type of a parameter alone, whose field it reads.
#[lower]
fn high_of(p: Pair<WIDE>) -> U<8> {
    p.high
}

/// One that reads its argument twice, which makes a wire of it, and no
/// constant.
#[lower]
fn mixes(x: U<8>) -> U<8> {
    x ^ (x >> 1u32)
}

/// The same beside the constant.
#[lower]
fn mixes_in(x: U<8>) -> U<8> {
    x ^ (x >> 1u32) ^ U::from(W as u8)
}

/// One with a type parameter of its own, called as a unit's is. It reads
/// `x` twice.
#[lower]
fn first<T: txhdl::types::Value + Copy>(on: Bit, x: T, y: T) -> T {
    mux(on, x, mux(on, y, x))
}

/// A unit that a macro writes stands nowhere in the file's own text, so it
/// takes each function by its own lowering, whatever the function reads
/// (issue 2344).
macro_rules! unit {
    ($name:ident, $a:ident => $e:expr) => {
        #[derive(Trace, Default)]
        pub struct $name<const W: usize> {}
        #[lower]
        impl<const W: usize> Unit for $name<W> {
            async fn run(&mut self, $a: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set($e);
                }
            }
        }
    };
}
unit!(MadeOnce, a => adds(a.get()));
unit!(Twice, a => adds_twice(a.get()));
unit!(Both, a => adds_both::<2>(a.get()));
unit!(Own, a => adds_own::<5>(a.get()));
unit!(OfUnit, a => adds_own::<W>(a.get()));
unit!(Last, a => adds_last(a.get()));
unit!(MadeMixes, a => mixes(a.get() + 1));
unit!(Sum, a => adds(a.get()) + U::<8>::from(W as u8));

/// This one and the next two stand at the top of the file by hand, where a
/// function is put in as text unless it reads a name of the unit's.
#[derive(Trace, Default)]
pub struct Once<const W: usize> {}
#[lower]
impl<const W: usize> Unit for Once<W> {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(adds(d.get()));
        }
    }
}

#[derive(Trace, Default)]
pub struct Mixes<const W: usize> {}
#[lower]
impl<const W: usize> Unit for Mixes<W> {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(mixes(d.get() + 1));
        }
    }
}

#[derive(Trace, Default)]
pub struct MixesIn<const W: usize> {}
#[lower]
impl<const W: usize> Unit for MixesIn<W> {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(mixes_in(d.get() + 1));
        }
    }
}

#[derive(Trace, Default)]
pub struct Joined<const W: usize> {}
#[lower]
impl<const W: usize> Unit for Joined<W> {
    async fn run(&mut self, d: In<U<8>>, q: Out<Bytes>) {
        loop {
            DefaultClock::rising().await;
            q.set(bytes(d.get()));
        }
    }
}

#[derive(Trace, Default)]
pub struct Highs<const WIDE: usize> {}
#[lower]
impl<const WIDE: usize> Unit for Highs<WIDE> {
    async fn run(&mut self, d: In<Pair<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(high_of(d.get()));
        }
    }
}

/// Its parameter stands behind an attribute.
#[derive(Trace, Default)]
pub struct Marked<const W: usize> {}
#[lower]
impl<#[allow(unused_variables)] const W: usize> Unit for Marked<W> {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(adds(d.get()));
        }
    }
}

/// A unit with a type of the name that a function has for its own.
#[derive(Trace, Default)]
pub struct Firsts<T: txhdl::types::Value + Copy + Default + 'static> {
    pub kept: Reg<T>,
    pub on: Reg<Bit>,
}
#[lower]
impl<T: txhdl::types::Value + Copy + Default + 'static> Unit for Firsts<T> {
    async fn run(&mut self, d: In<T>, q: Out<T>) {
        loop {
            DefaultClock::rising().await;
            let (on, kept) = (self.on.get(), self.kept.get());
            self.on.set(!on);
            self.kept.set(first(on, mux(on, d.get(), kept), kept));
            q.set(self.kept.get());
        }
    }
}

/// A unit with no such parameter, as before.
#[derive(Trace, Default)]
pub struct Plain {}
#[lower]
impl Unit for Plain {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(adds(d.get()));
        }
    }
}

/// What a unit adds to 100 in the run.
fn in_run<F: std::future::Future<Output = ()>>(
    unit: impl FnOnce(In<U<8>>, Out<U<8>>) -> F,
) -> u64 {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut sim = Running::new(unit(d, q_out));
    d_out.set(U::from(100u8));
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    q.get().raw() as u64 - 100
}

/// The sum of the numbers that its netlist adds.
fn in_netlist(net: txhdl::netlist::Lowered) -> u64 {
    let v = net.verilog();
    v.split("8'")
        .skip(1)
        .map(|s| {
            let (radix, digits) = s.split_at(1);
            let radix = if radix == "h" { 16 } else { 2 };
            let end = digits.find(|c: char| !c.is_digit(radix));
            let digits = &digits[..end.unwrap_or(digits.len())];
            u64::from_str_radix(digits, radix).expect("a number")
        })
        .sum()
}

macro_rules! adds {
    ($unit:ty, $n:expr) => {
        let mut unit = <$unit>::default();
        assert_eq!(in_run(|d, q| unit.run(d, q)), $n, stringify!($unit));
        let net = <$unit>::lowered("adds");
        assert_eq!(in_netlist(net), $n, stringify!($unit));
    };
}

#[test]
fn a_constant_is_the_one_of_the_functions_place() {
    adds!(Plain, 7);
    adds!(Once<3>, 7);
    adds!(MadeOnce<3>, 7);
    adds!(Twice<3>, 14);
    adds!(Both<3>, 9);
    adds!(Last<3>, 40);
    adds!(Marked<3>, 7);
}

#[test]
fn a_parameter_is_the_one_that_the_function_or_the_unit_has() {
    adds!(Own<3>, 5);
    adds!(OfUnit<3>, 3);
    adds!(Sum<3>, 10);
}

#[test]
fn a_constant_in_a_structs_field_is_too() {
    let v = Joined::<3>::lowered("joined").verilog();
    assert!(v.contains("8'h7") || v.contains("8'b00000111"), "{v}");
}

#[test]
fn and_one_in_a_parameters_type() {
    let v = Highs::<3>::lowered("highs").verilog();
    assert!(v.contains("assign q = d[15:8];"), "{v}");
}

/// A function put in as text calls its wires `f_x_1`, and one taken by its
/// own lowering `f_x_i1`. Only one that reads a name of the unit's is that.
#[test]
fn a_function_that_reads_no_such_name_is_put_in_as_before() {
    let v = Mixes::<3>::lowered("mixed").verilog();
    assert!(v.contains(" mixes_x_1 ") && !v.contains("_i1"), "{v}");
    let v = MixesIn::<3>::lowered("mixed").verilog();
    assert!(v.contains(" mixes_in_x_i1 ") && v.contains("8'h7"), "{v}");
}

#[test]
fn a_unit_that_a_macro_writes_takes_each_by_its_own_lowering() {
    let v = MadeMixes::<3>::lowered("mixed").verilog();
    assert!(v.contains(" mixes_x_i1 ") && !v.contains("_x_1 "), "{v}");
}

#[test]
fn a_functions_own_type_is_no_name_of_the_units() {
    let v = Firsts::<U<8>>::lowered("firsts").verilog();
    assert!(v.contains(" first_x_1 ") && !v.contains("_i1"), "{v}");
}
