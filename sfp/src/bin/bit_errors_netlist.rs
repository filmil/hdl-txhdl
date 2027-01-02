// SPDX-License-Identifier: Apache-2.0
//! The Verilog of the bit error test's units, for the board's top.
use sfp::checking::Checking;
use sfp::counting::{Counting, GOOD, RETRY, SETTLE};
use sfp::readout::Readout;
use sfp::sending::Sending;
use txhdl::comp::DefaultClock;
use txhdl_parts::gtp::{self, PllReset, RxReset, TxReset};

type Pll = PllReset![LOCK = gtp::LOCK, Domain = DefaultClock];
type Tx = TxReset![LATEST = gtp::LATEST, Domain = DefaultClock];
type Rx = RxReset![
    RECOVERY = gtp::RECOVERY,
    LATEST = gtp::LATEST,
    Domain = DefaultClock
];

fn main() {
    print!("{}", Checking::verilog("sfp_checking"));
    print!(
        "\n{}",
        Counting::<SETTLE, GOOD, RETRY>::verilog("sfp_counting")
    );
    print!("\n{}", Sending::verilog("sfp_sending"));
    print!("\n{}", Readout::verilog("sfp_readout"));
    print!("\n{}", Pll::verilog("pll_reset"));
    print!("\n{}", Tx::verilog("tx_reset"));
    print!("\n{}", Rx::verilog("rx_reset"));
}
