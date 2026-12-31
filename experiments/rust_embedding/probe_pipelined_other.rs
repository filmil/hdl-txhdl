// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value of another call, kept outside of the function.
// Expected to fail with the macro's own message, "only the value of an
// operation of this call is awaited".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    p.await + KEPT.take().await
}
