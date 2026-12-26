// SPDX-License-Identifier: Apache-2.0
//! A bit chosen by a value, `x.bit(i.raw() as usize)`, past the end of
//! `x` is nought in the Rust run (issue 2162). Verilog gave `x` for it,
//! VHDL stopped the simulation, and a one-bit value could not be
//! indexed at all. The index may reach `2^k - 1` places, `k` its bits:
//! where that is past the end, the bit is chosen from the value
//! extended by noughts to `2^k` bits, a wire, so the select is always
//! inside it; where it is not, the text is as it was. A place known to
//! be past the end is the nought. Here is what is written for each, in
//! Verilog and in VHDL, beside what the Rust run gives.
use std::panic::{catch_unwind, AssertUnwindSafe};
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// A value of ten bits chosen by four, one of eight by three, and one
/// of ten at a place past its end.
#[derive(Trace, Default)]
pub struct Pick {
    pub past: Reg<Bit>,
    pub exact: Reg<Bit>,
    pub beyond: Reg<Bit>,
    pub boundary: Reg<Bit>,
}

#[lower]
impl Unit for Pick {
    async fn run(
        &mut self,
        (x, i, y, j): (In<U<10>>, In<U<4>>, In<U<8>>, In<U<3>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            let v = x.get();
            with!(self <= {
                past: v.bit(i.get().raw() as usize),
                exact: y.get().bit(j.get().raw() as usize),
                beyond: v.bit(12),
                boundary: v.bit(10),
            });
            q.set(self.past.get());
        }
    }
}

/// The three registers after an edge with `x` and `i`, `y` and `j` at
/// the inputs.
fn after(x: u16, i: u8, y: u8, j: u8) -> [bool; 4] {
    let (x_out, x_in) = signal::<U<10>, DefaultClock>();
    let (i_out, i_in) = signal::<U<4>, DefaultClock>();
    let (y_out, y_in) = signal::<U<8>, DefaultClock>();
    let (j_out, j_in) = signal::<U<3>, DefaultClock>();
    let (q_out, _q) = signal::<Bit, DefaultClock>();
    let mut unit = Pick::default();
    let (past, exact, beyond) = (unit.past, unit.exact, unit.beyond);
    let boundary = unit.boundary;
    let mut sim = Running::new(unit.run((x_in, i_in, y_in, j_in), q_out));
    x_out.set(U::from(x));
    i_out.set(U::from(i));
    y_out.set(U::from(y));
    j_out.set(U::from(j));
    sim.cycle();
    stop();
    [
        past.get().to_bool(),
        exact.get().to_bool(),
        beyond.get().to_bool(),
        boundary.get().to_bool(),
    ]
}

#[test]
fn the_rust_run_gives_nought_past_the_end() {
    // Every bit of `x` set: the last place is 9, then nought.
    assert_eq!(after(0x3ff, 9, 0xff, 7), [true, true, false, false]);
    assert_eq!(after(0x3ff, 10, 0xff, 7), [false, true, false, false]);
    assert_eq!(after(0x3ff, 15, 0xff, 7), [false, true, false, false]);
    // A place inside the value is that bit.
    assert_eq!(after(0x200, 9, 0x80, 7), [true, true, false, false]);
    assert_eq!(after(0x200, 8, 0x01, 0), [false, true, false, false]);
}

#[test]
fn the_verilog_chooses_from_a_value_extended_by_noughts() {
    let v = Pick::lowered("pick").verilog();
    for want in [
        // Ten bits by four: the index has 16 places.
        "wire [15:0] sl0 = {{6{1'b0}}, x};",
        "past <= sl0[i];",
        // Eight bits by three: the places are the bits.
        "exact <= y[j];",
        // A place past the end is the nought.
        "beyond <= 1'b0;",
        "boundary <= 1'b0;",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl1"), "a wire too many in\n{v}");
    assert!(!v.contains("x[i]"), "an index past the end in\n{v}");
}

#[test]
fn the_vhdl_chooses_from_a_value_extended_by_noughts() {
    let v = Pick::lowered("pick").vhdl();
    for want in [
        "signal sl0 : unsigned(15 downto 0) :=",
        "sl0 <= resize(x, 16);",
        "sl0(to_integer(i))",
        "y(to_integer(j))",
        "beyond <= '0';",
        "boundary <= '0';",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl1"), "a wire too many in\n{v}");
    assert!(
        !v.contains("x(to_integer(i))") && !v.contains("x(12)"),
        "an index past the end in\n{v}"
    );
}

/// A value of sixteen bits chosen by four, a power of two, which is
/// exact; one bit chosen by two, which neither language can index; and
/// a part of three bits chosen by two.
#[derive(Trace, Default)]
pub struct Exact {
    pub whole: Reg<Bit>,
    pub one: Reg<Bit>,
    pub part: Reg<Bit>,
}

#[lower]
impl Unit for Exact {
    async fn run(
        &mut self,
        (z, k, b, m, d, s): (
            In<U<16>>,
            In<U<4>>,
            In<U<1>>,
            In<U<2>>,
            In<U<8>>,
            In<U<2>>,
        ),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                whole: z.get().bit(k.get().raw() as usize),
                one: b.get().bit(m.get().raw() as usize),
                part: d.get().slice::<2, 3>().bit(s.get().raw() as usize),
            });
            q.set(self.whole.get());
        }
    }
}

/// The registers after an edge, `z` by `k`, `b` by `m`, `d` by `s`.
fn after_exact(z: u16, k: u8, b: u8, m: u8, d: u8, s: u8) -> [bool; 3] {
    let (z_out, z_in) = signal::<U<16>, DefaultClock>();
    let (k_out, k_in) = signal::<U<4>, DefaultClock>();
    let (b_out, b_in) = signal::<U<1>, DefaultClock>();
    let (m_out, m_in) = signal::<U<2>, DefaultClock>();
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (s_out, s_in) = signal::<U<2>, DefaultClock>();
    let (q_out, _q) = signal::<Bit, DefaultClock>();
    let mut unit = Exact::default();
    let (whole, one, part) = (unit.whole, unit.one, unit.part);
    let mut sim =
        Running::new(unit.run((z_in, k_in, b_in, m_in, d_in, s_in), q_out));
    z_out.set(U::from(z));
    k_out.set(U::from(k));
    b_out.set(U::from(b));
    m_out.set(U::from(m));
    d_out.set(U::from(d));
    s_out.set(U::from(s));
    sim.cycle();
    stop();
    [
        whole.get().to_bool(),
        one.get().to_bool(),
        part.get().to_bool(),
    ]
}

#[test]
fn the_rust_run_of_the_one_bit_and_the_part() {
    // The one bit is itself at place 0 and nought elsewhere.
    assert_eq!(after_exact(0x8000, 15, 1, 0, 0, 0), [true, true, false]);
    assert_eq!(after_exact(0x8000, 14, 1, 1, 0, 0), [false, false, false]);
    assert_eq!(after_exact(0x8000, 14, 1, 3, 0, 0), [false, false, false]);
    // The part is bits 2 to 4 of `d`: place 2 is its top, bit 4.
    assert_eq!(after_exact(0, 0, 0, 0, 0x10, 2), [false, false, true]);
    assert_eq!(after_exact(0, 0, 0, 0, 0xff, 3), [false, false, false]);
}

#[test]
fn the_verilog_of_the_one_bit_and_the_part() {
    let v = Exact::lowered("exact").verilog();
    for want in [
        // Sixteen bits by four is exact: no wire.
        "whole <= z[k];",
        // One bit by two: the bit extended to the index's four places.
        "[3:0] sl0 = {{3{1'b0}}, b};",
        "one <= sl0[m];",
        // Three bits by two: extended to four.
        "[3:0] sl1 = {{1{1'b0}}, d[4:2]};",
        "part <= sl1[s];",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn the_vhdl_of_the_one_bit_and_the_part() {
    let v = Exact::lowered("exact").vhdl();
    for want in [
        "whole <= z(to_integer(k))",
        "sl0 <= unsigned'(to_unsigned(0, 3) & b);",
        "sl0(to_integer(m))",
        "sl1 <= resize(d(4 downto 2), 4);",
        "sl1(to_integer(s))",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// An index of thirteen bits into a value of ten, which would need a
/// wire of 8192 bits.
#[derive(Trace, Default)]
pub struct Wide {
    pub r: Reg<Bit>,
}

#[lower]
impl Unit for Wide {
    async fn run(&mut self, (x, i): (In<U<10>>, In<U<13>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                r: x.get().bit(i.get().raw() as usize),
            });
            q.set(self.r.get());
        }
    }
}

#[test]
fn an_index_too_wide_is_refused_by_name() {
    let r = catch_unwind(AssertUnwindSafe(|| {
        Wide::lowered("wide").verilog();
    }));
    let why = r
        .err()
        .map(|e| {
            e.downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default()
        })
        .expect("refused");
    assert!(
        why.contains("an index of 13 bits")
            && why.contains("`wide`")
            && why.contains("Narrow the index to at most 12 bits"),
        "{why}"
    );
}

/// A value of one bit at a number, at one place that is computed, and a
/// value of two bits at one bit of index: the bit at nought is the value,
/// past it nought, and neither language indexes the value of one bit.
#[derive(Trace, Default)]
pub struct Ones {
    pub zero: Reg<Bit>,
    pub past: Reg<Bit>,
    pub by_one: Reg<Bit>,
    pub exact: Reg<Bit>,
}

#[lower]
impl Unit for Ones {
    async fn run(
        &mut self,
        (b, m, y, n): (In<U<1>>, In<U<1>>, In<U<2>>, In<U<1>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                zero: b.get().bit(0),
                past: b.get().bit(1),
                by_one: b.get().bit(m.get().raw() as usize),
                exact: y.get().bit(n.get().raw() as usize),
            });
            q.set(self.zero.get());
        }
    }
}

#[test]
fn a_value_of_one_bit_is_itself_at_nought_and_nought_past_it() {
    let net = Ones::lowered("ones");
    let v = net.verilog();
    for want in [
        "zero <= b;",
        "past <= 1'b0;",
        // The one bit extended to the index's two places.
        "[1:0] sl0 = {{1{1'b0}}, b};",
        "by_one <= sl0[m];",
        // Two bits by one: exact, no wire.
        "exact <= y[n];",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl1"), "a wire too many in\n{v}");
    let h = net.vhdl();
    for want in ["zero <= b;", "past <= '0';", "sl0 <= "] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
    }
    assert!(!h.contains("b(0)"), "an index of a scalar in\n{h}");
}

/// A value of one bit that a `let` names, a part of one bit.
#[derive(Trace, Default)]
pub struct Named {
    pub chosen: Reg<Bit>,
}

#[lower]
impl Unit for Named {
    async fn run(&mut self, (d, s): (In<U<8>>, In<U<2>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let one = d.get().slice::<5, 1>();
            with!(self <= {
                chosen: one.bit(s.get().raw() as usize),
            });
            q.set(self.chosen.get());
        }
    }
}

#[test]
fn a_part_of_one_bit_that_a_let_names_is_extended() {
    let net = Named::lowered("named");
    let v = net.verilog();
    for want in ["{{3{1'b0}}, one}", "chosen <= sl0[s];"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let h = net.vhdl();
    assert!(h.contains("sl0 <= "), "no wire in\n{h}");
}

/// One value chosen from at two widths of index, and twice at one.
#[derive(Trace, Default)]
pub struct Two {
    pub a: Reg<Bit>,
    pub b: Reg<Bit>,
    pub c: Reg<Bit>,
}

#[lower]
impl Unit for Two {
    async fn run(
        &mut self,
        (x, i, j, k): (In<U<10>>, In<U<4>>, In<U<5>>, In<U<4>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                a: x.get().bit(i.get().raw() as usize),
                b: x.get().bit(j.get().raw() as usize),
                c: x.get().bit(k.get().raw() as usize),
            });
            q.set(self.a.get());
        }
    }
}

#[test]
fn one_value_at_two_widths_has_a_wire_for_each_and_one_at_one_width() {
    let v = Two::lowered("two").verilog();
    for want in [
        "[15:0] sl0 = {{6{1'b0}}, x};",
        "[31:0] sl1 = {{22{1'b0}}, x};",
        "a <= sl0[i];",
        "b <= sl1[j];",
        "c <= sl0[k];",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    assert!(!v.contains("sl2"), "a wire too many in\n{v}");
}

/// An index of twelve bits is the widest that may pass the end.
#[derive(Trace, Default)]
pub struct Twelve {
    pub r: Reg<Bit>,
}

#[lower]
impl Unit for Twelve {
    async fn run(&mut self, (x, i): (In<U<8>>, In<U<12>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                r: x.get().bit(i.get().raw() as usize),
            });
            q.set(self.r.get());
        }
    }
}

#[test]
fn an_index_of_twelve_bits_is_extended_to_4096() {
    let v = Twelve::lowered("twelve").verilog();
    assert!(v.contains("[4095:0] sl0 = "), "no wire of 4096 in\n{v}");
    assert!(v.contains("r <= sl0[i];"), "no select in\n{v}");
}

/// A sum of two literals as the place: Rust wraps it at the literals'
/// width, three bits here, so `7 + 1` is place 0 and not 8, which on a
/// value of eight bits is a bit and not the nought (issue 2162).
#[derive(Trace, Default)]
pub struct Wraps {
    pub wrapped: Reg<Bit>,
}

#[lower]
impl Unit for Wraps {
    async fn run(&mut self, x: In<U<8>>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                wrapped: x.get().bit(
                    (U::<3>::from(7u8) + U::<3>::from(1u8)).raw() as usize
                ),
            });
            q.set(self.wrapped.get());
        }
    }
}

#[test]
fn a_sum_of_literals_that_wraps_is_not_folded_as_a_number() {
    for x in [0u8, 1, 2, 0x80, 0xff] {
        let (x_out, x_in) = signal::<U<8>, DefaultClock>();
        let (q_out, _q) = signal::<Bit, DefaultClock>();
        let mut unit = Wraps::default();
        let wrapped = unit.wrapped;
        let mut sim = Running::new(unit.run(x_in, q_out));
        x_out.set(U::from(x));
        sim.cycle();
        stop();
        // Place 0 of the value, as the Rust run has it.
        assert_eq!(wrapped.get().to_bool(), x & 1 == 1, "x = {x}");
    }
    let v = Wraps::lowered("wraps").verilog();
    assert!(
        !v.contains("wrapped <= 1'b0;"),
        "the place was folded to 8, past the end, in\n{v}"
    );
    assert!(v.contains("wrapped <= "), "no drive in\n{v}");
}
