// SPDX-License-Identifier: Apache-2.0
// Probe for #2342. A `let mut` in a function under `#[lower]`. Expected to
// fail with the macro's own message.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
fn next(a: U<8>) -> U<8> {
    #[allow(unused_mut)]
    let mut b = a + 1;
    b
}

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
            let y = next(x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}
