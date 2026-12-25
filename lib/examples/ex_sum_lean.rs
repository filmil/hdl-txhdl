// SPDX-License-Identifier: Apache-2.0
//! The units admitted by `arith_nested`, a sum inside a sum, and by
//! `arith_not`, `~` in one (issue 2112): `ex_tie`'s `Acc`, replayed
//! alone, with its step and its enable driven by the bench and not tied;
//! `Stepped`, which holds an `Acc` and ties both, replayed with it; and
//! `ex_arith`'s `Arith`, which negates. Each example is included unchanged
//! as a module; pass `--acc`, `--stepped` or `--arith`.
//!
//! The runs assert that they have edges where a sum passes 255 and is
//! cut, edges without `Acc`'s enable, where the total stays, edges where
//! the tied step moves the total, and edges where `Arith`'s difference is
//! below nought.
#[path = "ex_arith.rs"]
#[allow(dead_code)]
mod arith_ex;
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

/// `Stepped` with the `Acc` in it: the total is compared by its path,
/// `acc.total`, and the step of three and the enable are in the model of
/// the parent alone.
fn replay_stepped() {
    let (x_out, x) = signal::<U<8>, DefaultClock>();
    let (y_out, y) = signal::<U<8>, DefaultClock>();
    let mut top = tie_ex::Stepped::default();
    let total = top.acc.total;
    let init = vec![("acc.total", total.get().raw())];
    let mut sim = Running::new(top.run(x, y_out));
    let mut cycles = Vec::new();
    let (mut stepped, mut cut) = (false, false);
    for v in [10u8, 0, 100, 139, 0, 200, 47, 5] {
        x_out.set(U::from(v));
        let was = total.get().raw();
        sim.cycle();
        let now = total.get().raw();
        // The state compared after this edge has the step in it.
        stepped |= now != (was + u128::from(v)) % 256;
        cut |= now < was;
        cycles.push(Cycle {
            inputs: vec![("x", u128::from(v))],
            reset: false,
            state: vec![("acc.total", now)],
            words: vec![],
            outputs: vec![("y", y.get().raw())],
        });
    }
    stop();
    assert!(stepped, "an edge whose total the tied step moves");
    assert!(cut, "an edge where the sum passes 255");
    let net = tie_ex::Stepped::lowered("stepped");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

/// `ex_arith`'s operands and more, an edge each; the divisor is never
/// nought, where the Verilog's remainder is `x`.
fn replay_arith() {
    let (a_out, a) = signal::<U<8>, DefaultClock>();
    let (b_out, b) = signal::<U<8>, DefaultClock>();
    let (p_out, p) = signal::<U<8>, DefaultClock>();
    let (r_out, r) = signal::<U<8>, DefaultClock>();
    let (n_out, n) = signal::<U<8>, DefaultClock>();
    let (s_out, s) = signal::<U<8>, DefaultClock>();
    let mut unit = arith_ex::Arith::default();
    let (prod, rest) = (unit.prod, unit.rest);
    let (neg, sum) = (unit.neg, unit.sum);
    let state = || {
        vec![
            ("prod", prod.get().raw()),
            ("rest", rest.get().raw()),
            ("neg", neg.get().raw()),
            ("sum", sum.get().raw()),
        ]
    };
    let init = state();
    let mut sim = Running::new(unit.run((a, b), (p_out, r_out, n_out, s_out)));
    let mut cycles = Vec::new();
    let (mut wraps, mut fits) = (false, false);
    for (x, y) in [
        (7u8, 3u8),
        (1, 1),
        (200, 3),
        (16, 16),
        (255, 255),
        (0, 9),
        (128, 2),
        (99, 250),
    ] {
        a_out.set(U::from(x));
        b_out.set(U::from(y));
        // `x + (~y + 1)` before it is cut to eight bits: past 255 when
        // `x` is no less than `y`.
        let whole = u32::from(x) + u32::from((!y).wrapping_add(1));
        wraps |= whole > 255;
        fits |= whole <= 255;
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![("a", u128::from(x)), ("b", u128::from(y))],
            reset: false,
            state: state(),
            words: vec![],
            outputs: vec![
                ("p", p.get().raw()),
                ("r", r.get().raw()),
                ("n", n.get().raw()),
                ("s", s.get().raw()),
            ],
        });
    }
    stop();
    assert!(wraps, "a difference whose sum passes 255");
    assert!(fits, "a difference below nought, whose sum does not");
    let net = arith_ex::Arith::lowered("arith");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--acc") {
        replay_acc();
    } else if args.iter().any(|a| a == "--stepped") {
        replay_stepped();
    } else if args.iter().any(|a| a == "--arith") {
        replay_arith();
    } else {
        panic!("expected --acc, --stepped or --arith");
    }
}
