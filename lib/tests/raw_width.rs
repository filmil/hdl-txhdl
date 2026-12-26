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
        "far <= {{4{1'b0}}, code};",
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
        "code <= (a xor shift_right(a, 1));",
        "far <= resize(code, 8);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl3"), "a signal too many in\n{v}");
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
    let net = Turns::lowered("turns");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "= (n - 4'h4);",
        "= ((n - 4'h4) - 4'h1);",
        "(4'h0 < sl",
        "(for0 != sl",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    for want in [
        "<= (n - to_unsigned(4, 4));",
        "<= ((n - to_unsigned(4, 4)) - to_unsigned(1, 4));",
        "(to_unsigned(0, 4) < sl",
        "(for0 /= sl",
    ] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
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
    pub neg: Reg<Bit>,
    pub eq_l: Reg<Bit>,
    pub ne_l: Reg<Bit>,
    pub lt_l: Reg<Bit>,
    pub ge_l: Reg<Bit>,
    pub gt_r: Reg<Bit>,
    pub le_r: Reg<Bit>,
    pub low: Reg<U<4>>,
    pub dna: Reg<U<4>>,
    pub pick: Reg<U<4>>,
    pub held: Reg<U<4>>,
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
                neg: Bit::from(!(x.raw() < 16)),
                eq_l: Bit::from(30 == (x + y).raw()),
                ne_l: Bit::from(30 != (x + y).raw()),
                lt_l: Bit::from(16 < x.raw()),
                ge_l: Bit::from(16 >= x.raw()),
                gt_r: Bit::from(x.raw() > 16),
                le_r: Bit::from(x.raw() <= 16),
                low: x.raw() & 19,
                dna: 19 & x.raw(),
                pick: mux(x.raw() < 16, x, y),
            });
            if x.raw() > 16 {
                self.held.set(y);
            }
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
        unit.eq, unit.ne, unit.lt, unit.ge, unit.gt, unit.le, unit.neg,
        unit.eq_l, unit.ne_l, unit.lt_l, unit.ge_l, unit.gt_r, unit.le_r,
    ];
    let (low, dna, pick, held) = (unit.low, unit.dna, unit.pick, unit.held);
    let mut sim = Running::new(unit.run((a_in, b_in), q_out));
    a_out.set(U::from(15u8));
    b_out.set(U::from(15u8));
    sim.cycle();
    stop();
    let want = [
        false, true, true, false, true, false, false, false, true, false, true,
        false, true,
    ];
    assert_eq!(regs.map(|r| r.get().to_bool()), want);
    assert_eq!([low, dna, pick, held].map(|r| r.get().raw()), [3, 3, 15, 0]);
    let net = Fold::lowered("fold");
    let (v, h) = (net.verilog(), net.vhdl());
    let names = [
        "eq", "ne", "lt", "ge", "gt", "le", "neg", "eq_l", "ne_l", "lt_l",
        "ge_l", "gt_r", "le_r",
    ];
    for (n, one) in names.iter().zip(want) {
        let one = u8::from(one);
        let line = |t: &str, x: String| {
            assert!(
                t.lines().any(|l| l.trim() == format!("{n}{x}")),
                "no `{n}{x}` in\n{t}"
            );
        };
        line(&v, format!(" <= 1'b{one};"));
        line(&h, format!(" <= '{one}';"));
    }
    // What an `&` loses meets noughts.
    assert!(v.contains("low <= (a & 4'h3);"), "in\n{v}");
    assert!(v.contains("dna <= (4'h3 & a);"), "in\n{v}");
    assert!(h.contains("low <= (a and to_unsigned(3, 4));"), "in\n{h}");
    assert!(h.contains("dna <= (to_unsigned(3, 4) and a);"), "in\n{h}");
    // An answer as the condition of a choice; an `if` that is never taken
    // is not written.
    assert!(v.contains("pick <= (1'b1 ? a : b);"), "in\n{v}");
    assert!(
        !v.contains("held <=") && !h.contains("held <="),
        "in\n{v}\n{h}"
    );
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

/// A shifted number, which has no width of its own: the emitters write
/// it at its amount's, two bits here, unless it is given another.
#[derive(Trace, Default)]
pub struct Shifts {
    pub mask: Reg<U<4>>,
    pub clear: Reg<U<4>>,
    pub one: Reg<U<8>>,
    pub pick: Reg<U<8>>,
    pub typed: Reg<U<8>>,
    pub ones: Reg<U<8>>,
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
                one: 1u128 << n.raw(),
                pick: if x == n.zext::<4>() { x.raw() } else { 1 << n.raw() },
                typed: U::<8>::from(1u8) << (n.raw() as usize),
                // What the refusal of `(1 << n.raw()) - 1` says to write.
                ones: (U::<8>::from(1u8) << (n.raw() as usize)) - 1,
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
    let wide = [unit.one, unit.pick, unit.typed, unit.ones];
    let mut sim = Running::new(unit.run((a_in, i_in), q_out));
    a_out.set(U::from(15u8));
    i_out.set(U::from(3u8));
    sim.cycle();
    stop();
    assert_eq!((mask.get().raw(), clear.get().raw()), (8, 7));
    assert_eq!(wide.map(|r| r.get().raw()), [8, 8, 8, 7]);
    let net = Shifts::lowered("shifts");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "mask <= (a & (4'b0001 << i));",
        "clear <= (a & (~(4'b0001 << i)));",
        // All of a drive: the register sizes it.
        "one <= (2'h1 << i);",
        "typed <= (8'b00000001 << i);",
        "ones <= ((8'b00000001 << i) - 8'h1);",
        // And in a choice, beside an integer of another width.
        "{{4{1'b0}}, a} : (8'b00000001 << i));",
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

/// What the review asked: a literal's integer, a quotient of two widths,
/// and a cut value in a register of its own width.
#[derive(Trace, Default)]
pub struct More {
    pub five: Reg<U<8>>,
    pub never: Reg<Bit>,
    pub low: Reg<U<4>>,
    pub quot: Reg<U<8>>,
    pub over: Reg<U<8>>,
    pub same: Reg<U<4>>,
    pub branch: Reg<U<4>>,
}

#[lower]
impl Unit for More {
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
            let five = U::<4>::from(5u8);
            with!(self <= {
                five: five.raw(),
                never: Bit::from(five.raw() == 30),
                low: five.raw() & 19,
                quot: x.raw() / d.raw(),
                over: d.raw() % x.raw(),
                same: (x + y).raw(),
                branch: if x == y { (x + y).raw() } else { x.raw() },
            });
            q.set(self.five.get());
        }
    }
}

#[test]
fn what_the_review_asked_of_each_form() {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (b_out, b_in) = signal::<U<4>, DefaultClock>();
    let (c_out, c_in) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = More::default();
    let wide = [unit.five, unit.quot, unit.over];
    let narrow = [unit.low, unit.same, unit.branch];
    let never = unit.never;
    let mut sim = Running::new(unit.run((a_in, b_in, c_in), q_out));
    a_out.set(U::from(15u8));
    b_out.set(U::from(15u8));
    c_out.set(U::from(7u8));
    sim.cycle();
    stop();
    assert_eq!(wide.map(|r| r.get().raw()), [5, 2, 7]);
    assert_eq!(narrow.map(|r| r.get().raw()), [1, 14, 14]);
    assert!(!never.get().to_bool());
    let net = More::lowered("more");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "five <= {{4{1'b0}}, 4'b0101};",
        "never <= 1'b0;",
        "low <= (4'b0101 & 4'h3);",
        "quot <= ({{4{1'b0}}, a} / c);",
        "over <= (c % {{4{1'b0}}, a});",
        "same <= (a + b);",
        "branch <= ((a == b) ? (a + b) : a);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    for want in [
        "five <= resize(unsigned'(\"0101\"), 8);",
        "never <= '0';",
        "quot <= (resize(a, 8) / c);",
        "over <= resize((c rem resize(a, 8)), 8);",
        "same <= (a + b);",
    ] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
    }
    // The register is the cut, so there is no wire for the sum.
    assert!(!v.contains("sl0") && !h.contains("sl0"), "in\n{v}\n{h}");
}

/// Bounds that are integers but do not end in a `.raw()`, and a low bound
/// that a narrow register never reaches.
#[derive(Trace, Default)]
pub struct Bounds {
    pub n: Reg<U<4>>,
    pub cast: Reg<U<8>>,
    pub part: Reg<U<8>>,
    pub none: Reg<U<8>>,
}

#[lower]
impl Unit for Bounds {
    async fn run(&mut self, len: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(len.get());
            DefaultClock::rising().await;
            for _ in 0..self.n.get().raw() as u32 {
                DefaultClock::rising().await;
                self.cast.set(self.cast.get() + 1);
            }
            for _ in 0..(self.n.get().raw() & 7) as usize {
                DefaultClock::rising().await;
                self.part.set(self.part.get() + 1);
            }
            for _ in 16..self.n.get().raw() as usize {
                DefaultClock::rising().await;
                self.none.set(self.none.get() + 1);
            }
            q.set(self.part.get());
        }
    }
}

#[test]
fn a_bound_that_is_an_integer_is_counted_to() {
    let (len_out, len) = signal::<U<4>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Bounds::default();
    let counts = [unit.cast, unit.part, unit.none];
    let mut sim = Running::new(unit.run(len, q_out));
    len_out.set(U::from(10u8));
    for _ in 0..16 {
        sim.cycle();
    }
    stop();
    let [cast, part, none] = counts.map(|r| r.get().raw());
    assert!(cast == 10 && part > 0 && none == 0, "{cast} {part} {none}");
    let net = Bounds::lowered("bounds");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in ["= (n - 4'h1);", "= ((n & 4'h7) - 4'h1);", "(4'h0 < n)"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    // `16 < n` of four bits is false, and not `0 < n`.
    assert!(v.contains("1'b0"), "in\n{v}");
    assert!(!v.contains("(5'h10 < n)"), "in\n{v}");
    assert!(h.contains("<= (n - to_unsigned(1, 4));"), "in\n{h}");
}

refused!(
    a_literal_after_raw_and_a_sum,
    "in `probe`: Rust computes this on",
    |x, y, d| mux(U::<4>::from(5u8).raw() + 1 == d.raw(), d, d + 1)
);
refused!(
    a_quotient_by_a_number_too_wide,
    "`(a / 5'h10)` in `probe`",
    |x, y, d| mux(x.raw() / 16 == d.raw(), d, d + 1)
);
refused!(
    a_remainder_by_a_number_too_wide,
    "`(a % 5'h10)` in `probe`",
    |x, y, d| mux(x.raw() % 16 == d.raw(), d, d + 1)
);
refused!(
    a_number_too_wide_or_an_integer,
    "`(5'h10 | a)` in `probe`",
    |x, y, d| mux((16 | x.raw()) == d.raw(), d, d + 1)
);
refused!(
    a_shifted_number_compared,
    "`(4'h1 << a)` in `probe`: Rust shifts the number",
    |x, y, d| mux((1 << x.raw()) == d.raw(), d, d + 1)
);
refused!(
    a_shifted_number_less_one,
    "`U::<8>::from(1u8) << (i.raw() as usize)`, and compute with that",
    |x, y, d| (1u128 << x.raw()) - 1
);
refused!(
    a_choice_with_a_shifted_number_compared,
    "Rust shifts the number",
    |x, y, d| mux(
        (if x == y { x.raw() } else { 1 << x.raw() }) == d.raw(),
        d,
        d + 1
    )
);
refused!(
    a_shift_by_a_shifted_number,
    "`(4'h1 << a)` in `probe`: Rust shifts the number",
    |x, y, d| d << (1usize << x.raw())
);
refused!(
    a_number_shifted_right,
    "`(9'h100 >> a)` in `probe`: Rust shifts the number",
    |x, y, d| 256u128 >> x.raw()
);

/// A constant with the name of a local below, reached by its path.
mod limits {
    pub const TURNS: usize = 2;
}

/// More bounds of a loop that waits: two casts, a const parameter with a
/// cast, one that is itself counted to, and a constant by its path beside a
/// local of its name (issue 2158).
#[derive(Trace, Default)]
pub struct MoreBounds<const K: usize> {
    pub n: Reg<U<4>>,
    pub casts: Reg<U<8>>,
    pub param: Reg<U<8>>,
    pub closed: Reg<U<8>>,
    pub path: Reg<U<8>>,
}

#[allow(non_snake_case)]
#[lower]
impl<const K: usize> Unit for MoreBounds<K> {
    async fn run(&mut self, len: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(len.get());
            DefaultClock::rising().await;
            for _ in 0..(self.n.get().raw() as u32) as usize {
                DefaultClock::rising().await;
                self.casts.set(self.casts.get() + 1);
            }
            for _ in 0..K as u32 {
                DefaultClock::rising().await;
                self.param.set(self.param.get() + 1);
            }
            for _ in 0..=self.n.get().raw() as u32 {
                DefaultClock::rising().await;
                self.closed.set(self.closed.get() + 1);
            }
            let TURNS = self.casts.get();
            q.set(TURNS);
            for _ in 0..limits::TURNS {
                DefaultClock::rising().await;
                self.path.set(self.path.get() + 1);
            }
            DefaultClock::rising().await;
        }
    }
}

#[test]
fn a_bound_is_read_as_it_is_written() {
    for n in [0u8, 5, 10, 15] {
        let (len_out, len) = signal::<U<4>, DefaultClock>();
        let (q_out, _q) = signal::<U<8>, DefaultClock>();
        let mut unit = MoreBounds::<3>::default();
        let counts = [unit.casts, unit.param, unit.closed, unit.path];
        let mut sim = Running::new(unit.run(len, q_out));
        len_out.set(U::from(n));
        // Two edges to the first loop, and then an edge a turn.
        let n = u128::from(n);
        let want = [n, 3, n + 1, 2];
        for _ in 0..2 + want.iter().sum::<u128>() {
            sim.cycle();
        }
        stop();
        assert_eq!(counts.map(|r| r.get().raw()), want, "n = {n}");
    }
    let v = MoreBounds::<3>::lowered("more").verilog();
    // Of each loop, whether it goes round: the last turn is one less than
    // the bound, or the bound itself where it is counted to.
    for want in [
        "sl0 = (n - 4'h1);",
        "(for0 != sl0)",
        "(for1 != 2'h2)",
        "(for2 != n)",
        "(for3 != 1'h1)",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
