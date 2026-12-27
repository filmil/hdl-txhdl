// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A `join!` in the body of a loop, which would be left
// out of the netlist as `println!` is. Expected to fail with the macro's own
// message.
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
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            join!(async {
                q.set(self.r.get());
            })
            .await;
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
