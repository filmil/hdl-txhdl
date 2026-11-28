// SPDX-License-Identifier: Apache-2.0
//! The memory of a run with a pipeline, against its length (issue 2093).
//!
//! `drive` over `pipeline::add`, with a source that offers a
//! transaction at every edge and a sink that takes every result, runs
//! the number of cycles given as the first argument. It checks that
//! every result came out once, in order, and one more than what went
//! in. Then it prints one line: the cycles, the transactions offered
//! and taken, the results, the wall time in milliseconds, and the peak
//! resident set size in kibibytes, read from `VmHWM` in
//! `/proc/self/status`, so on Linux only. Given a second argument, it
//! fails if the peak is above that many kibibytes.
//!
//! A run's memory should depend on the processes alive, a pipeline's
//! depth here, and not on the transactions ever taken.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;
use txhdl::comp::{chan, join2, Clock, DefaultClock, Running};
use txhdl::pipeline::{add, drive};
use txhdl::types::U;

async fn inc(x: U<32>) -> U<32> {
    add(x, U::<32>::from(1u32)).await
}

/// The peak resident set size, in kibibytes.
fn peak_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status")
        .expect("/proc/self/status, which Linux has");
    s.lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .expect("a VmHWM line in kB")
}

fn main() {
    let mut args = std::env::args().skip(1);
    let cycles: u64 = args
        .next()
        .and_then(|a| a.parse().ok())
        .expect("usage: proc_growth CYCLES [MAX_KIB]");
    let max_kib: Option<u64> =
        args.next().map(|a| a.parse().expect("MAX_KIB, a number"));
    let (in_tx, in_rx) = chan::<U<32>, DefaultClock>();
    let (out_tx, out_rx) = chan::<U<32>, DefaultClock>();
    let sent = Rc::new(Cell::new(0u64));
    let n = sent.clone();
    let source = async move {
        loop {
            DefaultClock::rising().await;
            if in_tx.ready().to_bool() {
                in_tx.send(U::<32>::from(n.get() as u32));
                n.set(n.get() + 1);
            }
        }
    };
    let mut sim = Running::new(join2(source, drive(inc, in_rx, out_tx)));
    let start = Instant::now();
    let mut got = 0u64;
    for _ in 0..cycles {
        if let Some(v) = out_rx.recv() {
            assert_eq!(v.raw() as u64, (got + 1) & 0xffff_ffff, "in order");
            got += 1;
        }
        sim.cycle();
    }
    let ms = start.elapsed().as_millis();
    let sent = sent.get();
    assert!(cycles < 100 || got > 0, "no result in {cycles} cycles");
    assert!(got <= sent && sent - got <= 8, "{got} results of {sent}");
    let peak = peak_kib();
    println!(
        "cycles {cycles} transactions {sent} results {got} ms {ms} \
         peak_kib {peak}"
    );
    if let Some(max) = max_kib {
        assert!(peak <= max, "a peak of {peak} KiB, above {max}");
    }
}
