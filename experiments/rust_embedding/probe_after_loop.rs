// SPDX-License-Identifier: Apache-2.0
// Probe for #2197. A statement after a loop with a `break`. Expected to fail
// with the macro's own message for the statement, which comes before the one
// for the `break`: no loop of a netlist ends.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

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
            q.set(self.r.get());
            if d.get() == 3 {
                break;
            }
        }
        self.r.set(U::from(5u8));
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
