// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A function `mux` in the body of a closure, with TxHDL's
// in the file. Expected to fail, by whatever message: the call is not
// TxHDL's.
use txhdl::comp::mux;
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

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
            let pick = |a: U<8>| {
                fn mux(c: Bit, no: U<8>, yes: U<8>) -> U<8> {
                    if c.to_bool() {
                        yes
                    } else {
                        no
                    }
                }
                mux(a.bit(0), a, U::<8>::from(0u8))
            };
            let y = pick(x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
