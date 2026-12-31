// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An argument and an operation whose parts would have one
// name: the first stage's mark of `wait`, and the cell of `v`. Expected to
// fail with the macro's own message, "two parts of the unit would be called
// `wait0_v`".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, v: U<32>) -> U<64> {
    let wait = mul(a, v);
    wait.await + v.zext::<64>()
}
