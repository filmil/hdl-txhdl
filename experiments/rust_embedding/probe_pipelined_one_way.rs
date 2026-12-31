// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value awaited on one way through and not on the other:
// the function would end at once there, and the unit would wait. Expected to
// fail with the macro's own message, "with no `if` in it".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    if a == b {
        p.await
    } else {
        U::from(0u8)
    }
}
