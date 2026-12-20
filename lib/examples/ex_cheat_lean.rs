// SPDX-License-Identifier: Apache-2.0
//! The counter of `ex_cheat` replayed in its Lean model (issue 2105).
//! `ex_cheat.rs` is a listing of the tutorial and of the cheat sheet,
//! whose run is shown whole, so the run for the replay lives here: the
//! example is read in as a module, unchanged, and this binary drives its
//! counter, enabled for ten edges and then not, with a reset on the
//! fifth, and prints the counter's Lean model with the run replayed in
//! it.
#[path = "ex_cheat.rs"]
#[allow(dead_code)]
mod cheat;

use cheat::Counter;
use txhdl::comp::trace::stop;
use txhdl::comp::{set_reset, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::Bit;

fn main() {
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
