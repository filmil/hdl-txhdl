// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A lowered `mux` at the top of the file, and a unit in a
// module with a plain `mux` of its own. The top's body is only for units at
// the top (#2344), so the call is read as TxHDL's. Expected to fail with the
// macro's own message, "takes 3 arguments, and this call has 2".
use txhdl::lower;
use txhdl::types::U;

#[lower]
pub fn mux(a: U<8>, b: U<8>) -> U<8> {
    a + b
}

pub mod inner {
    use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

    fn mux(a: U<8>, b: U<8>) -> U<8> {
        a & b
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
                let y = mux(x, x + 1);
                if go.to_bool() {
                    out.send(y);
                }
            }
        }
    }
}
