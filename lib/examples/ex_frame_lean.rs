// SPDX-License-Identifier: Apache-2.0
//! `ex_frame`'s `Framer` replayed in its Lean model (issue 2112). Its line
//! is a chain of choices whose branches are a bit of the byte at the
//! loop's index (`cond_bit`) and the parity of the byte's eight bits
//! (`bitwise_bit`). The example is included unchanged as a module.
//!
//! The lowering adds `at_wait` and `for0`, which the simulator has no
//! probe for (issue 2117); they are tracked here from the process as
//! written, as in `ex_phases_lean`.
//!
//! The run sends a byte without parity and one with, and asserts that it
//! is at every wait and every turn of the loop, and that the sink takes
//! both frames. The second byte's parity is one and its top bit is set, so
//! that a parity without that bit is wrong, and neither end first gives
//! the same bits.
#[path = "ex_frame.rs"]
#[allow(dead_code)]
mod frame_ex;

use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{chan, now, signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};

fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// The bytes sent, the first without parity and the second with.
const SENT: [u8; 2] = [0xa5, 0xc4];

/// The bits of a byte's frame: a start bit, the byte low bit first, its
/// parity if it has one, and a stop bit.
fn frame(byte: u8, parity: bool) -> Vec<u8> {
    let mut bits = vec![0];
    bits.extend((0..8).map(|i| (byte >> i) & 1));
    if parity {
        bits.push((byte.count_ones() % 2) as u8);
    }
    bits.push(1);
    bits
}

fn main() {
    let (byte_tx, bytes) = chan::<U<8>, DefaultClock>();
    let (parity_out, parity) = signal::<Bit, DefaultClock>();
    let (line, line_rx) = chan::<Bit, DefaultClock>();
    let bp = collect("bytes", &byte_tx);
    let lp = collect("line", &line_rx);
    let mut probes = collect("bytes", &byte_tx);
    probes.extend(collect("line", &line_rx));
    let kept = keep(probes);
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };
    let mut framer = frame_ex::Framer::default();
    let sr = framer.sr;
    let init = vec![("sr", sr.get().raw()), ("at_wait", 0), ("for0", 0)];
    let mut sim = Running::new(framer.run((bytes, parity), line));
    let (mut at_wait, mut for0) = (0u128, 0u128);
    let mut next = 0usize;
    let (mut waits, mut turns) = ([false; 5], [false; 8]);
    let mut got = Vec::new();
    let mut cycles = Vec::new();
    for t in 0..28 {
        if next < SENT.len() && byte_tx.ready().to_bool() {
            byte_tx.send(U::<8>::from(SENT[next]));
            next += 1;
        }
        // Low at the first frame's last data bit, and high at the
        // second's.
        let par = t >= 12;
        parity_out.set(par);
        if let Some(b) = line_rx.recv() {
            got.push(u8::from(b.to_bool()));
        }
        let valid = value(&bp, "bytes.rx_valid");
        let inputs = vec![
            ("bytes_data", value(&bp, "bytes.rx_data")),
            ("bytes_valid", valid),
            ("parity", u128::from(par)),
            ("line_ready", value(&lp, "line.tx_ready")),
        ];
        let edge = now();
        sim.cycle();
        waits[at_wait as usize] = true;
        if at_wait == 2 {
            turns[for0 as usize] = true;
        }
        (at_wait, for0) = match at_wait {
            0 if valid == 1 => (1, for0),
            1 => (2, 0),
            2 if for0 < 7 => (2, for0 + 1),
            2 if par => (3, for0),
            2 | 3 => (4, for0),
            4 => (0, for0),
            other => (other, for0),
        };
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![
                ("sr", sr.get().raw()),
                ("at_wait", at_wait),
                ("for0", for0),
            ],
            words: vec![],
            outputs: vec![
                ("bytes_ready", pulse(edge, "bytes.rx_ready")),
                ("line_data", pulse(edge, "line.tx_data")),
                ("line_valid", pulse(edge, "line.tx_valid")),
            ],
        });
    }
    stop();
    assert_eq!(waits, [true; 5], "the run is at each of the waits");
    assert_eq!(turns, [true; 8], "the run is at each of the turns");
    let want = [frame(SENT[0], false), frame(SENT[1], true)].concat();
    assert_eq!(got, want, "the sink takes both frames");
    let net = frame_ex::Framer::lowered("framer");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
