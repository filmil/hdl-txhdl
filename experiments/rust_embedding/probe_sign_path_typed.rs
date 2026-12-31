// SPDX-License-Identifier: Apache-2.0
// Probe for #2390. The method called by its path, with the width.
// Expected to fail, as a function without a lowering.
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
            q.set(Bit::from(I::<4>::raw(x.get()) < I::<4>::raw(y.get())));
        }
    }
}
