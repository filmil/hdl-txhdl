// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. An argument as a field's value in a struct, with the name
// and the type of the unit's own `tag`. Expected to fail with the macro's
// own message, "with no `{` in it".
use txhdl::pipelined;
use txhdl::types::U;
use txhdl::{Transaction, Value};

#[derive(Transaction, Value, Clone, Copy, Default)]
pub struct Pair {
    pub of: U<2>,
    pub product: U<64>,
}

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>, tag: U<2>) -> Pair {
    let p = mul(a, b);
    Pair {
        of: tag,
        product: (p.await),
    }
}
