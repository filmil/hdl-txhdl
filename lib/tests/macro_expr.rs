// SPDX-License-Identifier: Apache-2.0
//! An expression that a `macro_rules!` gives a lowered unit is one operand
//! there, as in Rust: `$e * 2` for `1 + 2` is six, in the run and in the
//! netlist (issue 2189). The macro states what each value is in Rust once
//! more, outside of the unit, and the test holds both to that.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    signal, Clock, DefaultClock, In, Out, Reg, Regs, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{case, lower, when, with, Trace};

/// Two conditions of the build that differ.
const ON: bool = true;
const OFF: bool = false;

/// A unit with its arguments as operands: of a bound, of a difference, of a
/// condition and its failure, of a method and a cast; and a type.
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
