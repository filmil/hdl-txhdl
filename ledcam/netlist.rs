// SPDX-License-Identifier: Apache-2.0
//! The Verilog of `ledcam_board`, the board's design as
//! ledcam/board/ledcam_top.v instantiates it, on standard output: the
//! unit at the board's symbol, 3 333 333 cycles of 50 MHz, a fifteenth
//! of a second (issue 2247).
use txhdl_parts::ledcam::board::LedBoard;

/// Cycles a symbol at 50 MHz: 50 000 000 / 15, less a third of a
/// cycle, which makes a symbol a part in ten million short.
const SYM: usize = 3_333_333;
const _: () = assert!(50_000_000 / 15 == SYM, "a fifteenth at 50 MHz");

fn main() {
    print!("{}", LedBoard::<SYM>::lowered("ledcam_board").verilog());
}
