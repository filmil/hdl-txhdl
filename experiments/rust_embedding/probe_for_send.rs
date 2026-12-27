// SPDX-License-Identifier: Apache-2.0
// Probe for #2175. A `send` in an unrolled `for` of a body with two waits.
// Expected to fail with the macro's own message, as an output there is.
use txhdl::comp::{until, Clock, DefaultClock, In, Reg, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, tx: Tx<U<4>>) {
        loop {
            until(DefaultClock::rising, || tx.ready().to_bool()).await;
            for i in 0..1 {
                tx.send(d.get() + i);
            }
            DefaultClock::rising().await;
            self.r.set(d.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
