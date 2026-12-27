// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. The loop is taken out of the Rust run by an attribute.
// Expected to fail with the macro's own message: the netlist kept it.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        #[cfg(any())]
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
