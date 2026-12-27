// SPDX-License-Identifier: Apache-2.0
//! `join!` is the nested `join2` it stands for, in the netlist to the byte
//! and in the run, for any number of processes and of children (issue 2236).
//! What it refuses has probes in `experiments`.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    join2, join_all, set_reset, signal, Clock, DefaultClock, Ends, In, Out,
    Reg, Running, Unit, Units,
};
use txhdl::types::U;
use txhdl::{join, lower, Trace};

/// A unit of four registers whose `run` is what the macro is given.
macro_rules! four {
    ($name:ident, $this:ident $d:ident $q:ident: $($run:tt)*) => {
        #[derive(Trace, Default)]
        pub struct $name {
            pub a: Reg<U<8>>,
            pub b: Reg<U<8>>,
            pub c: Reg<U<8>>,
            pub e: Reg<U<8>>,
        }

        #[lower]
        impl Unit for $name {
            async fn run(&mut self, $d: In<U<8>>, $q: Out<U<8>>) {
                let $this = &*self;
                $($run)*
            }
        }
    };
}

// Four processes: the second waits twice in a turn, so a reset sends it
// back to its first wait, and the third is on the falling edge.
four!(Joined, this d q:
    join!(
        async {
            loop {
                DefaultClock::rising().await;
                this.a.set(d.get());
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                this.b.set(this.a.get() + 1);
                DefaultClock::rising().await;
                this.c.set(this.b.get() + this.c.get());
            }
        },
        async {
            loop {
                DefaultClock::falling().await;
                this.e.set(this.c.get());
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                q.set(this.e.get());
            }
        },
    )
    .await;
);

four!(Nested, this d q:
    join2(
        async {
            loop {
                DefaultClock::rising().await;
                this.a.set(d.get());
            }
        },
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    this.b.set(this.a.get() + 1);
                    DefaultClock::rising().await;
                    this.c.set(this.b.get() + this.c.get());
                }
            },
            join2(
                async {
                    loop {
                        DefaultClock::falling().await;
                        this.e.set(this.c.get());
                    }
                },
                async {
                    loop {
                        DefaultClock::rising().await;
                        q.set(this.e.get());
                    }
                },
            ),
        ),
    )
    .await;
);

// By a path, with `async move`, no comma after the last, a `join2` in it
// and a `join!` of one.
four!(Mixed, this d q:
    txhdl::join!(
        async move {
            loop {
                DefaultClock::rising().await;
                this.a.set(d.get());
            }
        },
        join2(
            async move {
                loop {
                    DefaultClock::rising().await;
                    this.b.set(this.a.get() + 1);
                    DefaultClock::rising().await;
                    this.c.set(this.b.get() + this.c.get());
                }
            },
            async move {
                loop {
                    DefaultClock::falling().await;
                    this.e.set(this.c.get());
                }
            }
        ),
        join![async move {
            loop {
                DefaultClock::rising().await;
                q.set(this.e.get());
            }
        }]
    )
    .await;
);

#[test]
fn the_netlist_is_that_of_the_nested_join() {
    let nested = Nested::lowered("u");
    for l in [Joined::lowered("u"), Mixed::lowered("u")] {
        assert_eq!(l.verilog(), nested.verilog());
        assert_eq!(l.vhdl(), nested.vhdl());
    }
    // The fourth process sets an output from a register and holds nothing
    // itself, so it is an `assign` and not a block.
    let v = nested.verilog();
    assert_eq!(v.matches("always @(").count(), 3, "{v}");
    assert!(v.contains("assign q = e;"), "{v}");
}

/// What a unit puts out in sixteen cycles, with a reset for two of them
/// that begins while the second process is between its waits.
fn outputs<T>() -> Vec<u128>
where
    T: Unit<In<U<8>>, Out<U<8>>> + Default + 'static,
{
    std::thread::spawn(|| {
        let (d_out, d) = signal::<U<8>, DefaultClock>();
        let (q_out, q) = signal::<U<8>, DefaultClock>();
        let mut unit = T::default();
        let mut sim = Running::new(unit.run(d, q_out));
        let mut seen = Vec::new();
        for t in 0..16u8 {
            d_out.set(U::from(3 * t));
            set_reset((7..9).contains(&t));
            sim.cycle();
            seen.push(q.get().raw());
        }
        stop();
        seen
    })
    .join()
    .unwrap()
}

#[test]
fn the_run_is_that_of_the_nested_join() {
    let nested = outputs::<Nested>();
    assert!(nested.iter().any(|q| *q != 0), "{nested:?}");
    assert_eq!(outputs::<Joined>(), nested);
    assert_eq!(outputs::<Mixed>(), nested);
}

/// One process, as it is without a join.
#[derive(Trace, Default)]
pub struct One {
    pub a: Reg<U<8>>,
}

#[lower]
impl Unit for One {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        join!(async {
            loop {
                DefaultClock::rising().await;
                self.a.set(d.get() + 1);
                q.set(self.a.get());
            }
        })
        .await;
    }
}

/// The same with no join. It is the child of the units below, too.
#[derive(Trace, Default)]
pub struct Inc {
    pub a: Reg<U<8>>,
}

#[lower]
impl Unit for Inc {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.a.set(d.get() + 1);
            q.set(self.a.get());
        }
    }
}

#[test]
fn a_join_of_one_is_the_process() {
    let (one, inc) = (One::lowered("u"), Inc::lowered("u"));
    assert_eq!(one.verilog(), inc.verilog());
    assert_eq!(one.vhdl(), inc.vhdl());
    let seen = outputs::<One>();
    assert!(seen.iter().any(|q| *q != 0), "{seen:?}");
    assert_eq!(seen, outputs::<Inc>());
}

/// A chain of registers, one process each: `$n` takes one more than `$p`.
macro_rules! chain {
    ($name:ident, $last:ident: $($p:ident $n:ident),+) => {
        #[derive(Trace, Default)]
        pub struct $name {
            pub s0: Reg<U<8>>,
            $(pub $n: Reg<U<8>>,)+
        }

        #[lower]
        impl Unit for $name {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                let this = &*self;
                join!(
                    async {
                        loop {
                            DefaultClock::rising().await;
                            this.s0.set(d.get());
                            q.set(this.$last.get());
                        }
                    },
                    $(async {
                        loop {
                            DefaultClock::rising().await;
                            this.$n.set(this.$p.get() + 1);
                        }
                    },)+
                )
                .await;
            }
        }
    };
}

chain!(Twenty, s19:
    s0 s1, s1 s2, s2 s3, s3 s4, s4 s5, s5 s6, s6 s7, s7 s8, s8 s9, s9 s10,
    s10 s11, s11 s12, s12 s13, s13 s14, s14 s15, s15 s16, s16 s17, s17 s18,
    s18 s19);

#[test]
fn twenty_processes_are_twenty_blocks() {
    let v = Twenty::lowered("u").verilog();
    assert_eq!(v.matches("always @(posedge clk)").count(), 20, "{v}");
    for k in 1..20 {
        let want = format!("s{k} <= (s{} + 8'h1);", k - 1);
        assert!(v.contains(&want), "no `{want}` in\n{v}");
    }
}

#[test]
fn twenty_processes_each_take_their_step() {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Twenty::default();
    let last = unit.s19;
    let mut sim = Running::new(unit.run(d, q_out));
    d_out.set(U::from(100u8));
    for _ in 0..19 {
        sim.cycle();
    }
    let before = last.get().raw();
    sim.cycle();
    stop();
    // After nineteen edges the last has counted from the reset's zeros.
    assert_eq!((before, last.get().raw()), (19, 119));
}

/// Three children in a row, and two beside them in an array, by `join!`,
/// with a child in parentheses, a join of one in it, and the comma after the
/// argument of `join_all` that rustfmt writes where the line breaks.
#[derive(Trace, Default)]
pub struct Kids {
    pub a: Inc,
    pub b: Inc,
    pub c: Inc,
    pub lanes: Units<Inc, 2>,
}

#[rustfmt::skip]
#[allow(unused_parens)]
#[lower]
impl Unit for Kids {
    async fn run(
        &mut self,
        (d, xs): (In<U<8>>, [In<U<8>>; 2]),
        (q, ys): (Out<U<8>>, [Out<U<8>>; 2]),
    ) {
        let (ab_tx, ab_rx) = signal::<U<8>, DefaultClock>();
        let (bc_tx, bc_rx) = signal::<U<8>, DefaultClock>();
        let mut x_ends = Ends::from(xs);
        let mut y_ends = Ends::from(ys);
        join!(
            (self.a.run(d, ab_tx)),
            join!(self.b.run(ab_rx, bc_tx)),
            self.c.run(bc_rx, q),
            join_all(
                self.lanes.iter_mut().enumerate().map(|(i, lane)| {
                    lane.run(x_ends.take(i), y_ends.take(i))
                }),
            ),
        )
        .await;
    }
}

/// The same by `join2`, and with the comma after the closure that rustfmt
/// writes, by which the array's children were lost.
#[derive(Trace, Default)]
pub struct KidsNested {
    pub a: Inc,
    pub b: Inc,
    pub c: Inc,
    pub lanes: Units<Inc, 2>,
}

#[lower]
impl Unit for KidsNested {
    async fn run(
        &mut self,
        (d, xs): (In<U<8>>, [In<U<8>>; 2]),
        (q, ys): (Out<U<8>>, [Out<U<8>>; 2]),
    ) {
        let (ab_tx, ab_rx) = signal::<U<8>, DefaultClock>();
        let (bc_tx, bc_rx) = signal::<U<8>, DefaultClock>();
        let mut x_ends = Ends::from(xs);
        let mut y_ends = Ends::from(ys);
        join2(
            self.a.run(d, ab_tx),
            join2(
                self.b.run(ab_rx, bc_tx),
                join2(
                    self.c.run(bc_rx, q),
                    join_all(self.lanes.iter_mut().enumerate().map(
                        |(i, lane)| lane.run(x_ends.take(i), y_ends.take(i)),
                    )),
                ),
            ),
        )
        .await;
    }
}

#[test]
fn children_are_joined_as_by_the_nested_join() {
    let (kids, nested) = (Kids::lowered("u"), KidsNested::lowered("u"));
    assert_eq!(kids.verilog(), nested.verilog());
    assert_eq!(kids.vhdl(), nested.vhdl());
    let v = kids.verilog();
    for kid in ["u_a", "u_b", "u_c", "u_lanes_0", "u_lanes_1"] {
        assert!(v.contains(kid), "no `{kid}` in\n{v}");
    }
}

#[test]
fn every_child_runs() {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (x0_out, x0) = signal::<U<8>, DefaultClock>();
    let (x1_out, x1) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let (y0_out, y0) = signal::<U<8>, DefaultClock>();
    let (y1_out, y1) = signal::<U<8>, DefaultClock>();
    let mut unit = Kids::default();
    let mut sim =
        Running::new(unit.run((d, [x0, x1]), (q_out, [y0_out, y1_out])));
    d_out.set(U::from(10u8));
    x0_out.set(U::from(20u8));
    x1_out.set(U::from(30u8));
    // Two steps for each child in the row, and some to spare.
    for _ in 0..10 {
        sim.cycle();
    }
    stop();
    let seen = [q, y0, y1].map(|w| w.get().raw());
    assert_eq!(seen, [13, 21, 31]);
}
