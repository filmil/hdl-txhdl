// SPDX-License-Identifier: Apache-2.0
// Probe for #2238. A `join2` of two children that nothing awaits: the
// netlist had both, and the Rust run steps neither. Expected to fail with
// the macro's own message.
use txhdl::comp::{join2, signal, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Kid {
    pub r: Reg<U<4>>,
}

#[lower]
impl Unit for Kid {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(self.r);
        }
    }
}

#[derive(Trace, Default)]
pub struct Probe {
    pub a: Kid,
    pub b: Kid,
}

#[lower]
impl Unit for Probe {
    async fn run(&mut self, d: In<U<4>>, q: Out<U<4>>) {
        let (mid_out, mid) = signal::<U<4>, DefaultClock>();
        join2(self.a.run(d, mid_out), self.b.run(mid, q));
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
