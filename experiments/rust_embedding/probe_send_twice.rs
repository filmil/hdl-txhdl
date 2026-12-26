// SPDX-License-Identifier: Apache-2.0
// Probe for #2170. Two sends on one channel, in two arms of an `if`.
// Expected to fail with the macro's own message: each `send` under an
// `if` is one drive of the channel's wires, so there can be one.
use txhdl::comp::{Clock, DefaultClock, In, Reg, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Either {
    pub last: Reg<U<4>>,
}

#[lower]
impl Unit for Either {
    async fn run(&mut self, (d, c): (In<U<4>>, In<Bit>), tx: Tx<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let mut a = d.get();
            if c.get() == Bit::One {
                tx.send(a);
                a = a + 1;
            } else {
                a = a + 2;
                tx.send(a);
            }
            self.last.set(a);
        }
    }
}

pub fn netlist() -> String {
    Either::lowered("either").verilog()
}
