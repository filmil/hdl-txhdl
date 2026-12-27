// SPDX-License-Identifier: Apache-2.0
// Probe for #2196. The condition of a wait reads a `let` from before that
// wait. Expected to fail with the macro's own message, as in a statement.
use txhdl::comp::{until, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let a = d.get() + 1;
            q.set(a);
            until(DefaultClock::rising, || a == 3).await;
            self.r.set(d.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
