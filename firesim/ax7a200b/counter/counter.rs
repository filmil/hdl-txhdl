// SPDX-License-Identifier: Apache-2.0
//! A counter for FireSim to step (issue 2229): it loads a value, and then
//! adds another in every cycle. So after a load, `n` cycles leave
//! `a + n * b` in it, and a cycle too many or too few shows at once.
//!
//! Its ports are those of FireSim's GCD example, whose circuit and host
//! harness run it as a Verilog black box.
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// The counter. It holds zero from the start.
#[derive(Trace, Default)]
pub struct Counter {
    pub count: Reg<U<16>>,
}

#[lower]
impl Unit for Counter {
    async fn run(
        &mut self,
        (a, b, e): (In<U<16>>, In<U<16>>, In<Bit>),
        (z, v): (Out<U<16>>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            let next = self.count + b.get();
            self.count.set(mux(e.get(), a.get(), next));
            z.set(self.count.get());
            v.set(self.count == 0);
        }
    }
}
