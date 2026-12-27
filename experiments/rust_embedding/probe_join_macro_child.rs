// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A child's `run` beside a loop in a `join!`. Expected to
// fail with the macro's own message, as with `join2` (#2197).
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{join, lower, Trace};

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
            q.set(self.r.get());
        }
    }
}

#[derive(Trace, Default)]
pub struct Probe {
    pub kid: Kid,
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join!(self.kid.run(d.clone(), q), async {
            loop {
                DefaultClock::rising().await;
                self.r.set(d.get());
            }
        })
        .await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
