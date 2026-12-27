// SPDX-License-Identifier: Apache-2.0
// Probe for #2179. `let mut a = a + 1` after a wait reads the `a` from before
// it. Expected to fail with the macro's own message, as without the `mut`.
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
        loop {
            DefaultClock::rising().await;
            let mut a = d.get();
            a = a + 1;
            q.set(a);
            DefaultClock::rising().await;
            let mut a = a + 1;
            a = a + d.get();
            self.r.set(a);
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
