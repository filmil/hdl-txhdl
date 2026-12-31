// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An operation with no clocks given. Expected to fail with
// the macro's own message, "say how many clocks `mul` takes".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    p.await
}
