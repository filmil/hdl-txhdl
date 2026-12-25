// SPDX-License-Identifier: Apache-2.0
//! `ex_if`'s `Pulser` replayed in its Lean model (issue 2112). Its body
//! is an `if` of three arms and an else (`else_if`), whose second arm is
//! taken when the unit is not busy (`cond_not`). The example is included
//! unchanged as a module.
//!
//! The run asserts that every arm is taken, the second with `go` and
//! without, and that there are edges where two arms' conditions hold at
//! once and the later arm would have done something else: a reset while
//! idle with `go` high, a reset while busy with the count at one, and an
//! idle edge with the count left at one. Those are what tell a chain that
//! takes the first from one that does not. It also asserts a run of
//! length nought, whose count goes down past nought.
#[path = "ex_if.rs"]
#[allow(dead_code)]
mod if_ex;

use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{chan, now, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// Reset, `go` and the length, an edge each: a reset with `go` high, a
/// run of three, an idle edge with the count left at one, a run of two
/// while `go` stays high, a reset in the middle of a run of four, one
/// where a run of one would end, and the start of a run of nought.
const SCRIPT: [(bool, bool, u8); 21] = [
    (true, true, 3),
    (false, true, 3),
    (false, false, 3),
    (false, false, 3),
    (false, false, 3),
    (false, false, 3),
    (false, true, 2),
    (false, true, 2),
    (false, true, 2),
    (false, true, 4),
    (false, false, 4),
    (true, false, 4),
    (false, false, 4),
    (false, true, 1),
    (false, false, 1),
    (false, false, 1),
    (false, true, 1),
    (true, false, 1),
    (false, true, 0),
    (false, false, 0),
    (false, false, 0),
];

fn main() {
    let (rst_out, rst) = signal::<Bit, DefaultClock>();
    let (go_out, go) = signal::<Bit, DefaultClock>();
    let (len_out, len) = signal::<U<4>, DefaultClock>();
    let (active_out, active) = signal::<Bit, DefaultClock>();
    let (done_tx, done_rx) = chan::<U<4>, DefaultClock>();
    let dp = collect("done", &done_rx);
    let kept = keep(collect("done", &done_rx));
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut pulser = if_ex::Pulser::default();
    let (count, busy, runs) = (pulser.count, pulser.busy, pulser.runs);
    let state = || {
        vec![
            ("count", count.get().raw()),
            ("busy", u128::from(busy.get().to_bool())),
            ("runs", runs.get().raw()),
        ]
    };
    let init = state();
    let mut sim =
        Running::new(pulser.run((rst, go, len), (active_out, done_tx)));
    let mut cycles = Vec::new();
    let mut arms = [false; 5];
    let (mut reset_over_go, mut idle_over_last) = (false, false);
    let (mut reset_over_last, mut below_nought) = (false, false);
    for (r, g, l) in SCRIPT {
        rst_out.set(r);
        go_out.set(g);
        len_out.set(U::from(l));
        let _ = done_rx.recv();
        let ready = value(&dp, "done.tx_ready");
        // What the arms' conditions read: the registers before the edge.
        let (idle, last) = (!busy.get().to_bool(), count.get().raw() == 1);
        let arm = match () {
            _ if r => 0,
            _ if idle && g => 1,
            _ if idle => 2,
            _ if last => 3,
            _ => 4,
        };
        arms[arm] = true;
        reset_over_go |= r && idle && g && l != 0;
        idle_over_last |= !r && idle && last;
        reset_over_last |= r && !idle && last;
        below_nought |= !r && !idle && count.get().raw() == 0;
        let edge = now();
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![
                ("rst", u128::from(r)),
                ("go", u128::from(g)),
                ("len", u128::from(l)),
                ("done_ready", ready),
            ],
            reset: r,
            state: state(),
            words: vec![],
            outputs: vec![
                ("active", u128::from(active.get().to_bool())),
                ("done_data", pulse(edge, "done.tx_data")),
                ("done_valid", pulse(edge, "done.tx_valid")),
            ],
        });
    }
    stop();
    assert_eq!(arms, [true; 5], "every arm, the second with go and without");
    assert!(reset_over_go, "a reset while idle, with go high");
    assert!(idle_over_last, "an idle edge with the count at one");
    assert!(reset_over_last, "a reset while busy, with the count at one");
    assert!(below_nought, "a run of length nought, counted down");
    let net = if_ex::Pulser::lowered("pulser");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
