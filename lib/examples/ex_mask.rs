// SPDX-License-Identifier: Apache-2.0
//! A mask of `i` ones, `(1 << i.raw()) - 1`, and other numbers computed
//! from a shifted one.
//!
//! In Rust `1u128 << i.raw()` is an integer, and so is what is computed
//! from it and numbers. In hardware it needs a width, and none is written.
//! The low bits of a sum, a difference, a product, a complement and a
//! shift to the left are the same at any width, so the netlist computes
//! each at the width of the register it goes into (issue 2159).
//!
//! `i` has four bits, so it passes the end of the registers of eight. Each
//! result is on an output port, so that all are traced and replayed under
//! nvc and Verilator. The run takes every `i`, for a `d` that is odd and
//! for one that is even.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::U;
use txhdl::{lower, with, Trace};

// begin{unit}
/// Masks and their like, each at the width of its register.
#[derive(Trace, Default)]
pub struct Mask {
    /// The mask, in eight bits and in twenty.
    pub mask: Reg<U<8>>,
    pub wide: Reg<U<20>>,
    /// All but one bit, and the bit two places on.
    pub inverse: Reg<U<20>>,
    pub twice: Reg<U<20>>,
    /// A difference that borrows in eight bits, and a product.
    pub less: Reg<U<8>>,
    pub times: Reg<U<8>>,
    /// The mask or an integer of four bits.
    pub pick: Reg<U<20>>,
    /// The low bits of `d`, and `d` with one bit added.
    pub low: Reg<U<8>>,
    pub sum: Reg<U<8>>,
    /// The mask, taken only where `d` is odd.
    pub kept: Reg<U<8>>,
}

#[lower]
impl Unit for Mask {
    async fn run(
        &mut self,
        (d, i): (In<U<8>>, In<U<4>>),
        (
            q_mask,
            q_wide,
            q_inverse,
            q_twice,
            q_less,
            q_times,
            q_pick,
            q_low,
            q_sum,
            q_kept,
        ): (
            Out<U<8>>,
            Out<U<20>>,
            Out<U<20>>,
            Out<U<20>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<20>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let n = i.get();
            let odd = x.bit(0);
            with!(self <= {
                mask: (1u128 << n.raw()) - 1,
                wide: (1u128 << n.raw()) - 1,
                inverse: !(1u128 << n.raw()),
                twice: (1u128 << n.raw()) << 2,
                less: ((1u128 << n.raw()) + 256) - 9,
                times: (3u128 << n.raw()) * 5,
                pick: if odd.to_bool() {
                    n.raw()
                } else {
                    (1u128 << n.raw()) - 1
                },
                low: x.raw() & ((1u128 << n.raw()) - 1),
                sum: x + (1u128 << n.raw()),
                odd ? kept: (1u128 << n.raw()) - 1,
            });
            q_mask.set(self.mask.get());
            q_wide.set(self.wide.get());
            q_inverse.set(self.inverse.get());
            q_twice.set(self.twice.get());
            q_less.set(self.less.get());
            q_times.set(self.times.get());
            q_pick.set(self.pick.get());
            q_low.set(self.low.get());
            q_sum.set(self.sum.get());
            q_kept.set(self.kept.get());
        }
    }
}
// end{unit}

fn main() {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (i_out, i) = signal::<U<4>, DefaultClock>();
    let (mask_o, q_mask) = signal::<U<8>, DefaultClock>();
    let (wide_o, q_wide) = signal::<U<20>, DefaultClock>();
    let (inverse_o, q_inverse) = signal::<U<20>, DefaultClock>();
    let (twice_o, q_twice) = signal::<U<20>, DefaultClock>();
    let (less_o, q_less) = signal::<U<8>, DefaultClock>();
    let (times_o, q_times) = signal::<U<8>, DefaultClock>();
    let (pick_o, q_pick) = signal::<U<20>, DefaultClock>();
    let (low_o, q_low) = signal::<U<8>, DefaultClock>();
    let (sum_o, q_sum) = signal::<U<8>, DefaultClock>();
    let (kept_o, q_kept) = signal::<U<8>, DefaultClock>();
    let mut unit = Mask::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("d", &d);
        w.add("i", &i);
        w.add("mask", &unit);
        w.add("q_mask", &q_mask);
        w.add("q_wide", &q_wide);
        w.add("q_inverse", &q_inverse);
        w.add("q_twice", &q_twice);
        w.add("q_less", &q_less);
        w.add("q_times", &q_times);
        w.add("q_pick", &q_pick);
        w.add("q_low", &q_low);
        w.add("q_sum", &q_sum);
        w.add("q_kept", &q_kept);
        w.start();
    }
    let outs = (
        mask_o, wide_o, inverse_o, twice_o, less_o, times_o, pick_o, low_o,
        sum_o, kept_o,
    );
    let mut sim = Running::new(unit.run((d, i), outs));
    println!(" i   d  mask      wide  low  kept");
    let mut held = 0;
    for x in [0x5bu8, 0xa4] {
        for n in 0..16u8 {
            d_out.set(U::from(x));
            i_out.set(U::from(n));
            // Registered at the next edge, and on the outputs the edge after.
            sim.cycle();
            sim.cycle();
            let ones = (1u128 << n) - 1;
            println!(
                "{n:2} {x:3x} {:5x} {:9x} {:4x} {:5x}",
                q_mask.get().raw(),
                q_wide.get().raw(),
                q_low.get().raw(),
                q_kept.get().raw()
            );
            assert_eq!(q_mask.get().raw(), ones & 0xff, "`mask` at {n}");
            assert_eq!(q_wide.get().raw(), ones, "`wide` at {n}");
            assert_eq!(q_low.get().raw(), u128::from(x) & ones, "`low` at {n}");
            if x & 1 == 1 {
                held = ones & 0xff;
            }
            assert_eq!(q_kept.get().raw(), held, "`kept` at {n}");
        }
    }
    // One more edge, so that the trace ends after the last value is held.
    sim.cycle();
    stop();
    let net = Mask::lowered("mask");
    txhdl::netlist::write_vhdl_from_env(&net);
    print!("\n{}", net.verilog());
}
