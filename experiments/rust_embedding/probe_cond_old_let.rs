// SPDX-License-Identifier: Apache-2.0
// Probe for #2196. The condition of an `if` that waits reads a `let` from
// before an earlier wait. Expected to fail with the macro's own message: the
// `let` is a wire, and by then it is that of a later turn.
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
            let a = d.get() + 1;
            q.set(a);
            DefaultClock::rising().await;
            if a == 3 {
                DefaultClock::rising().await;
            }
            self.r.set(d.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
