// SPDX-License-Identifier: Apache-2.0
//! The units admitted by `cond_operator` (issue 2112), a bitwise operator
//! as a choice's branch: `ex_queue`'s `Queue4`, `ex_valif`'s `Choose` and
//! `ex_inplace`'s `Window`. Each example file is included unchanged as a
//! module; pass `--queue`, `--valif` or `--inplace`.
//!
//! Each run asserts that it takes the branches its replay is for, on
//! edges where the planted copy's operator would have given other bits.
#[path = "ex_inplace.rs"]
#[allow(dead_code)]
mod inplace_ex;
#[path = "ex_queue.rs"]
#[allow(dead_code)]
mod queue_ex;
#[path = "ex_valif.rs"]
#[allow(dead_code)]
mod valif_ex;

use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{chan, now, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// The offers of `ex_queue`, and nothing taken for the first eight edges:
/// the queue fills, is held full, and drains while more is offered.
fn replay_queue() {
    let (tx, inp) = chan::<U<8>, DefaultClock>();
    let (out, rx) = chan::<U<8>, DefaultClock>();
    let ip = collect("inp", &tx);
    let op = collect("out", &rx);
    let mut probes = collect("inp", &tx);
    probes.extend(collect("out", &rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut fifo = queue_ex::Queue4::default();
    let (head, tail, full) = (fifo.head, fifo.tail, fifo.full);
    let mem = fifo.mem.clone();
    let state = || {
        vec![
            ("head", head.get().raw()),
            ("tail", tail.get().raw()),
            ("full", u128::from(full.get().to_bool())),
        ]
    };
    let words = || {
        let at = |k: u8| mem.read(U::<2>::from(k)).raw();
        vec![("mem", (0..4).map(at).collect::<Vec<u128>>())]
    };
    let (init, init_words) = (state(), words());
    let mut sim = Running::new(fifo.run(inp, out));
    let offers = [1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 0];
    let mut next = 1u8;
    let mut cycles = Vec::new();
    let (mut fills, mut stays, mut drains) = (false, false, false);
    for (t, &offer) in offers.iter().enumerate() {
        if offer == 1 && tx.ready().to_bool() {
            tx.send(U::<8>::from(next));
            next += 1;
        }
        if t >= 8 {
            let _ = rx.recv();
        }
        let inputs = vec![
            ("inp_data", value(&ip, "inp.rx_data")),
            ("inp_valid", value(&ip, "inp.rx_valid")),
            ("out_ready", value(&op, "out.tx_ready")),
        ];
        let was = full.get().to_bool();
        let edge = now();
        sim.cycle();
        let pop = pulse(edge, "out.tx_valid");
        let is = full.get().to_bool();
        fills |= !was && is;
        stays |= was && is && pop == 0;
        drains |= was && !is && pop == 1;
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: state(),
            words: words(),
            outputs: vec![
                ("inp_ready", pulse(edge, "inp.rx_ready")),
                ("out_data", pulse(edge, "out.tx_data")),
                ("out_valid", pop),
            ],
        });
    }
    stop();
    assert!(fills, "an edge that fills the queue");
    assert!(stays, "an edge with the queue full and nothing taken");
    assert!(drains, "an edge that takes from a full queue");
    let net = queue_ex::Queue4::lowered("queue4");
    print!(
        "{}{}",
        lean(&net),
        lean_replay(&net, &init, &init_words, &cycles)
    );
}

/// Every operation on each of `ex_valif`'s pairs, an edge each.
fn replay_valif() {
    let (op_out, op) = signal::<U<2>, DefaultClock>();
    let (a_out, a) = signal::<U<8>, DefaultClock>();
    let (b_out, b) = signal::<U<8>, DefaultClock>();
    let (i_out, i) = signal::<U<8>, DefaultClock>();
    let (m_out, m) = signal::<U<8>, DefaultClock>();
    let mut unit = valif_ex::Choose::default();
    let (by_if, by_match) = (unit.by_if, unit.by_match);
    let state = || {
        vec![
            ("by_if", by_if.get().raw()),
            ("by_match", by_match.get().raw()),
        ]
    };
    let init = state();
    let mut sim = Running::new(unit.run((op, a, b), (i_out, m_out)));
    let mut cycles = Vec::new();
    let (mut ops, mut xored, mut anded) = ([false; 4], false, false);
    for (x, y) in [(0x0fu8, 0xf0u8), (200, 100), (0xaa, 0x0f)] {
        for o in 0..4u8 {
            op_out.set(U::from(o));
            a_out.set(U::from(x));
            b_out.set(U::from(y));
            ops[usize::from(o)] = true;
            // Where both have a bit set, `^` and `|` differ; where one has
            // a bit the other has not, `&` and `|` do; the shared bit keeps
            // the `&` from being nought.
            xored |= o >= 2 && x & y != 0;
            anded |= o == 3 && x & y != 0 && x != y;
            sim.cycle();
            cycles.push(Cycle {
                inputs: vec![
                    ("op", u128::from(o)),
                    ("a", u128::from(x)),
                    ("b", u128::from(y)),
                ],
                reset: false,
                state: state(),
                words: vec![],
                outputs: vec![("i", i.get().raw()), ("m", m.get().raw())],
            });
        }
    }
    stop();
    assert_eq!(ops, [true; 4], "every operation");
    assert!(xored, "the `^` branch, on inputs that share a bit");
    assert!(
        anded,
        "the `&` branch, on inputs that share a bit and differ"
    );
    let net = valif_ex::Choose::lowered("choose");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

/// `ex_inplace`'s run: a clear, eight words added, the top reached, and a
/// clear again.
fn replay_inplace() {
    let (x_out, x) = signal::<U<8>, DefaultClock>();
    let (en_out, en) = signal::<Bit, DefaultClock>();
    let (clear_out, clear) = signal::<Bit, DefaultClock>();
    let (sum_out, sum) = signal::<U<8>, DefaultClock>();
    let (full_out, full) = signal::<Bit, DefaultClock>();
    let mut window = inplace_ex::Window::default();
    let (acc, n, top) = (window.acc, window.n, window.top);
    let state = || {
        vec![
            ("acc", acc.get().raw()),
            ("n", n.get().raw()),
            ("top", u128::from(top.get().to_bool())),
        ]
    };
    let init = state();
    let mut sim = Running::new(window.run((x, en, clear), (sum_out, full_out)));
    let mut cycles = Vec::new();
    let (mut masked, mut whole, mut cleared) = (false, false, false);
    for c in 0..14u8 {
        let (v, e, z) = (c * 3 + 1, c != 0 && c != 12, c == 0 || c == 12);
        x_out.set(U::from(v));
        en_out.set(e);
        clear_out.set(z);
        let (held, at_top) = (acc.get().raw(), top.get().to_bool());
        // The planted copy's mask is one bit lower.
        masked |= !at_top && held & 0xf0 != held & 0x78;
        whole |= at_top && held & 0xf0 != held;
        cleared |= at_top && z;
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![
                ("x", u128::from(v)),
                ("en", u128::from(e)),
                ("clear", u128::from(z)),
            ],
            reset: false,
            state: state(),
            words: vec![],
            outputs: vec![
                ("sum", sum.get().raw()),
                ("full", u128::from(full.get().to_bool())),
            ],
        });
    }
    stop();
    assert!(masked, "a masked sum that the other mask would change");
    assert!(whole, "a whole sum that the mask would change");
    assert!(cleared, "a clear at the top");
    let net = inplace_ex::Window::lowered("window");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--queue") {
        replay_queue();
    } else if args.iter().any(|a| a == "--valif") {
        replay_valif();
    } else if args.iter().any(|a| a == "--inplace") {
        replay_inplace();
    } else {
        panic!("expected --queue, --valif or --inplace");
    }
}
