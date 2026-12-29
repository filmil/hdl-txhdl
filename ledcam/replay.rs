// SPDX-License-Identifier: Apache-2.0
//! The board's design, `LedBoard`, run with a short symbol and read
//! back at its pins, so that the build simulates its netlist against
//! this run under nvc and Verilator (issue 2247).
//!
//! The run is the design whole, feeders and all, with four cycles a
//! symbol in place of the board's 3 333 333. It reads each LED in the
//! middle of each symbol, as the part's own reader does, after the
//! board's polarity, and asserts that every line delivers its own text
//! with counts that go up by one, and that the calibration comes at
//! once and comes again.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{now, signal, DefaultClock, Running, Unit};
use txhdl::types::U;
use txhdl_parts::ledcam::board::{text, LedBoard, POL};
use txhdl_parts::ledcam::read::{Deframer, Event};

/// Cycles a symbol: few, so that the run and its replay stay short.
const SYM: usize = 4;

fn main() {
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    let mut board = LedBoard::<SYM>::default();
    let ticks = [
        board.cam.line0.tick,
        board.cam.line1.tick,
        board.cam.line2.tick,
        board.cam.line3.tick,
    ];
    let cal_state = board.cam.cal.state;
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("own", &own);
        w.add("take", &take);
        w.add("pins", &pins);
        w.add("ledboard", &board);
        w.start();
    }
    let mut sim = Running::new(board.run((own, take), pins_o));
    let mut readers: Vec<Deframer> = (0..4).map(|_| Deframer::new()).collect();
    let mut counts: Vec<Vec<u8>> = vec![Vec::new(); 4];
    let (mut state, mut patterns, mut bad) = (0, 0, 0);
    println!("   t  line  frame");
    for _ in 0..SYM * 760 {
        sim.cycle();
        let lit = pins.get().raw() as u8 ^ POL as u8;
        let was = state;
        state = cal_state.get().raw();
        if was != 2 && state == 2 {
            patterns += 1;
            println!("{:4}  all   calibration {patterns}", now());
        }
        if state == 2 {
            continue;
        }
        if was == 2 {
            for d in readers.iter_mut() {
                d.reset();
                let _ = d.push(false);
            }
        }
        for k in 0..4 {
            if ticks[k].get().raw() as usize != SYM / 2 {
                continue;
            }
            match readers[k].push(lit >> k & 1 != 0) {
                Some(Event::Frame { seq, payload }) => {
                    let s = String::from_utf8_lossy(&payload).into_owned();
                    println!("{:4}  {k}     seq {seq}: {s:?}", now());
                    let n = counts[k].len() as u8;
                    assert_eq!(payload, text(k, n), "line {k}'s text {n}");
                    counts[k].push(n);
                }
                Some(Event::Bad) => bad += 1,
                None => {}
            }
        }
    }
    assert_eq!(bad, 0, "bad frames");
    assert!(patterns >= 2, "{patterns} calibrations");
    for (k, c) in counts.iter().enumerate() {
        assert!(c.len() >= 5, "line {k}: {} texts", c.len());
    }
    stop();
    let net = LedBoard::<SYM>::lowered("ledboard");
    txhdl::netlist::write_netlists_from_env(&[&net]);
}
