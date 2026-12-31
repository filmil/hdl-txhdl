// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An operation with the name of its operand. Both operands
// are the argument, so the types fit when the unit takes them for its
// product. Expected to fail with the macro's own message, "`p` is an
// argument too".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(p: U<32>, b: U<32>) -> U<64> {
    let p = mul(p, p);
    p.await
}
