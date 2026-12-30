// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `mux` of the file's own with one argument, at which the
// lowering panicked. Expected to fail with the macro's own message, "takes 3
// arguments, and this call has 1".
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

fn mux(x: U<8>) -> U<8> {
    x + 1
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
            let y = mux(x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
