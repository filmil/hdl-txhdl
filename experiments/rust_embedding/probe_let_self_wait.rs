// SPDX-License-Identifier: Apache-2.0
// Probe for #2179. A `let` after a wait that takes the name of one from
// before it and reads that one. Expected to fail with the macro's own
// message: a `let` is a wire, and does not hold its value across a wait.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<8>>,
    pub s: Reg<U<8>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let a = d.get();
            self.r.set(a);
            DefaultClock::rising().await;
            let a = a + 1;
            self.s.set(a);
            q.set(self.s.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
