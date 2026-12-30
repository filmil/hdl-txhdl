// SPDX-License-Identifier: Apache-2.0
//! The Verilog of `LedCombos` at the board's symbol, under the module
//! name `ledcam_board`, so that `board/ledcam_top.v` takes it as it
//! takes the text design (issue 2282). The round's table is given to
//! the netlist's memory, which nothing writes.
use txhdl_parts::ledcam::combos::LedCombos;

const SYM: usize = 3_333_333;
const _: () = assert!(50_000_000 / 15 == SYM, "a fifteenth at 50 MHz");

fn main() {
    let mut net = LedCombos::<SYM>::lowered("ledcam_board");
    net.init("codes", &LedCombos::<SYM>::words());
    print!("{}", net.verilog());
}
