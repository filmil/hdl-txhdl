// SPDX-License-Identifier: Apache-2.0
//! Where an arm of a `match` that yields a value ends (issue 2166). The
//! comma of a turbofish, `slice::<2, 4>()`, ended the arm, and the rest of
//! it was refused as an arm that is not `pattern => value`. An angle that
//! compares or shifts opens nothing, so the comma after it does end the
//! arm; `Angles` has those with no `>` between them and the comma.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

#[derive(Trace, Default)]
pub struct Arms {
    pub part: Reg<U<4>>,
    pub chain: Reg<U<8>>,
    pub less: Reg<Bit>,
}

#[lower]
impl Unit for Arms {
    async fn run(&mut self, (d, s): (In<U<8>>, In<U<2>>), q: Out<U<4>>) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let n = s.get();
            with!(self <= {
                part: match n.raw() {
                    0 => x.slice::<2, 4>(),
                    1 => {
                        x.slice::<1, 4>()
                    }
                    2 => x.slice::<1, 6>().slice::<2, 4>(),
                    _ => x.slice::<0, 4>(),
                },
                chain: match n.bit(0) {
                    Bit::One => x.slice::<4, 4>().zext::<8>() + 1,
                    Bit::Zero => x,
                },
                less: Bit::from(match n.bit(1) {
                    Bit::One => x < U::<8>::from(9u8),
                    Bit::Zero => x > U::<8>::from(9u8),
                }),
            });
            q.set(self.part.get());
        }
    }
}

#[test]
fn an_arm_ends_after_its_turbofish() {
    for d in 0..=255u8 {
        for s in 0..4u8 {
            let (d_out, d_in) = signal::<U<8>, DefaultClock>();
            let (s_out, s_in) = signal::<U<2>, DefaultClock>();
            let (q_out, _q) = signal::<U<4>, DefaultClock>();
            let mut unit = Arms::default();
            let (part, chain, less) = (unit.part, unit.chain, unit.less);
            let mut sim = Running::new(unit.run((d_in, s_in), q_out));
            d_out.set(U::from(d));
            s_out.set(U::from(s));
            sim.cycle();
            stop();
            let lo = [2, 1, 3, 0][usize::from(s)];
            assert_eq!(part.get().raw(), u128::from((d >> lo) & 15));
            let sum = if s & 1 == 1 { (d >> 4) + 1 } else { d };
            assert_eq!(chain.get().raw(), u128::from(sum));
            let want = if s & 2 == 2 { d < 9 } else { d > 9 };
            assert_eq!(less.get().to_bool(), want);
        }
    }
    let net = Arms::lowered("arms");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "part <= ((s == 2'h0) ? d[5:2] : ((s == 2'h1) ? d[4:1] : \
         ((s == 2'h2) ? d[6:3] : d[3:0])));",
        "chain <= ((s[0] == 1'b1) ? ({{4{1'b0}}, d[7:4]} + 8'h1) : d);",
        "less <= ((s[1] == 1'b1) ? (d < 8'b00001001) : \
         (d > 8'b00001001));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    for want in ["d(5 downto 2)", "d(4 downto 1)", "d(6 downto 3)"] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
    }
}

/// A part of a value, by a call with two numbers in its angles.
#[lower]
fn part<const LO: usize, const N: usize>(v: U<8>) -> U<N> {
    v.slice::<LO, N>()
}

/// A constant whose path has a type with angles of its own in its angles,
/// so that two of them close at once.
struct Of<const N: usize, T>(std::marker::PhantomData<T>);
impl<const N: usize, T> Of<N, T> {
    const NUM: usize = N;
}

/// What an angle may be besides a turbofish, right before the comma that
/// ends the arm; the angles of a path's turbofish; and a last arm with no
/// comma after it.
#[derive(Trace, Default)]
pub struct Angles {
    pub less: Reg<Bit>,
    pub shift: Reg<U<8>>,
    pub path: Reg<U<4>>,
    pub last: Reg<U<4>>,
}

#[lower]
impl Unit for Angles {
    async fn run(
        &mut self,
        (d, e, s): (In<U<8>>, In<U<8>>, In<U<2>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let y = e.get();
            let n = s.get();
            with!(self <= {
                less: Bit::from(match n.bit(0) {
                    Bit::One => x < y,
                    Bit::Zero => x <= y,
                }),
                shift: match n.raw() {
                    0 => x << 1,
                    1 => x >> 1,
                    2 => x << 2,
                    _ => y,
                },
                path: match n.bit(1) {
                    Bit::One => part::<4, 4>(x),
                    Bit::Zero => y.slice::<0, 4>() + Of::<9, Option<U<4>>>::NUM,
                },
                last: match n.bit(0) {
                    Bit::One => x.slice::<2, 4>(),
                    _ => x.slice::<0, 4>()
                },
            });
            q.set(self.less.get());
        }
    }
}

#[test]
fn an_arm_ends_after_an_angle_that_compares_or_shifts() {
    for i in 0..1u32 << 14 {
        // Six bits of each value, spread over its eight.
        let wide = |v: u32| ((v & 63) | ((v & 3) << 6)) as u8;
        let (d, e, s) = (wide(i), wide(i >> 6), (i >> 12) as u8);
        let (d_out, d_in) = signal::<U<8>, DefaultClock>();
        let (e_out, e_in) = signal::<U<8>, DefaultClock>();
        let (s_out, s_in) = signal::<U<2>, DefaultClock>();
        let (q_out, _q) = signal::<Bit, DefaultClock>();
        let mut unit = Angles::default();
        let (less, shift) = (unit.less, unit.shift);
        let parts = [unit.path, unit.last];
        let mut sim = Running::new(unit.run((d_in, e_in, s_in), q_out));
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        s_out.set(U::from(s));
        sim.cycle();
        stop();
        let odd = s & 1 == 1;
        assert_eq!(less.get().to_bool(), if odd { d < e } else { d <= e });
        let moved = [d << 1, d >> 1, d << 2, e][usize::from(s)];
        assert_eq!(shift.get().raw(), u128::from(moved));
        let want = [
            if s & 2 == 2 {
                d >> 4
            } else {
                (e & 15).wrapping_add(9) & 15
            },
            if odd { (d >> 2) & 15 } else { d & 15 },
        ];
        assert_eq!(parts.map(|r| r.get().raw()), want.map(u128::from));
    }
    let net = Angles::lowered("angles");
    let (v, h) = (net.verilog(), net.vhdl());
    for want in [
        "less <= ((s[0] == 1'b1) ? (d < e) : (d <= e));",
        "shift <= ((s == 2'h0) ? (d << 8'h1) : ((s == 2'h1) ? \
         (d >> 8'h1) : ((s == 2'h2) ? (d << 8'h2) : e)));",
        "path <= ((s[1] == 1'b1) ? d[7:4] : (e[3:0] + 4'h9));",
        "last <= ((s[0] == 1'b1) ? d[5:2] : d[3:0]);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    for want in ["(d < e)", "(d <= e)", "d(7 downto 4)", "d(5 downto 2)"] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
    }
}

/// A number by a type and by itself, so that a comma stands after the
/// type in the angles.
struct By<T, const N: usize>(std::marker::PhantomData<T>);
impl<T, const N: usize> By<T, N> {
    const NUM: usize = N;
    const ODD: bool = N % 2 == 1;
}

/// The type of a function in the angles, whose `->` closes none of them
/// (issue 2169): in an argument of a call, in an arm, inside angles of its
/// own that close together with the outer ones, and in the pattern of an
/// arm, before its `=>`.
#[derive(Trace, Default)]
pub struct Arrow {
    pub arg: Reg<U<8>>,
    pub arm: Reg<U<8>>,
    pub deep: Reg<U<8>>,
    pub pat: Reg<U<8>>,
}

#[lower]
impl Unit for Arrow {
    async fn run(&mut self, (d, c): (In<U<8>>, In<Bit>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            self.arg
                .set(mux(c.get(), x + By::<fn(u8) -> u8, 9>::NUM, x));
            self.arm.set(match c.get() {
                Bit::One => x + By::<fn(u8) -> Option<u8>, 5>::NUM,
                Bit::Zero => x,
            });
            self.deep.set(match c.get() {
                Bit::One => x + By::<Option<fn(u8) -> Option<u8>>, 3>::NUM,
                Bit::Zero => x,
            });
            self.pat.set(match c.get().to_bool() {
                By::<fn(u8) -> u8, 7>::ODD => x + 1,
                _ => x + 2,
            });
            q.set(self.arg.get());
        }
    }
}

#[test]
fn the_arrow_of_a_type_closes_no_angle() {
    for d in 0..=255u8 {
        for c in [false, true] {
            let (d_out, d_in) = signal::<U<8>, DefaultClock>();
            let (c_out, c_in) = signal::<Bit, DefaultClock>();
            let (q_out, _q) = signal::<U<8>, DefaultClock>();
            let mut unit = Arrow::default();
            let regs = [unit.arg, unit.arm, unit.deep, unit.pat];
            let mut sim = Running::new(unit.run((d_in, c_in), q_out));
            d_out.set(U::from(d));
            c_out.set(Bit::from(c));
            sim.cycle();
            stop();
            let add = if c { [9, 5, 3, 1] } else { [0, 0, 0, 2] };
            let want = add.map(|n| u128::from(d.wrapping_add(n)));
            assert_eq!(regs.map(|r| r.get().raw()), want);
        }
    }
    let v = Arrow::lowered("arrow").verilog();
    for want in [
        "arg <= (c ? (d + 8'h9) : d);",
        "arm <= ((c == 1'b1) ? (d + 8'h5) : d);",
        "deep <= ((c == 1'b1) ? (d + 8'h3) : d);",
        "? (d + 8'h1) : (d + 8'h2));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
