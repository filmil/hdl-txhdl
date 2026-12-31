// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. The value of an operation that is never awaited, under a
// name that Rust says nothing about. Expected to fail with the macro's own
// message, "`_p` is never awaited".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let _p = mul(a, b);
    a.zext::<64>()
}
