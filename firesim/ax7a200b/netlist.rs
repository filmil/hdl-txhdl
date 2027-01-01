// SPDX-License-Identifier: Apache-2.0
//! The Ethernet host link as the FireSim top on the AX7A200B
//! instantiates it: the Verilog of `host_bridge`, HostLink, LiteMaster
//! and the board's own registers joined, on standard output (issues
//! 1931 and 2259).
//!
//! The argument is the design's device number on the wire, the driver's
//! `+device=`: 5, or 6 for the second of two boards on one switch (issue
//! 2376).
use board_regs::BoardBridge;

fn main() {
    let device = std::env::args().nth(1);
    let text = match device.as_deref() {
        Some("5") => BoardBridge::<5>::verilog("host_bridge"),
        Some("6") => BoardBridge::<6>::verilog("host_bridge"),
        other => panic!("a device number, 5 or 6, and not {other:?}"),
    };
    print!("{text}");
}
