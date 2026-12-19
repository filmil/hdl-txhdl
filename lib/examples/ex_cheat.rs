// SPDX-License-Identifier: Apache-2.0
//! The cheat sheet's design: a counter that ticks an output once per
//! eight cycles while enabled. Small enough to show whole, and it
//! shows everything: a unit with a register, a wait, a read, a
//! predicated drive, an output, a lowering and a waveform.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    set_reset, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

// begin{unit}
#[derive(Trace, Default)]
pub struct Counter {
    pub n: Reg<U<3>>,
}

#[lower]
impl Unit for Counter {
    async fn run(&mut self, enable: In<Bit>, tick: Out<Bit>) {
        loop {
            DefaultClock::rising().await; // wait, then read
            with!(self <= { enable.get() ? n: self.n + 1 });
            tick.set(self.n == 7);
        }
    }
}
// end{unit}

// begin{main}
/// The counter's run for `--lean-replay`: the run of `main`, enabled
/// for ten edges and then not, with a reset on the fifth, and the count
/// after every edge. It prints the counter's Lean model with the run
/// replayed in it (issue 2105).
fn lean_replay_run() {
    let (en_out, enable) = signal::<Bit, DefaultClock>();
    let (tick_out, tick) = signal::<Bit, DefaultClock>();
    let mut counter = Counter::default();
    let n = counter.n;
    let init = vec![("n", n.get().raw())];
    let mut sim = Running::new(counter.run(enable, tick_out));
    let mut cycles = Vec::new();
    for c in 0..12 {
        let (en, reset) = (c < 10, c == 4);
        set_reset(reset);
        en_out.set(Bit::from_bool(en));
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![("enable", u128::from(en))],
            reset,
            state: vec![("n", n.get().raw())],
            words: vec![],
            outputs: vec![("tick", u128::from(tick.get().to_bool()))],
        });
    }
    set_reset(false);
    stop();
    let net = Counter::lowered("counter");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    // With --lean-replay, the counter's Lean model and a run replayed
    // in it (issue 2105).
    if std::env::args().any(|a| a == "--lean-replay") {
        lean_replay_run();
        return;
    }
    let (en_out, enable) = signal::<Bit, DefaultClock>();
    let (tick_out, tick) = signal::<Bit, DefaultClock>();
    let mut counter = Counter::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("enable", &enable);
        w.add("counter", &counter);
        w.add("tick", &tick);
        w.start();
    }
    let mut sim = Running::new(counter.run(enable, tick_out));
    for c in 0..12 {
        en_out.set(c < 10);
        sim.cycle();
    }
    stop();
    print!("{}", Counter::verilog("counter"));
    txhdl::netlist::write_vhdl_from_env(&Counter::lowered("counter"));
}
// end{main}
