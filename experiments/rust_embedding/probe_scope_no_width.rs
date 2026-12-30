// SPDX-License-Identifier: Apache-2.0
// Probe for #2344. A unit in a module that calls a lowered function with a
// const parameter from the top of the file, and does not say the parameter.
// Expected to fail with rustc's "type annotations needed", E0284: the call
// says it, `more::<8>(..)`.
use txhdl::lower;
use txhdl::types::U;

#[lower]
pub fn more<const N: usize>(a: U<N>) -> U<N> {
    a + 1
}

pub mod inner {
    use super::more;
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
                q.set(more(d.get()));
            }
        }
    }
}
