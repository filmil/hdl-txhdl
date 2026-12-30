// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value awaited through a reference, by which it could be
// awaited again. Expected to fail with the macro's own message, "with no `&`
// in it".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    (&mut p).await
}
