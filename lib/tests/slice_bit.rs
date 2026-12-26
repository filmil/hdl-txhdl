// SPDX-License-Identifier: Apache-2.0
//! A bit of a slice at a computed place (issue 2153). The netlist added
//! the slice's offset to the index, at the index's own width, and the sum
//! wrapped: bit 3 of `d[5:2]`, by a two-bit index, was read at place 1 of
//! `d` and not at 5. The slice is a wire now, and the index is its own.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl::{check, lower, with, Trace};

#[derive(Trace, Default)]
pub struct Pick {
    pub at: Reg<Bit>,
    pub named: Reg<Bit>,
    pub part: Reg<Bit>,
    pub sum: Reg<Bit>,
    pub known: Reg<Bit>,
    pub one: Reg<Bit>,
    pub past: Reg<Bit>,
}

#[lower]
impl Unit for Pick {
    async fn run(
        &mut self,
        (d, i, j): (In<U<8>>, In<U<2>>, In<U<3>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let n = i.get();
            let mid = x.slice::<2, 4>();
            with!(self <= {
                at: x.slice::<2, 4>().bit(n.raw() as usize),
                named: mid.bit(n.raw() as usize),
                // A part of a part is one part.
                part: x.slice::<1, 6>().slice::<2, 4>().bit(n.raw() as usize),
                // An index that is computed, cut to its own two bits.
                sum: x.slice::<2, 4>().bit((n + 1).raw() as usize),
                known: x.slice::<2, 4>().bit(3),
                one: x.slice::<5, 1>().bit(n.raw() as usize),
                // An index that reaches past the four bits.
                past: x.slice::<2, 4>().bit(j.get().raw() as usize),
            });
            q.set(self.at.get());
        }
    }
}

/// The registers after an edge with `d`, `i` and `j` at the inputs.
fn after(d: u8, i: u8, j: u8) -> [bool; 7] {
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (i_out, i_in) = signal::<U<2>, DefaultClock>();
    let (j_out, j_in) = signal::<U<3>, DefaultClock>();
    let (q_out, _q) = signal::<Bit, DefaultClock>();
    let mut unit = Pick::default();
    let regs = [
        unit.at, unit.named, unit.part, unit.sum, unit.known, unit.one,
        unit.past,
    ];
    let mut sim = Running::new(unit.run((d_in, i_in, j_in), q_out));
    d_out.set(U::from(d));
    i_out.set(U::from(i));
    j_out.set(U::from(j));
    sim.cycle();
    stop();
    regs.map(|r| r.get().to_bool())
}

/// What the netlist's text is held to: bit `i` of the slice, and of the
/// one-bit slice nought past its place. A bit past a wider slice's end is
/// nought too in the Rust run. The netlist indexes the slice's wire with
/// it, as it does any other value: `x` in Verilog, and an index out of
/// range in VHDL, which stops a simulation (issue 2162).
#[test]
fn the_rust_run_reads_the_bit_of_the_slice() {
    for d in 0..=255u8 {
        for j in 0..8u8 {
            let i = j % 4;
            let bit = |k: u8| (d >> k) & 1 == 1;
            let want = [
                bit(2 + i),
                bit(2 + i),
                bit(3 + i),
                bit(2 + (i + 1) % 4),
                bit(5),
                i == 0 && bit(5),
                j < 4 && bit(2 + j % 4),
            ];
            assert_eq!(after(d, i, j), want, "d = {d}, i = {i}, j = {j}");
        }
    }
}

#[test]
fn the_verilog_indexes_a_wire_of_the_slice() {
    let v = Pick::lowered("pick").verilog();
    for want in [
        "wire [3:0] sl0 = d[5:2];",
        "at <= sl0[i];",
        "assign mid = d[5:2];",
        "named <= mid[i];",
        "= d[6:3];",
        "sum <= sl0[(i + 2'h1)];",
        "known <= d[5];",
        "one <= (d[5] & (i == 2'h0));",
        "past <= sl0[j];",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    // No offset is added to an index.
    assert!(!v.contains("+ 2'h2") && !v.contains("+ 2'h3"), "in\n{v}");
}

#[test]
fn the_vhdl_indexes_a_signal_of_the_slice() {
    let v = Pick::lowered("pick").vhdl();
    for want in [
        "signal sl0 : unsigned(3 downto 0)",
        "sl0 <= d(5 downto 2);",
        "sl0(to_integer(i));",
        "named <= mid(to_integer(i));",
        "<= d(6 downto 3);",
        "sum <= sl0(to_integer((i + 1)));",
        "known <= d(5);",
        "one <= (d(5) and tobit((i = to_unsigned(0, 2))));",
        "past <= sl0(to_integer(j));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// The same bit wherever a value may stand: a `let`, a choice's selector
/// and its branch, a condition, a check, an index of another, and a loop
/// that is unrolled. Neither language indexes a part, so each is to read a
/// wire.
#[derive(Trace, Default)]
pub struct Where {
    pub named: Reg<Bit>,
    pub chosen: Reg<U<8>>,
    pub branch: Reg<Bit>,
    pub under: Reg<U<8>>,
    pub deep: Reg<Bit>,
    pub unrolled: Reg<Bit>,
}

#[lower]
impl Unit for Where {
    async fn run(&mut self, (d, i): (In<U<8>>, In<U<2>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let n = i.get();
            let b = x.slice::<2, 4>().bit(n.raw() as usize);
            let mut any = Bit::Zero;
            for k in 0..2 {
                any = any | x.slice::<4, 4>().bit((n + k).raw() as usize);
            }
            check!(
                x.slice::<2, 4>().bit(n.raw() as usize) == Bit::One
                    || x != U::<8>::from(255u8),
                "all ones have it set"
            );
            with!(self <= {
                named: !b,
                chosen: if x.slice::<2, 4>().bit(n.raw() as usize) == Bit::One {
                    x
                } else {
                    x + 1
                },
                branch: if n == U::<2>::from(0u8) {
                    x.slice::<1, 4>().bit(n.raw() as usize)
                } else {
                    x.slice::<3, 4>().bit(n.raw() as usize)
                },
                deep: x.slice::<2, 4>().bit(
                    x.slice::<2, 4>()
                        .bit(n.raw() as usize)
                        .zext::<2>()
                        .raw() as usize
                ),
                unrolled: any,
            });
            if x.slice::<2, 4>().bit(n.raw() as usize) == Bit::One {
                self.under.set(x);
            }
            q.set(self.named.get());
        }
    }
}

/// And in a loop that waits, whose counter is the index: how many of the
/// slice's bits are set, one looked at a cycle.
#[derive(Trace, Default)]
pub struct Count {
    pub ones: Reg<U<4>>,
}

#[lower]
impl Unit for Count {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            for k in 0..4 {
                DefaultClock::rising().await;
                if d.get().slice::<2, 4>().bit(k) == Bit::One {
                    self.ones.set(self.ones.get() + 1);
                }
            }
            q.set(self.ones.get());
        }
    }
}

#[test]
fn a_waiting_loop_counts_the_bits_of_a_slice() {
    for d in [0u8, 0x55, 0xb4, 0xff] {
        let (d_out, d_in) = signal::<U<8>, DefaultClock>();
        let (q_out, _q) = signal::<U<4>, DefaultClock>();
        let mut unit = Count::default();
        let ones = unit.ones;
        let mut sim = Running::new(unit.run(d_in, q_out));
        d_out.set(U::from(d));
        for _ in 0..5 {
            sim.cycle();
        }
        stop();
        let count = (2..6).filter(|k| (d >> k) & 1 == 1).count() as u128;
        assert_eq!(ones.get().raw(), count, "d = {d:#x}");
    }
}

#[test]
fn a_bit_of_a_slice_is_read_wherever_it_stands() {
    for (d, i) in [(0x55u8, 0u8), (0x55, 1), (0xb4, 2), (0xb4, 3), (0xff, 3)] {
        let (d_out, d_in) = signal::<U<8>, DefaultClock>();
        let (i_out, i_in) = signal::<U<2>, DefaultClock>();
        let (q_out, _q) = signal::<Bit, DefaultClock>();
        let mut unit = Where::default();
        let bits = [unit.named, unit.branch, unit.deep, unit.unrolled];
        let (chosen, under) = (unit.chosen, unit.under);
        let mut sim = Running::new(unit.run((d_in, i_in), q_out));
        d_out.set(U::from(d));
        i_out.set(U::from(i));
        sim.cycle();
        stop();
        let bit = |k: u8| (d >> k) & 1 == 1;
        let b = bit(2 + i);
        assert_eq!(
            bits.map(|r| r.get().to_bool()),
            [
                !b,
                if i == 0 { bit(1) } else { bit(3 + i) },
                bit(2 + u8::from(b)),
                bit(4 + i) || bit(4 + (i + 1) % 4),
            ],
            "d = {d:#x}, i = {i}"
        );
        let next = u128::from(d.wrapping_add(u8::from(!b)));
        assert_eq!(chosen.get().raw(), next);
        assert_eq!(under.get().raw(), if b { u128::from(d) } else { 0 });
    }
}

/// A select of a select in Verilog is `d[5:2][i]`, and an index of a part
/// in VHDL `d(5 downto 2)(to_integer(i))`: neither is written anywhere,
/// and the one wire of each part is what every use reads.
#[test]
fn no_part_is_indexed_wherever_the_bit_stands() {
    let nets = [Where::lowered("where_it_is"), Count::lowered("count")];
    for net in nets {
        let (v, h) = (net.verilog(), net.vhdl());
        assert!(!v.contains("]["), "in\n{v}");
        assert!(!h.contains(")(to_integer"), "in\n{h}");
        let count = |t: &str, w: &str| t.matches(w).count();
        assert_eq!(count(&v, "= d[5:2];"), 1, "in\n{v}");
        assert_eq!(count(&h, "<= d(5 downto 2);"), 1, "in\n{h}");
    }
    let v = Where::lowered("where_it_is").verilog();
    for want in ["assign b = sl", "if ((sl", "assert"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let v = Count::lowered("count").verilog();
    assert!(v.contains("sl0[for0]"), "in\n{v}");
}
