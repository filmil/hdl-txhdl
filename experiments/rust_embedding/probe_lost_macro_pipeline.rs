// SPDX-License-Identifier: Apache-2.0
// Probe for #2353. A macro of the user's own that writes a function, in a
// function under `#[pipeline]`, whose name is an operator's. Expected to
// fail with the macro's own message, "cannot lower".
use txhdl::pipeline;
use txhdl::pipeline::{add, mul};
use txhdl::types::U;

macro_rules! other {
    ($name:ident) => {
        async fn $name(a: U<64>, b: U<64>) -> U<64> {
            a - b
        }
    };
}

#[pipeline(mul = 1, add = 1)]
pub async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
    other!(add);
    let p = mul(a, b).await;
    add(p, c).await
}

pub async fn sum(a: U<64>, b: U<64>) -> U<64> {
    add(a, b).await
}
