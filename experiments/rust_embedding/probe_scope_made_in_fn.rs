// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A macro that writes a plain function of a lowered one's
// name, in a lowered function. Expected to fail with the macro's own
// message, "would not be in the netlist" (#2342).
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

#[lower]
pub fn after(a: U<8>) -> U<8> {
    plain!(next);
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
