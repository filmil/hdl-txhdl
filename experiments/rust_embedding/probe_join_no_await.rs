// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. A join of loops that nothing awaits. Expected to fail
// with the macro's own message: the Rust run never does it.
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
        let this = &*self;
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    this.r.set(d.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    q.set(this.r.get());
                }
            },
        );
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
