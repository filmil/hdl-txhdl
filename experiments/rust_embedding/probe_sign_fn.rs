// SPDX-License-Identifier: Apache-2.0
// Probe for #2390. The same in a lowered function. Expected to
// fail: "the `.raw()` of a signed value loses its sign in a netlist".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, I};
use txhdl::{lower, Trace};

#[lower]
pub fn below(a: I<4>, b: I<4>) -> Bit {
    Bit::from(a.raw() < b.raw())
}

#[derive(Trace, Default)]
pub struct Below {}

#[lower]
impl Unit for Below {
    async fn run(&mut self, (x, y): (In<I<4>>, In<I<4>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            q.set(below(x.get(), y.get()));
        }
    }
}
