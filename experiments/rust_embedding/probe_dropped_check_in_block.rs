// SPDX-License-Identifier: Apache-2.0
// Probe for #2342. A `check!` in a block that yields a value, in the loop of
// a unit. Expected to fail with the macro's own message.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{check, lower, Trace};

#[derive(Trace, Default)]
pub struct Next {}

#[lower]
impl Unit for Next {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = inp.head();
            let go = inp.peek().is_some() & out.ready();
            let _ = inp.recv_if(out.ready());
            let y = {
                check!(x < 9, "x is a digit");
                x + 1
            };
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
