// SPDX-License-Identifier: Apache-2.0
// Probe for #2341. A lowered `mux` at the top of the file, whose body the
// lowering takes for the name, and a unit in a module with a `mux` of its
// own. The call is held to the type that stands beside a lowered function,
// and here is none. Expected to fail with rustc's "constant provided when a
// type was expected", E0747.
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
