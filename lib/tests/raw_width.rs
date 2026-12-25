// SPDX-License-Identifier: Apache-2.0
//! `.raw()` cuts a computed value to its own width (issue 2151): in Rust
//! `(x + y).raw()` has lost its carry before anything wider reads it.
//! The netlist dropped the `.raw()`, and Verilog then sized the sum by
//! what it was compared with or driven into. Here is what is written for
//! a value that can grow, a wire of its own width, and for the places
//! that size a value by itself and need none, beside what the Rust run
//! gives.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::U;
use txhdl::{lower, with, Trace};

/// An integer from a helper with a `let`, which is a wire of the unit.
#[lower]
fn mix(v: U<4>) -> u128 {
    let t = v.raw() | 2;
    t ^ (t >> 1)
}

#[derive(Trace, Default)]
pub struct Cut {
    pub sum: Reg<U<8>>,
    pub eq: Reg<U<8>>,
    pub inv: Reg<U<8>>,
    pub amt: Reg<U<8>>,
    pub low: Reg<U<8>>,
    pub wide: Reg<U<8>>,
    pub both: Reg<U<8>>,
    pub pick: Reg<U<8>>,
    pub cut: Reg<U<2>>,
    pub half: Reg<U<8>>,
    pub through: Reg<U<8>>,
    pub late: Reg<U<8>>,
    pub via: Reg<U<8>>,
}

// `acc = acc | ..`: the lowering takes no `|=`.
#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Cut {
    async fn run(
        &mut self,
        (a, b, c): (In<U<4>>, In<U<4>>, In<U<8>>),
        q: Out<U<8>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let x = a.get();
            let y = b.get();
            let d = c.get();
            // A name for a register's or a port's integer is no wire.
            let k = a.get().raw();
            // A wire that holds an integer, read by another of a wider one.
            let odd = x.raw() | 1;
            let met = odd & d.raw();
            // And one that reads the last value of a loop.
            let mut acc = x.raw();
            for i in 0..2 {
                acc = acc | (y.raw() >> i);
            }
            let late = acc & d.raw();
            // The helper's wire is listed after this one, which reads it.
            let via = mix(x);
            with!(self <= {
                sum: (x + y).raw(),
                eq: mux((x + y).raw() == d.raw(), d, d + 1),
                inv: mux((!x).raw() < d.raw(), d, d + 1),
                amt: d << ((x + y).raw() as usize),
                low: mux(k == d.raw(), d, d + 1),
                wide: x.raw(),
                both: y.raw() | d.raw(),
                pick: if x == y { x.raw() } else { d.raw() },
                cut: d.raw(),
                half: ((x + y) >> 1usize).raw(),
                through: met,
                late: late,
                via: via,
            });
            q.set(self.sum.get());
        }
    }
}

/// The registers after an edge with `a`, `b` and `c` at the inputs.
fn after(a: u8, b: u8, c: u8) -> [u128; 13] {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (b_out, b_in) = signal::<U<4>, DefaultClock>();
    let (c_out, c_in) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Cut::default();
    let regs = [
        unit.sum,
        unit.eq,
        unit.inv,
        unit.amt,
        unit.low,
        unit.wide,
        unit.both,
        unit.pick,
        unit.half,
        unit.through,
        unit.late,
        unit.via,
    ];
    let cut = unit.cut;
    let mut sim = Running::new(unit.run((a_in, b_in, c_in), q_out));
    a_out.set(U::from(a));
    b_out.set(U::from(b));
    c_out.set(U::from(c));
    sim.cycle();
    stop();
    let mut all = [0; 13];
    all[..12].copy_from_slice(&regs.map(|r| r.get().raw()));
    all[12] = cut.get().raw();
    all
}

#[test]
fn the_rust_run_cuts_at_raw() {
    // 15 + 15 is 14 and equals 14; `!15` is 0 and is less. Half of 14 is
    // 7, and not the 15 that the carry shifted down would make it.
    assert_eq!(
        after(15, 15, 14),
        [14, 14, 14, 0, 15, 15, 15, 15, 7, 14, 14, 8, 2]
    );
    // 9 + 8 is 1: the amount is one, not seventeen.
    assert_eq!(after(9, 8, 9), [1, 10, 9, 18, 9, 9, 9, 9, 0, 9, 9, 14, 1]);
}

#[test]
fn the_verilog_has_a_wire_for_each_cut() {
    let v = Cut::lowered("cut").verilog();
    for want in [
        "wire [3:0] sl0 = (a + b);",
        "wire [3:0] sl1 = (~a);",
        "(sl0 == c)",
        "(sl1 < c)",
        "amt <= (c << (a + b));",
        "(a == c)",
        "sum <= {{4{1'b0}}, sl0};",
        "wide <= {{4{1'b0}}, a};",
        "both <= ({{4{1'b0}}, b} | c);",
        "pick <= ((a == b) ? {{4{1'b0}}, a} : c);",
        "cut <= c[1:0];",
        "wire [3:0] sl2 = ((a + b) >> 4'h1);",
        "half <= {{4{1'b0}}, sl2};",
        "assign met = ({{4{1'b0}}, odd} & c);",
        "through <= met;",
        "= ({{4{1'b0}}, acc_l",
        "via <= {{4{1'b0}}, via_w};",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl3"), "a wire too many in\n{v}");
}

#[test]
fn the_vhdl_has_a_signal_for_each_cut() {
    let v = Cut::lowered("cut").vhdl();
    for want in [
        "signal sl0 : unsigned(3 downto 0) :=",
        "sl0 <= (a + b);",
        "sl1 <= (not a);",
        "(sl0 = c)",
        "(sl1 < c)",
        "amt <= shift_left(c, to_integer((a + b)));",
        "sum <= resize(sl0, 8);",
        "wide <= resize(a, 8);",
        "both <= (resize(b, 8) or c);",
        "pick <= resize(a, 8) when (a = b) else c;",
        "cut <= c(1 downto 0);",
        "sl2 <= shift_right((a + b), 1);",
        "half <= resize(sl2, 8);",
        "met <= (resize(odd, 8) and c);",
        "through <= met;",
        "<= (resize(acc_l",
        "via <= resize(via_w, 8);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// Four less than `n` turns of a loop that waits.
#[derive(Trace, Default)]
pub struct Turns {
    pub n: Reg<U<4>>,
    pub turns: Reg<U<8>>,
}

#[lower]
impl Unit for Turns {
    async fn run(&mut self, len: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(len.get());
            DefaultClock::rising().await;
            for _ in 0..(self.n.get() - 4).raw() as usize {
                DefaultClock::rising().await;
                self.turns.set(self.turns.get() + 1);
            }
            q.set(self.turns.get());
        }
    }
}

/// How many turns are made in twelve cycles at a length `n`.
fn turns(n: u8) -> u128 {
    let (len_out, len) = signal::<U<4>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Turns::default();
    let turns = unit.turns;
    let mut sim = Running::new(unit.run(len, q_out));
    len_out.set(U::from(n));
    for _ in 0..12 {
        sim.cycle();
    }
    stop();
    turns.get().raw()
}

#[test]
fn a_bound_of_nought_runs_no_turn() {
    assert_eq!(turns(4), 0);
    assert!(turns(6) > 0);
}

/// Both tests of the loop, on entering it and on going round, read the
/// bound at its own width, and the entry still tests for an empty range.
#[test]
fn a_computed_bound_is_cut_where_it_is_compared() {
    let v = Turns::lowered("turns").verilog();
    for want in [
        "= (n - 4'h4);",
        "= ((n - 4'h4) - 4'h1);",
        "(4'h0 < sl",
        "(for0 != sl",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
