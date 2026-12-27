// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. A register set before the loop. Expected to fail with the
// macro's own message: the netlist did not have it.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
    pub n: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        self.n.set(U::from(5u8));
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r.get() + self.n.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
