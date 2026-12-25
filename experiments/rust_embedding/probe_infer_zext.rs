// SPDX-License-Identifier: Apache-2.0
//! Probe 15d. Expected to fail: an extension with its width left to
//! inference (issue 2148). Rust infers eight bits from the register, and
//! cuts the sum at four before it extends it. The lowering sees no types,
//! and without the width the netlist would keep the sum's carry.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Sum {
    pub sum: Reg<U<8>>,
}

#[lower]
impl Unit for Sum {
    async fn run(&mut self, (a, b): (In<U<4>>, In<U<4>>), y: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.sum.set((a.get() + b.get()).zext());
            y.set(self.sum);
        }
    }
}
