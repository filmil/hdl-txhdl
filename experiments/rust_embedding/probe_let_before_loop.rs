// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. A `let` before the loop that is no name for `self`.
// Expected to fail with the macro's own message: the loop read a net of that
// name, which nothing drives.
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
        let first = d.get();
        loop {
            DefaultClock::rising().await;
            self.r.set(first);
            q.set(self.r.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
