// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. The same as `probe_scope_const_in_run`, in a unit that a
// macro writes, whose place in the file is not known. Expected to fail with
// a message of the macro's own, by one of two checks.
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

fn other(a: U<8>) -> U<8> {
    a + 2
}

macro_rules! unit {
    () => {
        #[derive(Trace, Default)]
        pub struct Add {}

        #[lower]
        impl Unit for Add {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                #[allow(non_upper_case_globals)]
                const next: fn(U<8>) -> U<8> = other;
                loop {
                    DefaultClock::rising().await;
                    q.set(next(d.get()));
                }
            }
        }
    };
}
unit!();
