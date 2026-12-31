// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A lowered function at the top of the file, and a unit in
// a module with a plain one of that name. Expected to fail with the macro's
// own message, "is a function without `#[lower]` here".
use txhdl::lower;
use txhdl::types::U;

#[lower]
pub fn next(a: U<8>) -> U<8> {
    a + 1
}

pub mod inner {
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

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
}
