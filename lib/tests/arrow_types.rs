// SPDX-License-Identifier: Apache-2.0
//! The type of a function in a declaration, `fn(u8) -> u8`, whose `->` closes
//! no angle (issue 2178): in a field, before the fields that are registers,
//! and in the bound of a unit's parameter, beside a lifetime. Each stopped
//! the build before.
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
