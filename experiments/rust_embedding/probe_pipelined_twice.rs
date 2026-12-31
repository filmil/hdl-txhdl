// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value that is awaited twice. Expected to fail with the
// macro's own message, "`p` is awaited more than once".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    p.await + p.await
}
