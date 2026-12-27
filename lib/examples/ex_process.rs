// SPDX-License-Identifier: Apache-2.0
//! The processes of a unit as functions of it. Each is an `async fn` with
//! a loop and a name that says what it does, in an `impl` of the unit's
//! own under `#[lower]`, and `run` joins them. It is the unit with their
//! bodies written in `run` as `async` blocks, in the run and in the
//! netlist, where the ports have the names that `run` gives them (issue
//! 2237).
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
use txhdl::types::U;
use txhdl::{join, lower, Trace};

/// The sum of the last two samples.
#[derive(Trace, Default)]
pub struct LastTwo {
    pub new: Reg<U<8>>,
    pub old: Reg<U<8>>,
}

#[lower]
impl LastTwo {
    /// Takes a sample at each edge, and keeps the one before.
    async fn sample(&self, x: In<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.new.set(x.get());
            self.old.set(self.new);
        }
    }

    /// Shows the sum of the two.
    async fn show(&self, sum: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            sum.set(self.new + self.old);
        }
    }
}

#[lower]
impl Unit for LastTwo {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        join!(self.sample(d), self.show(q)).await;
    }
}

fn main() {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut unit = LastTwo::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("d", &d);
        w.add("last_two", &unit);
        w.add("q", &q);
        w.start();
    }
    let mut sim = Running::new(unit.run(d, q_out));
    println!("  d    q");
    for v in [1u8, 2, 3, 10, 20, 30, 0, 0, 0] {
        d_out.set(U::from(v));
        sim.cycle();
        println!("{v:>3}  {:>3}", q.get().raw());
    }
    stop();
    txhdl::netlist::write_vhdl_from_env(&LastTwo::lowered("last_two"));
    print!("\n{}", LastTwo::verilog("last_two"));
}
