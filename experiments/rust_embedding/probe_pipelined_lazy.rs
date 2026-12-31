// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A value awaited behind an `&&`, which does not always
// come to its right side. Expected to fail with the macro's own message,
// "with no `&&` in it".
use txhdl::pipelined;
use txhdl::types::{Bit, U};

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> Bit {
    let p = mul(a, b);
    Bit::from((a == b) && (p.await != U::<64>::from(0u8)))
}
