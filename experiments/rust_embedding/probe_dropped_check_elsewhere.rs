// SPDX-License-Identifier: Apache-2.0
// Probe for #2342. A `check!` in a function under `#[lower]` that a unit
// takes from another module. The function has no lowering then. Expected to
// fail with rustc's "no function or associated item named `lowered` found
// for struct `next`", E0599.
use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

mod other {
    use txhdl::types::U;
    use txhdl::{check, lower};

    #[lower]
    pub fn next(a: U<8>) -> U<8> {
        check!(a < 9, "a is a digit");
        a + 1
    }
}
use other::next;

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
