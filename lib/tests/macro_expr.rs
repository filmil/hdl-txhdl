// SPDX-License-Identifier: Apache-2.0
//! An expression that a `macro_rules!` gives a lowered unit is one operand
//! there, as in Rust: `$e * 2` for `1 + 2` is six, in the run and in the
//! netlist (issue 2189). The macro states what each value is in Rust once
//! more, outside of the unit, and the test holds both to that.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    signal, until, Clock, DefaultClock, In, Out, Reg, Regs, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{case, lower, select, when, with, Trace};

/// Two conditions of the build that differ.
const ON: bool = true;
const OFF: bool = false;

/// A unit with its arguments as operands: of a bound, of a difference, and of
/// a condition and its failure; and a type.
macro_rules! make {
    ($unit:ident, $want:ident, $ty:ty, $turns:expr, $less:expr, $c:expr) => {
        #[derive(Trace, Default)]
        pub struct $unit {
            pub turns: Reg<$ty>,
            pub left: Reg<$ty>,
            pub both: Reg<$ty>,
            pub neither: Reg<$ty>,
            pub done: Reg<Bit>,
        }

        /// The turns, what is left, and whether the two conditions hold with
        /// `go` off, as Rust has them.
        const $want: (u128, u128, bool, bool) =
            ($turns * 2, 10 - $less, $c && OFF, !$c);

        #[lower]
        impl Unit for $unit {
            async fn run(&mut self, go: In<Bit>, q: Out<$ty>) {
                loop {
                    DefaultClock::rising().await;
                    self.left.set(U::<8>::from(10u8 - $less));
                    if $c && go.get() == Bit::One {
                        self.both.set(self.both.get() + 1);
                    }
                    if !$c {
                        self.neither.set(self.neither.get() + 1);
                    }
                    for _ in 0..$turns * 2 {
                        DefaultClock::rising().await;
                        self.turns.set(self.turns.get() + 1);
                    }
                    self.done.set(Bit::One);
                    q.set(self.turns.get());
                }
            }
        }
    };
}

/// The operators of one class, which Rust sets apart in levels of its own: a
/// product of a sum, a bit of an or, a shift of a sum, and the right side of
/// a difference and of a quotient.
macro_rules! levels {
    ($sum:expr, $or:expr, $quot:expr) => {
        #[derive(Trace, Default)]
        pub struct Levels {
            pub regs: Regs<U<8>, 6>,
            pub by_when: Reg<U<8>>,
            pub by_with: Reg<U<8>>,
            pub by_case: Reg<U<8>>,
        }

        const LEVELS: [u8; 6] =
            [$sum * 2, $or & 1, $sum << 1, 10 - $sum, 8 / $quot, $or ^ 1];

        #[lower]
        impl Unit for Levels {
            async fn run(&mut self, go: In<Bit>, q: Out<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    self.regs[0].set(U::<8>::from($sum * 2u8));
                    self.regs[1].set(U::<8>::from($or & 1u8));
                    self.regs[2].set(U::<8>::from($sum << 1u8));
                    self.regs[3].set(U::<8>::from(10u8 - $sum));
                    self.regs[4].set(U::<8>::from(8u8 / $quot));
                    self.regs[5].set(U::<8>::from($or ^ 1u8));
                    // In the macros for a drive, which read their parts
                    // as they are written.
                    when!(Bit::One => self {
                        by_when: U::<8>::from($sum * 2u8)
                    });
                    with!(self <= { by_with: U::<8>::from($sum * 2u8) });
                    case!(go.get() => {
                        Bit::One => { self.by_case <= U::<8>::from(0u8) },
                        _ => { self.by_case <= U::<8>::from($sum * 2u8) },
                    });
                    q.set(self.regs[0].get());
                }
            }
        }
    };
}
levels!(1 + 2, 4 | 3, 4 / 2);

#[test]
fn an_argument_is_one_operand_at_each_level() {
    let (_go_out, go) = signal::<Bit, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Levels::default();
    let regs: [Reg<U<8>>; 6] = std::array::from_fn(|k| unit.regs[k]);
    let drives = [unit.by_when, unit.by_with, unit.by_case];
    let mut sim = Running::new(unit.run(go, q_out));
    sim.cycle();
    stop();
    assert_eq!(drives.map(|r| r.get().raw()), [u128::from(LEVELS[0]); 3]);
    let v = Levels::lowered("levels").verilog();
    for (k, want) in LEVELS.into_iter().enumerate() {
        assert_eq!(regs[k].get().raw(), u128::from(want), "{k} in the run");
        let text = format!("regs_{k} <= 8'b{want:08b};");
        assert!(v.contains(&text), "no `{text}` in\n{v}");
    }
    for name in ["by_when", "by_with", "by_case"] {
        let text = format!("{name} <= 8'b{:08b};", LEVELS[0]);
        assert!(v.contains(&text), "no `{text}` in\n{v}");
    }
}

make!(Sums, SUMS, U<8>, 1 + 2, 1 + 2, ON || OFF);
make!(Plain, PLAIN, U<8>, 3, 4, ON);
make!(Shifts, SHIFTS, U<8>, 1 << 1, 7 & 3, OFF == ON);

/// The unit run to its first `done`, with `go` off.
macro_rules! check {
    ($unit:ident, $want:ident) => {{
        let (go_out, go) = signal::<Bit, DefaultClock>();
        let (q_out, _q) = signal::<U<8>, DefaultClock>();
        let mut unit = $unit::default();
        let done = unit.done;
        let regs = [unit.turns, unit.left, unit.both, unit.neither];
        let mut sim = Running::new(unit.run(go, q_out));
        go_out.set(Bit::Zero);
        let mut edges = 0;
        while done.get() == Bit::Zero {
            sim.cycle();
            edges += 1;
            assert!(edges < 64, "the loop does not end");
        }
        stop();
        let got = regs.map(|r| r.get().raw());
        let (turns, left, both, neither) = $want;
        let want = [turns, left, u128::from(both), u128::from(neither)];
        assert_eq!(got, want, "{} in the run", stringify!($unit));
        $unit::lowered("unit").verilog()
    }};
}

#[test]
fn an_argument_is_one_operand() {
    let v = check!(Sums, SUMS);
    // Six turns, seven left, and the condition with `go` in it.
    for want in [
        "(for0 != 3'h5)",
        "left <= 8'b00000111;",
        "((1'b1 || 1'b0) && (go == 1'b1))",
        "(!(1'b1 || 1'b0))",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let v = check!(Plain, PLAIN);
    assert!(v.contains("(for0 != 3'h5)"), "in\n{v}");
    let v = check!(Shifts, SHIFTS);
    assert!(v.contains("(for0 != 2'h3)"), "in\n{v}");
}

const A: i64 = 5;
const B: i64 = 9;
const PAIR: &[i64; 2] = &[4, 6];

/// A type that is another, so that a cast to it has angles.
type Same<T> = T;

#[derive(PartialEq)]
struct Made {
    on: bool,
}

/// The same function twice, as Rust has it and under `#[lower]`, which gives
/// it back for the simulation: what the two return differs where an argument
/// comes apart. Comparisons and shifts, whose angles are no type's; a place
/// and a call after an argument; a reference to a sum; a sign; and types.
macro_rules! forms {
    ($($(#[$m:meta])? $name:ident),*; $cmp:expr, $shift:expr, $deref:expr,
     $sum:expr, $f:expr, $neg:expr, $big:expr, $root:expr, $far:expr,
     $alt:expr, $or:expr, $made:expr, $step:expr, $ty:ty, $wide:ty, $fun:ty,
     $any:ty, $ptr:ty, $by:ty) => {
        $(
            // A closure is called where it is written, which is the form.
            #[allow(clippy::all)]
            $(#[$m])?
            fn $name() -> Vec<i64> {
                let mut out: Vec<i64> = Vec::new();
                out.push(i64::from(!$cmp));
                out.push(i64::from($cmp == false));
                out.push($shift * 2);
                out.push($deref[0]);
                let r = &mut $sum;
                *r += 1;
                out.push(*r);
                out.push($f(3));
                out.push(10 - $neg);
                out.push(-$neg);
                out.push($neg.abs());
                // 255 + 2 in eight bits is one, and 255 with 2 in them more.
                out.push(i64::from($big as $wide));
                // A path from the root after a `>`, which is no type's.
                out.push(i64::from($root && false));
                out.push($far + 1);
                // A `>` that closes angles, before a `>=`.
                out.push(i64::from(false as Same<bool> >= $alt));
                // A comparison between commas, whose angle opens nothing.
                let (lt, gt) = ((true < $alt, 0), (0, $or > true));
                out.push(i64::from(lt.0) * 2 + i64::from(gt.1));
                // Alone in its place: a value, an argument, a condition, an
                // assignment, and the ends of a range.
                let mut v = $sum;
                v += $sum;
                out.push(v);
                if $cmp {
                    out.push(1);
                }
                for i in $neg..$sum {
                    out.push(i);
                }
                for i in $neg..=$sum {
                    out.push(i);
                }
                v <<= $far;
                v >>= $sum;
                out.push(v);
                // A literal of a struct, before a block, and a statement
                // that ends itself.
                if $made {
                    out.push(2);
                }
                $step
                out.push(3);
                // A type, where types stand.
                let t: Vec<Vec<$ty>> = vec![vec![Some(1)]];
                let u = Vec::<$ty>::new();
                let f: Option<$fun> = Some(|x| x + 1);
                let b: Box<$any> = Box::new(1u8);
                let by: $by = &9;
                out.push(i64::from(*by));
                out.push((by as $ptr).align_offset(1) as i64);
                out.push((t.len() + u.len()) as i64);
                out.push(i64::from(f.map_or(0, |f| f(6))));
                out.push(std::mem::size_of_val(&*b) as i64);
                out
            }
        )*
    };
}
forms!(
    as_rust, #[lower] as_lowered;
    A < B && B > A, A << 1 >> 1, *PAIR, A + 2, |x: i64| x + 1, -3i64,
    255i64 + 2, A < B || B > ::core::primitive::i64::MAX,
    A << 1 >> ::core::primitive::u8::MIN, false || true, true || false,
    Made { on: true } == Made { on: ON }, if A > B { unreachable!() },
    Option<u8>, u8, fn(u8) -> u8, dyn Send + Sync,
    *const u8, &u8
);

/// One macro gives its argument on to another, as an operand of its own.
macro_rules! outer {
    ($e:expr) => {
        inner!($e * 2);
    };
}
macro_rules! inner {
    ($e:expr) => {
        const NESTED: i64 = 10 - $e;
        #[lower]
        fn nested() -> i64 {
            10 - $e
        }
    };
}
outer!(1 + 2);

/// A visibility that is left out, which comes as a group with nothing in it.
macro_rules! seen {
    ($v:vis $name:ident) => {
        #[lower]
        $v fn $name() -> i64 {
            7
        }
    };
}
seen!(unseen);
seen!(pub seen_by_all);

/// A literal with a sign, by itself and given on as an expression.
macro_rules! signed {
    ($($(#[$m:meta])? $name:ident),*; $l:literal) => {
        $(
            $(#[$m])?
            fn $name() -> [i64; 3] {
                [$l.abs(), 10 - $l, -$l]
            }
        )*
    };
}
macro_rules! signs {
    ($($(#[$m:meta])? $name:ident),*; $e:expr) => {
        $(
            $(#[$m])?
            fn $name() -> [i64; 3] {
                [$e.abs(), 10 - $e, -$e]
            }
        )*
    };
}
macro_rules! given_on {
    ($rust:ident, $lowered:ident, $l:literal) => {
        signs!($rust, #[lower] $lowered; $l);
    };
}
signed!(sign_as_rust, #[lower] sign_as_lowered; -3i64);
given_on!(given_as_rust, given_as_lowered, -3i64);

#[test]
fn a_function_is_given_back_with_its_operands() {
    assert_eq!(as_lowered(), as_rust());
    assert_eq!((nested(), NESTED), (4, 4));
    assert_eq!((unseen(), seen_by_all()), (7, 7));
    assert_eq!(sign_as_lowered(), sign_as_rust());
    assert_eq!(given_as_lowered(), given_as_rust());
    assert_eq!(sign_as_rust(), [3, 13, 3]);
}

const TURNS: u8 = 3;

/// Forms that lowered before and still do: a condition after the bars of a
/// wait, which has brackets, a bound with a cast, which stands alone, and a
/// value; and an or under a `!`.
macro_rules! alone {
    ($c:expr, $n:expr, $v:expr, $cmp:expr) => {
        #[derive(Trace, Default)]
        pub struct Alone {
            pub turns: Reg<U<8>>,
            pub value: Reg<U<8>>,
            pub fails: Reg<U<8>>,
        }

        /// The turns, the value and the count, as Rust has them.
        const ALONE: [u128; 3] = [$n as u128, 7, if !$cmp { 1 } else { 0 }];

        #[lower]
        impl Unit for Alone {
            async fn run(&mut self, go: In<Bit>, q: Out<U<8>>) {
                loop {
                    until(DefaultClock::rising, || $c).await;
                    self.value.set($v);
                    if !$cmp && go.get() == Bit::One {
                        self.fails.set(self.fails.get() + 1);
                    }
                    for _ in 0..$n {
                        DefaultClock::rising().await;
                        self.turns.set(self.turns.get() + 1);
                    }
                    q.set(self.turns.get());
                }
            }
        }
    };
}
alone!(ON || OFF, TURNS as usize, U::<8>::from(7u8), OFF || ON);

#[test]
fn an_argument_that_stands_alone_lowers() {
    let (go_out, go) = signal::<Bit, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let mut unit = Alone::default();
    let regs = [unit.turns, unit.value, unit.fails];
    let mut sim = Running::new(unit.run(go, q_out));
    go_out.set(Bit::One);
    for _ in 0..4 {
        sim.cycle();
    }
    stop();
    assert_eq!(regs.map(|r| r.get().raw()), ALONE);
    let v = Alone::lowered("alone").verilog();
    for want in ["(for0 != 2'h2)", "(!(1'b0 || 1'b1))"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// What a testbench keeps: a register for each place of `with!`, `when!`,
/// `case!` and `select!` that an argument may stand in (issue 2191).
#[derive(Default)]
pub struct Bench {
    pub r: Regs<U<8>, 20>,
}

/// The process that drives them, and what plain Rust makes of the same
/// arguments in the same expressions. The process is written here whole,
/// since the three macros find a local by its name where they stand.
macro_rules! slots {
    ($at:expr, $sum:expr, $or:expr, $ro:expr, $p:pat) => {
        async fn bench(t: &Bench) {
            loop {
                DefaultClock::rising().await;
                with!(t <= {
                    // The value alone, and with more on each side of it.
                    r[0]: $sum,
                    r[1]: $sum * 2,
                    r[2]: 2 * $sum,
                    // The condition, and the value after one.
                    $or && OFF ? r[3]: 1u8,
                    !$ro ? r[4]: 1u8,
                    $or ? r[5]: $sum,
                    ON ? r[6]: $sum * 2,
                    $or && OFF ? { r[7]: 1u8 } else { r[7]: $sum * 2 },
                });
                with!($at <= { r[8]: $sum });
                when!($or && OFF => t { r[9]: 1u8 }
                    else { r[9]: $sum * 2 });
                when!(!$ro => t { r[10]: 1u8 } else { r[10]: 2u8 });
                when!($or => $at { r[11]: $sum });
                case!($sum => {
                    $p => { t.r[12] <= $sum },
                    _ => { t.r[12] <= 0u8 },
                });
                case!($sum * 2 => {
                    6 => { t.r[13] <= $sum * 2 },
                    _ => { t.r[13] <= 0u8 },
                });
                t.r[14].set(select!($sum => { $p => $sum, _ => 0u8 }));
                t.r[15].set(select!($sum * 2 => {
                    6 => $sum * 2,
                    _ => 0u8,
                }));
                asked(t, None);
                asked(t, Some(5));
            }
        }
        const WANT: [u8; 16] = [
            $sum,
            $sum * 2,
            2 * $sum,
            ($or && OFF) as u8,
            (!$ro) as u8,
            if $or { $sum } else { 0 },
            $sum * 2,
            if $or && OFF { 1 } else { $sum * 2 },
            $sum,
            if $or && OFF { 1 } else { $sum * 2 },
            if !$ro { 1 } else { 2 },
            if $or { $sum } else { 0 },
            if matches!($sum, $p) { $sum } else { 0 },
            if $sum * 2 == 6 { $sum * 2 } else { 0 },
            if matches!($sum, $p) { $sum } else { 0 },
            if $sum * 2 == 6 { $sum * 2 } else { 0 },
        ];
    };
}
slots!(*t, 1u8 + 2, ON || OFF, OFF || ON, 0 | 3);

/// An argument with a `?` of its own, which is not the one of an entry.
macro_rules! asks {
    ($of:expr) => {
        fn asked(t: &Bench, of: Option<u8>) -> Option<()> {
            with!(t <= {
                r[16]: $of,
                $of > 1 ? r[17]: $of,
            });
            when!($of > 9 => t { r[18]: 1u8 } else { r[18]: $of });
            case!($of => {
                5 => { t.r[19] <= $of },
                _ => { t.r[19] <= 0u8 },
            });
            Some(())
        }
    };
}
asks!(of?);

#[test]
fn an_argument_is_one_operand_in_a_testbench() {
    let t = &Bench::default();
    let mut sim = Running::new(bench(t));
    sim.cycle();
    stop();
    for (k, want) in WANT.into_iter().chain([5; 4]).enumerate() {
        assert_eq!(t.r[k].get().raw(), u128::from(want), "place {k}");
    }
}
