// SPDX-License-Identifier: Apache-2.0
//! The brightness test, `LedLevels`, run with a short symbol and read
//! back at its pins, so that the build simulates its netlist against
//! this run under nvc and Verilator (issue 2282).
//!
//! A symbol here is one PWM period, 128 cycles, in place of the
//! board's 3 333 333. The run counts the cycles each LED is lit in each
//! symbol, after the board's polarity, and asserts the dark, the
//! calibration and every step of the staircase, for one round and the
//! start of the next.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::types::U;
use txhdl_parts::ledcam::levels::{
    level, LedLevels, DARK, DUTY, POL, ROUND, STEP,
};
use txhdl_parts::ledcam::{CAL_EACH, CAL_LEN, CAL_OFF, CAL_ON};

/// Cycles a symbol: one PWM period.
const SYM: usize = 128;

/// The cycles of a symbol at `pos` in the round that LED `k` is lit.
fn want(pos: usize, k: usize) -> usize {
    if pos < DARK {
        0
    } else if pos < DARK + CAL_ON {
        SYM
    } else if pos < DARK + CAL_ON + CAL_OFF {
        0
    } else if pos < DARK + CAL_LEN {
        if (pos - DARK - CAL_ON - CAL_OFF) / CAL_EACH == k {
            SYM
        } else {
            0
        }
    } else {
        DUTY[level(k, (pos - DARK - CAL_LEN) / STEP)]
    }
}

fn main() {
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    let mut unit = LedLevels::<SYM>::default();
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("own", &own);
        w.add("take", &take);
        w.add("pins", &pins);
        w.add("ledlevels", &unit);
        w.start();
    }
    let mut sim = Running::new(unit.run((own, take), pins_o));
    let symbols = ROUND + DARK + CAL_LEN;
    for n in 0..symbols {
        let mut lit = [0usize; 4];
        for _ in 0..SYM {
            sim.cycle();
            let p = pins.get().raw() as usize ^ POL;
            for (k, c) in lit.iter_mut().enumerate() {
                *c += p >> k & 1;
            }
        }
        let pos = n % ROUND;
        for (k, &c) in lit.iter().enumerate() {
            // A symbol as counted here may hold a cycle of the one
            // before: the first value is seen a cycle after reset.
            assert!(
                c.abs_diff(want(pos, k)) <= 1,
                "symbol {n}, LED {k}: {c} cycles lit, not {}",
                want(pos, k)
            );
        }
    }
    println!("{symbols} symbols of {SYM} cycles, as the documents say");
    stop();
    let net = LedLevels::<SYM>::lowered("ledlevels");
    txhdl::netlist::write_netlists_from_env(&[&net]);
}
