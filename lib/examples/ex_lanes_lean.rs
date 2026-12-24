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
//! reads it. The plain input `x` is the value set before the edge; the
//! register `got` and the plain output `y`, which only this rising-edge
//! process drives, are read after the cycle. A channel's inputs, the
//! head of the buffer on the receiving side and the room on the sending
//! side, are levels, the channel's state as the edge before left it, so
//! their probes are read before the edge. What the lane drives on a
//! channel, the sender's `valid` and data and the receiver's `ready`,
//! are pulses of the step they are asserted in, so they are read from
//! the trace kept in memory, `trace::keep`, at the step of the rising
//! edge itself, where a waveform samples them. A sender's data is
//! compared only where its recorded `valid` is high, as the testbench
//! compares it, and the run is checked to reach what it is for: a
//! sender that meets a low `ready`, and offers on some edges and not on
//! others.
#[path = "ex_lanes.rs"]
#[allow(dead_code)]
mod lanes;

use lanes::{Lane, Lanes};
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

/// The run for `--top`: the three lanes in their ring, as `ex_lanes` runs
/// them, replayed in the model of `Lanes<3>`, whose channels are the
/// ring's. A ring's channels are made inside the unit's `run`, so no run
/// sees them, and the replay compares the parent's ports and each lane's
/// register by its path, `lanes_0.got`; the ring is shown by what the
/// lanes receive through it. Lane `k` is given `10k + t` at edge `t`, so
/// that the lanes' inputs differ from each other and from edge to edge,
/// and what a lane gets through the ring is its left neighbour's input
/// two edges earlier.
fn top_replay() {
    let (x0_out, x0) = signal::<U<8>, DefaultClock>();
    let (x1_out, x1) = signal::<U<8>, DefaultClock>();
    let (x2_out, x2) = signal::<U<8>, DefaultClock>();
    let (y0_out, y0) = signal::<U<8>, DefaultClock>();
    let (y1_out, y1) = signal::<U<8>, DefaultClock>();
    let (y2_out, y2) = signal::<U<8>, DefaultClock>();
    let mut unit = Lanes::<3>::default();
    let gots = [unit.lanes[0].got, unit.lanes[1].got, unit.lanes[2].got];
    let init: Vec<(&'static str, u128)> = vec![
        ("lanes_0.got", gots[0].get().raw()),
        ("lanes_1.got", gots[1].get().raw()),
        ("lanes_2.got", gots[2].get().raw()),
    ];
    let drive = [x0_out, x1_out, x2_out];
    let ys = [y0, y1, y2];
    let mut sim =
        Running::new(unit.run([x0, x1, x2], [y0_out, y1_out, y2_out]));
    let (xn, yn) = (["xs_0", "xs_1", "xs_2"], ["ys_0", "ys_1", "ys_2"]);
    let gn = ["lanes_0.got", "lanes_1.got", "lanes_2.got"];
    let mut cycles = Vec::new();
    for t in 0..10u128 {
        let mut inputs = Vec::new();
        for (k, d) in drive.iter().enumerate() {
            let v = 10 * k as u128 + t;
            d.set(U::<8>::from(v as u8));
            inputs.push((xn[k], v));
        }
        sim.cycle();
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: (0..3).map(|k| (gn[k], gots[k].get().raw())).collect(),
            words: vec![],
            outputs: (0..3).map(|k| (yn[k], ys[k].get().raw())).collect(),
        });
    }
    stop();
    // The run reaches what each planted copy of the model changes: the
    // lanes' inputs differ from one another, so a lane that takes its
    // data from the wrong channel gets another lane's value; and what a
    // lane receives moves on consecutive edges, with a take and an offer
    // on one edge, so a channel that places an offer before the take has
    // freed the head, or loses it, shows in `got`.
    let of = |n: &str, f: fn(&Cycle) -> &Vec<(&'static str, u128)>| {
        cycles
            .iter()
            .map(|c| f(c).iter().find(|(m, _)| *m == n).unwrap().1)
            .collect::<Vec<u128>>()
    };
    for t in 0..cycles.len() {
        let xs: Vec<u128> =
            xn.iter().map(|n| of(n, |c| &c.inputs)[t]).collect();
        assert!(
            xs[0] != xs[1] && xs[1] != xs[2] && xs[0] != xs[2],
            "the lanes' inputs do not differ at edge {t}"
        );
    }
    for n in gn {
        let g = of(n, |c| &c.state);
        assert!(
            g.windows(2).filter(|w| w[0] != w[1]).count() >= 5,
            "`{n}` does not move on consecutive edges: {g:?}"
        );
    }
    let net = Lanes::<3>::lowered("lanes");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

/// With `--verilog`, the netlist of `Lanes<3>` as the writer prints it,
/// which holds the channel module as the writer writes it: the text
/// `//tools/netlist_lean` holds to the model of the channel (issue 2112).
fn main() {
    if std::env::args().any(|a| a == "--verilog") {
        print!("{}", Lanes::<3>::lowered("lanes").verilog());
        return;
    }
    if std::env::args().any(|a| a == "--top") {
        top_replay();
        return;
    }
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
    // The run reaches what it is for, or the replay would not show it.
    let of = |n: &str| -> Vec<u128> {
        cycles
            .iter()
            .map(|c| {
                c.inputs
                    .iter()
                    .chain(&c.outputs)
                    .find(|(m, _)| *m == n)
                    .unwrap()
                    .1
            })
            .collect()
    };
    assert!(
        of("right_ready").contains(&0),
        "the sender never meets a low ready"
    );
    let offers = of("right_valid");
    assert!(
        offers.contains(&1) && offers.contains(&0),
        "the sender always or never offers"
    );
    assert!(of("left_ready").contains(&1), "the lane never takes");
    let net = Lane::lowered("lane");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
