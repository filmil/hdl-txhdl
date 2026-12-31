// SPDX-License-Identifier: Apache-2.0
// Probe for #2390. The same through a `let`. Expected to
// fail: "the `.raw()` of a signed value loses its sign in a netlist".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, I};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Below {}

#[lower]
impl Unit for Below {
    async fn run(&mut self, (x, y): (In<I<4>>, In<I<4>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let (a, b) = (x.get(), y.get());
            q.set(Bit::from(a.raw() < b.raw()));
        }
    }
}
