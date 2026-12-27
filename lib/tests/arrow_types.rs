// SPDX-License-Identifier: Apache-2.0
//! The type of a function in a declaration, `fn(u8) -> u8`, whose `->` closes
//! no angle (issue 2178): in a field, before the fields that are registers,
//! and in the bound of a unit's parameter, beside a lifetime. Each stopped
//! the build before. So did an arrow or a lifetime in the `where` of a
//! lowered `impl`, and a bound for every lifetime, `for<'b> Fn(&'b u8)`.
use std::marker::PhantomData;
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

/// The fields after such a type are read: registers, and one renamed.
#[derive(Trace, Default)]
pub struct Held {
    pub kind: PhantomData<fn(u8) -> u8>,
    pub count: Reg<U<8>>,
    pub two: PhantomData<fn(u8) -> Option<fn() -> u8>>,
    #[rename("total")]
    pub sum: Reg<U<8>>,
}

#[lower]
impl Unit for Held {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.count.set(self.count.get() + 1);
            self.sum.set(self.sum.get() + d.get());
            q.set(self.sum.get());
        }
    }
}

/// A parameter with such a bound, before another one.
#[derive(Trace)]
pub struct Bound<F: Fn(u8) -> u8 + Copy + 'static, const N: usize> {
    pub f: PhantomData<F>,
    pub r: Reg<U<N>>,
}

impl<F: Fn(u8) -> u8 + Copy + 'static, const N: usize> Default for Bound<F, N> {
    fn default() -> Self {
        Bound {
            f: PhantomData,
            r: Reg::default(),
        }
    }
}

#[lower]
impl<F: Fn(u8) -> u8 + Copy + 'static, const N: usize> Unit for Bound<F, N> {
    async fn run(&mut self, d: In<U<N>>, q: Out<U<N>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

/// The bound in a `where`, of the struct and of the lowered `impl`.
#[derive(Trace)]
pub struct Where<F, const N: usize>
where
    F: Fn(u8) -> u8 + 'static,
{
    pub f: PhantomData<F>,
    pub r: Reg<U<N>>,
}

impl<F, const N: usize> Default for Where<F, N>
where
    F: Fn(u8) -> u8 + 'static,
{
    fn default() -> Self {
        Where {
            f: PhantomData,
            r: Reg::default(),
        }
    }
}

#[lower]
impl<F, const N: usize> Unit for Where<F, N>
where
    F: Fn(u8) -> u8 + 'static,
    for<'b> &'b F: Fn(u8) -> u8,
{
    async fn run(&mut self, d: In<U<N>>, q: Out<U<N>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

/// An arrow inside another's arguments, two arguments, and a last bound
/// whose closing angles are written `>>`.
#[rustfmt::skip]
#[derive(Trace)]
pub struct Deep<F: Fn(fn() -> u8) -> u8, G: Fn(u8, u8) -> u8,
                H: Fn(u8) -> Option<u8>> {
    pub f: PhantomData<(F, G, H)>,
    pub r: Reg<U<4>>,
}

impl<F, G, H> Default for Deep<F, G, H>
where
    F: Fn(fn() -> u8) -> u8,
    G: Fn(u8, u8) -> u8,
    H: Fn(u8) -> Option<u8>,
{
    fn default() -> Self {
        Deep {
            f: PhantomData,
            r: Reg::default(),
        }
    }
}

#[rustfmt::skip]
#[lower]
impl<F: Fn(fn() -> u8) -> u8, G: Fn(u8, u8) -> u8, H: Fn(u8) -> Option<u8>>
    Unit for Deep<F, G, H>
{
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

/// A lifetime of the unit's own.
#[derive(Trace)]
pub struct Life<'a, F: Fn(&'a u8) -> u8> {
    pub f: PhantomData<(&'a u8, F)>,
    pub r: Reg<U<4>>,
}

impl<'a, F: Fn(&'a u8) -> u8> Default for Life<'a, F> {
    fn default() -> Self {
        Life {
            f: PhantomData,
            r: Reg::default(),
        }
    }
}

#[lower]
impl<'a, F: Fn(&'a u8) -> u8> Unit for Life<'a, F> {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

/// A bound for every lifetime, whose `for` is not that of the `impl`.
#[derive(Trace)]
pub struct Every<F: for<'b> Fn(&'b [u8]) -> &'b u8> {
    pub f: PhantomData<F>,
    pub r: Reg<U<4>>,
}

impl<F: for<'b> Fn(&'b [u8]) -> &'b u8> Default for Every<F> {
    fn default() -> Self {
        Every {
            f: PhantomData,
            r: Reg::default(),
        }
    }
}

#[lower]
impl<F: for<'b> Fn(&'b [u8]) -> &'b u8> Unit for Every<F> {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

/// A function of the file with such a bound, and with one in its `where`.
#[lower]
fn bumped<F: Fn(u8) -> u8, G>(_f: F, _g: G, x: U<4>) -> U<4>
where
    G: Fn(u8, u8) -> u8,
{
    x + 3
}

fn same(x: u8) -> u8 {
    x
}

fn larger(a: u8, b: u8) -> u8 {
    a.max(b)
}

/// It is called from a lowered body.
#[derive(Trace, Default)]
pub struct Calls {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Calls {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(bumped(same, larger, d.get()));
            q.set(self.r.get());
        }
    }
}

#[test]
fn the_fields_after_an_arrow_are_read() {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Held::default();
    let (count, sum) = (unit.count, unit.sum);
    let mut sim = Running::new(unit.run(d, q_out));
    d_out.set(U::from(7u8));
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    assert_eq!((count.get().raw(), sum.get().raw()), (3, 21));
    let v = Held::lowered("held").verilog();
    for want in [
        "reg [7:0] count = 8'h0;",
        "reg [7:0] total = 8'h0;",
        "count <= (count + 8'h1);",
        "total <= (total + d);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn a_parameter_after_an_arrow_is_read() {
    let (d_out, d) = signal::<U<6>, DefaultClock>();
    let (q_out, _q) = signal::<U<6>, DefaultClock>();
    let mut unit = Bound::<fn(u8) -> u8, 6>::default();
    let r = unit.r;
    let mut sim = Running::new(unit.run(d, q_out));
    d_out.set(U::from(41u8));
    sim.cycle();
    stop();
    assert_eq!(r.get().raw(), 41);
    let v = Bound::<fn(u8) -> u8, 6>::lowered("bound").verilog();
    assert!(v.contains("reg [5:0] r = 6'h0;"), "in\n{v}");
}

/// Runs `unit` for one cycle with nine at its input, and holds `r` to
/// `want` in the run and the Verilog to `drive`.
macro_rules! holds {
    ($unit:expr, $lowered:expr, $want:expr, $drive:expr) => {{
        let (d_out, d) = signal::<U<4>, DefaultClock>();
        let (q_out, _q) = signal::<U<4>, DefaultClock>();
        let mut unit = $unit;
        let r = unit.r;
        let mut sim = Running::new(unit.run(d, q_out));
        d_out.set(U::from(9u8));
        sim.cycle();
        stop();
        assert_eq!(r.get().raw(), $want);
        let v = $lowered.verilog();
        assert!(v.contains($drive), "no `{}` in\n{v}", $drive);
    }};
}

type One = fn(u8) -> u8;
type Two = fn(u8, u8) -> u8;

#[test]
fn a_bound_with_an_arrow_is_read_wherever_it_stands() {
    type Held = Where<One, 4>;
    holds!(Held::default(), Held::lowered("held"), 9, "r <= d;");
    type Nested = Deep<fn(fn() -> u8) -> u8, Two, fn(u8) -> Option<u8>>;
    holds!(Nested::default(), Nested::lowered("deep"), 9, "r <= d;");
    type Lived = Life<'static, fn(&'static u8) -> u8>;
    holds!(Lived::default(), Lived::lowered("life"), 9, "r <= d;");
    type First = Every<for<'b> fn(&'b [u8]) -> &'b u8>;
    holds!(First::default(), First::lowered("every"), 9, "r <= d;");
}

#[test]
fn a_function_with_such_a_bound_is_inlined() {
    let calls = Calls::lowered("calls");
    holds!(Calls::default(), calls, 12, "r <= (d + 4'h3);");
}
