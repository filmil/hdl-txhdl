// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A `let` in what the function gives. Expected to fail with
// the macro's own message, "with no `{` in it".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    {
        let c = p.await;
        c + c
    }
}
