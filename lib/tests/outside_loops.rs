// SPDX-License-Identifier: Apache-2.0
//! What a `run` with loops may hold outside of them (issue 2197): joins of
//! `async` blocks, one join in another, a name for `self`, an attribute and
//! a loop's label. Each loop is a process of the netlist. All else there
//! would be in the Rust run alone, and is refused; `experiments` has a probe
//! for each kind.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    join2, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::U;
use txhdl::{lower, Trace};

/// Three processes, by one join in another, with a name for `self`.
#[derive(Trace, Default)]
pub struct Three {
    pub a: Reg<U<8>>,
    pub b: Reg<U<8>>,
    pub c: Reg<U<8>>,
}

#[lower]
impl Unit for Three {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        let this = &*self;
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    this.a.set(d.get());
                }
            },
            txhdl::comp::join2(
                async {
                    loop {
                        DefaultClock::rising().await;
                        this.b.set(this.a.get() + 1);
                    }
                },
                async {
                    loop {
                        DefaultClock::rising().await;
                        this.c.set(this.b.get() + 1);
                        q.set(this.c.get());
                    }
                },
            ),
        )
        .await;
    }
}

#[test]
fn a_join_in_a_join_is_three_processes() {
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Three::default();
    let c = unit.c;
    let mut sim = Running::new(unit.run(d_in, q_out));
    d_out.set(U::from(5u8));
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    assert_eq!(c.get().raw(), 7);
    let v = Three::lowered("three").verilog();
    assert_eq!(v.matches("always @(posedge clk)").count(), 3, "{v}");
    for want in ["a <= d;", "b <= (a + 8'h1);", "c <= (b + 8'h1);"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// Three processes again, by the other spellings: `&self`, `async move`, a
/// path from the root, and the inner join as the first argument.
#[derive(Trace, Default)]
pub struct Spelled {
    pub a: Reg<U<8>>,
    pub b: Reg<U<8>>,
    pub c: Reg<U<8>>,
}

#[lower]
impl Unit for Spelled {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        let this = &self;
        ::txhdl::comp::join2(
            join2(
                async move {
                    loop {
                        DefaultClock::rising().await;
                        this.a.set(d.get());
                    }
                },
                async move {
                    loop {
                        DefaultClock::rising().await;
                        this.b.set(this.a.get() + 1);
                    }
                },
            ),
            async move {
                loop {
                    DefaultClock::rising().await;
                    this.c.set(this.b.get() + 1);
                    q.set(this.c.get());
                }
            },
        )
        .await;
    }
}

#[test]
fn every_spelling_of_a_join_is_taken() {
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Spelled::default();
    let c = unit.c;
    let mut sim = Running::new(unit.run(d_in, q_out));
    d_out.set(U::from(5u8));
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    assert_eq!(c.get().raw(), 7);
    let v = Spelled::lowered("spelled").verilog();
    assert_eq!(v.matches("always @(posedge clk)").count(), 3, "{v}");
}

/// A loop with an attribute and a label.
#[derive(Trace, Default)]
pub struct Marked {
    pub a: Reg<U<8>>,
}

#[lower]
impl Unit for Marked {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        #[allow(unused_labels)]
        'turn: loop {
            DefaultClock::rising().await;
            self.a.set(d.get());
            q.set(self.a.get());
        }
    }
}

#[test]
fn a_loop_with_a_mark_is_a_process() {
    let v = Marked::lowered("marked").verilog();
    assert!(v.contains("a <= d;"), "in\n{v}");
}
