// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. The value of an operation, given a name and never
// awaited. Expected to fail with "unused variable: `p`".
#![deny(unused_variables)]
use txhdl::pipeline::ops::mul;
use txhdl::types::U;

pub async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
    let p = mul::<3>(a, b);
    c
}
