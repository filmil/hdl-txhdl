// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A `use` that gives the module's name in a path to another
// module, before the loop of `run`. Expected to fail with the macro's own
// message, "stands outside of the loops of `run`".
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

pub mod foo {
    use txhdl::lower;
    use txhdl::types::U;

    #[lower]
    pub fn next(a: U<8>) -> U<8> {
        a + 1
    }
}

pub mod other {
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
        use other as foo;
        loop {
            DefaultClock::rising().await;
            q.set(foo::next(d.get()));
        }
    }
}
