// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A method as a process beside a loop in a `join!`: it is
// one in the Rust run, and the lowering reads none. Expected to fail with the
// macro's own message.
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
        let this = &*self;
        join!(this.show(&q), async {
            loop {
                DefaultClock::rising().await;
                this.r.set(d.get());
            }
        },)
        .await;
    }
}

impl Probe {
    async fn show(&self, q: &Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            q.set(self.r.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
