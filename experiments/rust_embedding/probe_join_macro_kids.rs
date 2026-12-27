// SPDX-License-Identifier: Apache-2.0
// Probe for #2236. A `join!` of children that nothing awaits: the netlist
// would have them and the Rust run not. Expected to fail with the macro's own
// message.
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::U;
use txhdl::{join, lower, Trace};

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
            q.set(self.r.get());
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
        let (mid_tx, mid_rx) = signal::<U<4>, DefaultClock>();
        join!(self.a.run(d, mid_tx), self.b.run(mid_rx, q));
    }
}

pub fn netlist() -> String {
    Probe::lowered("probe").verilog()
}
