// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A function beside a child in a `join2`, by a `join!`: the
// netlist would have the child alone. Expected to fail with the macro's own
// message.
use txhdl::comp::{join2, Clock, DefaultClock, In, Out, Reg, Unit};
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
    pub a: Kid,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join2(self.a.run(d, q), join!(count())).await;
    }
}

async fn count() {
    loop {
        DefaultClock::rising().await;
        println!("a turn");
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
