// SPDX-License-Identifier: Apache-2.0
//! A bit chosen by a value that can pass the end of the value it is
//! chosen from (issues 2162 and 2172).
//!
//! `x` has six bits and `i` three, so `i` runs from nought to seven and
//! places six and seven are past the end of `x`. The Rust run gives
//! nought for those, and the netlist must give the same: a Verilog
//! simulator with four states gives `x` for a select past the end, and
//! VHDL checks the index, so nvc stops the simulation. Verilator has two
//! states and reads such a select as nought, so it is nvc's check that
//! fails without the fix. The lowering chooses the bit from `x` extended
//! by noughts to the eight places `i` can name, a wire, so that the
//! select is always inside it. `y` has eight bits, which `i` names
//! exactly, and has no wire.
//!
//! Both bits are on output ports, so that both are traced and replayed
//! under nvc and Verilator. The run takes every place of `i` in turn,
//! twice: once with every bit of `x` set, so that a bit past the end is
//! the only nought, and once with bits of both kinds in `x`, so that a
//! bit read from the wrong place, or an `x` that is ignored, shows.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

// begin{unit}
/// A bit of a value of six bits and a bit of one of eight, each chosen by
/// the same three-bit place.
#[derive(Trace, Default)]
pub struct IndexPast {
    /// The bit of `x`, where the place can be past its end.
    pub short: Reg<Bit>,
    /// The bit of `y`, where it cannot.
    pub whole: Reg<Bit>,
}

#[lower]
impl Unit for IndexPast {
    async fn run(
        &mut self,
        (x, y, i): (In<U<6>>, In<U<8>>, In<U<3>>),
        (qs, qw): (Out<Bit>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                short: x.get().bit(i.get().raw() as usize),
                whole: y.get().bit(i.get().raw() as usize),
            });
            qs.set(self.short.get());
            qw.set(self.whole.get());
        }
    }
}
// end{unit}

/// The values of `x`: every bit set, so that a bit past the end is the
/// only nought, and bits of both kinds that are not the same read from
/// either end.
const XS: [u8; 2] = [0x3f, 0x2c];
/// Bits of both kinds that are not the same read from either end, so that
/// a bit chosen from the wrong place shows.
const Y: u8 = 0xb4;

fn main() {
    let (x_out, x_in) = signal::<U<6>, DefaultClock>();
    let (y_out, y_in) = signal::<U<8>, DefaultClock>();
    let (i_out, i_in) = signal::<U<3>, DefaultClock>();
    let (qs_out, qs) = signal::<Bit, DefaultClock>();
    let (qw_out, qw) = signal::<Bit, DefaultClock>();
    let mut unit = IndexPast::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("x", &x_in);
        w.add("y", &y_in);
        w.add("i", &i_in);
        w.add("index_past", &unit);
        w.add("qs", &qs);
        w.add("qw", &qw);
        w.start();
    }
    let mut sim = Running::new(unit.run((x_in, y_in, i_in), (qs_out, qw_out)));
    y_out.set(U::from(Y));
    for x in XS {
        x_out.set(U::from(x));
        println!("x = {x:06b}, y = {Y:08b}");
        for k in 0..8u8 {
            i_out.set(U::from(k));
            // The bits are registered at the next edge, and are on the
            // outputs the edge after.
            sim.cycle();
            sim.cycle();
            let (s, h) = (qs.get().to_bool(), qw.get().to_bool());
            println!(
                "i = {k}: x[i] = {}{}, y[i] = {}",
                u8::from(s),
                if k >= 6 { " (past the end)" } else { "" },
                u8::from(h)
            );
            assert_eq!(s, k < 6 && (x >> k) & 1 == 1, "x[{k}] of {x:06b}");
            assert_eq!(h, (Y >> k) & 1 == 1, "y[{k}]");
        }
    }
    // One more edge, so that the trace ends after the last place is held.
    sim.cycle();
    stop();
    let net = IndexPast::lowered("index_past");
    txhdl::netlist::write_vhdl_from_env(&net);
    print!("\n{}", net.verilog());
}
