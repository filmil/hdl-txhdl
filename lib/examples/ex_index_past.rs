// SPDX-License-Identifier: Apache-2.0
//! A bit chosen by a value that can pass the end of the value it is
//! chosen from (issues 2162 and 2172).
//!
//! `x` has six bits and `i` three, so `i` runs from nought to seven and
//! places six and seven are past the end of `x`. The Rust run gives
//! nought for those, and the netlist must give the same: Verilog would
//! give `x` for a select past the end, and VHDL would stop the
//! simulation. The lowering chooses the bit from `x` extended by noughts
//! to the eight places `i` can name, a wire, so that the select is
//! always inside it. `y` has eight bits, which
//! `i` names exactly, and has no wire.
//!
//! The run takes every place of `i` in turn, and is checked against the
//! netlist under nvc and Verilator.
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
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                short: x.get().bit(i.get().raw() as usize),
                whole: y.get().bit(i.get().raw() as usize),
            });
            q.set(self.short.get());
        }
    }
}
// end{unit}

/// Every bit of `x` set, so that a bit past its end is the only nought.
const X: u8 = 0x3f;
/// Bits of both kinds, so that a bit chosen from the wrong place shows.
const Y: u8 = 0xa5;

fn main() {
    let (x_out, x_in) = signal::<U<6>, DefaultClock>();
    let (y_out, y_in) = signal::<U<8>, DefaultClock>();
    let (i_out, i_in) = signal::<U<3>, DefaultClock>();
    let (q_out, q) = signal::<Bit, DefaultClock>();
    let mut unit = IndexPast::default();
    let (short, whole) = (unit.short, unit.whole);
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("x", &x_in);
        w.add("y", &y_in);
        w.add("i", &i_in);
        w.add("index_past", &unit);
        w.add("q", &q);
        w.start();
    }
    let mut sim = Running::new(unit.run((x_in, y_in, i_in), q_out));
    x_out.set(U::from(X));
    y_out.set(U::from(Y));
    println!("x = {X:06b}, y = {Y:08b}");
    for k in 0..8u8 {
        i_out.set(U::from(k));
        sim.cycle();
        sim.cycle();
        let (s, h) = (short.get().to_bool(), whole.get().to_bool());
        println!(
            "i = {k}: x[i] = {}{}, y[i] = {}",
            u8::from(s),
            if k >= 6 { " (past the end)" } else { "" },
            u8::from(h)
        );
        assert_eq!(s, k < 6, "x[{k}]");
        assert_eq!(h, (Y >> k) & 1 == 1, "y[{k}]");
    }
    stop();
    let net = IndexPast::lowered("index_past");
    txhdl::netlist::write_vhdl_from_env(&net);
    print!("\n{}", net.verilog());
}
