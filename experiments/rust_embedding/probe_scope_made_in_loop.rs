// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A macro that writes a plain function of a lowered one's
// name, in the loop of `run`. Expected to fail with the macro's own
// message, "the lowering does not see what `plain!` writes" (#2353).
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
