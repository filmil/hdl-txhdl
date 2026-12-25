// SPDX-License-Identifier: Apache-2.0
//! A unit's ports as named structs rather than tuples. `Diff` takes
//! the two operands of a subtraction, channels of one type, so a swap
//! of the two in a tuple would compile and be wrong; as fields of a
//! struct each is named where it is declared, where it is passed and
//! where it is read. `Top` takes its operands as a role of an
//! `interface!`, and passes them to `Diff` in a struct literal whose
//! fields are joined by name. The netlist of the top is checked
//! against this run under both simulators, at its ports.
use txhdl::comp::trace::{collect, keep, stop, Probe, Wave};
use txhdl::comp::{
    chan, join2, now, signal, Chan, Clock, DefaultClock, Out, Reg, Running, Rx,
    Tx, Unit,
};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};
use txhdl::{interface, lower, with, Trace};

// begin{unit}
/// The operands of a subtraction.
pub struct DiffIn<const W: usize> {
    pub minuend: Rx<U<W>>,
    pub subtrahend: Rx<U<W>>,
}

/// The difference, and whether the subtraction borrowed.
pub struct DiffOut<const W: usize> {
    pub diff: Tx<U<W>>,
    pub borrow: Out<Bit>,
}

/// Takes one of each operand when both are there and the output has
/// room, and counts the differences it sent.
#[derive(Trace, Default)]
pub struct Diff<const W: usize> {
    pub count: Reg<U<8>>,
}

#[lower]
impl<const W: usize> Unit for Diff<W> {
    async fn run(
        &mut self,
        DiffIn {
            minuend,
            subtrahend,
        }: DiffIn<W>,
        out: DiffOut<W>,
    ) {
        loop {
            DefaultClock::rising().await;
            let fire = out.diff.ready()
                & minuend.peek().is_some()
                & subtrahend.peek().is_some();
            let a = minuend.recv_if(fire).unwrap_or_default();
            let b = subtrahend.recv_if(fire).unwrap_or_default();
            with!(self <= { fire ? count: self.count + 1 });
            if fire.to_bool() {
                out.diff.send(a - b);
            }
            out.borrow.set(fire & (b > a));
        }
    }
}

interface! {
    Operands {
        minuend: Chan<U<8>>,
        subtrahend: Chan<U<8>>,
    }
    role Source { out minuend, out subtrahend }
    role Sink { in minuend, in subtrahend }
}

/// The operands come in as the sink of an interface, and go to the
/// child by name.
#[derive(Trace, Default)]
pub struct Top {
    pub diff: Diff<8>,
}

#[lower]
impl Unit for Top {
    async fn run(&mut self, inp: Sink, out: DiffOut<8>) {
        self.diff
            .run(
                DiffIn {
                    subtrahend: inp.subtrahend,
                    minuend: inp.minuend,
                },
                out,
            )
            .await;
    }
}
// end{unit}

/// The subtractions of the run: a minuend and a subtrahend.
const PAIRS: [(u8, u8); 6] =
    [(9, 4), (3, 7), (200, 56), (0, 1), (15, 15), (128, 1)];

/// The value a probe holds now, as a number.
fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// The run for `--lean-replay`: the subtractor alone, between a source
/// that sends a minuend on every edge and a subtrahend on every other,
/// and a sink that takes nothing on three edges, as `main` drives it.
/// Each value is read where the Verilog testbench reads it: a channel's
/// inputs, the buffer's head and the room, before the edge; a `valid`
/// and a `ready`, which are pulses of their step, at the rising edge
/// from the trace kept in memory; the borrow, a plain output, after the
/// edge. It prints the subtractor's Lean model with the run replayed in
/// it, so that its receives, by `recv_if`, are seen on edges where an
/// operand is missing and nothing is taken (issue 2112).
fn lean_replay_run() {
    let (min_tx, min_rx) = chan::<U<8>, DefaultClock>();
    let (sub_tx, sub_rx) = chan::<U<8>, DefaultClock>();
    let (res_tx, res_rx) = chan::<U<8>, DefaultClock>();
    let (borrow_out, borrow) = signal::<Bit, DefaultClock>();
    let (mi, su, re) = (
        collect("minuend", &min_rx),
        collect("subtrahend", &sub_rx),
        collect("out_diff", &res_rx),
    );
    let mut probes = collect("minuend", &min_rx);
    probes.extend(collect("subtrahend", &sub_rx));
    probes.extend(collect("out_diff", &res_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut diff = Diff::<8>::default();
    let count = diff.count;
    let init = vec![("count", count.get().raw())];
    let edges = 16;
    let source = async move {
        let (mut m, mut s) = (0, 0);
        for t in 0..edges {
            DefaultClock::rising().await;
            if m < PAIRS.len() && min_tx.ready().to_bool() {
                min_tx.send(U::<8>::from(PAIRS[m].0));
                m += 1;
            }
            if s < PAIRS.len() && t % 2 == 0 && sub_tx.ready().to_bool() {
                sub_tx.send(U::<8>::from(PAIRS[s].1));
                s += 1;
            }
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let sink = async move {
        for t in 0..edges {
            DefaultClock::rising().await;
            let _ = res_rx.recv_if(Bit::from_bool(!(6..9).contains(&t)));
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let ins = DiffIn {
        minuend: min_rx,
        subtrahend: sub_rx,
    };
    let outs = DiffOut {
        diff: res_tx,
        borrow: borrow_out,
    };
    let run = diff.run(ins, outs);
    let mut sim = Running::new(join2(run, join2(source, sink)));
    let mut cycles = Vec::new();
    for _ in 0..edges {
        let inputs = vec![
            ("minuend_data", value(&mi, "minuend.rx_data")),
            ("minuend_valid", value(&mi, "minuend.rx_valid")),
            ("subtrahend_data", value(&su, "subtrahend.rx_data")),
            ("subtrahend_valid", value(&su, "subtrahend.rx_valid")),
            ("out_diff_ready", value(&re, "out_diff.tx_ready")),
        ];
        let edge = now();
        sim.cycle();
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![("count", count.get().raw())],
            words: vec![],
            outputs: vec![
                ("minuend_ready", pulse(edge, "minuend.rx_ready")),
                ("subtrahend_ready", pulse(edge, "subtrahend.rx_ready")),
                ("out_diff_data", pulse(edge, "out_diff.tx_data")),
                ("out_diff_valid", pulse(edge, "out_diff.tx_valid")),
                ("out_borrow", u128::from(borrow.get().to_bool())),
            ],
        });
    }
    stop();
    let net = Diff::<8>::lowered("ports_diff");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

/// The run for `--lean-top-replay`: the wrapper `Top` itself, with the
/// subtractor as its child, over the run `main` drives and the edges
/// `lean_replay_run` replays: the operands come in at the wrapper's own
/// ports, `inp_minuend` and `inp_subtrahend`, and the model compares the
/// wrapper's ports and the child's register, `diff.count`, on each edge.
/// What it holds that the subtractor's replay does not is the joins of
/// the wrapper's ports to the child's (issue 2141): each value is read
/// where `lean_replay_run` reads it.
fn lean_top_replay_run() {
    let (source, sink) = Operands::new();
    let (res_tx, res_rx) = chan::<U<8>, DefaultClock>();
    let (borrow_out, borrow) = signal::<Bit, DefaultClock>();
    let (mi, su, re) = (
        collect("inp_minuend", &sink.minuend),
        collect("inp_subtrahend", &sink.subtrahend),
        collect("out_diff", &res_rx),
    );
    let mut probes = collect("inp_minuend", &sink.minuend);
    probes.extend(collect("inp_subtrahend", &sink.subtrahend));
    probes.extend(collect("out_diff", &res_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut top = Top::default();
    let count = top.diff.count;
    let init = vec![("diff.count", count.get().raw())];
    let edges = 16;
    let sender = async move {
        let (mut m, mut s) = (0, 0);
        for t in 0..edges {
            DefaultClock::rising().await;
            if m < PAIRS.len() && source.minuend.ready().to_bool() {
                source.minuend.send(U::<8>::from(PAIRS[m].0));
                m += 1;
            }
            if s < PAIRS.len()
                && t % 2 == 0
                && source.subtrahend.ready().to_bool()
            {
                source.subtrahend.send(U::<8>::from(PAIRS[s].1));
                s += 1;
            }
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let taker = async move {
        for t in 0..edges {
            DefaultClock::rising().await;
            let _ = res_rx.recv_if(Bit::from_bool(!(6..9).contains(&t)));
        }
        loop {
            DefaultClock::rising().await;
        }
    };
    let out = DiffOut {
        diff: res_tx,
        borrow: borrow_out,
    };
    let run = top.run(sink, out);
    let mut sim = Running::new(join2(run, join2(sender, taker)));
    let mut cycles = Vec::new();
    for _ in 0..edges {
        let inputs = vec![
            ("inp_minuend_data", value(&mi, "inp_minuend.rx_data")),
            ("inp_minuend_valid", value(&mi, "inp_minuend.rx_valid")),
            ("inp_subtrahend_data", value(&su, "inp_subtrahend.rx_data")),
            (
                "inp_subtrahend_valid",
                value(&su, "inp_subtrahend.rx_valid"),
            ),
            ("out_diff_ready", value(&re, "out_diff.tx_ready")),
        ];
        let edge = now();
        sim.cycle();
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![("diff.count", count.get().raw())],
            words: vec![],
            outputs: vec![
                ("inp_minuend_ready", pulse(edge, "inp_minuend.rx_ready")),
                (
                    "inp_subtrahend_ready",
                    pulse(edge, "inp_subtrahend.rx_ready"),
                ),
                ("out_diff_data", pulse(edge, "out_diff.tx_data")),
                ("out_diff_valid", pulse(edge, "out_diff.tx_valid")),
                ("out_borrow", u128::from(borrow.get().to_bool())),
            ],
        });
    }
    stop();
    let net = Top::lowered("ports");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    // With --lean-replay, the subtractor's Lean model and a run replayed
    // in it (issue 2112).
    if std::env::args().any(|a| a == "--lean-replay") {
        lean_replay_run();
        return;
    }
    // With --lean-top-replay, the wrapper's model, the subtractor inside
    // it, and a run of the wrapper replayed in it (issue 2141).
    if std::env::args().any(|a| a == "--lean-top-replay") {
        lean_top_replay_run();
        return;
    }
    // With --lean, the Lean model of the top alone, the subtractor
    // inside it as a child, which Lean elaborates (issue 2112).
    if std::env::args().any(|a| a == "--lean") {
        print!("{}", lean(&Top::lowered("ports")));
        return;
    }
    let (source, sink) = Operands::new();
    let (res_tx, res_rx) = chan::<U<8>, DefaultClock>();
    let (borrow_out, borrow) = signal::<Bit, DefaultClock>();
    let mut top = Top::default();
    let count = top.diff.count;
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("inp_minuend", &sink.minuend);
        w.add("inp_subtrahend", &sink.subtrahend);
        w.add("top", &top);
        w.add("out_diff", &res_rx);
        w.add("out_borrow", &borrow);
        w.start();
    }
    let out = DiffOut {
        diff: res_tx,
        borrow: borrow_out,
    };
    let mut sim = Running::new(top.run(sink, out));
    // The minuends come every cycle, the subtrahends every other
    // cycle, and the sink takes nothing for three cycles.
    let (mut mi, mut si) = (0, 0);
    let mut results = 0;
    println!(" t minuend subtrahend count diff borrow");
    for t in 0..16 {
        let m = if mi < PAIRS.len() && source.minuend.ready().to_bool() {
            source.minuend.send(U::from(PAIRS[mi].0));
            mi += 1;
            format!("{}", PAIRS[mi - 1].0)
        } else {
            "-".to_string()
        };
        let s = if si < PAIRS.len()
            && t % 2 == 0
            && source.subtrahend.ready().to_bool()
        {
            source.subtrahend.send(U::from(PAIRS[si].1));
            si += 1;
            format!("{}", PAIRS[si - 1].1)
        } else {
            "-".to_string()
        };
        let taken = if (6..9).contains(&t) {
            None
        } else {
            res_rx.recv()
        };
        if let Some(d) = taken {
            let (a, b) = PAIRS[results];
            assert_eq!(d.raw() as u8, a.wrapping_sub(b), "pair {results}");
            results += 1;
        }
        sim.cycle();
        println!(
            "{:2} {:>7} {:>10} {:5} {:>4} {:6}",
            t,
            m,
            s,
            count.get().raw(),
            taken.map_or("-".to_string(), |d| d.raw().to_string()),
            borrow.get().to_bool() as u8,
        );
    }
    assert_eq!(results, PAIRS.len(), "every pair answered");
    stop();
    txhdl::netlist::write_vhdl_from_env(&Top::lowered("ports"));
    print!("\n{}", Top::verilog("ports"));
}
