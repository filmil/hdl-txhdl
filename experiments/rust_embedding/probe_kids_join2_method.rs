// SPDX-License-Identifier: Apache-2.0
// Probe for #2238. A process of the unit's own in a `join2` beside a child:
// the netlist had the child alone. Expected to fail with the macro's own
// message.
use txhdl::comp::{join2, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Kid {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Kid {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r);
        }
    }
}

async fn tick() {
    loop {
        DefaultClock::rising().await;
    }
}

#[derive(Trace, Default)]
pub struct Probe {
    pub a: Kid,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join2(self.a.run(d, q), tick()).await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
