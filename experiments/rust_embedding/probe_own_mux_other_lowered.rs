// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A `mux` under `#[lower]` in another module, brought in by
// a `use`: the lowering takes such a function from the top of the file
// alone, and reads this one as TxHDL's. Expected to fail with rustc's
// "expected fn item, found a different fn item", E0308.
use other::mux;
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

mod other {
    use super::*;
    /// The other way round than TxHDL's.
    #[lower]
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
            let y = mux(x.bit(0), x, U::<8>::from(0u8));
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
