// SPDX-License-Identifier: Apache-2.0
// Probe for #2238. A `join_all` that the lowering does not read, as a
// statement of its own. Expected to fail with the macro's own message.
use txhdl::comp::{join_all, Clock, DefaultClock, In, Out, Reg, Unit};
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

#[derive(Trace, Default)]
pub struct Count {
    pub n: Reg<U<4>>,
}

#[lower]
impl Unit for Count {
    async fn run(&mut self, _: (), _: ()) {
        loop {
            DefaultClock::rising().await;
            self.n.set(self.n.get() + 1);
        }
    }
}

#[derive(Trace, Default)]
pub struct Probe {
    pub a: Kid,
    pub more: [Count; 2],
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join_all(self.more.iter_mut().map(|m| m.run((), ()))).await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
