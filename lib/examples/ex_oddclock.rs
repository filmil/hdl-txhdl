// SPDX-License-Identifier: Apache-2.0
//! A unit on a clock that rises at odd ticks.
//!
//! `Odd` has period 5 and phase 1: it rises at ticks 1, 6, 11, 16, so
//! every second edge is at an odd tick. The testbench made from the
//! trace once visited the even ticks alone, which is all a design needs
//! whose clocks rise at even ones. Here it then gave the netlist `gain`
//! one edge early at every odd edge, and compared the handshakes at
//! every second edge only (issue 2265). It visits every tick now, where
//! a clock needs it.
//!
//! `gain` changes just before each edge, so a testbench that gives it at
//! the wrong edge shows in the sum.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    chan, join2, now, signal, until, Clock, In, Reg, Running, Rx, Tx, Unit,
};
use txhdl::types::U;
use txhdl::{lower, Trace};

// begin{units}
/// Rises at 1, 6, 11, 16: at an odd tick and an even one in turn.
pub struct Odd;
impl Clock for Odd {
    const NAME: &'static str = "odd";
    const PERIOD: u64 = 5;
    const PHASE: u64 = 1;
}

/// Adds each word it takes, and the gain at that edge, to a sum, and
/// passes the sum on.
#[derive(Trace, Default)]
pub struct Adder {
    pub sum: Reg<U<8>, Odd>,
}

#[lower]
impl Unit for Adder {
    async fn run(
        &mut self,
        (inp, gain): (Rx<U<8>, Odd>, In<U<8>, Odd>),
        out: Tx<U<8>, Odd>,
    ) {
        loop {
            until(Odd::rising, || {
                inp.peek().is_some() && out.ready().to_bool()
            })
            .await;
            let v = inp.recv().unwrap_or_default();
            let next = self.sum.get() + v + gain.get();
            out.send(next);
            self.sum.set(next);
        }
    }
}
// end{units}

/// Offers 1, 2, 3 and so on, whenever the channel can take one.
async fn source(tx: Tx<U<8>, Odd>) {
    let mut n = 1u8;
    loop {
        until(Odd::rising, || tx.ready().to_bool()).await;
        tx.send(n);
        n += 1;
    }
}

/// Takes what comes and says when.
async fn sink(rx: Rx<U<8>, Odd>) {
    loop {
        let v = rx.wait().await;
        println!("t={:>2} took {}", now(), v.raw());
    }
}

fn main() {
    let (inp_tx, inp) = chan::<U<8>, Odd>();
    let (out, out_rx) = chan::<U<8>, Odd>();
    let (gain_o, gain) = signal::<U<8>, Odd>();
    let mut adder = Adder::default();

    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<Odd>();
        wave.add("inp", &inp);
        wave.add("gain", &gain);
        wave.add("out", &out_rx);
        wave.add("adder", &adder);
        wave.start();
    }

    let mut sim = Running::new(join2(
        join2(source(inp_tx), adder.run((inp, gain), out)),
        sink(out_rx),
    ));
    // A gain of 3, 6, 9 and so on, a new one at each edge.
    for tick in 0..46u8 {
        if tick % 5 == 1 {
            gain_o.set((tick / 5 + 1) * 3);
        }
        sim.step();
    }
    stop();
    txhdl::netlist::write_vhdl_from_env(&Adder::lowered("odd_adder"));
}
