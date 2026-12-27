// SPDX-License-Identifier: Apache-2.0
// Probe for #2175. An output driven in an unrolled `for` of a body with two
// waits. Expected to fail with the macro's own message: an output there is
// a wire chosen by the state, and the loop's code is not sorted into those.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, (d, c): (In<U<4>>, In<Bit>), outs: [Out<Bit>; 2]) {
        loop {
            DefaultClock::rising().await;
            for i in 0..2 {
                outs[i].set(d.get().bit(i) & c.get());
            }
            DefaultClock::rising().await;
            self.r.set(d.get());
        }
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
