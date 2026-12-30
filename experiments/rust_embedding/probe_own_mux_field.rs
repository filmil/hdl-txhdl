// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `mux` of the file's own as the value of a field.
// Expected to fail with rustc's "expected fn item, found a different fn
// item", E0308.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace, Transaction, Value};

/// The other way round than TxHDL's.
fn mux(c: Bit, no: U<8>, yes: U<8>) -> U<8> {
    if c.to_bool() {
        yes
    } else {
        no
    }
}

#[derive(Transaction, Value, Clone, Copy, Default)]
pub struct Pair {
    pub low: U<8>,
    pub high: U<8>,
}

#[derive(Trace, Default)]
pub struct Pick {}

#[lower]
impl Unit for Pick {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<Pair>) {
        loop {
            DefaultClock::rising().await;
            let x = inp.head();
            let go = inp.peek().is_some() & out.ready();
            let _ = inp.recv_if(out.ready());
            let y = Pair {
                low: mux(x.bit(0), x, U::<8>::from(0u8)),
                high: x,
            };
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
