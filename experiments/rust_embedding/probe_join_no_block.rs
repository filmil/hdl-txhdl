// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. An argument of a join that is no `async` block. Expected
// to fail with the macro's own message: the netlist had the loop alone.
use txhdl::comp::{join2, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join2(std::future::ready(self.r.set(U::from(5u8))), async {
            loop {
                DefaultClock::rising().await;
                self.r.set(d.get());
                q.set(self.r.get());
            }
        })
        .await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
