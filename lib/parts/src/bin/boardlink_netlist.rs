// SPDX-License-Identifier: Apache-2.0
//! The Verilog of one end of the link between two boards, on standard
//! output, for a synthesis run that says how fast it can go and what it
//! costs (issue 2299).
//!
//! The argument is the characters a clock, `2` or `4`. Both shapes have
//! the same line rate, so the first wants 250 MHz and the second 125.
//! The rest is the same in both: two channels of 256-bit words, eight
//! words each way, and the times the documents give.
//!
//! The periods here are for the part's own check, which looks at nothing
//! but how the board's compares with the line's, so one set serves both
//! shapes. What the synthesis holds the clocks to is in the constraints.
use txhdl::comp::Clock;
use txhdl_parts::boardlink::{BoardLink, Standard};

/// The host's clock.
pub struct Host;
impl Clock for Host {
    const NAME: &'static str = "clk_host";
    const PERIOD: u64 = 20;
}

/// The board's own clock, which is the transmitter's.
pub struct Board;
impl Clock for Board {
    const NAME: &'static str = "clk_board";
    const PERIOD: u64 = 4;
}

/// The clock recovered from the line.
pub struct Line;
impl Clock for Line {
    const NAME: &'static str = "clk_line";
    const PERIOD: u64 = 4;
}

/// Prints one end with `$chars` characters a clock. The end is built
/// first, since it is `default()` that checks the parameters.
macro_rules! print_end {
    ($chars:literal, $line:literal) => {{
        type End = BoardLink![
            Config = Standard,
            CHANNELS = 2,
            WIDTH = 256,
            LIMBS = 2,
            BODY = 288,
            BODY_LIMBS = 3,
            CHARS = $chars,
            LINE = $line,
            SESSION = 16,
            ADDR = 3,
            DEPTH = 8,
            PTRS = 4,
            HostClock = Host,
            BoardClock = Board,
            LineClock = Line,
        ];
        let _ = End::default();
        print!("{}", End::verilog("board_link"));
    }};
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("2") => print_end!(2, 16),
        Some("4") => print_end!(4, 32),
        other => panic!("2 or 4 characters a clock, not {other:?}"),
    }
}
