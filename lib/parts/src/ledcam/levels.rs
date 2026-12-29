// SPDX-License-Identifier: Apache-2.0
//! Four steady brightness levels on the board's LEDs, for measuring
//! only (issue 2282).
//!
//! Before the reader is given more than lit and dark, a film has to
//! show how far apart the levels a phone sees are, and how far a lit
//! neighbour's glow moves them. `LedLevels` sends no data. Over and
//! over, it shows:
//! - `DARK` symbols with all four dark, so that the calibration's long
//!   lit stretch starts at the same moment on every LED;
//! - the calibration that `LedCam` shows, all lit, all dark, then each
//!   alone, so that the reader finds the four and their order;
//! - a staircase of `STEPS` steps of `STEP` symbols each, in four
//!   rows of four. In step `s` of row `r`, LED `k` holds level
//!   `(s + k * r) mod 4`. Row 0 has all four LEDs alike; rows 1 and 3
//!   have each LED's neighbours on the board one level below and one
//!   above it, the one way and the other; row 2 has them two away. So
//!   each LED shows each level four times, among four different
//!   neighbourhoods, and a film can tell a level's own brightness from
//!   its neighbours' glow.
//!
//! A level is the part of each PWM period an LED is lit: `DUTY[i]` of
//! `PERIOD` cycles, nothing, a third, two thirds and all. At 50 MHz a
//! period of 128 cycles is about 390 kHz, so even an exposure of
//! 1/2000 s takes in some 200 periods, and the phone sees a mean.
//!
//! The pins are as `LedBoard`'s: an LED is lit by a low pin, and
//! `own` and `take` work as they do there.
use super::{CAL_EACH, CAL_LEN, CAL_OFF, CAL_ON};
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// Cycles in a PWM period.
pub const PERIOD: usize = 128;
/// The four levels, in cycles lit of each period: none, a third, two
/// thirds, all.
pub const DUTY: [usize; 4] = [0, 43, 85, 128];
/// Symbols all dark before each calibration.
pub const DARK: usize = 10;
/// Symbols in a step of the staircase: about half a second at 15 a
/// second.
pub const STEP: usize = 8;
/// Steps in the staircase: four rows of four.
pub const STEPS: usize = 16;
/// Symbols in one round: the dark, the calibration and the staircase.
pub const ROUND: usize = DARK + CAL_LEN + STEPS * STEP;
/// All four LEDs are lit by a low pin.
pub const POL: usize = 0b1111;

/// The level LED `k` holds in step `s` of the staircase, 0 to 15: step
/// `s mod 4` of row `s / 4`.
pub const fn level(k: usize, s: usize) -> usize {
    (s % 4 + k * (s / 4)) % 4
}

/// Whether an LED at level `idx` is lit at `p` cycles into the period.
#[lower]
pub fn lit(idx: U<2>, p: U<8>) -> Bit {
    let duty = mux(
        Bit::from(idx == 0),
        U::<8>::from(DUTY[0] as u8),
        mux(
            Bit::from(idx == 1),
            U::<8>::from(DUTY[1] as u8),
            mux(
                Bit::from(idx == 2),
                U::<8>::from(DUTY[2] as u8),
                U::<8>::from(DUTY[3] as u8),
            ),
        ),
    );
    Bit::from(p < duty)
}

/// The staircase and the calibration on the four LEDs. `SYM` is the
/// symbol time in cycles of the clock the unit runs on.
#[derive(Trace)]
pub struct LedLevels<const SYM: usize> {
    /// Cycles into the symbol.
    pub tick: Reg<U<32>>,
    /// The symbol within the round.
    pub pos: Reg<U<8>>,
    /// Cycles into the PWM period.
    pub pwm: Reg<U<7>>,
}

impl<const SYM: usize> LedLevels<SYM> {
    /// The parameters the documents allow, checked where it is built.
    const CHECKED: () = {
        assert!(SYM >= 1, "a symbol is at least one cycle");
        assert!(SYM <= u32::MAX as usize, "a symbol fits 32 bits of cycles");
        assert!(ROUND <= 256, "a round fits the position's eight bits");
        assert!(PERIOD == 128, "the period is the counter's seven bits");
        assert!(STEP == 8, "a step is the position's low three bits");
        assert!(STEPS == 16, "four rows of four steps");
        assert!(CAL_EACH == 2, "each LED alone for two symbols");
    };
}

impl<const SYM: usize> Default for LedLevels<SYM> {
    fn default() -> Self {
        let () = Self::CHECKED;
        LedLevels {
            tick: Reg::default(),
            pos: Reg::default(),
            pwm: Reg::default(),
        }
    }
}

#[lower]
impl<const SYM: usize> Unit<(In<U<4>>, In<U<4>>), Out<U<4>>>
    for LedLevels<SYM>
{
    async fn run(
        &mut self,
        (own, take): (In<U<4>>, In<U<4>>),
        pins: Out<U<4>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let tick = self.tick.get();
            let pos = self.pos.get();
            let pwm = self.pwm.get();
            let step = Bit::from(tick == U::<32>::from((SYM - 1) as u32));
            let last = Bit::from(pos == U::<8>::from((ROUND - 1) as u8));
            // The calibration, `c` symbols into it.
            let c = pos - U::<8>::from(DARK as u8);
            let in_cal = Bit::from(pos >= U::<8>::from(DARK as u8))
                & Bit::from(pos < U::<8>::from((DARK + CAL_LEN) as u8));
            let on = in_cal & Bit::from(c < U::<8>::from(CAL_ON as u8));
            let one =
                in_cal & Bit::from(c >= U::<8>::from((CAL_ON + CAL_OFF) as u8));
            let k = ((c - U::<8>::from((CAL_ON + CAL_OFF) as u8)) >> 1u32)
                .slice::<0, 2>();
            let solo = mux(
                Bit::from(k == 0),
                U::<4>::from(1u8),
                mux(
                    Bit::from(k == 1),
                    U::<4>::from(2u8),
                    mux(
                        Bit::from(k == 2),
                        U::<4>::from(4u8),
                        U::<4>::from(8u8),
                    ),
                ),
            );
            let cal =
                mux(on, U::<4>::from(15u8), mux(one, solo, U::<4>::from(0u8)));
            // The staircase: step `s` of row `r`, and LED `k` at level
            // `s + k * r`, all modulo 4, which two bits keep.
            let stairs_at = U::<8>::from((DARK + CAL_LEN) as u8);
            let in_stairs = Bit::from(pos >= stairs_at);
            let n = (pos - stairs_at) >> 3u32;
            let s = n.slice::<0, 2>();
            let r = n.slice::<2, 2>();
            let r2 = r << 1u32;
            let p = pwm.zext::<8>();
            let l0 = lit(s, p);
            let l1 = lit(s + r, p);
            let l2 = lit(s + r2, p);
            let l3 = lit(s + r + r2, p);
            let stairs = l3
                .zext::<1>()
                .concat::<1, 2>(l2.zext::<1>())
                .concat::<1, 3>(l1.zext::<1>())
                .concat::<1, 4>(l0.zext::<1>());
            let mine = mux(in_stairs, stairs, cal);
            let t = take.get();
            let shown = (t & mine) | (!t & own.get());
            with!(self <= {
                tick: mux(step, U::<32>::from(0u32), tick + 1),
                pwm: pwm + 1,
                step ? pos: mux(last, U::<8>::from(0u8), pos + 1),
            });
            pins.set(shown ^ U::<4>::from(POL as u8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use txhdl::comp::{signal, Running};

    /// A short symbol, of whole PWM periods, so that a step's share lit
    /// is exact.
    const SYM: usize = 2 * PERIOD;

    /// The unit run for `rounds` rounds from reset: for each symbol, the
    /// cycles each LED was lit.
    fn run(rounds: usize) -> Vec<[usize; 4]> {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let mut unit = LedLevels::<SYM>::default();
        let mut sim = Running::new(unit.run((own, take), pins_o));
        let mut out = Vec::new();
        for _ in 0..rounds * ROUND {
            let mut sym = [0usize; 4];
            for _ in 0..SYM {
                sim.cycle();
                let p = pins.get().raw() as usize ^ POL;
                for (k, n) in sym.iter_mut().enumerate() {
                    *n += p >> k & 1;
                }
            }
            out.push(sym);
        }
        out
    }

    /// Each symbol of a round shows what the documents say: dark, the
    /// calibration, then each LED at its level, for two rounds.
    #[test]
    fn a_round_is_dark_calibration_and_staircase() {
        let syms = run(2);
        // The first value is seen a cycle after reset, so each symbol
        // as counted here may hold one cycle of the one before.
        let near = |got: usize, want: usize| got.abs_diff(want) <= 1;
        for (i, sym) in syms.iter().enumerate() {
            let pos = i % ROUND;
            for k in 0..4 {
                let want = if pos < DARK {
                    0
                } else if pos < DARK + CAL_ON {
                    SYM
                } else if pos < DARK + CAL_ON + CAL_OFF {
                    0
                } else if pos < DARK + CAL_LEN {
                    let alone = (pos - DARK - CAL_ON - CAL_OFF) / CAL_EACH;
                    if alone == k {
                        SYM
                    } else {
                        0
                    }
                } else {
                    let s = (pos - DARK - CAL_LEN) / STEP;
                    DUTY[level(k, s)] * SYM / PERIOD
                };
                assert!(
                    near(sym[k], want),
                    "symbol {i} (round {}), LED {k}: {} cycles lit, not {want}",
                    i / ROUND,
                    sym[k]
                );
            }
        }
    }

    /// Each LED shows each level four times, and among at least three
    /// different neighbourhoods: the levels of its neighbours on the
    /// board, whose row is 3, 2, 1, 0 from the left.
    #[test]
    fn every_level_among_different_neighbours() {
        for k in 0..4usize {
            for l in 0..4 {
                let steps: Vec<usize> =
                    (0..STEPS).filter(|&s| level(k, s) == l).collect();
                assert_eq!(steps.len(), 4, "LED {k}, level {l}");
                let mut around: Vec<Vec<usize>> = steps
                    .iter()
                    .map(|&s| {
                        [k.wrapping_sub(1), k + 1]
                            .into_iter()
                            .filter(|&j| j < 4)
                            .map(|j| level(j, s))
                            .collect()
                    })
                    .collect();
                around.sort();
                around.dedup();
                assert!(
                    around.len() >= 3,
                    "LED {k}, level {l}: neighbours {around:?}"
                );
            }
        }
    }

    /// A pin the design keeps, `take` low, shows `own`, whatever the
    /// staircase is at.
    #[test]
    fn own_shows_where_not_taken() {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0b0101u8));
        take_o.set(U::from(0b0011u8));
        let mut unit = LedLevels::<SYM>::default();
        let mut sim = Running::new(unit.run((own, take), pins_o));
        for _ in 0..ROUND * SYM {
            sim.cycle();
            let lit = pins.get().raw() as usize ^ POL;
            assert_eq!(lit & 0b1100, 0b0100, "pins {lit:04b}");
        }
    }

    /// The unit lowers.
    #[test]
    fn lowers() {
        let v = LedLevels::<SYM>::lowered("ledlevels").verilog();
        assert!(v.contains("module ledlevels"));
    }
}
