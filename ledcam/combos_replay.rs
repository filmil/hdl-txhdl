// SPDX-License-Identifier: Apache-2.0
//! The combinations test, `LedCombos`, run with a short symbol and read
//! back at its pins, so that the build simulates its netlist, with the
//! round's table in its memory, against this run under nvc and
//! Verilator (issue 2282).
//!
//! A symbol here is one PWM period, 1024 cycles, in place of the
//! board's 3 333 333, and the run is 96 symbols: the whole header of
//! block 0 and its first 26 combinations, some 98 000 cycles, so that
//! the simulators finish quickly. A word is taken at the start of a
//! period, which here is the end of its symbol, so each symbol shows
//! the word of the one before, whole. The full round is checked by the
//! design's own Rust test.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::types::U;
use txhdl_parts::ledcam::combos::{
    duty, order, symbol, LedCombos, PERIOD, POL,
};

/// Cycles a symbol: one PWM period.
const SYM: usize = PERIOD;

fn main() {
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    let mut unit = LedCombos::<SYM>::default();
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("own", &own);
        w.add("take", &take);
        w.add("pins", &pins);
        w.add("ledcombos", &unit);
        w.start();
    }
    let o = order();
    let mut sim = Running::new(unit.run((own, take), pins_o));
    let symbols = 96;
    for n in 0..symbols {
        let mut lit = [0usize; 4];
        for _ in 0..SYM {
            sim.cycle();
            let p = pins.get().raw() as usize ^ POL;
            for (k, c) in lit.iter_mut().enumerate() {
                *c += p >> k & 1;
            }
        }
        if n == 0 {
            continue;
        }
        let before = symbol(n - 1, &o);
        for (k, &c) in lit.iter().enumerate() {
            let want = duty(before[k]);
            assert!(
                c.abs_diff(want) <= 2,
                "symbol {n}, LED {k}: {c} cycles lit, not {want}"
            );
        }
    }
    println!("{symbols} symbols of {SYM} cycles, as the table says");
    stop();
    let mut net = LedCombos::<SYM>::lowered("ledcombos");
    net.init("codes", &LedCombos::<SYM>::words());
    txhdl::netlist::write_netlists_from_env(&[&net]);
}
