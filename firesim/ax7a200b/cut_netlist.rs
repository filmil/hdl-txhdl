// SPDX-License-Identifier: Apache-2.0
//! The Verilog of `cut_side`, all that a board has beside its half of a design
//! that FireAxe has cut (issue 2387), on standard output.
//!
//! The argument is the half: `base`, which has the bridges that the host
//! speaks to, or `half`, which has the module that was cut out. They differ in
//! what the gate's `id` reads, and so a host can tell that it has loaded them
//! the right way round.
use cut_side::CutSide;
use txhdl::comp::Clock;
use txhdl_parts::boardlink::Standard;

/// The board's 125 MHz, which is the link's transmitter's. The periods here
/// are for the link's own check alone, which looks at nothing but how the
/// board's compares with the line's.
struct Board;
impl Clock for Board {
    const NAME: &'static str = "clk_board";
    const PERIOD: u64 = 8;
}

/// The other board's, recovered from the line.
struct Line;
impl Clock for Line {
    const NAME: &'static str = "clk_line";
    const PERIOD: u64 = 8;
}

/// How long the simulator may take for an answer: a tenth of a second of the
/// host's 50 MHz, in 23 bits.
///
/// An access of the pair's program waits for no target cycle and so for
/// nothing that comes over the cable. Its registers answer at once. `STEP`, the
/// one that could be held, is a queue of two words in front of the bridge, and
/// the bridge takes the next when the step before is done; the program asks
/// for a step only then. So neither the length of a step nor that of the cable
/// is in this time. A program that asked for three steps without waiting
/// would be held for the first. Another design's bridges need the same look.
/// cut_boards.cc prints what the longest access took.
const WAIT: usize = 5_000_000;
const COUNT: usize = 23;

fn main() {
    // "CUT" and the half's number.
    let text = match std::env::args().nth(1).as_deref() {
        Some("base") => {
            CutSide::<Standard, 0x4355_5400, WAIT, COUNT, Board, Line>::verilog(
                "cut_side",
            )
        }
        Some("half") => {
            CutSide::<Standard, 0x4355_5401, WAIT, COUNT, Board, Line>::verilog(
                "cut_side",
            )
        }
        other => panic!("`base` or `half`, not {other:?}"),
    };
    print!("{text}");
}
