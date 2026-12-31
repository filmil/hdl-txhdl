// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A lowered function and a plain one of one name, each
// under a `#[cfg(..)]`. Expected to fail with the macro's own message, "it
// is there more than once".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[cfg(any())]
#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}
#[cfg(not(any()))]
pub fn next(a: U<8>) -> U<8> {
    a + 2
}

#[derive(Trace, Default)]
pub struct Add {}

#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(next(d.get()));
        }
    }
}
