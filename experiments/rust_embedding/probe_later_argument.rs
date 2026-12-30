// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value that is still to come, handed to another call as
// its argument. Expected to fail with E0277, since a channel takes no
// `Later`: it is not a `Transaction`.
use txhdl::comp::{chan, DefaultClock};
use txhdl::pipeline::ops::Later;
use txhdl::types::U;

pub fn hand_on(p: Later<U<64>>) {
    let (tx, _rx) = chan::<Later<U<64>>, DefaultClock>();
    tx.send(p);
}
