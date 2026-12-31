// SPDX-License-Identifier: Apache-2.0
// Probe for #2238. Two children one after the other: the netlist had both at
// once, and the Rust run never comes to the second. Expected to fail with
// the macro's own message.
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Unit};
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
        self.a.run(d, mid_out).await;
        self.b.run(mid, q).await;
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
