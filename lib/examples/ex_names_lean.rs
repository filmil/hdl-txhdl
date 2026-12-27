// SPDX-License-Identifier: Apache-2.0
//! The counter of `ex_names` replayed in its Lean model (issue 2112,
//! `slice_operands`). `ex_names.rs` is a listing of the examples
//! document, whose run is shown whole, so the run for the replay lives
//! here: the example is read in as a module, unchanged, and this binary
//! drives its counter for twelve edges, enabled on all but every fourth,
//! with a reset on the seventh, and prints the counter's Lean model with
//! the run replayed in it. The counter's `odd` output is a bit of a wire
//! read through a slice, which is what the replay holds the model to.
#[path = "ex_names.rs"]
#[allow(dead_code)]
mod names;

use names::Counter;
use txhdl::comp::trace::stop;
use txhdl::comp::{set_reset, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn main() {
    let (go_out, go) = signal::<Bit, DefaultClock>();
    let (step_out, step) = signal::<U<4>, DefaultClock>();
    let (sum_out, sum) = signal::<U<8>, DefaultClock>();
    let (odd_out, odd) = signal::<Bit, DefaultClock>();
    let mut counter = Counter::default();
    let (count, last) = (counter.count, counter.last);
    let init = vec![("count", count.get().raw()), ("last", last.get().raw())];
    let mut sim = Running::new(counter.run((go, step), (sum_out, odd_out)));
    let mut cycles = Vec::new();
    for c in 0..12u32 {
        let (en, st, reset) = (c % 4 != 3, c % 5, c == 6);
        set_reset(reset);
        go_out.set(Bit::from_bool(en));
        step_out.set(U::<4>::from(st as u8));
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![("go", u128::from(en)), ("step", u128::from(st))],
            reset,
            state: vec![
                ("count", count.get().raw()),
                ("last", last.get().raw()),
            ],
            words: vec![],
            outputs: vec![
                ("sum", sum.get().raw()),
                ("odd", u128::from(odd.get().to_bool())),
            ],
        });
    }
    set_reset(false);
    stop();
    let net = Counter::lowered("names");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
