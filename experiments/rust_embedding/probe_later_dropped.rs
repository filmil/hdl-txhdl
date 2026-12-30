// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. The value of an operation, dropped where it is made.
// Expected to fail with the text of its `must_use`, "an operation that nobody
// awaits is hardware for nothing".
#![deny(unused_must_use)]
use txhdl::pipeline::ops::mul;
use txhdl::types::U;

pub async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
    mul::<3>(a, b);
    c
}
