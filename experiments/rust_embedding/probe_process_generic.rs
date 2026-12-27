// SPDX-License-Identifier: Apache-2.0
// Probe for #2237. A process with a parameter of its own. Expected to fail
// with the macro's own message.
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
        self.step::<1>(d, q).await;
    }
}

#[lower]
impl Probe {
    async fn step<const N: usize>(&self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r);
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
