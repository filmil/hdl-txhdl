// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A lowered function under a `#[cfg(..)]` that is off, and
// a plain one of that name by a glob. Expected to fail with the macro's own
// message, "it stands under a `#[cfg(..)]`".
#[allow(unused_imports)]
use plain::*;
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

pub mod plain {
    use txhdl::types::U;

    pub fn next(a: U<8>) -> U<8> {
        a + 1
    }
}

#[cfg(any())]
#[lower]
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
