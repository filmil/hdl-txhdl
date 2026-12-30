// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. An `sra` of the file's own, which shifts in zeros.
// Expected to fail with rustc's "expected fn item, found a different fn
// item", E0308.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

fn sra(x: U<8>, k: usize) -> U<8> {
    x >> k
}

#[derive(Trace, Default)]
pub struct Pick {}

#[lower]
impl Unit for Pick {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = inp.head();
            let go = inp.peek().is_some() & out.ready();
            let _ = inp.recv_if(out.ready());
            let y = sra(x, 2);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
