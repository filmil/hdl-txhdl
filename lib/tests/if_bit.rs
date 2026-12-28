// SPDX-License-Identifier: Apache-2.0
//! The condition of an `if` in what stands under `#[lower]` may be a `Bit`,
//! or a register or an input of one (issue 2212). Each form against the same
//! with `.to_bool()`: the netlists to the byte, and the run. What is refused
//! has probes in `experiments`.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    join2, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit, Wire,
};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, when, with, Trace};

type W = U<8>;

/// What a unit puts out in thirty cycles, in which the two bits have all
/// four values at the turns of a loop of two waits as well. Each unit here
/// puts out enough of its registers that any of its conditions, taken the
/// wrong way, would show.
fn outputs<T>() -> Vec<u128>
where
    T: Unit<(In<Bit>, In<Bit>, In<W>), Out<W>> + Default + 'static,
{
    std::thread::spawn(|| {
        let (a_out, a) = signal::<Bit, DefaultClock>();
        let (b_out, b) = signal::<Bit, DefaultClock>();
        let (d_out, d) = signal::<W, DefaultClock>();
        let (q_out, q) = signal::<W, DefaultClock>();
        let mut unit = T::default();
        let mut sim = Running::new(unit.run((a, b, d), q_out));
        let mut seen = Vec::new();
        for t in 0..30u8 {
            a_out.set(t % 3 < 1);
            b_out.set(t % 5 < 2);
            d_out.set(U::from(t / 3 + 1));
            sim.cycle();
            seen.push(q.get().raw());
        }
        stop();
        seen
    })
    .join()
    .unwrap()
}

/// The first unit is the second with `.to_bool()` left out.
macro_rules! same {
    ($a:ident, $b:ident) => {
        let (a, b) = ($a::lowered("u"), $b::lowered("u"));
        assert_eq!(a.verilog(), b.verilog());
        assert_eq!(a.vhdl(), b.vhdl());
        let seen = outputs::<$a>();
        assert!(seen.iter().any(|q| *q != seen[0]), "{seen:?}");
        assert_eq!(seen, outputs::<$b>());
    };
}

/// A function under the attribute, with an `if` as its value.
#[lower]
fn pick(a: Bit, b: Bit, x: W) -> W {
    if a & !b {
        x
    } else {
        U::from(9u8)
    }
}

#[lower]
fn pick_bool(a: Bit, b: Bit, x: W) -> W {
    if (a & !b).to_bool() {
        x
    } else {
        U::from(9u8)
    }
}

/// A unit of two processes, its body given twice.
macro_rules! forms {
    ($name:ident, $this:ident $a:ident $b:ident $d:ident $q:ident:
     $($run:tt)*) => {
        #[derive(Trace, Default)]
        pub struct $name {
            pub on: Reg<Bit>,
            pub n: Reg<W>,
            pub m: Reg<W>,
        }

        #[lower]
        impl Unit for $name {
            async fn run(
                &mut self,
                ($a, $b, $d): (In<Bit>, In<Bit>, In<W>),
                $q: Out<W>,
            ) {
                let $this = &*self;
                $($run)*
            }
        }
    };
}

// An operator of bits, a register, an input read again behind the `if`, a
// `bool`, `else if`, a `not` of brackets, and an `if` as a value.
forms!(Bits, this a b d q:
    join!(
        async {
            loop {
                DefaultClock::rising().await;
                let (x, y) = (a.get(), b.get());
                if x & y {
                    this.on.set(!this.on);
                } else if !(x | y) {
                    this.on.set(false);
                }
                if this.on {
                    this.n.set(this.n + 1);
                } else if a {
                    this.n.set(d.get());
                } else if d.get() == 3 {
                    this.n.set(U::from(7u8));
                }
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                let z = if b { this.n.get() } else { this.m.get() };
                this.m.set(pick(a.get(), b.get(), z));
                q.set(this.m + this.n.get());
            }
        },
    )
    .await;
);

forms!(Bools, this a b d q:
    join!(
        async {
            loop {
                DefaultClock::rising().await;
                let (x, y) = (a.get(), b.get());
                if (x & y).to_bool() {
                    this.on.set(!this.on);
                } else if (!(x | y)).to_bool() {
                    this.on.set(false);
                }
                if this.on.to_bool() {
                    this.n.set(this.n + 1);
                } else if a.get().to_bool() {
                    this.n.set(d.get());
                } else if d.get() == 3 {
                    this.n.set(U::from(7u8));
                }
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                let z = if b.get().to_bool() {
                    this.n.get()
                } else {
                    this.m.get()
                };
                this.m.set(pick_bool(a.get(), b.get(), z));
                q.set(this.m + this.n.get());
            }
        },
    )
    .await;
);

#[test]
fn a_bit_is_a_condition() {
    same!(Bits, Bools);
}

// The same `if`s where they stand in the arguments of the runtime's macros
// and in a loop of two waits.
forms!(Inside, this a b d q:
    join2(
        async {
            loop {
                DefaultClock::rising().await;
                with!(this <= { n: if a { d.get() } else { this.m.get() } });
                DefaultClock::rising().await;
                if this.on {
                    this.on.set(b.get());
                } else {
                    this.on.set(a.get());
                }
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                when!(b.get() => this {
                    m: if this.on { this.n.get() } else { d.get() },
                });
                q.set(this.m + this.n.get());
            }
        },
    )
    .await;
);

forms!(InsideBools, this a b d q:
    join2(
        async {
            loop {
                DefaultClock::rising().await;
                with!(this <= {
                    n: if a.get().to_bool() { d.get() } else { this.m.get() }
                });
                DefaultClock::rising().await;
                if this.on.to_bool() {
                    this.on.set(b.get());
                } else {
                    this.on.set(a.get());
                }
            }
        },
        async {
            loop {
                DefaultClock::rising().await;
                when!(b.get() => this {
                    m: if this.on.to_bool() {
                        this.n.get()
                    } else {
                        d.get()
                    },
                });
                q.set(this.m + this.n.get());
            }
        },
    )
    .await;
);

#[test]
fn an_if_in_a_macro_of_ours_takes_one() {
    same!(Inside, InsideBools);
}

/// A process that is a function of its unit, and a function beside it that
/// is none.
#[derive(Trace, Default)]
pub struct Process {
    pub on: Reg<Bit>,
    pub n: Reg<W>,
    pub m: Reg<W>,
}

#[lower]
impl Process {
    async fn count(&self, x: In<Bit>, y: In<Bit>, d: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            if x.get() ^ y.get() {
                self.n.set(d.get());
            } else {
                self.on.set(y.get());
            }
            DefaultClock::rising().await;
            if self.on {
                self.m.set(self.n);
            }
            q.set(self.m + self.n.get());
        }
    }

    const LOW: u32 = 3;

    pub const fn low(up: bool) -> u32 {
        if up {
            Self::LOW + 1
        } else {
            Self::LOW
        }
    }

    pub fn level(&self) -> u32 {
        if self.on {
            5
        } else {
            Self::low(false)
        }
    }
}

#[lower]
impl Unit for Process {
    async fn run(&mut self, (a, b, d): (In<Bit>, In<Bit>, In<W>), q: Out<W>) {
        self.count(a, b, d, q).await;
    }
}

forms!(ProcessLoop, this a b d q:
    loop {
        DefaultClock::rising().await;
        if (a.get() ^ b.get()).to_bool() {
            this.n.set(d.get());
        } else {
            this.on.set(b.get());
        }
        DefaultClock::rising().await;
        if this.on.to_bool() {
            this.m.set(this.n);
        }
        q.set(this.m + this.n.get());
    }
);

#[test]
fn a_process_that_is_a_function_takes_one() {
    same!(Process, ProcessLoop);
    let mut unit = Process::default();
    assert_eq!(unit.level(), 3);
    unit.on = Reg::new(true);
    assert_eq!(unit.level(), 5);
}

/// A wire of a `Bit`, as it stands.
#[derive(Trace, Default)]
pub struct Wired {
    pub both: Wire<Bit>,
    pub n: Reg<W>,
}

#[lower]
impl Unit for Wired {
    async fn run(&mut self, (a, b, d): (In<Bit>, In<Bit>, In<W>), q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.both.set(a.get() & b.get());
            if self.both {
                self.n.set(d.get());
            }
            q.set(self.n);
        }
    }
}

#[derive(Trace, Default)]
pub struct WiredBool {
    pub both: Wire<Bit>,
    pub n: Reg<W>,
}

#[lower]
impl Unit for WiredBool {
    async fn run(&mut self, (a, b, d): (In<Bit>, In<Bit>, In<W>), q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.both.set(a.get() & b.get());
            if self.both.get().to_bool() {
                self.n.set(d.get());
            }
            q.set(self.n);
        }
    }
}

#[test]
fn a_wire_is_a_condition() {
    same!(Wired, WiredBool);
}

/// What is not wrapped stays Rust's: a guard, a `let`, a constant, a macro
/// that is not ours, and `!=` beside a bracket.
#[allow(clippy::all, unused_braces)]
#[lower]
fn left_alone(n: u32, v: Option<u32>) -> u32 {
    const BIG: u32 = if u32::BITS == 32 { 100 } else { 50 };
    macro_rules! twice {
        (if $e:expr) => {
            2 * $e
        };
    }
    macro_rules! only {
        (if $c:ident { $e:expr }) => {
            if $c {
                $e
            } else {
                0
            }
        };
    }
    const fn step(n: u32) -> u32 {
        if n > 4 {
            n + 1
        } else {
            n
        }
    }
    let yes = true;
    static SMALL: u32 = if BIG > 60 { 2 } else { 1 };
    // The first braces are not those of the `if`.
    if !match n {
        0 => false,
        _ => true,
    } {
        return SMALL;
    }
    if n == 5 && !{ n == 4 } {
        return only!(if yes {
            step(n)
        });
    }
    if n > 0 && if n == 6 { true } else { false } {
        return 60;
    }
    let m = match n {
        x if x > BIG => x,
        x if x == 7 => {
            if x != (3) {
                twice!(if x)
            } else {
                0
            }
        }
        _ => 1,
    };
    if let Some(k) = v {
        m + k
    } else {
        m
    }
}

#[test]
fn the_rest_is_rusts() {
    assert_eq!(left_alone(101, None), 101);
    assert_eq!(left_alone(7, Some(1)), 15);
    assert_eq!(left_alone(8, None), 1);
    assert_eq!(left_alone(0, None), 2);
    assert_eq!(left_alone(6, None), 60);
    assert_eq!(left_alone(5, None), 6);
}
