// SPDX-License-Identifier: Apache-2.0
//! The Ethernet host link as the FireSim top on the AX7A200B
//! instantiates it: the Verilog of `host_bridge`, HostLink, LiteMaster
//! and the board's own registers joined, on standard output (issues
//! 1931 and 2259).
use board_regs::BoardBridge;

/// The design's device number on the wire; the driver's `+device=`.
const DEVICE: usize = 5;

fn main() {
    print!("{}", BoardBridge::<DEVICE>::verilog("host_bridge"));
}
