// SPDX-License-Identifier: Apache-2.0
//! The Verilog of `board_led` and `bus_watch`, what LED 4 of the FireSim tops
//! tells a phone, on standard output (issue 2258).
use board_status::{BoardLed, BusWatch};

/// A sixteenth of a second at the board's 200 MHz.
const TICK: usize = 12_500_000;
/// A symbol, a fifteenth of a second, less a third of a cycle.
const SYM: usize = 13_333_333;
const _: () = assert!(TICK * 16 == 200_000_000 && SYM == 200_000_000 / 15);

fn main() {
    print!("{}", BoardLed::<TICK, SYM>::verilog("board_led"));
    print!("{}", BusWatch::verilog("bus_watch"));
}
