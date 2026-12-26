// SPDX-License-Identifier: Apache-2.0
//! Where `.raw()` cuts a value.
//!
//! The sum of two four-bit values is four bits wide, and `.raw()` makes
//! an integer of those four bits: a wider register or a wider value to
//! compare with does not bring the carry back. The netlist gives such a
//! sum a wire of its own width, since Verilog would size it by what it
//! goes into, and VHDL would refuse it there (issue 2151).
//!
//! The adder takes two values, the sum that is expected, eight bits
//! wide, and a length. It sends the sum, or 255 when it is not the one
//! expected, four fewer times than the length says: a loop whose bound
//! is computed, and holds no turn for a length of four. The run is
//! checked against the netlist under nvc and Verilator.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    chan, mux, now, Clock, DefaultClock, Reg, Running, Rx, Tx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace, Transaction as TransactionDerive, Value};

// begin{unit}
/// Two values to add, what the sum should be, and a length.
#[derive(TransactionDerive, Value, Clone, Copy, Default)]
pub struct Job {
    /// One value.
    pub a: U<4>,
    /// The other.
    pub b: U<4>,
    /// The sum expected.
    pub want: U<8>,
    /// Four more than how many times the sum goes.
    pub len: U<4>,
}

/// Adds a job's values and sends the sum.
#[derive(Trace, Default)]
pub struct Adder {
    /// The sum, wider than it can be.
    pub sum: Reg<U<8>>,
    /// Whether it is the one expected.
    pub same: Reg<Bit>,
    /// The job's length.
    pub len: Reg<U<4>>,
}

#[lower]
impl Unit<Rx<Job>, Tx<U<8>>> for Adder {
    async fn run(&mut self, jobs: Rx<Job>, out: Tx<U<8>>) {
        loop {
            let job = jobs.wait().await;
            self.sum.set((job.a + job.b).raw());
            self.same
                .set(Bit::from((job.a + job.b).raw() == job.want.raw()));
            self.len.set(job.len);
            DefaultClock::rising().await;
            for _ in 0..(self.len.get() - 4).raw() as usize {
                DefaultClock::rising().await;
                out.send(mux(
                    self.same.get(),
                    self.sum.get(),
                    U::<8>::from(255u8),
                ));
            }
        }
    }
}
// end{unit}

fn main() {
    let (job_tx, jobs) = chan::<Job, DefaultClock>();
    let (out, out_rx) = chan::<U<8>, DefaultClock>();
    let mut adder = Adder::default();
    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("jobs", &jobs);
        w.add("adder", &adder);
        w.add("out", &out);
        w.start();
    }
    let mut sim = Running::new(adder.run(jobs, out));
    // 15 and 15 make 14, sent twice; 3 and 4 do not make 9; 9 and 8
    // make 1, sent no times; 1 and 2 make 3.
    let plan = [
        (15u8, 15u8, 14u8, 6u8),
        (3, 4, 9, 5),
        (9, 8, 1, 4),
        (1, 2, 3, 5),
    ];
    let mut next = 0usize;
    let mut got: Vec<u8> = Vec::new();
    println!(" t job          out");
    for _ in 0..20u32 {
        let job = if next < plan.len() && job_tx.ready().to_bool() {
            let (a, b, want, len) = plan[next];
            job_tx.send(Job {
                a: U::from(a),
                b: U::from(b),
                want: U::from(want),
                len: U::from(len),
            });
            next += 1;
            format!("{a}+{b}={want}? {len}")
        } else {
            "-".to_string()
        };
        let sent = match out_rx.recv() {
            Some(v) => {
                got.push(v.raw() as u8);
                v.raw().to_string()
            }
            None => "-".to_string(),
        };
        sim.cycle();
        println!("{:2} {job:<12} {sent:>3}", now());
    }
    assert_eq!(got, [14, 14, 255, 3], "each sum cut to four bits");
    stop();
    let net = Adder::lowered("adder");
    txhdl::netlist::write_vhdl_from_env(&net);
    print!("\n{}", net.verilog());
}
