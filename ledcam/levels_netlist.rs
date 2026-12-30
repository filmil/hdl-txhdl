// SPDX-License-Identifier: Apache-2.0
//! The Verilog of `LedLevels` at the board's symbol, under the module
//! name `ledcam_board`, so that `board/ledcam_top.v` takes it as it
//! takes the text design (issue 2282).
use txhdl_parts::ledcam::levels::LedLevels;

const SYM: usize = 3_333_333;
const _: () = assert!(50_000_000 / 15 == SYM, "a fifteenth at 50 MHz");

fn main() {
    print!("{}", LedLevels::<SYM>::lowered("ledcam_board").verilog());
}
