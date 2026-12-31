// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A unit in a block that has a plain function by a glob,
// and a lowered one of that name at the top of the file. Expected to fail
// with the macro's own message, "further in may bring in another".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

pub mod plain {
    use txhdl::types::U;

    pub fn next(a: U<8>) -> U<8> {
        a + 2
    }
}

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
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
