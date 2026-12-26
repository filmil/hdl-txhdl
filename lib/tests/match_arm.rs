// SPDX-License-Identifier: Apache-2.0
//! Where an arm of a `match` that yields a value ends (issue 2166). The
//! comma of a turbofish, `slice::<2, 4>()`, ended the arm, and the rest of
//! it was refused as an arm that is not `pattern => value`. An angle that
//! is a comparison opens nothing, so the comma after it does end the arm.
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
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
    let v = Arms::lowered("arms").verilog();
    for want in [
        "d[5:2]", "d[4:1]", "d[6:3]", "d[3:0]", "d[7:4]", "(d < 8'b",
        "(d > 8'b",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}
