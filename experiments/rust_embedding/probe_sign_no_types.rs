// SPDX-License-Identifier: Apache-2.0
// Probe for #2390. The method with an empty `::<>`. Expected to
// fail: "method `raw::<..>` is not lowered".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, I};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Below {}

// The formatter would take the `::<>` away.
#[lower]
#[rustfmt::skip]
impl Unit for Below {
    async fn run(&mut self, (x, y): (In<I<4>>, In<I<4>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            q.set(Bit::from(x.get().raw::<>() < y.get().raw::<>()));
        }
    }
}
