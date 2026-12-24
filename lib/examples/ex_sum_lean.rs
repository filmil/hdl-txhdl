// SPDX-License-Identifier: Apache-2.0
//! The unit admitted by `arith_nested` (issue 2112), a sum inside a sum:
//! `ex_tie`'s `Acc`, replayed alone, with its step and its enable driven
//! by the bench and not tied. The example is included unchanged as a
//! module; pass `--acc`.
//!
//! The run asserts that it has edges where the sum passes 255 and is cut,
//! and edges without the enable, where the total stays.
#[path = "ex_tie.rs"]
#[allow(dead_code)]
mod tie_ex;

use txhdl::comp::trace::stop;
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn replay_acc() {
    let (x_out, x) = signal::<U<8>, DefaultClock>();
    let (step_out, step) = signal::<U<8>, DefaultClock>();
    let (en_out, en) = signal::<Bit, DefaultClock>();
    let (y_out, y) = signal::<U<8>, DefaultClock>();
    let mut acc = tie_ex::Acc::default();
    let total = acc.total;
    let init = vec![("total", total.get().raw())];
    let mut sim = Running::new(acc.run(tie_ex::AccIn { x, step, en }, y_out));
    let mut cycles = Vec::new();
    let (mut cut, mut held) = (false, false);
    // The input, the step and the enable, an edge each.
    for (v, s, e) in [
        (10u8, 3u8, true),
        (100, 7, true),
        (50, 50, false),
        (120, 40, true),
        (1, 254, true),
        (200, 100, true),
        (9, 1, false),
        (0, 1, true),
    ] {
        x_out.set(U::from(v));
        step_out.set(U::from(s));
        en_out.set(e);
        let was = total.get().raw();
        cut |= e && was + u128::from(v) + u128::from(s) > 255;
        held |= !e && v != 0;
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![
                ("x", u128::from(v)),
                ("step", u128::from(s)),
                ("en", u128::from(e)),
            ],
            reset: false,
            state: vec![("total", total.get().raw())],
            words: vec![],
            outputs: vec![("y", y.get().raw())],
        });
    }
    stop();
    assert!(cut, "an edge where the sum passes 255");
    assert!(held, "an edge without the enable");
    let net = tie_ex::Acc::lowered("stepped_acc");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--acc") {
        replay_acc();
    } else {
        panic!("expected --acc");
    }
}
