// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A function of the user's with the name of a wire of the
// unit, which its text would mean instead. Expected to fail with the macro's
// own message, "the unit has a name `held` of its own".
use txhdl::pipelined;
use txhdl::types::U;

fn held(v: U<64>) -> U<64> {
    v
}

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    held(p.await)
}
