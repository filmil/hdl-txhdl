// SPDX-License-Identifier: Apache-2.0
//! Numbers of thirty-two bits and more in registers that are wider still.
//!
//! Verilog reads a decimal without a width as a signed number of
//! thirty-two bits. `4294967295` is then minus one, and a register of
//! forty bits would take its sign: forty ones, where the Rust run has
//! thirty-two. So the netlist writes a number of 2^31 or more with the
//! bits it needs, `32'hffffffff`, which is unsigned and is widened with
//! zeros (issue 2307).
//!
//! The numbers are here alone, as the arms of a choice, in a sum and on
//! an output. What is added to a choice of numbers depends on their width,
//! so there they have one, `U::<40>::from(..)` (issue 2310). Each result
//! is on an output port, so that all are traced and replayed under nvc and
//! Verilator.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

// begin{unit}
/// Large numbers, each in a register of forty bits.
#[derive(Trace, Default)]
pub struct BigConst {
    /// The input, an edge late.
    pub was: Reg<Bit>,
    /// A number alone, taken where the input is one.
    pub plain: Reg<U<40>>,
    /// A number as an arm of a choice, and one added to that.
    pub pick: Reg<U<40>>,
    pub sum: Reg<U<40>>,
    /// Both arms are large, and one needs all forty bits.
    pub wide: Reg<U<40>>,
}

#[lower]
impl Unit for BigConst {
    async fn run(
        &mut self,
        s: In<Bit>,
        (q_plain, q_pick, q_sum, q_wide, q_top): (
            Out<U<40>>,
            Out<U<40>>,
            Out<U<40>>,
            Out<U<40>>,
            Out<U<40>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let c = s.get();
            with!(self <= {
                was: c,
                c ? plain: 0xffff_ffffu64,
                pick: mux(c, 0xffff_ffffu64, 1),
                sum: mux(c, U::<40>::from(0xffff_ffffu64), U::from(1u8)) + 1,
                wide: mux(c, 0xab_cdef_0123u64, 0xffff_ffff),
            });
            q_plain.set(self.plain.get());
            q_pick.set(self.pick.get());
            q_sum.set(self.sum.get());
            q_wide.set(self.wide.get());
            q_top.set(mux(self.was.get(), 0x8000_0000u64, 0));
        }
    }
}
// end{unit}

fn main() {
    let (s_out, s) = signal::<Bit, DefaultClock>();
    let (plain_o, q_plain) = signal::<U<40>, DefaultClock>();
    let (pick_o, q_pick) = signal::<U<40>, DefaultClock>();
    let (sum_o, q_sum) = signal::<U<40>, DefaultClock>();
    let (wide_o, q_wide) = signal::<U<40>, DefaultClock>();
    let (top_o, q_top) = signal::<U<40>, DefaultClock>();
    let mut unit = BigConst::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("s", &s);
        w.add("big_const", &unit);
        w.add("q_plain", &q_plain);
        w.add("q_pick", &q_pick);
        w.add("q_sum", &q_sum);
        w.add("q_wide", &q_wide);
        w.add("q_top", &q_top);
        w.start();
    }
    let outs = (plain_o, pick_o, sum_o, wide_o, top_o);
    let mut sim = Running::new(unit.run(s, outs));
    println!("s       plain        pick         sum        wide         top");
    let ports = [&q_plain, &q_pick, &q_sum, &q_wide, &q_top];
    let mut plain = 0;
    for one in [false, true, false, true, true] {
        s_out.set(Bit::from(one));
        // Registered at the next edge, and on the outputs the edge after.
        sim.cycle();
        sim.cycle();
        let of = |a: u128, b: u128| if one { a } else { b };
        plain = of(0xffff_ffff, plain);
        let want = [
            plain,
            of(0xffff_ffff, 1),
            of(0x1_0000_0000, 2),
            of(0xab_cdef_0123, 0xffff_ffff),
            of(0x8000_0000, 0),
        ];
        let got = ports.map(|q| q.get().raw());
        print!("{}", u8::from(one));
        got.iter().for_each(|v| print!(" {v:>11x}"));
        println!();
        assert_eq!(got, want);
    }
    // One more edge, so that the trace ends after the last value is held.
    sim.cycle();
    stop();
    let net = BigConst::lowered("big_const");
    txhdl::netlist::write_vhdl_from_env(&net);
    print!("\n{}", net.verilog());
}
