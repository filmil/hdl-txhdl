// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An operation of no clock. Expected to fail with the
// macro's own message, "one at least and 62 at most, not `0`".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 0)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    p.await
}
