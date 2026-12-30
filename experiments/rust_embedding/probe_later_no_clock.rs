// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An operation of no clock, which would have nothing to
// wait for. Expected to fail with E0080, "an operation takes one clock at
// least".
use txhdl::pipeline::ops::{mul, Later};
use txhdl::types::U;

pub fn at_once(a: U<32>, b: U<32>) -> Later<U<64>> {
    mul::<0>(a, b)
}
