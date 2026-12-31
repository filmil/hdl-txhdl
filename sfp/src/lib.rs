// SPDX-License-Identifier: Apache-2.0
//! The two SFP cages of the Alinx AX7A200B: a bit error test of their two
//! serial lanes (issue 2372).
//!
//! The FPGA's transceivers send a pseudo-random pattern and check the one
//! that comes in. What is here counts the errors, sets the lanes up, and
//! lets a host read and write all that through the JTAG cable:
//!
//! - [`checking::Checking`] adds up a lane's errors on the clock that the
//!   receiver recovers from the line, 64 words at a time;
//! - [`counting::Counting`] keeps the lane's counts on the board's clock,
//!   says whether the lane is good, and asks for a new start of a receiver
//!   that finds nothing;
//! - [`sending::Sending`] sets the pattern of a transmitter and makes a
//!   single wrong word;
//! - [`readout::Readout`] is the register that the cable reaches.
//!
//! The transceivers, their clocks and the pins are in `board/`, and the
//! resets of the transceivers are [`txhdl_parts::gtp`]'s. The page numbers
//! are those of the transceivers' guide, UG482 (v1.9).
#![deny(missing_docs)]
use txhdl::comp::Clock;

pub mod checking;
pub mod counting;
pub mod readout;
pub mod sending;

/// The board's clock, 125 MHz. A tick of the simulation is a nanosecond.
pub struct Board;

impl Clock for Board {
    const NAME: &'static str = "clk_board";
    const PERIOD: u64 = 8;
}

/// The clock of the words that are sent, 250 MHz: one of 20 bits with each
/// edge, which is 5 Gb/s. It comes from the same source as the board's, and
/// each edge of that is one of this.
pub struct Line;

impl Clock for Line {
    const NAME: &'static str = "clk_line";
    const PERIOD: u64 = 4;
}

/// The clock of the words that are received, which the receiver recovers
/// from the line. It is as fast as [`Line`], to within the difference of the
/// two boards' oscillators, and stands still or runs wild without a signal.
pub struct Recovered;

impl Clock for Recovered {
    const NAME: &'static str = "clk_recovered";
    const PERIOD: u64 = 4;
    const PHASE: u64 = 1;
}

/// The JTAG cable's clock, as `BSCANE2` hands it to the logic: about 30 MHz,
/// as fast as `lib/board/bscan_user4.xdc` has it.
pub struct Cable;

impl Clock for Cable {
    const NAME: &'static str = "tck";
    const PERIOD: u64 = 34;
    const PHASE: u64 = 3;
}
