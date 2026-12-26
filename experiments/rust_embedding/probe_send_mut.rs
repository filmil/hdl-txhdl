// SPDX-License-Identifier: Apache-2.0
// Probe for #2170. A `send` under an `if` that assigns to a `let mut`.
// Expected to fail with the macro's own message: the netlist makes the
// send after the whole `if`, where the variable has its last value.
use txhdl::comp::{Clock, DefaultClock, In, Reg, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Offer {
    pub last: Reg<U<4>>,
}

#[lower]
impl Unit for Offer {
    async fn run(&mut self, (d, c): (In<U<4>>, In<Bit>), tx: Tx<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let mut a = U::<4>::from(1u8);
            if c.get() == Bit::One {
                a = d.get();
                tx.send(a);
            }
            self.last.set(a);
        }
    }
}

pub fn netlist() -> String {
    Offer::lowered("offer").verilog()
}
