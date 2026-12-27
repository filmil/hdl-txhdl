// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. A child's `run` joined with a loop. Expected to fail with
// the macro's own message: the netlist had the loop alone.
use txhdl::comp::{join2, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Kid {
    pub n: Reg<U<4>>,
}

#[lower]
impl Unit for Kid {
    async fn run(&mut self, _i: (), _o: ()) {
        loop {
            DefaultClock::rising().await;
            self.n.set(self.n + 1);
        }
    }
}

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
    pub kid: Kid,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        join2(self.kid.run((), ()), async {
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
