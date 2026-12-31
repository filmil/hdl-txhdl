// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. Two operations, which are for the next step. Expected to
// fail with the macro's own message, "a pipeline has one operation and one
// wait for now".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    let q = mul(b, a);
    p.await + q.await
}
