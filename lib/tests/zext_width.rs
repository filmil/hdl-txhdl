// SPDX-License-Identifier: Apache-2.0
//! An extension under `#[lower]` states its width (issue 2148). Left to
//! inference it was dropped: the netlist kept the carry of an extended
//! sum, inverted the bits above an extended `!`, and joined too few bits
//! in a concatenation, where the Rust run did none of these. Without the
//! width the lowering refuses it now, which `probe_infer_zext` in
//! experiments/rust_embedding shows; here is what it writes with one, in
//! Verilog and in VHDL, beside what the Rust run gives.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

#[derive(Trace, Default)]
pub struct Widen {
    pub sum: Reg<U<8>>,
    pub inv: Reg<U<8>>,
    pub cat: Reg<U<8>>,
}

#[lower]
impl Unit for Widen {
    async fn run(&mut self, (a, b): (In<U<4>>, In<U<4>>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = a.get();
            let y = b.get();
            with!(self <= {
                sum: (x + y).zext::<8>(),
                inv: (!x).zext::<8>(),
                cat: x.concat::<4, 8>(Bit::from(x < y).zext::<4>()),
            });
            q.set(self.sum.get());
        }
    }
}

/// The registers after an edge with `a` and `b` at the inputs.
fn after(a: u8, b: u8) -> [u128; 3] {
    let (a_out, a_in) = signal::<U<4>, DefaultClock>();
    let (b_out, b_in) = signal::<U<4>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Widen::default();
    let (sum, inv, cat) = (unit.sum, unit.inv, unit.cat);
    let mut sim = Running::new(unit.run((a_in, b_in), q_out));
    a_out.set(U::from(a));
    b_out.set(U::from(b));
    sim.cycle();
    stop();
    [sum.get().raw(), inv.get().raw(), cat.get().raw()]
}

#[test]
fn the_rust_run_cuts_before_it_extends() {
    assert_eq!(after(15, 15), [14, 0, 0xf0]);
    assert_eq!(after(3, 9), [12, 12, 0x31]);
}

#[test]
fn the_verilog_states_each_width() {
    let v = Widen::lowered("widen").verilog();
    for want in [
        "sum <= {{4{1'b0}}, (a + b)};",
        "inv <= {{4{1'b0}}, (~a)};",
        "cat <= {a, {{3{1'b0}}, (a < b)}};",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn the_vhdl_states_each_width() {
    let v = Widen::lowered("widen").vhdl();
    for want in [
        "sum <= resize((a + b), 8);",
        "inv <= resize((not a), 8);",
        "cat <= unsigned'(a & unsigned'(to_unsigned(0, 3) & tobit((a < b))));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
