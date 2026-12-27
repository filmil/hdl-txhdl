// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A `join!` of nothing. Expected to fail with the macro's
// own message.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{join, lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join!().await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
