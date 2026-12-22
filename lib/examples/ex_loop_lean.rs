// SPDX-License-Identifier: Apache-2.0
//! `Merge<3>` and `Merge<5>` of `ex_loop` replayed in their Lean models
//! (issue 2112): units with an array of input channels and one output
//! channel, whose unrolled `found` chain starts from `1'b0`
//! (`bitwise_bits`). `ex_loop.rs` is read in unchanged as a module;
//! pass `--5` for `Merge<5>`, otherwise `Merge<3>` runs.
#[path = "ex_loop.rs"]
#[allow(dead_code)]
mod loop_ex;

use loop_ex::Merge;
use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{chan, join2, now, Clock, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

/// The value a probe holds now, as a number.
fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// The edges the sink takes on: pauses early so the output channel
/// fills and `out_ready` drops low.
const TAKE: [bool; 14] = [
    false, false, false, true, true, false, false, true, true, true, false,
    true, true, true,
];

const IN_DATA: [&str; 5] = [
    "ins_0_data",
    "ins_1_data",
    "ins_2_data",
    "ins_3_data",
    "ins_4_data",
];
const IN_VALID: [&str; 5] = [
    "ins_0_valid",
    "ins_1_valid",
    "ins_2_valid",
    "ins_3_valid",
    "ins_4_valid",
];
const IN_READY: [&str; 5] = [
    "ins_0_ready",
    "ins_1_ready",
    "ins_2_ready",
    "ins_3_ready",
    "ins_4_ready",
];

fn replay<const N: usize>(name: &str) {
    let mut txs = Vec::with_capacity(N);
    let mut rxs = Vec::with_capacity(N);
    let mut in_probes = Vec::with_capacity(N);
    let mut kept_probes = Vec::new();
    for i in 0..N {
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let tag = format!("ins_{i}");
        in_probes.push(collect(&tag, &tx));
        kept_probes.extend(collect(&tag, &tx));
        txs.push(tx);
        rxs.push(rx);
    }
    let ins: [_; N] = rxs.try_into().ok().expect("N input channels");
    let (out_tx, out_rx) = chan::<U<8>, DefaultClock>();
    let out_probes = collect("out", &out_rx);
    kept_probes.extend(collect("out", &out_rx));
    let kept = keep(kept_probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };

    let mut unit = Merge::<N>::default();
    let count = unit.count;
    let init = vec![("count", count.get().raw())];

    let sources = async move {
        for k in 0..TAKE.len() {
            DefaultClock::rising().await;
            for (i, tx) in txs.iter().enumerate() {
                if (k == i || k == i + 1) && tx.ready().to_bool() {
                    tx.send(U::<8>::from((10 * i + k) as u8));
                }
            }
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let sink = async move {
        for t in TAKE {
            DefaultClock::rising().await;
            let _ = out_rx.recv_if(Bit::from_bool(t));
        }
        loop {
            DefaultClock::rising().await;
        }
    };

    let run = unit.run(ins, out_tx);
    let mut sim = Running::new(join2(run, join2(sources, sink)));
    let mut cycles: Vec<Cycle> = Vec::with_capacity(TAKE.len());
    for _ in 0..TAKE.len() {
        let mut inputs = Vec::with_capacity(2 * N + 1);
        for (i, probes) in in_probes.iter().enumerate() {
            let p_data = format!("ins_{i}.rx_data");
            let p_valid = format!("ins_{i}.rx_valid");
            inputs.push((IN_DATA[i], value(probes, &p_data)));
            inputs.push((IN_VALID[i], value(probes, &p_valid)));
        }
        inputs.push(("out_ready", value(&out_probes, "out.tx_ready")));
        let edge = now();
        sim.cycle();
        let mut outputs = Vec::with_capacity(N + 2);
        for (i, &rn) in IN_READY.iter().enumerate().take(N) {
            let p_ready = format!("ins_{i}.rx_ready");
            outputs.push((rn, pulse(edge, &p_ready)));
        }
        outputs.push(("out_data", pulse(edge, "out.tx_data")));
        outputs.push(("out_valid", pulse(edge, "out.tx_valid")));
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![("count", count.get().raw())],
            words: vec![],
            outputs,
        });
    }
    stop();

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
        of("out_ready").contains(&0),
        "the output channel never met a low ready"
    );
    let offers = of("out_valid");
    assert!(
        offers.contains(&1) && offers.contains(&0),
        "the output always or never offers"
    );
    let active_inputs = (0..N)
        .filter(|i| of(&format!("ins_{i}_ready")).contains(&1))
        .count();
    assert!(active_inputs >= 2, "fewer than two inputs were taken");

    let net = Merge::<N>::lowered(name);
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    if std::env::args().any(|a| a == "--5") {
        replay::<5>("merge5");
    } else {
        replay::<3>("merge");
    }
}
