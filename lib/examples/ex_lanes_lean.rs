// SPDX-License-Identifier: Apache-2.0
//! The lane of `ex_lanes` replayed in its Lean model (issue 2112): a
//! unit with a channel at each end, whose ports the model holds as their
//! parts, `_data`, `_valid` and `_ready`. `ex_lanes.rs` is read in
//! unchanged as a module; here one lane runs alone between a source,
//! which sends into its left channel on some edges, and a sink, which
//! takes from its right channel on some, so that the right channel fills
//! and the lane's sender meets a low `ready`.
//!
//! Each value is read where the Verilog testbench, `//tools/fst2tb`,
//! reads it, from the run's own trace probes. A plain input is set
//! before the edge, and a register and a plain output are read after
//! it. A channel's inputs, the head of the buffer on the receiving side
//! and the room on the sending side, are the channel's state as the
//! edge before left it, so they are read before the edge. A `valid` and
//! a `ready` are pulses of the step they are asserted in, so they are
//! read from the trace kept in memory, `trace::keep`, at the step of the
//! rising edge itself, where a waveform samples them. A
//! sender's data is compared only where its recorded `valid` is high,
//! as the testbench compares it.
#[path = "ex_lanes.rs"]
#[allow(dead_code)]
mod lanes;

use lanes::Lane;
use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{
    chan, join2, now, signal, Clock, DefaultClock, Running, Unit,
};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

/// The value a probe holds now, as a number.
fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// The edges the source sends on, when there is room, and the edges
/// the sink takes on.
const SEND: [bool; 12] = [
    true, true, false, true, true, true, false, false, true, true, false, true,
];
const TAKE: [bool; 12] = [
    false, false, true, false, false, true, true, true, false, false, true,
    true,
];

fn main() {
    let (x_out, x) = signal::<U<8>, DefaultClock>();
    let (y_out, y) = signal::<U<8>, DefaultClock>();
    let (left_tx, left_rx) = chan::<U<8>, DefaultClock>();
    let (right_tx, right_rx) = chan::<U<8>, DefaultClock>();
    // Both sides of each channel are probed through either end.
    let left = collect("left", &left_tx);
    let right = collect("right", &right_rx);
    let mut probes = collect("left", &left_tx);
    probes.extend(collect("right", &right_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut lane = Lane::default();
    let got = lane.got;
    let init = vec![("got", got.get().raw())];
    let source = async move {
        for (k, s) in SEND.iter().enumerate() {
            DefaultClock::rising().await;
            if *s && left_tx.ready().to_bool() {
                left_tx.send(U::<8>::from(100 + k as u8));
            }
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let sink = async move {
        for t in TAKE {
            DefaultClock::rising().await;
            let _ = right_rx.recv_if(Bit::from_bool(t));
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let run = lane.run((x, left_rx), (y_out, right_tx));
    let mut sim = Running::new(join2(run, join2(source, sink)));
    let mut cycles = Vec::new();
    for k in 0..SEND.len() {
        let v = 10 + k as u128;
        x_out.set(U::<8>::from(v as u8));
        let inputs = vec![
            ("x", v),
            ("left_data", value(&left, "left.rx_data")),
            ("left_valid", value(&left, "left.rx_valid")),
            ("right_ready", value(&right, "right.tx_ready")),
        ];
        // The cycle's first step is its rising edge, where the pulses
        // are read from the trace kept.
        let edge = now();
        sim.cycle();
        let outputs = vec![
            ("y", y.get().raw()),
            ("left_ready", pulse(edge, "left.rx_ready")),
            ("right_data", pulse(edge, "right.tx_data")),
            ("right_valid", pulse(edge, "right.tx_valid")),
        ];
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![("got", got.get().raw())],
            words: vec![],
            outputs,
        });
    }
    stop();
    let net = Lane::lowered("lane");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
