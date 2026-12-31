// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An operand with the name of the operation, a constant of
// the file's. Rust lets no `let` shadow a constant, so this only says it
// sooner. Expected to fail with the macro's own message, "`p` is this
// operation itself".
use txhdl::pipelined;
use txhdl::types::U;

#[allow(non_upper_case_globals)]
const p: U<32> = U::<32>::new(7);

#[pipelined(mul = 3)]
pub async fn f(b: U<32>) -> U<64> {
    let p = mul(p, b);
    p.await
}
