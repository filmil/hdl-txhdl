// SPDX-License-Identifier: Apache-2.0
//! A process that is an `async fn` of its unit is the `async` block with its
//! body, in the netlist to the byte and in the run, under a reset too (issue
//! 2237). What is refused has probes in `experiments`.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    join2, set_reset, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Ports, Trace, Value};

type W = U<8>;

/// What a unit puts out in twenty cycles, with a reset for two of them that
/// begins while a process of three waits is between two.
fn outputs<T>() -> Vec<u128>
where
    T: Unit<In<W>, Out<W>> + Default + 'static,
{
    std::thread::spawn(|| {
        let (d_out, d) = signal::<W, DefaultClock>();
        let (q_out, q) = signal::<W, DefaultClock>();
        let mut unit = T::default();
        let mut sim = Running::new(unit.run(d, q_out));
        let mut seen = Vec::new();
        for t in 0..20u8 {
            d_out.set(U::from(3 * t + 1));
            set_reset((7..9).contains(&t));
            sim.cycle();
            seen.push(q.get().raw());
        }
        stop();
        seen
    })
    .join()
    .unwrap()
}

/// Two units are one: their netlists to the byte, and their runs.
macro_rules! same {
    ($a:ident, $b:ident) => {
        let (a, b) = ($a::lowered("u"), $b::lowered("u"));
        assert_eq!(a.verilog(), b.verilog());
        assert_eq!(a.vhdl(), b.vhdl());
        let seen = outputs::<$a>();
        assert!(seen.iter().any(|q| *q != 0), "{seen:?}");
        assert_eq!(seen, outputs::<$b>());
    };
}

/// A process of three waits and one of one, with ports by other names. The
/// register `x` has the name of a parameter, and is no port.
#[derive(Trace, Default)]
pub struct Functions {
    pub x: Reg<W>,
    pub held: Reg<W>,
    pub sum: Reg<W>,
}

#[lower]
impl Functions {
    /// Takes a sample, holds it for a cycle and adds it.
    async fn sample(&self, x: In<W>) {
        loop {
            DefaultClock::rising().await;
            self.x.set(x.get());
            DefaultClock::rising().await;
            self.held.set(self.x);
            DefaultClock::rising().await;
            self.sum.set(self.sum + self.held);
        }
    }

    /// Shows the sum.
    #[allow(clippy::needless_pass_by_value)]
    async fn show(&self, out: Out<W>) {
        loop {
            DefaultClock::rising().await;
            out.set(self.sum);
        }
    }

    /// No process, and left as it is.
    pub fn total(&self) -> u128 {
        self.sum.get().raw()
    }
}

#[lower]
impl Unit for Functions {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        join!(self.sample(d), self.show(q)).await;
    }
}

/// The same, one function called through a name for `self`, in a `join2`
/// with a block.
#[derive(Trace, Default)]
pub struct Mixed {
    pub x: Reg<W>,
    pub held: Reg<W>,
    pub sum: Reg<W>,
}

#[lower]
impl Mixed {
    async fn sample(&self, x: &In<W>) {
        loop {
            DefaultClock::rising().await;
            self.x.set(x.get());
            DefaultClock::rising().await;
            self.held.set(self.x);
            DefaultClock::rising().await;
            self.sum.set(self.sum + self.held);
        }
    }
}

#[lower]
impl Unit for Mixed {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        let this = &*self;
        join2(async { this.sample(&d).await }, async {
            loop {
                DefaultClock::rising().await;
                q.set(this.sum);
            }
        })
        .await;
    }
}

/// The same with the bodies written out in `run`.
#[derive(Trace, Default)]
pub struct Blocks {
    pub x: Reg<W>,
    pub held: Reg<W>,
    pub sum: Reg<W>,
}

#[lower]
impl Unit for Blocks {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        let this = &*self;
        join!(
            async {
                loop {
                    DefaultClock::rising().await;
                    this.x.set(d.get());
                    DefaultClock::rising().await;
                    this.held.set(this.x);
                    DefaultClock::rising().await;
                    this.sum.set(this.sum + this.held);
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    q.set(this.sum);
                }
            },
        )
        .await;
    }
}

#[test]
fn functions_are_the_blocks_with_their_bodies() {
    same!(Functions, Blocks);
    same!(Mixed, Blocks);
    assert_eq!(Functions::default().total(), 0);
}

/// A value with a field by the name of a parameter.
#[derive(Value, Clone, Copy, Default, Debug, PartialEq)]
pub struct Beat {
    pub x: W,
    pub y: W,
}

/// A parameter `x` beside a register `x` that `with!` sets, and beside the
/// field `x` of a value: neither is the port. Nor does the field's label in
/// a pattern, `x: v`, give the name `x` to anything; the netlist leaves out
/// the macro it stands in.
#[derive(Trace, Default)]
pub struct Named {
    pub x: Reg<W>,
}

#[lower]
impl Named {
    async fn take(&self, x: In<W>, y: Out<Beat>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= { x: x.get() });
            y.set(Beat {
                x: x.get(),
                y: self.x.get(),
            });
            println!("{}", {
                let Beat { x: v, .. } = Beat::default();
                v.raw()
            });
        }
    }
}

#[lower]
impl Unit for Named {
    async fn run(&mut self, d: In<W>, q: Out<Beat>) {
        self.take(d, q).await;
    }
}

/// The same with no function.
#[derive(Trace, Default)]
pub struct NamedLoop {
    pub x: Reg<W>,
}

#[lower]
impl Unit for NamedLoop {
    async fn run(&mut self, d: In<W>, q: Out<Beat>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= { x: d.get() });
            q.set(Beat {
                x: d.get(),
                y: self.x.get(),
            });
        }
    }
}

#[test]
fn a_field_by_a_parameters_name_stays() {
    let (a, b) = (Named::lowered("u"), NamedLoop::lowered("u"));
    assert_eq!(a.verilog(), b.verilog());
    assert_eq!(a.vhdl(), b.vhdl());
    let (d_out, d) = signal::<W, DefaultClock>();
    let (q_out, q) = signal::<Beat, DefaultClock>();
    let mut unit = Named::default();
    let mut sim = Running::new(unit.run(d, q_out));
    d_out.set(U::from(3u8));
    sim.cycle();
    d_out.set(U::from(5u8));
    sim.cycle();
    stop();
    let want = Beat {
        x: U::from(5u8),
        y: U::from(3u8),
    };
    assert_eq!(q.get(), want);
}

/// Two units of one name. The function of the first stands in the file, and
/// that of the second is written by a macro, which the search does not see:
/// it finds the first's.
mod first {
    use super::*;

    #[derive(Trace, Default)]
    pub struct Twin {
        pub r: Reg<W>,
    }

    #[lower]
    impl Twin {
        async fn step(&self, d: In<W>, q: Out<W>) {
            loop {
                DefaultClock::rising().await;
                self.r.set(d.get() + 1);
                q.set(self.r);
            }
        }
    }

    #[lower]
    impl Unit for Twin {
        async fn run(&mut self, d: In<W>, q: Out<W>) {
            self.step(d, q).await;
        }
    }
}

mod second {
    use super::*;

    #[derive(Trace, Default)]
    pub struct Twin {
        pub r: Reg<W>,
    }

    macro_rules! step {
        ($by:literal) => {
            #[lower]
            impl Twin {
                async fn step(&self, d: In<W>, q: Out<W>) {
                    loop {
                        DefaultClock::rising().await;
                        self.r.set(d.get() + $by);
                        q.set(self.r);
                    }
                }
            }
        };
    }
    step!(2);

    #[lower]
    impl Unit for Twin {
        async fn run(&mut self, d: In<W>, q: Out<W>) {
            self.step(d, q).await;
        }
    }
}

#[test]
fn the_function_read_is_the_one_compiled() {
    let v = first::Twin::lowered("u").verilog();
    assert!(v.contains("r <= (d + 8'h1);"), "{v}");
    assert_ne!(outputs::<first::Twin>(), outputs::<second::Twin>());
}

#[test]
#[should_panic(expected = "`step` that `#[lower]` read in this file is not")]
fn another_units_function_is_refused() {
    second::Twin::lowered("u");
}

/// A unit and its function in two modules, each with a `STEP` of its own:
/// Rust takes the function's, and the netlist would take the unit's.
mod apart {
    use super::*;

    /// What the netlist would add.
    pub const STEP: u32 = 1;

    #[derive(Trace, Default)]
    pub struct Split {
        pub r: Reg<W>,
    }

    #[lower]
    impl Unit for Split {
        async fn run(&mut self, d: In<W>, q: Out<W>) {
            self.step(d, q).await;
        }
    }

    mod inner {
        use super::{Split, W};
        use txhdl::comp::{Clock, DefaultClock, In, Out};
        use txhdl::lower;

        const STEP: u32 = 2;

        #[lower]
        impl Split {
            pub async fn step(&self, d: In<W>, q: Out<W>) {
                loop {
                    DefaultClock::rising().await;
                    self.r.set(d.get() + STEP);
                    q.set(self.r);
                }
            }
        }
    }
}

#[test]
#[should_panic(expected = "write them in one module")]
fn a_function_in_another_module_is_refused() {
    assert_eq!(apart::STEP, 1);
    apart::Split::lowered("u");
}

/// One function alone, that joins two more: `run` is one process function.
#[derive(Trace, Default)]
pub struct Nested {
    pub x: Reg<W>,
    pub held: Reg<W>,
    pub sum: Reg<W>,
}

#[lower]
impl Nested {
    async fn all(&self, i: In<W>, o: Out<W>) {
        join!(self.sample(i), self.show(o)).await;
    }
    async fn sample(&self, x: In<W>) {
        loop {
            DefaultClock::rising().await;
            self.x.set(x.get());
            DefaultClock::rising().await;
            self.held.set(self.x);
            DefaultClock::rising().await;
            self.sum.set(self.sum + self.held);
        }
    }
    async fn show(&self, x: Out<W>) {
        loop {
            DefaultClock::rising().await;
            x.set(self.sum);
        }
    }
}

#[lower]
impl Unit for Nested {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        self.all(d, q).await;
    }
}

#[test]
fn a_function_alone_may_join_others() {
    same!(Nested, Blocks);
}

/// One function joined twice, with the ports of one the other way round in
/// the other, and with parameters by the names of the ports they are not.
#[derive(Trace, Default)]
pub struct Twice {
    pub n: Reg<W>,
}

#[lower]
impl Twice {
    async fn pass(&self, a: In<W>, b: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            q.set(a.get() - b.get());
        }
    }
}

#[lower]
impl Unit for Twice {
    async fn run(&mut self, (a, b): (In<W>, In<W>), (q, r): (Out<W>, Out<W>)) {
        join!(
            self.pass(a.clone(), b.clone(), q),
            self.pass(b.clone(), a.clone(), r),
        )
        .await;
    }
}

#[test]
fn a_function_joined_twice_is_two_processes() {
    let v = Twice::lowered("u").verilog();
    assert!(v.contains("assign q = (a - b);"), "{v}");
    assert!(v.contains("assign r = (b - a);"), "{v}");
    let (a_out, a) = signal::<W, DefaultClock>();
    let (b_out, b) = signal::<W, DefaultClock>();
    let (q_out, q) = signal::<W, DefaultClock>();
    let (r_out, r) = signal::<W, DefaultClock>();
    let mut unit = Twice::default();
    let mut sim = Running::new(unit.run((a, b), (q_out, r_out)));
    a_out.set(U::from(9u8));
    b_out.set(U::from(4u8));
    sim.cycle();
    assert_eq!((q.get().raw(), r.get().raw()), (5, 251));
    stop();
}

/// Two ports of one side of `run`.
#[derive(Ports)]
pub struct Side {
    pub a: In<W>,
    pub b: In<W>,
}

/// A process given the fields of a side, one by one.
#[derive(Trace, Default)]
pub struct Fields {
    pub n: Reg<W>,
}

#[lower]
impl Fields {
    async fn less(&self, x: In<W>, y: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(x.get() - y.get());
            q.set(self.n);
        }
    }
}

#[lower]
impl Unit for Fields {
    async fn run(&mut self, inp: Side, q: Out<W>) {
        self.less(inp.b, inp.a, q).await;
    }
}

/// The same with no function.
#[derive(Trace, Default)]
pub struct FieldsLoop {
    pub n: Reg<W>,
}

#[lower]
impl Unit for FieldsLoop {
    async fn run(&mut self, inp: Side, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(inp.b.get() - inp.a.get());
            q.set(self.n);
        }
    }
}

#[test]
fn a_function_takes_the_fields_of_a_side() {
    let (a, b) = (Fields::lowered("u"), FieldsLoop::lowered("u"));
    assert_eq!(a.verilog(), b.verilog());
    assert_eq!(a.vhdl(), b.vhdl());
    assert!(a.verilog().contains("(inp_b - inp_a)"), "{}", a.verilog());
}

/// A generic unit, whose function uses the unit's parameter.
#[derive(Trace, Default)]
pub struct Step<const N: usize> {
    pub n: Reg<U<N>>,
}

#[lower]
impl<const N: usize> Step<N> {
    async fn count(&self, d: In<U<N>>, q: Out<U<N>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(self.n + d.get() + U::<N>::from(1u8));
            q.set(self.n);
        }
    }
}

#[lower]
impl<const N: usize> Unit for Step<N> {
    async fn run(&mut self, d: In<U<N>>, q: Out<U<N>>) {
        self.count(d, q).await;
    }
}

/// The same with no function.
#[derive(Trace, Default)]
pub struct StepLoop<const N: usize> {
    pub n: Reg<U<N>>,
}

#[lower]
impl<const N: usize> Unit for StepLoop<N> {
    async fn run(&mut self, d: In<U<N>>, q: Out<U<N>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(self.n + d.get() + U::<N>::from(1u8));
            q.set(self.n);
        }
    }
}

#[test]
fn a_function_uses_the_units_parameters() {
    let (a, b) = (Step::<8>::lowered("u"), StepLoop::<8>::lowered("u"));
    assert_eq!(a.verilog(), b.verilog());
    assert_eq!(a.vhdl(), b.vhdl());
    assert_eq!(outputs::<Step<8>>(), outputs::<StepLoop<8>>());
}

/// A unit that answers the reset itself, in a process of two waits: the
/// process goes on under reset, and is not sent back to its first wait.
#[derive(Trace, Default)]
pub struct Own {
    pub a: Reg<W>,
    pub b: Reg<W>,
}

#[lower]
impl Own {
    async fn step(&self, r: In<Bit>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.a.set(self.a + 1);
            DefaultClock::rising().await;
            if r.get().to_bool() {
                self.b.set(U::from(100u8));
            } else {
                self.b.set(self.a);
            }
            q.set(self.b);
        }
    }
}

#[lower]
impl Unit for Own {
    async fn run(&mut self, rst: In<Bit>, q: Out<W>) {
        self.step(rst, q).await;
    }
}

/// The same with no function.
#[derive(Trace, Default)]
pub struct OwnLoop {
    pub a: Reg<W>,
    pub b: Reg<W>,
}

#[lower]
impl Unit for OwnLoop {
    async fn run(&mut self, rst: In<Bit>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.a.set(self.a + 1);
            DefaultClock::rising().await;
            if rst.get().to_bool() {
                self.b.set(U::from(100u8));
            } else {
                self.b.set(self.a);
            }
            q.set(self.b);
        }
    }
}

/// What such a unit puts out beside `Functions`, joined in this order, with
/// a reset of three cycles: the mark of the one must not reach the other.
fn beside<T>(first: bool) -> Vec<(u128, u128)>
where
    T: Unit<In<Bit>, Out<W>> + Default + 'static,
{
    std::thread::spawn(move || {
        let (rst_out, rst) = signal::<Bit, DefaultClock>();
        let (p_out, p) = signal::<W, DefaultClock>();
        let (d_out, d) = signal::<W, DefaultClock>();
        let (q_out, q) = signal::<W, DefaultClock>();
        let (mut own, mut other) = (T::default(), Functions::default());
        let (a, b) = (own.run(rst, p_out), other.run(d, q_out));
        let both = async move {
            if first {
                join!(a, b).await
            } else {
                join!(b, a).await
            }
        };
        let mut sim = Running::new(both);
        let mut seen = Vec::new();
        for t in 0..20u8 {
            let on = (6..9).contains(&t);
            set_reset(on);
            rst_out.set(Bit::from_bool(on));
            d_out.set(U::from(3 * t + 1));
            sim.cycle();
            seen.push((p.get().raw(), q.get().raw()));
        }
        stop();
        seen
    })
    .join()
    .unwrap()
}

#[test]
fn a_unit_that_answers_the_reset_keeps_its_place() {
    let (a, b) = (Own::lowered("u"), OwnLoop::lowered("u"));
    assert_eq!(a.verilog(), b.verilog());
    assert_eq!(a.vhdl(), b.vhdl());
    let alone = outputs::<Functions>();
    assert!(alone.iter().any(|q| *q != 0));
    for first in [true, false] {
        let seen = beside::<Own>(first);
        assert_eq!(seen, beside::<OwnLoop>(first));
        // It is under reset at its second wait, and does what it says there.
        assert!(seen.iter().any(|(p, _)| *p == 100), "{seen:?}");
    }
}
