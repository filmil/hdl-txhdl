// SPDX-License-Identifier: Apache-2.0
// Probe for #2212. `&&` between two bits, which Rust keeps for `bool`. Expected
// to fail as it does without the attribute: write `&`.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, (a, d): (In<Bit>, In<U<4>>), q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let (a, d) = (a.get(), d.get());
            if a && a {
                self.r.set(d);
            }
            q.set(self.r);
        }
    }
}

pub fn netlist() -> String {
    let _ = Bit::One;
    Probe::lowered("probe").verilog()
}
