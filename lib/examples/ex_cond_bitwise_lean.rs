// SPDX-License-Identifier: Apache-2.0
//! The units newly admitted by `cond_bitwise` (issue 2112):
//! `ex_rename`'s `Queue` (`when!(taking & !giving => ...)`) and
//! `ex_rstmemown`'s `Wipe` (`r | we.get() ? m.at(slot): word`).
//! Each example file is included unchanged as a module; pass
//! `--rename` or `--rstmemown`.
#[path = "ex_rename.rs"]
#[allow(dead_code)]
mod rename_ex;
#[path = "ex_rstmemown.rs"]
#[allow(dead_code)]
mod rstmemown_ex;

use txhdl::comp::trace::stop;
use txhdl::comp::{set_reset, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn replay_rename() {
    let (push_out, push) = signal::<Bit, DefaultClock>();
    let (word_out, word) = signal::<U<8>, DefaultClock>();
    let (pop_out, pop) = signal::<Bit, DefaultClock>();
    let (head_out, head) = signal::<U<8>, DefaultClock>();
    let (full_out, full) = signal::<Bit, DefaultClock>();
    let mut queue = rename_ex::Queue::default();
    let (nxt, held, count) = (queue.next, queue.buffer, queue.count);
    let init = vec![
        ("nxt", nxt.get().raw()),
        ("held", held.get().raw()),
        ("count", count.get().raw()),
    ];
    let mut sim =
        Running::new(queue.run((push, word, pop), (head_out, full_out)));
    let script: [(bool, u8, bool); 8] = [
        (true, 0x11, false),
        (true, 0x22, false),
        (true, 0x33, false),
        (false, 0, true),
        (false, 0, true),
        (true, 0x44, false),
        (true, 0x55, true),
        (false, 0, true),
    ];
    let mut cycles = Vec::new();
    for (p, v, q) in script {
        push_out.set(p);
        word_out.set(U::<8>::from(v));
        pop_out.set(q);
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![
                ("push", u128::from(p)),
                ("word", u128::from(v)),
                ("pop", u128::from(q)),
            ],
            reset: false,
            state: vec![
                ("nxt", nxt.get().raw()),
                ("held", held.get().raw()),
                ("count", count.get().raw()),
            ],
            words: vec![],
            outputs: vec![
                ("head", head.get().raw()),
                ("full", u128::from(full.get().to_bool())),
            ],
        });
    }
    stop();
    let net = rename_ex::Queue::lowered("queue");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn replay_rstmemown() {
    let (rst_o, rst) = signal::<Bit, DefaultClock>();
    let (we_o, we) = signal::<Bit, DefaultClock>();
    let (d_o, d) = signal::<U<8>, DefaultClock>();
    let (a_o, a) = signal::<U<2>, DefaultClock>();
    let (q_o, q) = signal::<U<8>, DefaultClock>();
    let mut store = rstmemown_ex::Wipe::default();
    let at = store.at;
    let m = store.m.clone();
    let init = vec![("at", at.get().raw())];
    let init_words = vec![("m", vec![0u128; 4])];
    let mut sim = Running::new(store.run((rst, we, d, a), q_o));
    let mut cycles = Vec::new();
    let mut step = |r: bool, w: bool, dv: u8, av: u8| {
        set_reset(r);
        rst_o.set(Bit::from_bool(r));
        we_o.set(Bit::from_bool(w));
        d_o.set(U::<8>::from(dv));
        a_o.set(U::<2>::from(av));
        sim.cycle();
        let mem_words: Vec<u128> = (0..4)
            .map(|i| m.read(U::<2>::from(i as u8)).raw())
            .collect();
        cycles.push(Cycle {
            inputs: vec![
                ("rst", u128::from(r)),
                ("we", u128::from(w)),
                ("d", u128::from(dv)),
                ("a", u128::from(av)),
            ],
            reset: r,
            state: vec![("at", at.get().raw())],
            words: vec![("m", mem_words)],
            outputs: vec![("q", q.get().raw())],
        });
    };
    for w in 0..4u8 {
        step(false, true, 0x10 + w, w);
    }
    for _ in 0..4 {
        step(true, false, 0, 0);
    }
    step(false, true, 0x42, 2);
    for w in 0..4u8 {
        step(false, false, 0, w);
    }
    set_reset(false);
    stop();
    let net = rstmemown_ex::Wipe::lowered("wipe");
    print!(
        "{}{}",
        lean(&net),
        lean_replay(&net, &init, &init_words, &cycles)
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--rename") {
        replay_rename();
    } else if args.iter().any(|a| a == "--rstmemown") {
        replay_rstmemown();
    } else {
        panic!("expected --rename or --rstmemown");
    }
}
