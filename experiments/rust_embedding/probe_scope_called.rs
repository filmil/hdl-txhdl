// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A lowered function at the top that calls a plain one,
// with a lowered one of that name by a glob. It has no lowering then.
// Expected to fail with rustc's "no function or associated item named
// `lowered` found for struct `after`", E0599.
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

pub mod inner {
    use super::after;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

    #[derive(Trace, Default)]
    pub struct Add {}
    #[lower]
    impl Unit for Add {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(after(d.get()));
            }
        }
    }
}

#[lower]
pub fn after(a: U<8>) -> U<8> {
    next(a)
}
