// SPDX-License-Identifier: Apache-2.0
// Probe for #2353. A macro of the user's own that writes a function, in the
// loop of `run`, whose name is a lowered one's at the top of the file.
// Expected to fail with the macro's own message, "cannot lower".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

macro_rules! plain {
    ($name:ident) => {
        fn $name(a: U<8>) -> U<8> {
            a + 2
        }
    };
}

#[derive(Trace, Default)]
pub struct Add {}

#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            plain!(next);
            q.set(next(d.get()));
        }
    }
}
