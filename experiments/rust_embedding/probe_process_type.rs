// SPDX-License-Identifier: Apache-2.0
// Probe for #2237. A process whose `impl` names the unit's parameter
// otherwise. Expected to fail with the macro's own message.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Probe<const N: usize> {
    pub r: Reg<U<4>>,
}

#[lower]
impl<const N: usize> Unit for Probe<N> {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        self.step(d, q).await;
    }
}

#[lower]
impl<const M: usize> Probe<M> {
    async fn step(&self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r);
        }
    }
}

pub fn netlist() -> String {
    Probe::<1>::lowered("probe").verilog()
}
