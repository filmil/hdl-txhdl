// SPDX-License-Identifier: Apache-2.0
//! A lowered function called by its name in a unit is the function that the
//! name means where the unit stands, whatever lowered function of that name
//! is at the top of the file (issue 2344). Each function here adds another
//! number, and each unit adds the same one in the run and in the netlist.
//! What is refused has the probes `probe_scope_*`.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Running};
use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

/// At the top of the file: one more.
#[lower]
fn next(a: U<8>) -> U<8> {
    a + 1
}

/// And one that calls it.
#[lower]
fn after_next(a: U<8>) -> U<8> {
    next(next(a))
}

/// A unit at the top.
#[derive(Trace, Default)]
pub struct Add {}
#[lower]
impl Unit for Add {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(next(d.get()) + after_next(d.get()) - d.get());
        }
    }
}

/// The top's function, brought in by its name.
mod by_name {
    use super::next;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Named {}
    #[lower]
    impl Unit for Named {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

/// The same under another name.
mod by_other_name {
    use super::next as follow;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Follow {}
    #[lower]
    impl Unit for Follow {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(follow(d.get()));
            }
        }
    }
}

/// The top's function that calls another of the top's, in a module with a
/// function of that other's name.
mod by_call {
    use super::after_next;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 40
    }
    #[derive(Trace, Default)]
    pub struct Called {}
    #[lower]
    impl Unit for Called {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(after_next(d.get()) + next(d.get()) - d.get());
            }
        }
    }
}

/// A function of the module's own.
mod of_module {
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 3
    }
    #[derive(Trace, Default)]
    pub struct Own {}
    #[lower]
    impl Unit for Own {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

/// The same with everything of the top's brought in.
mod beside_glob {
    use super::*;
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 4
    }
    #[derive(Trace, Default)]
    pub struct Mine {}
    #[lower]
    impl Unit for Mine {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

/// One brought in by its name beside another by a glob.
mod by_name_beside_glob {
    #[allow(unused_imports)]
    use super::many::*;
    use super::one::next;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Chosen {}
    #[lower]
    impl Unit for Chosen {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

/// The function that a glob brings in.
mod many {
    use txhdl::lower;
    use txhdl::types::U;
    #[lower]
    pub fn next(a: U<8>) -> U<8> {
        a + 50
    }
}

/// The function that is brought in by its name.
mod one {
    use txhdl::lower;
    use txhdl::types::U;
    #[lower]
    pub fn next(a: U<8>) -> U<8> {
        a + 6
    }
}

macro_rules! adds {
    ($unit:ty, $n:expr) => {
        let mut unit = <$unit>::default();
        assert_eq!(in_run(|d, q| unit.run(d, q)), $n, stringify!($unit));
        let net = <$unit>::lowered("add");
        assert_eq!(in_netlist(net), $n, stringify!($unit));
    };
}

/// Two of one name, of which the build has the second.
#[cfg(any())]
#[lower]
fn picked(a: U<8>) -> U<8> {
    a + 8
}
#[cfg(not(any()))]
#[lower]
fn picked(a: U<8>) -> U<8> {
    a + 9
}

/// A function that calls that one.
#[lower]
fn after_picked(a: U<8>) -> U<8> {
    picked(a) + 1
}

/// A unit at the top that calls both.
#[derive(Trace, Default)]
pub struct Picks {}
#[lower]
impl Unit for Picks {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(picked(d.get()) + after_picked(d.get()) - d.get());
        }
    }
}

#[test]
fn of_two_under_a_cfg_it_is_the_one_there_is() {
    adds!(Picks, 19);
}

/// Something with a method of the name, whose body holds a unit that calls the
/// top's function: no bare name means a method.
struct Holder;

impl Holder {
    fn next(&self) -> (u64, u64) {
        #[derive(Trace, Default)]
        struct InMethod {}

        #[lower]
        impl Unit for InMethod {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set(next(d.get()));
                }
            }
        }
        let mut unit = InMethod::default();
        let run = in_run(|d, q| unit.run(d, q));
        (run, in_netlist(InMethod::lowered("add")))
    }
}

#[test]
fn a_method_of_the_name_is_not_meant() {
    assert_eq!(Holder.next(), (1, 1));
}

/// What a unit adds to 100 in the run.
fn in_run<F: std::future::Future<Output = ()>>(
    unit: impl FnOnce(In<U<8>>, Out<U<8>>) -> F,
) -> u64 {
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut sim = Running::new(unit(d, q_out));
    d_out.set(U::from(100u8));
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    q.get().raw() as u64 - 100
}

/// What its netlist adds: the sum of the numbers that it adds, less the input
/// where that is added too.
fn in_netlist(net: txhdl::netlist::Lowered) -> u64 {
    let v = net.verilog();
    v.split("+ 8'h")
        .skip(1)
        .map(|s| {
            let hex: String =
                s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            u64::from_str_radix(&hex, 16).expect("a number")
        })
        .sum()
}

#[test]
fn a_name_is_the_function_that_it_means_there() {
    adds!(Add, 3);
    adds!(by_name::Named, 1);
    adds!(by_other_name::Follow, 1);
    adds!(by_call::Called, 42);
    adds!(of_module::Own, 3);
    adds!(beside_glob::Mine, 4);
    adds!(by_name_beside_glob::Chosen, 6);
}

/// A unit in a block, with a function of the block's own.
#[test]
fn in_a_block_too() {
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 7
    }
    #[derive(Trace, Default)]
    struct Local {}
    #[lower]
    impl Unit for Local {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
    adds!(Local, 7);
}

/// And with the function at the top of the file.
#[test]
fn a_block_sees_the_top() {
    #[derive(Trace, Default)]
    struct Outer {}
    #[lower]
    impl Unit for Outer {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
    adds!(Outer, 1);
}

/// A unit in a block behind an `if !`, which is no macro.
#[test]
fn a_block_behind_a_not_is_a_block() {
    if !U::<8>::from(1u8).bit(1).to_bool() {
        #[derive(Trace, Default)]
        struct Behind {}
        #[lower]
        impl Unit for Behind {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set(next(d.get()) + 32);
                }
            }
        }
        adds!(Behind, 33);
    }
}

/// Lowered functions with const parameters. A call from another module says
/// them, as the lowering cannot work them out from the arguments.
mod wide {
    use txhdl::lower;
    use txhdl::types::U;
    #[lower]
    pub fn more<const N: usize>(a: U<N>) -> U<N> {
        a + 10
    }
    /// One that the arguments do not tell: the call has to say it.
    #[lower]
    pub fn chosen<const K: usize, const ON: bool>(a: U<8>) -> U<8> {
        a + 11
    }
    /// One that calls it, with a parameter of its own.
    #[lower]
    pub fn hands_on<const K: usize>(a: U<8>) -> U<8> {
        chosen::<K, true>(a) + 1
    }
    /// One whose const parameter has a bound.
    #[lower]
    pub fn bound<const K: usize>(a: U<8>) -> U<8>
    where
        [u8; K]: Default,
    {
        a + 18
    }
    /// One with an attribute that only a function takes.
    #[lower]
    #[cfg_attr(debug_assertions, inline)]
    pub fn inlined(a: U<8>) -> U<8> {
        a + 19
    }
    /// One that has no lowering, and is a function of Rust all the same.
    #[lower]
    #[allow(dead_code)]
    pub const fn kept(a: U<8>) -> U<8> {
        a
    }
    /// One with a lifetime that has a name.
    #[lower]
    #[allow(clippy::needless_lifetimes, clippy::extra_unused_lifetimes)]
    pub fn lives<'a>(a: U<8>) -> U<8> {
        a + 13
    }
}
mod by_width {
    use super::wide::more;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Wide {}
    #[lower]
    impl Unit for Wide {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(more::<8>(d.get()));
            }
        }
    }
}

/// The parameters that the call has to say, by a unit's own too.
mod by_turbofish {
    use super::wide::{chosen, hands_on, lives};
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Said<const K: usize> {}
    #[lower]
    impl<const K: usize> Unit for Said<K> {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(
                    chosen::<K, false>(d.get())
                        + hands_on::<4>(d.get())
                        + lives(d.get())
                        - d.get()
                        - d.get(),
                );
            }
        }
    }
}

#[test]
fn const_parameters_that_the_call_says_are_known() {
    adds!(by_turbofish::Said<3>, 36);
}

#[test]
fn a_function_with_a_width_is_known_too() {
    adds!(by_width::Wide, 10);
}

/// More of them: a bound, and an attribute that no type may have.
mod by_bound {
    use super::wide::{bound, inlined};
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Bound {}
    #[lower]
    impl Unit for Bound {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(bound::<4>(d.get()) + inlined(d.get()) - d.get());
            }
        }
    }
}

#[test]
fn a_bound_and_an_attribute_are_no_hindrance() {
    adds!(by_bound::Bound, 37);
}

const W: usize = 7;

/// A function whose type has braces, which are not its body's.
#[lower]
fn braced(a: U<{ W + 1 }>) -> U<{ W + 1 }> {
    a + 20
}

#[derive(Trace, Default)]
pub struct Braced {}
#[lower]
impl Unit for Braced {
    async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            q.set(braced(d.get()));
        }
    }
}

/// The same from a module.
mod far {
    use super::braced;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[derive(Trace, Default)]
    pub struct Far {}
    #[lower]
    impl Unit for Far {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(braced(d.get()));
            }
        }
    }
}

/// A function that reads a constant of the top.
#[lower]
fn past(a: U<8>) -> U<8> {
    a + U::from(W as u8)
}

/// And a unit in a module with another constant of the name.
mod own_constant {
    use super::past;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    const W: usize = 3;
    #[derive(Trace, Default)]
    pub struct Past {}
    #[lower]
    impl Unit for Past {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(past(d.get()) + U::from(W as u8));
            }
        }
    }
}

#[test]
fn a_function_reads_the_constants_of_its_own_place() {
    adds!(own_constant::Past, 10);
}

#[test]
fn braces_in_a_type_are_no_body() {
    adds!(Braced, 20);
    adds!(far::Far, 20);
}

/// A name that a `use` brings in, and that is another function in a block
/// further in, where the tokens do not show it.
mod past_a_use {
    #[allow(unused_imports)]
    use super::one::next;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    fn twice(a: U<8>) -> U<8> {
        a + a
    }
    macro_rules! plain {
        ($name:ident) => {
            fn $name(a: U<8>) -> U<8> {
                a + a
            }
        };
    }

    #[test]
    #[should_panic(expected = "one function in the run and another")]
    fn a_constant_before_a_use_is_refused() {
        #[allow(non_upper_case_globals)]
        const next: fn(U<8>) -> U<8> = twice;
        #[derive(Trace, Default)]
        struct ByConst {}
        #[lower]
        impl Unit for ByConst {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set(next(d.get()));
                }
            }
        }
        let _ = ByConst::lowered("add");
    }

    #[test]
    #[should_panic(expected = "one function in the run and another")]
    fn what_a_macro_writes_before_a_use_is_refused() {
        plain!(next);
        #[derive(Trace, Default)]
        struct Made {}
        #[lower]
        impl Unit for Made {
            async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set(next(d.get()));
                }
            }
        }
        let _ = Made::lowered("add");
    }
}

/// What the tokens do not tell, and the function's type does.
mod another {
    use super::many::*;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

    /// A constant of the name, which is no function for the tokens.
    #[allow(non_upper_case_globals)]
    const next: fn(U<8>) -> U<8> = twice;
    fn twice(a: U<8>) -> U<8> {
        a + a
    }

    #[derive(Trace, Default)]
    pub struct ByConst {}
    #[lower]
    impl Unit for ByConst {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }

    /// The same by its path.
    #[derive(Trace, Default)]
    pub struct ByPath {}
    #[lower]
    impl Unit for ByPath {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(self::next(d.get()));
            }
        }
    }
}

#[test]
#[should_panic(expected = "one function in the run and another")]
fn a_constant_of_the_name_is_refused() {
    let _ = another::ByConst::lowered("add");
}

#[test]
#[should_panic(expected = "one function in the run and another")]
fn a_path_to_a_constant_is_refused() {
    let _ = another::ByPath::lowered("add");
}

/// One unit word for word in two modules, each with a function of its own.
mod first {
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 14
    }
    #[derive(Trace, Default)]
    pub struct Pair {}
    #[lower]
    impl Unit for Pair {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}
mod second {
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    #[lower]
    fn next(a: U<8>) -> U<8> {
        a + 15
    }
    #[derive(Trace, Default)]
    pub struct Pair {}
    #[lower]
    impl Unit for Pair {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

#[test]
fn a_unit_that_is_there_twice_has_each_its_own() {
    adds!(first::Pair, 14);
    adds!(second::Pair, 15);
}

/// A unit that a macro writes, with the call from the macro's arguments.
macro_rules! written {
    ($name:ident, $d:ident => $e:expr) => {
        #[derive(Trace, Default)]
        pub struct $name {}
        #[lower]
        impl Unit for $name {
            async fn run(&mut self, $d: In<U<8>>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    q.set($e);
                }
            }
        }
    };
}
written!(Written, d => next(d.get()) + 16);

/// The same where the name is a plain function, beside a lowered one by a
/// glob.
mod written_plain {
    use super::many::*;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};
    fn next(a: U<8>) -> U<8> {
        a + a
    }
    written!(Plain, d => next(d.get()));
}

#[test]
fn a_unit_that_a_macro_writes_has_the_function_of_its_place() {
    adds!(Written, 17);
}

#[test]
#[should_panic(expected = "one function in the run and another")]
fn and_not_another() {
    let _ = written_plain::Plain::lowered("add");
}

/// A function that a macro writes, beside a lowered one by a glob.
mod by_macro {
    use super::many::*;
    use txhdl::comp::{Clock, DefaultClock, In, Out, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

    macro_rules! plain {
        ($name:ident) => {
            fn $name(a: U<8>) -> U<8> {
                a + a
            }
        };
    }
    plain!(next);

    #[derive(Trace, Default)]
    pub struct Made {}
    #[lower]
    impl Unit for Made {
        async fn run(&mut self, d: In<U<8>>, q: Out<U<8>>) {
            loop {
                DefaultClock::rising().await;
                q.set(next(d.get()));
            }
        }
    }
}

#[test]
#[should_panic(expected = "one function in the run and another")]
fn a_function_that_a_macro_writes_is_refused() {
    let _ = by_macro::Made::lowered("add");
}
