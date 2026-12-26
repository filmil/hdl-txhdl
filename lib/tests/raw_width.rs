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
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// An integer from a helper with a `let`, which is a wire of the unit.
#[lower]
fn mix(v: U<4>) -> u128 {
    let t = v.raw() | 2;
    t ^ (t >> 1)
}

/// A helper the unit does not see the body of, as one in another file.
mod far {
    use txhdl::lower;
    use txhdl::types::U;

    #[lower]
    pub fn gray(v: U<4>) -> u128 {
        let t = v.raw();
        t ^ (t >> 1)
    }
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
    pub far: Reg<U<8>>,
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
            let code = far::gray(x);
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
                far: code,
            });
            q.set(self.sum.get());
        }
    }
}

/// The registers after an edge with `a`, `b` and `c` at the inputs.
fn after(a: u8, b: u8, c: u8) -> [u128; 14] {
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
        unit.far,
    ];
    let cut = unit.cut;
    let mut sim = Running::new(unit.run((a_in, b_in, c_in), q_out));
    a_out.set(U::from(a));
    b_out.set(U::from(b));
    c_out.set(U::from(c));
    sim.cycle();
    stop();
    let mut all = [0; 14];
    all[..13].copy_from_slice(&regs.map(|r| r.get().raw()));
    all[13] = cut.get().raw();
    all
}

#[test]
fn the_rust_run_cuts_at_raw() {
    // 15 + 15 is 14 and equals 14; `!15` is 0 and is less. Half of 14 is
    // 7, and not the 15 that the carry shifted down would make it.
    assert_eq!(
        after(15, 15, 14),
        [14, 14, 14, 0, 15, 15, 15, 15, 7, 14, 14, 8, 8, 2]
    );
    // 9 + 8 is 1: the amount is one, not seventeen.
    assert_eq!(
        after(9, 8, 9),
        [1, 10, 9, 18, 9, 9, 9, 9, 0, 9, 9, 14, 13, 1]
    );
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
        // Read twice in the helper, and no wire: a name is a name.
        "assign code = (a ^ (a >> 4'h1));",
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

/// An integer compared with a number too wide for it has one answer.
#[derive(Trace, Default)]
pub struct Fold {
    pub eq: Reg<Bit>,
    pub ne: Reg<Bit>,
    pub lt: Reg<Bit>,
    pub ge: Reg<Bit>,
    pub gt: Reg<Bit>,
    pub le: Reg<Bit>,
    pub not: Reg<Bit>,
    pub and: Reg<U<4>>,
}

#[lower]
impl Unit for Fold {
    async fn run(&mut self, (a, b): (In<U<4>>, In<U<4>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let x = a.get();
            let y = b.get();
            with!(self <= {
                eq: Bit::from((x + y).raw() == 30),
                ne: Bit::from((x + y).raw() != 30),
                lt: Bit::from(x.raw() < 16),
                ge: Bit::from(x.raw() >= 16),
                gt: Bit::from(16 > x.raw()),
                le: Bit::from(16 <= x.raw()),
                not: Bit::from(!(x.raw() < 16)),
                and: x.raw() & 19,
            });
            q.set(self.eq.get());
        }
    }
}

#[test]
fn a_comparison_with_a_number_too_wide_is_its_answer() {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (b_out, b_in) = signal::<U<4>, DefaultClock>();
    let (q_out, _q) = signal::<Bit, DefaultClock>();
    let mut unit = Fold::default();
    let regs = [
        unit.eq, unit.ne, unit.lt, unit.ge, unit.gt, unit.le, unit.not,
    ];
    let and = unit.and;
    let mut sim = Running::new(unit.run((a_in, b_in), q_out));
    a_out.set(U::from(15u8));
    b_out.set(U::from(15u8));
    sim.cycle();
    stop();
    let want = [false, true, true, false, true, false, false];
    assert_eq!(regs.map(|r| r.get().to_bool()), want);
    assert_eq!(and.get().raw(), 3);
    let net = Fold::lowered("fold");
    let (v, h) = (net.verilog(), net.vhdl());
    let names = ["eq", "ne", "lt", "ge", "gt", "le", "not"];
    for (n, one) in names.iter().zip(want) {
        let one = u8::from(one);
        let line = |t: &str, x: String| {
            assert!(
                t.lines()
                    .any(|l| l.contains(n) && l.trim_end().ends_with(&x)),
                "no `{n}{x}` in\n{t}"
            );
        };
        line(&v, format!(" <= 1'b{one};"));
        line(&h, format!(" <= '{one}';"));
    }
    // What an `&` loses meets noughts.
    assert!(h.contains("<= (a and to_unsigned(3, 4));"), "in\n{h}");
    assert!(!h.contains("to_unsigned(30") && !h.contains("to_unsigned(16"));
}

/// A unit that drives its register with one expression, and the test
/// that its lowering refuses it.
macro_rules! refused {
    ($name:ident, $words:literal, |$x:ident, $y:ident, $d:ident| $($e:tt)*) => {
        #[allow(unused_imports, unused_variables)]
        mod $name {
            use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
            use txhdl::types::U;
            use txhdl::{lower, Trace};

            #[derive(Trace, Default)]
            pub struct Probe {
                pub r: Reg<U<8>>,
            }

            #[lower]
            impl Unit for Probe {
                async fn run(
                    &mut self,
                    (a, b, c): (In<U<4>>, In<U<4>>, In<U<8>>),
                    q: Out<U<8>>,
                ) {
                    loop {
                        DefaultClock::rising().await;
                        let $x = a.get();
                        let $y = b.get();
                        let $d = c.get();
                        self.r.set($($e)*);
                        q.set(self.r.get());
                    }
                }
            }

            #[test]
            #[should_panic(expected = $words)]
            fn is_refused() {
                Probe::lowered("probe");
            }
        }
    };
}

refused!(
    a_sum_after_raw,
    "`(a + 4'h1)` in `probe`: Rust computes this on",
    |x, y, d| mux(x.raw() + 1 == d.raw(), d, y.zext::<8>())
);
refused!(
    a_sum_of_two_integers,
    "`(a + b)` in `probe`: Rust computes this on",
    |x, y, d| mux(x.raw() + y.raw() == d.raw(), d, d + 1)
);
refused!(
    a_sum_after_a_cast,
    "`(a + 4'h1)` in `probe`: Rust computes this on",
    |x, y, d| mux(x.raw() as usize + 1 == d.raw() as usize, d, y.zext::<8>())
);
refused!(
    a_not_after_raw,
    "`(~a)` in `probe`: Rust computes this on",
    |x, y, d| mux(!x.raw() == d.raw(), d, y.zext::<8>())
);
refused!(
    a_left_shift_after_raw,
    "`(a << 4'h1)` in `probe`: Rust computes",
    |x, y, d| mux(x.raw() << 1 == d.raw(), d, y.zext::<8>())
);
refused!(
    an_or_with_a_number_too_wide,
    "x.zext::<5>().raw()",
    |x, y, d| mux((x.raw() | 16) == d.raw(), d, y.zext::<8>())
);
refused!(
    a_value_beside_a_number_too_wide,
    "Rust reads the number as 14",
    |x, y, d| mux(x + y == 30, d, d + 1)
);
refused!(
    a_difference_after_raw,
    "`(a - 4'h1)` in `probe`: Rust computes",
    |x, y, d| mux(x.raw() - 1 == d.raw(), d, y.zext::<8>())
);
refused!(
    a_product_after_raw,
    "`(a * 4'h3)` in `probe`: Rust computes",
    |x, y, d| mux(x.raw() * 3 == d.raw(), d, y.zext::<8>())
);
refused!(
    an_exclusive_or_with_a_number_too_wide,
    "`(a ^ 5'h10)` in `probe`",
    |x, y, d| mux((x.raw() ^ 16) == d.raw(), d, y.zext::<8>())
);
refused!(
    a_number_too_wide_divided,
    "`(5'h10 / a)` in `probe`",
    |x, y, d| mux(16 / x.raw() == d.raw(), d, y.zext::<8>())
);
refused!(
    a_remainder_of_a_number_too_wide,
    "`(5'h10 % a)` in `probe`",
    |x, y, d| mux(16 % x.raw() == d.raw(), d, y.zext::<8>())
);
refused!(
    a_choice_of_a_number_too_wide,
    "the number 16 needs 5 bits",
    |x, y, d| if x == y { x.raw() } else { 16 }
);
// The offset of the slice is added to the integer (issue 2153).
refused!(
    a_computed_bit_of_a_slice,
    "`(b + 4'h2)` in `probe`: Rust computes",
    |x, y, d| d.slice::<2, 4>().bit(y.raw() as usize).zext::<8>()
        + x.zext::<8>()
);

/// A shifted number, which has no width of its own: the emitters write
/// it at its amount's, two bits here, unless it is given another.
#[derive(Trace, Default)]
pub struct Shifts {
    pub mask: Reg<U<4>>,
    pub clear: Reg<U<4>>,
}

#[lower]
impl Unit for Shifts {
    async fn run(&mut self, (a, i): (In<U<4>>, In<U<2>>), q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let x = a.get();
            let n = i.get();
            with!(self <= {
                mask: x.raw() & (1 << n.raw()),
                clear: x.raw() & !(1 << n.raw()),
            });
            q.set(self.mask.get());
        }
    }
}

/// Bit three of a value, by a two-bit amount: the shifted one is as wide
/// as the integer it masks.
#[test]
fn a_shifted_number_is_as_wide_as_what_it_masks() {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (i_out, i_in) = signal::<U<2>, DefaultClock>();
    let (q_out, _q) = signal::<U<4>, DefaultClock>();
    let mut unit = Shifts::default();
    let (mask, clear) = (unit.mask, unit.clear);
    let mut sim = Running::new(unit.run((a_in, i_in), q_out));
    a_out.set(U::from(15u8));
    i_out.set(U::from(3u8));
    sim.cycle();
    stop();
    assert_eq!((mask.get().raw(), clear.get().raw()), (8, 7));
    let net = Shifts::lowered("shifts");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "mask <= (a & (4'b0001 << i));",
        "clear <= (a & (~(4'b0001 << i)));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let one = "shift_left(unsigned'(\"0001\"), to_integer(i))";
    for want in [
        format!("mask <= (a and {one});"),
        format!("clear <= (a and (not {one}));"),
    ] {
        assert!(h.contains(&want), "no `{want}` in\n{h}");
    }
}
