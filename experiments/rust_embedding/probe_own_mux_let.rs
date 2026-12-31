// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `let` that gives the name to another function, with
// TxHDL's `mux` in the file. Expected to fail with the macro's own
// message, "is a value here, by a `let`" (#2344).
use txhdl::comp::mux;
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// The other way round than TxHDL's.
fn turned(c: Bit, no: U<8>, yes: U<8>) -> U<8> {
    if c.to_bool() {
        yes
    } else {
        no
    }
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
            let mux = turned;
            let y = mux(x.bit(0), x, U::<8>::from(0u8));
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
