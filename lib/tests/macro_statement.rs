// SPDX-License-Identifier: Apache-2.0
//! The macros that stand as statements in the loop of a unit (issue 2353).
//! Those that print, assert or panic are not in the netlist. A call with braces
//! ends at them, with no `;`, and the statement behind it is lowered. A macro
//! of the user's own is refused, by the probes `probe_lost_macro_*`.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Running};
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, with, Trace};

type B = U<8>;

#[derive(Trace, Default)]
pub struct Prints {
    pub x: Reg<B>,
    pub y: Reg<B>,
}

#[lower]
impl Unit for Prints {
    async fn run(&mut self, d: In<B>, (p, q, r): (Out<B>, Out<B>, Out<B>)) {
        loop {
            DefaultClock::rising().await;
            with! { self <= { x: d.get() } }
            p.set(self.x + 1);
            println! { "d is {}", d.get().raw() }
            q.set(self.x + 2);
            assert!(d.get().raw() < 200, "not so much");
            eprintln!("and x is {}", self.x.get().raw());
            debug_assert_ne!(d.get().raw(), 199);
            if d.get() == 100 {
                println! { "a hundred" }
                with! { self <= { y: d.get() } }
                assert!(d.get().raw() == 100);
            } else if d.get() == 250 {
                panic!("too much");
            }
            r.set(self.y + 3);
        }
    }
}

#[test]
fn what_stands_behind_a_macro_is_in_the_netlist() {
    let v = Prints::lowered("prints").verilog();
    println!("{v}");
    for n in 1..4 {
        assert!(v.contains(&format!("+ 8'h{n}")), "{n}");
    }
    for reg in ["x <= d;", "y <= d;"] {
        assert!(v.contains(reg), "{reg}");
    }
    for n in ["199", "8'hc7", "200", "8'hc8"] {
        assert!(!v.contains(n), "an assertion with {n}");
    }
}

#[test]
fn and_in_the_run() {
    let (d_out, d) = signal::<B, DefaultClock>();
    let (p_out, p) = signal::<B, DefaultClock>();
    let (q_out, q) = signal::<B, DefaultClock>();
    let (r_out, r) = signal::<B, DefaultClock>();
    let mut unit = Prints::default();
    let mut sim = Running::new(unit.run(d, (p_out, q_out, r_out)));
    d_out.set(U::from(100u8));
    for _ in 0..5 {
        sim.cycle();
    }
    stop();
    let seen = [p.get(), q.get(), r.get()].map(|x| x.raw());
    assert_eq!(seen, [101, 102, 103]);
}
