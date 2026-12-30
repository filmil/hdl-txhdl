// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. The same, with the lowered one by a glob at the top.
// Expected to fail with the macro's own message, "further in may bring in
// another".
#[allow(unused_imports)]
use many::*;
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

pub mod many {
    use txhdl::lower;
    use txhdl::types::U;

    #[lower]
    pub fn next(a: U<8>) -> U<8> {
        a + 1
    }
}

pub mod plain {
    use txhdl::types::U;

    pub fn next(a: U<8>) -> U<8> {
        a + 2
    }
}

pub fn netlist() -> String {
    #[allow(unused_imports)]
    use plain::*;
    #[derive(Trace, Default)]
    struct Add {}

    #[lower]
    impl Unit for Add {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }

    Add::verilog("add")
}
