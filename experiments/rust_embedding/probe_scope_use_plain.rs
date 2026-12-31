// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A plain function brought in by its name, and a lowered
// one of that name by a glob. Expected to fail with rustc's "expected type,
// found function `next` in `plain`", E0433.
#[allow(unused_imports)]
use many::*;
use plain::next;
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
