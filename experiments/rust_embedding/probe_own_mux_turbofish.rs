// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `mux` of the file's own with its type named. Expected
// to fail, by whatever message.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// The other way round than TxHDL's.
fn mux<T>(c: Bit, no: T, yes: T) -> T {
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
            let y = mux::<U<8>>(x.bit(0), x, U::<8>::from(0u8));
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
