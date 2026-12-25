// SPDX-License-Identifier: Apache-2.0
//! A shift is as wide as the value it shifts, however wide its amount
//! is (issue 2152). The netlist gave it the wider of the two, so an
//! extension of a shift by a wider amount was dropped, a concatenation
//! padded it with too few bits, and a `let` of one was too wide a wire:
//! each kept bits that the Rust run shifts out. Here is what is written
//! for each, in Verilog and in VHDL, beside what the Rust run gives.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::U;
use txhdl::{lower, with, Trace};

#[derive(Trace, Default)]
pub struct Shift {
    pub ext: Reg<U<8>>,
    pub cat: Reg<U<12>>,
    pub named: Reg<U<8>>,
    pub kept: Reg<U<12>>,
    pub right: Reg<U<12>>,
    pub down: Reg<U<8>>,
}

#[lower]
impl Unit for Shift {
    async fn run(&mut self, (a, n): (In<U<4>>, In<U<8>>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = a.get();
            let d = n.get();
            let s = x << (d.raw() as usize);
            with!(self <= {
                ext: (x << (d.raw() as usize)).zext::<8>(),
                cat: x.concat::<8, 12>((x << (d.raw() as usize)).zext::<8>()),
                named: s.zext::<8>(),
                kept: x.concat::<8, 12>(x.sra(d.raw() as usize).zext::<8>()),
                right: x.concat::<8, 12>((x >> (d.raw() as usize)).zext::<8>()),
                down: (x >> (d.raw() as usize)).zext::<8>(),
            });
            q.set(self.ext.get());
        }
    }
}

/// The registers after an edge with `a` and the amount `n` at the inputs.
fn after(a: u8, n: u8) -> [u128; 6] {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (n_out, n_in) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Shift::default();
    let (ext, cat, named) = (unit.ext, unit.cat, unit.named);
    let (kept, right, down) = (unit.kept, unit.right, unit.down);
    let mut sim = Running::new(unit.run((a_in, n_in), q_out));
    a_out.set(U::from(a));
    n_out.set(U::from(n));
    sim.cycle();
    stop();
    [
        ext.get().raw(),
        cat.get().raw(),
        named.get().raw(),
        kept.get().raw(),
        right.get().raw(),
        down.get().raw(),
    ]
}

#[test]
fn the_rust_run_cuts_a_shift_at_its_value() {
    assert_eq!(after(15, 1), [14, 0xf0e, 14, 0xf0f, 0xf07, 7]);
    // Past the value's width, and an amount only eight bits can hold.
    assert_eq!(after(15, 4), [0, 0xf00, 0, 0xf0f, 0xf00, 0]);
    assert_eq!(after(9, 16), [0, 0x900, 0, 0x90f, 0x900, 0]);
}

#[test]
fn the_verilog_cuts_a_shift_at_its_value() {
    let v = Shift::lowered("shift").verilog();
    for want in [
        "ext <= {{4{1'b0}}, (a << n)};",
        "cat <= {a, {{4{1'b0}}, (a << n)}};",
        "wire [3:0] s;",
        "assign s = (a << n);",
        "named <= {{4{1'b0}}, s};",
        "kept <= {a, {{4{1'b0}}, $unsigned($signed(a) >>> n)}};",
        "right <= {a, {{4{1'b0}}, (a >> n)}};",
        "down <= {{4{1'b0}}, (a >> n)};",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn the_vhdl_cuts_a_shift_at_its_value() {
    let v = Shift::lowered("shift").vhdl();
    for want in [
        "ext <= resize(shift_left(a, to_integer(n)), 8);",
        "cat <= unsigned'(a & resize(shift_left(a, to_integer(n)), 8));",
        "signal s : unsigned(3 downto 0) :=",
        "s <= shift_left(a, to_integer(n));",
        "named <= resize(s, 8);",
        "kept <= unsigned'(a & resize(unsigned(shift_right(signed(a), \
         to_integer(n))), 8));",
        "right <= unsigned'(a & resize(shift_right(a, to_integer(n)), 8));",
        "down <= resize(shift_right(a, to_integer(n)), 8);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
