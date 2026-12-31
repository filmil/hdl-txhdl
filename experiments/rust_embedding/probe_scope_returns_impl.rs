// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A unit in the body of a function that returns an `impl
// Trait`, with a plain function there and a lowered one of that name at the
// top of the file. Expected to fail with the macro's own message, "is a
// function without `#[lower]` here".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

pub fn netlist() -> impl AsRef<str> {
    fn next(a: U<8>) -> U<8> {
        a + 2
    }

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
