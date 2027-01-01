// SPDX-License-Identifier: Apache-2.0
// Probe for #2390. A field of a struct. Expected to
// fail: "the `.raw()` of a signed value loses its sign in a netlist".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, I, U};
use txhdl::{lower, Trace, Value};

#[derive(Clone, Copy, Default, Value)]
pub struct Point {
    pub at: I<4>,
    pub tag: U<4>,
}

#[derive(Trace, Default)]
pub struct Below {}

#[lower]
impl Unit for Below {
    async fn run(&mut self, p: In<Point>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            q.set(Bit::from(p.get().at.raw() < 0));
        }
    }
}
