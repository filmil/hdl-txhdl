// SPDX-License-Identifier: Apache-2.0
// Probe for #2158. A `for` that waits, whose upper bound reads a local.
// Expected to fail with the macro's own message: the width of the loop's
// counter is evaluated inside `lowered`, where there is no local. The
// bound that reads the register, `self.n.get().raw() as usize`, lowers.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Count {
    pub n: Reg<U<4>>,
    pub turns: Reg<U<8>>,
}

#[lower]
impl Unit for Count {
    async fn run(&mut self, len: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(len.get());
            DefaultClock::rising().await;
            let n = self.n.get().raw();
            for _ in 0..n as usize {
                DefaultClock::rising().await;
                self.turns.set(self.turns.get() + 1);
            }
            q.set(self.turns.get());
        }
    }
}

pub fn netlist() -> String {
    Count::lowered("count").verilog()
}
