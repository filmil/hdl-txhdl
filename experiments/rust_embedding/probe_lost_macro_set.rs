// SPDX-License-Identifier: Apache-2.0
// Probe for #2353. A macro of the user's own that writes a drive, in the
// loop of `run`. Expected to fail with the macro's own message, "cannot
// lower".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

macro_rules! drive {
    ($q:ident, $d:ident) => {
        $q.set($d.get() + 1)
    };
}

#[derive(Trace, Default)]
pub struct Add {}

#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            drive!(q, d);
        }
    }
}
