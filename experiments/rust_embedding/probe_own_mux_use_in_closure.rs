// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `use` in a closure that gives the name to another
// function, with TxHDL's `mux` in the file. Expected to fail with the
// macro's own message, "would not be in the netlist" (#2342).
use txhdl::comp::mux;
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

mod other {
    use super::*;
    /// The other way round than TxHDL's.
    pub fn mux(c: Bit, no: U<8>, yes: U<8>) -> U<8> {
        if c.to_bool() {
            yes
        } else {
            no
        }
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
            let pick = |a: U<8>| {
                use other::mux;
                mux(a.bit(0), a, U::<8>::from(0u8))
            };
            let y = pick(x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
