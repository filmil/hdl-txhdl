// SPDX-License-Identifier: Apache-2.0
//! The five units newly admitted by `compare_bits` (issue 2112):
//! `ex_case`'s `Sequencer`, `ex_seq`'s `Stepper`, `ex_seq_reset`'s
//! `Stepper` under reset, `ex_hold`'s `Stepper` with held outputs, and
//! `ex_serial`'s `Serial`. Each example file is included unchanged as a
//! module; pass `--case`, `--seq`, `--seq-reset`, `--hold` or `--serial`.
//!
//! For the multi-wait processes, the lowering adds `at_wait` (and
//! `for0` for `ex_serial`), which the simulator does not expose as a
//! probe (issue 2117); this harness tracks those two from the process
//! as written. It also adds `phase_held` and `busy_held` for `ex_hold`,
//! which hold what the ports `phase` and `busy` were last set to; their
//! values are read off those ports after each edge.
//!
//! Each run asserts that it reaches what its replay is for: every state
//! or wait of the process, and the handshakes, resets and loop turns in
//! between. Without that a replay would pass on a run that stopped
//! short of them, and say nothing about the part of the model it never
//! entered.
#[path = "ex_case.rs"]
#[allow(dead_code)]
mod case_ex;
#[path = "ex_hold.rs"]
#[allow(dead_code)]
mod hold_ex;
#[path = "ex_seq.rs"]
#[allow(dead_code)]
mod seq_ex;
#[path = "ex_seq_reset.rs"]
#[allow(dead_code)]
mod seq_reset_ex;
#[path = "ex_serial.rs"]
#[allow(dead_code)]
mod serial_ex;

use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{chan, now, set_reset, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

fn replay_case() {
    let (go, go_in) = signal::<Bit, DefaultClock>();
    let (drive, observed) = signal::<case_ex::State, DefaultClock>();
    let mut seq = case_ex::Sequencer::default();
    let (st, cnt) = (seq.state, seq.count);
    let init = vec![("state", st.get() as u128), ("count", cnt.get().raw())];
    let mut sim = Running::new(seq.run(go_in, drive));
    let mut cycles = Vec::new();
    let mut states = [false; 4];
    for cycle in 0..10 {
        let g = cycle == 0;
        go.set(g);
        sim.cycle();
        states[st.get() as usize] = true;
        cycles.push(Cycle {
            inputs: vec![("go", u128::from(g))],
            reset: false,
            state: vec![
                ("state", st.get() as u128),
                ("count", cnt.get().raw()),
            ],
            words: vec![],
            outputs: vec![("observed", observed.get() as u128)],
        });
    }
    stop();
    assert!(states.iter().all(|s| *s), "the run passes every state");
    let net = case_ex::Sequencer::lowered("sequencer");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn replay_seq(with_reset: bool) {
    let (word_tx, words) = chan::<U<8>, DefaultClock>();
    let (go_out, go) = signal::<Bit, DefaultClock>();
    let (sums, sum_rx) = chan::<U<8>, DefaultClock>();
    let wp = collect("words", &word_tx);
    let sp = collect("sums", &sum_rx);
    let mut probes = collect("words", &word_tx);
    probes.extend(collect("sums", &sum_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut stepper = seq_ex::Stepper::default();
    let held = stepper.held;
    let init = vec![("held", held.get().raw()), ("at_wait", 0)];
    let mut sim = Running::new(stepper.run((words, go), sums));
    let mut at_wait: u128 = 0;
    let mut next = 0usize;
    let mut cycles = Vec::new();
    let total = if with_reset { 20 } else { 14 };
    let words_list = [5u8, 40, 200, 77, 9];
    let (mut seen, mut unwaited, mut sent) = ([false; 3], false, false);
    let mut reset_in = [false; 3];
    for t in 0..total {
        let offer = if with_reset {
            matches!(t, 0..=2 | 7 | 13)
        } else {
            next < 3
        };
        if offer && next < words_list.len() && word_tx.ready().to_bool() {
            word_tx.send(U::<8>::from(words_list[next]));
            next += 1;
        }
        let rst = with_reset && matches!(t, 3 | 4 | 15);
        set_reset(rst);
        let g = if with_reset {
            matches!(t, 6 | 10 | 18)
        } else {
            matches!(t, 4 | 5 | 8)
        };
        go_out.set(g);
        let _ = sum_rx.recv();
        let wv = value(&wp, "words.rx_valid");
        let wd = value(&wp, "words.rx_data");
        let sr = value(&sp, "sums.tx_ready");
        let edge = now();
        sim.cycle();
        let sums_valid = pulse(edge, "sums.tx_valid");
        seen[at_wait as usize] |= !rst;
        unwaited |= g && at_wait != 2 && !rst;
        sent |= g && at_wait == 2 && !rst && sums_valid == 1;
        reset_in[at_wait as usize] |= rst;
        if rst {
            at_wait = 0;
        } else {
            at_wait = match at_wait {
                0 if wv == 1 => 1,
                1 => 2,
                2 if g => 0,
                other => other,
            };
        }
        cycles.push(Cycle {
            inputs: vec![
                ("words_data", wd),
                ("words_valid", wv),
                ("go", u128::from(g)),
                ("sums_ready", sr),
            ],
            reset: rst,
            state: vec![("held", held.get().raw()), ("at_wait", at_wait)],
            words: vec![],
            outputs: vec![
                ("words_ready", pulse(edge, "words.rx_ready")),
                ("sums_data", pulse(edge, "sums.tx_data")),
                ("sums_valid", sums_valid),
            ],
        });
    }
    set_reset(false);
    stop();
    assert!(seen.iter().all(|s| *s), "each wait, on an edge of no reset");
    assert!(unwaited, "an edge where go is high and not waited for");
    assert!(sent, "the last wait ends, and a sum is offered");
    if with_reset {
        assert!(reset_in[1] && reset_in[2], "a reset in each later wait");
    }
    let name = if with_reset { "stepper_r" } else { "stepper" };
    let net = seq_ex::Stepper::lowered(name);
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn replay_hold() {
    let (word_tx, words) = chan::<U<8>, DefaultClock>();
    let (go_out, go) = signal::<Bit, DefaultClock>();
    let (sums, sum_rx) = chan::<U<8>, DefaultClock>();
    let (phase_out, phase) = signal::<U<2>, DefaultClock>();
    let (busy_out, busy) = signal::<Bit, DefaultClock>();
    let wp = collect("words", &word_tx);
    let sp = collect("sums", &sum_rx);
    let mut probes = collect("words", &word_tx);
    probes.extend(collect("sums", &sum_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut stepper = hold_ex::Stepper::default();
    let held = stepper.held;
    let init = vec![
        ("held", held.get().raw()),
        ("at_wait", 0),
        ("phase_held", 0),
        ("busy_held", 0),
    ];
    let mut sim =
        Running::new(stepper.run((words, go), (sums, phase_out, busy_out)));
    let mut at_wait: u128 = 0;
    let mut next = 0usize;
    let mut cycles = Vec::new();
    let (mut seen, mut unwaited, mut sent) = ([false; 3], false, false);
    let mut phases = [false; 4];
    for t in 0..14u32 {
        if next < 2 && word_tx.ready().to_bool() {
            word_tx.send(U::<8>::from([5u8, 40][next]));
            next += 1;
        }
        let g = matches!(t, 4 | 5 | 9);
        go_out.set(g);
        let _ = sum_rx.recv();
        let wv = value(&wp, "words.rx_valid");
        let wd = value(&wp, "words.rx_data");
        let sr = value(&sp, "sums.tx_ready");
        let edge = now();
        sim.cycle();
        let sums_valid = pulse(edge, "sums.tx_valid");
        seen[at_wait as usize] = true;
        unwaited |= g && at_wait != 2;
        sent |= g && at_wait == 2 && sums_valid == 1;
        at_wait = match at_wait {
            0 if wv == 1 => 1,
            1 => 2,
            2 if g => 0,
            other => other,
        };
        let ph = phase.get().raw();
        phases[ph as usize] = true;
        let bz = u128::from(busy.get().to_bool());
        cycles.push(Cycle {
            inputs: vec![
                ("words_data", wd),
                ("words_valid", wv),
                ("go", u128::from(g)),
                ("sums_ready", sr),
            ],
            reset: false,
            state: vec![
                ("held", held.get().raw()),
                ("at_wait", at_wait),
                ("phase_held", ph),
                ("busy_held", bz),
            ],
            words: vec![],
            outputs: vec![
                ("words_ready", pulse(edge, "words.rx_ready")),
                ("sums_data", pulse(edge, "sums.tx_data")),
                ("sums_valid", sums_valid),
                ("phase", ph),
                ("busy", bz),
            ],
        });
    }
    stop();
    assert!(seen.iter().all(|s| *s), "the run is at each of the waits");
    assert!(unwaited, "an edge where go is high and not waited for");
    assert!(sent, "the last wait ends, and a sum is offered");
    assert!(
        phases[1] && phases[2],
        "phase set in both states that set it"
    );
    let net = hold_ex::Stepper::lowered("hold");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn replay_serial() {
    let (byte_tx, bytes) = chan::<U<8>, DefaultClock>();
    let (bits, bit_rx) = chan::<Bit, DefaultClock>();
    let bp = collect("bytes", &byte_tx);
    let op = collect("bits", &bit_rx);
    let mut probes = collect("bytes", &byte_tx);
    probes.extend(collect("bits", &bit_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut serial = serial_ex::Serial::default();
    let sr = serial.sr;
    let init = vec![("sr", sr.get().raw()), ("at_wait", 0), ("for0", 0)];
    let mut sim = Running::new(serial.run(bytes, bits));
    let sent = [0xa5u8, 0x3c];
    let mut next = 0usize;
    let mut at_wait: u128 = 0;
    let mut for0: u128 = 0;
    let mut cycles = Vec::new();
    let (mut seen, mut turns) = ([false; 2], [false; 8]);
    let mut got = Vec::new();
    for _ in 0..20 {
        if next < sent.len() && byte_tx.ready().to_bool() {
            byte_tx.send(U::<8>::from(sent[next]));
            next += 1;
        }
        if let Some(b) = bit_rx.recv() {
            got.push(u8::from(b.to_bool()));
        }
        let bv = value(&bp, "bytes.rx_valid");
        let bd = value(&bp, "bytes.rx_data");
        let br = value(&op, "bits.tx_ready");
        let edge = now();
        sim.cycle();
        seen[at_wait as usize] = true;
        if at_wait == 1 {
            turns[for0 as usize] = true;
        }
        if at_wait == 0 {
            if bv == 1 {
                at_wait = 1;
                for0 = 0;
            }
        } else if for0 == 7 {
            at_wait = 0;
        } else {
            for0 += 1;
        }
        cycles.push(Cycle {
            inputs: vec![
                ("bytes_data", bd),
                ("bytes_valid", bv),
                ("bits_ready", br),
            ],
            reset: false,
            state: vec![
                ("sr", sr.get().raw()),
                ("at_wait", at_wait),
                ("for0", for0),
            ],
            words: vec![],
            outputs: vec![
                ("bytes_ready", pulse(edge, "bytes.rx_ready")),
                ("bits_data", pulse(edge, "bits.tx_data")),
                ("bits_valid", pulse(edge, "bits.tx_valid")),
            ],
        });
    }
    stop();
    assert!(seen.iter().all(|s| *s), "the run is at each of the waits");
    assert!(turns.iter().all(|s| *s), "the run is at each of the turns");
    let bits_of = |b: &u8| (0..8).map(|i| (b >> i) & 1).collect::<Vec<_>>();
    let want: Vec<u8> = sent.iter().flat_map(bits_of).collect();
    assert_eq!(got, want, "the sink takes the bits of both bytes");
    let net = serial_ex::Serial::lowered("serial");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--case") {
        replay_case();
    } else if args.iter().any(|a| a == "--seq") {
        replay_seq(false);
    } else if args.iter().any(|a| a == "--seq-reset") {
        replay_seq(true);
    } else if args.iter().any(|a| a == "--hold") {
        replay_hold();
    } else if args.iter().any(|a| a == "--serial") {
        replay_serial();
    } else {
        panic!("expected --case, --seq, --seq-reset, --hold, or --serial");
    }
}
