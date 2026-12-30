// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A plain function in the body of a lowered one, and a
// lowered one of that name at the top of the file. Expected to fail with
// rustc's "no function or associated item named `lowered` found for struct
// `after`", E0599.
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

#[lower]
pub fn after(a: U<8>) -> U<8> {
    fn next(a: U<8>) -> U<8> {
        a + 2
    }
    next(a)
}

#[derive(Trace, Default)]
pub struct Add {}

#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(after(d.get()));
        }
    }
}
