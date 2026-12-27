// SPDX-License-Identifier: Apache-2.0
// Probe for #2174. An assignment to a `let mut` from before an `if` that has
// a wait inside, under that `if`. Expected to fail with the macro's own
// message: the assignment would be made whether the condition holds or not.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, (d, c): (In<U<4>>, In<Bit>), q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let mut a = d.get();
            if c.get() == Bit::One {
                a = a + 1;
                self.r.set(a);
                DefaultClock::rising().await;
            }
            q.set(self.r.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
