// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An argument whose cell would have the name of a mark of
// the station. Expected to fail with the macro's own message, "two parts of
// the unit would be called `wait0_busy`".
use txhdl::pipelined;
use txhdl::types::U;

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, busy: U<32>) -> U<64> {
    let p = mul(a, busy);
    p.await + busy.zext::<64>()
}
