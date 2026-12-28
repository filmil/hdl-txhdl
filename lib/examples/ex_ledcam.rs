// SPDX-License-Identifier: Apache-2.0
//! Four LEDs as four serial lines that a camera can read.
//!
//! Each line takes bytes and blinks them out as frames: a flag, a
//! header with the length and a sequence number, the bytes, and a
//! CRC, with a bit stuffed after five equal ones so that the reader
//! keeps its clock. Between the traffic the calibration lights all
//! four, then none, then each alone, so that a reader of a video
//! learns where each LED is and how bright it is when lit.
//!
//! The run feeds a short message to each line and reads the pins back
//! with the reader the part comes with, one sample in the middle of
//! each symbol, as a camera would take a frame. It prints what each
//! line delivered and asserts that it is what was sent, in frames whose
//! sequence numbers go up by one, with no bad frame; and that each
//! calibration shows all four, none, and each alone. Line 0 is
//! given a second message just before the calibration is due, so the
//! calibration asks while that frame is on the LED: the line finishes
//! the frame before it parks. In the last symbols LED 1 is given back
//! to the design, which blinks it through `own` while the other three
//! send one more message each. The unit is lowered, and the build simulates its
//! netlist against this run under nvc and Verilator, which compares
//! all four pins on every cycle.
use std::collections::BTreeSet;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, now, signal, DefaultClock, Running, Unit};
use txhdl::types::U;
use txhdl_parts::ledcam::read::{Deframer, Event};
use txhdl_parts::ledcam::LedCam;

/// Cycles per symbol: few, so that the run and its replay stay short.
/// On a board a symbol lasts two frames of the camera.
const SYM: usize = 4;
/// The calibration, every 400 symbols.
const EVERY: usize = 400;
/// LEDs 1 and 3 are lit by a low pin.
const POL: usize = 0b1010;

type Cam = LedCam<SYM, 8, 40, EVERY, POL>;

fn main() {
    let (tx0, rx0) = chan::<U<8>, DefaultClock>();
    let (tx1, rx1) = chan::<U<8>, DefaultClock>();
    let (tx2, rx2) = chan::<U<8>, DefaultClock>();
    let (tx3, rx3) = chan::<U<8>, DefaultClock>();
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    let mut cam = Cam::default();
    // Where each line is in its symbol, so that the reader samples in
    // the middle of one.
    let ticks = [
        cam.line0.tick,
        cam.line1.tick,
        cam.line2.tick,
        cam.line3.tick,
    ];
    let (cal_state, cal_timer) = (cam.cal.state, cam.cal.timer);
    let line0_phase = cam.line0.phase;
    // The inputs have their first values before the trace starts, so
    // that the netlist sees them from the first cycle.
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("b0", &rx0);
        w.add("b1", &rx1);
        w.add("b2", &rx2);
        w.add("b3", &rx3);
        w.add("own", &own);
        w.add("take", &take);
        w.add("pins", &pins);
        w.add("ledcam", &cam);
        w.start();
    }
    let mut sim =
        Running::new(cam.run((rx0, rx1, rx2, rx3, own, take), pins_o));
    let txs = [tx0, tx1, tx2, tx3];
    let mut sent: Vec<Vec<u8>> =
        [&b"boot ok"[..], b"temp 41", b"\x00\xff\x7e", b"x"]
            .iter()
            .map(|m| m.to_vec())
            .collect();
    // A second message for line 0, given twenty symbols before the
    // calibration is due, so that its frame is on the LED when the
    // calibration asks: the line finishes it, and then parks.
    let late = b"late one";
    let mut late_given = false;
    let mut next = [0usize; 4];
    let mut readers: Vec<Deframer> = (0..4).map(|_| Deframer::new()).collect();
    let mut got: Vec<Vec<u8>> = vec![Vec::new(); 4];
    let mut patterns = 0;
    let mut asks = 0;
    let mut state = 0;
    // The last symbols: LED 1, lit by a low pin, is given back to the
    // design, which blinks it through `own`, and the other three are
    // given one more message each.
    let mut owned_from = None;
    let mut owned_checks = 0;
    let more: [&[u8]; 4] = [b"and 0", b"", b"and 2", b"and 3"];
    let mut taken = 15u8;
    // Each line's last sequence number, the bad frames, which pattern
    // the late frame came in before, and what each calibration showed.
    let mut last_seq: [Option<u8>; 4] = [None; 4];
    let mut bad = 0;
    let mut late_before = None;
    let mut shown: BTreeSet<u8> = BTreeSet::new();
    let mut shown_whole = 0;
    println!("   t  line  frame");
    for c in 0..SYM as u64 * 640 {
        if !late_given && cal_timer.get().raw() as usize == EVERY - 20 {
            sent[0].extend_from_slice(late);
            late_given = true;
        }
        for k in 0..4 {
            if next[k] < sent[k].len() && txs[k].ready().to_bool() {
                txs[k].send(U::from(sent[k][next[k]]));
                next[k] += 1;
            }
        }
        let done = late_given && got == sent && state == 0;
        if owned_from.is_none() && done {
            owned_from = Some(c);
            taken = 0b1101;
            take_o.set(U::from(taken));
            for (k, m) in more.iter().enumerate() {
                sent[k].extend_from_slice(m);
            }
            println!("{:4}  1     given back to the design", now());
        }
        let phase = owned_from.map(|t| (c - t) / (2 * SYM as u64));
        let mine = phase.is_some_and(|p| p % 2 == 1);
        own_o.set(U::from(u8::from(mine) << 1));
        sim.cycle();
        let lit = pins.get().raw() as u8 ^ POL as u8;
        let was = state;
        state = cal_state.get().raw();
        if was == 0 && state == 1 {
            asks += 1;
            if asks == 2 {
                assert_eq!(
                    line0_phase.get().raw(),
                    1,
                    "line 0 is in a frame when the calibration asks"
                );
                println!(
                    "{:4}  all   calibration asked, line 0 in a frame",
                    now()
                );
            }
        }
        if was != 2 && state == 2 {
            patterns += 1;
            shown.clear();
            println!("{:4}  all   calibration {patterns}", now());
        }
        if state == 2 {
            // Of the LEDs the part has, the pattern lights all, none,
            // and each alone.
            shown.insert(lit & taken);
            continue;
        }
        if was == 2 {
            let want: BTreeSet<u8> = [taken, 0]
                .into_iter()
                .chain((0..4).map(|k| (1u8 << k) & taken))
                .collect();
            assert_eq!(shown, want, "calibration {patterns} on the pins");
            shown_whole += 1;
            // As a reader of pictures does, start every line afresh after
            // a calibration, with the dark symbol it ends on.
            for d in readers.iter_mut() {
                d.reset();
                let _ = d.push(false);
            }
        }
        if let Some(t) = owned_from {
            // In the middle of each half period, LED 1 is what the
            // design asked for, and the other three still send.
            if (c - t) % (2 * SYM as u64) == SYM as u64 {
                assert_eq!(lit >> 1 & 1 != 0, mine, "LED 1 at {}", now());
                owned_checks += 1;
            }
        }
        for k in 0..4 {
            if ticks[k].get().raw() as usize != SYM / 2
                || (k == 1 && owned_from.is_some())
            {
                continue;
            }
            match readers[k].push(lit >> k & 1 != 0) {
                Some(Event::Frame { seq, payload }) => {
                    println!(
                        "{:4}  {k}     seq {seq}: {:?}",
                        now(),
                        String::from_utf8_lossy(&payload)
                    );
                    if let Some(l) = last_seq[k] {
                        assert_eq!(seq, (l + 1) % 16, "line {k}'s sequence");
                    }
                    last_seq[k] = Some(seq);
                    if k == 0 && payload == late {
                        late_before = Some(patterns + 1);
                    }
                    got[k].extend(payload);
                }
                Some(Event::Bad) => {
                    println!("{:4}  {k}     bad", now());
                    bad += 1;
                }
                None => {}
            }
        }
    }
    assert_eq!(got, sent, "every line delivers what it was given");
    assert_eq!(bad, 0, "bad frames");
    assert_eq!(
        late_before,
        Some(2),
        "the late frame ends before the pattern"
    );
    assert!(patterns >= 2, "{patterns} calibrations");
    assert!(shown_whole >= 2, "{shown_whole} calibrations seen whole");
    assert!(asks >= 2, "the calibration asked {asks} times");
    assert!(owned_checks >= 8, "LED 1 checked {owned_checks} times");
    stop();
    let net = Cam::lowered("ledcam");
    txhdl::netlist::write_netlists_from_env(&[&net]);
    print!("\n{}", net.verilog());
}
