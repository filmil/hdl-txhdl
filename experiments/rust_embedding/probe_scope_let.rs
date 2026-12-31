// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A `let` in the loop that gives the name of the lowered
// function at the top to another. Expected to fail with a message of the
// macro's own, by one of two checks.
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

fn other(a: U<8>) -> U<8> {
    a + 2
}

#[derive(Trace, Default)]
pub struct Add {}

#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let next = other;
            q.set(next(d.get()));
        }
    }
}
