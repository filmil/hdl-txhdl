// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. A function of the file's with the name of one that the
// unit uses, and with its arguments, but the other way round. Expected to
// fail with rustc's "`mux` is ambiguous", E0659.
use txhdl::pipelined;
use txhdl::types::{Bit, U};

pub fn mux(c: Bit, no: U<64>, yes: U<64>) -> U<64> {
    if c.to_bool() {
        yes
    } else {
        no
    }
}

#[pipelined(mul = 3)]
pub async fn f(a: U<32>, b: U<32>) -> U<64> {
    let p = mul(a, b);
    mux(a.bit(0), p.await, U::from(0u8))
}
