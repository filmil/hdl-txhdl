// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A unit at the top of the file with a plain function, and
// a lowered one of that name by a glob. Expected to fail with the macro's
// own message, "is a function without `#[lower]` here".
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

fn next(a: U<8>) -> U<8> {
    a + 2
}

#[derive(Trace, Default)]
pub struct Add {}
#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(next(d.get()));
        }
    }
}
