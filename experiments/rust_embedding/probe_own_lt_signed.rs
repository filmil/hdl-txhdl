// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. An `lt_signed` of the file's own, which compares with no
// sign. Expected to fail with rustc's "expected fn item, found a different
// fn item", E0308.
use txhdl::comp::mux;
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

fn lt_signed(a: U<8>, b: U<8>) -> Bit {
    Bit::from(a < b)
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
            let y = mux(lt_signed(x, !x), x, !x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
