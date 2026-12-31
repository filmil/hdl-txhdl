// SPDX-License-Identifier: Apache-2.0
//! A table of symbols on the board's four LEDs, shown over and over
//! (issue 2282): the hardware of [`super::combos`]'s combinations and of
//! [`super::text`]'s text alike. It cares nothing for what the table
//! says.
//!
//! The levels are duties of a PWM period of [`PERIOD`] cycles. A symbol
//! word holds four codes of four bits, LED 0 in the low bits; code 0 is
//! dark and code n, 1 to 8, lights [`duty`]`(n)` = `4 << n` cycles of
//! each period, 8 to 1024. At 50 MHz the period is 20.48 us, 48.8 kHz.
//!
//! The unit is a symbol counter, the table's memory and the PWM. A word
//! is taken into the output at the start of a PWM period, so all four
//! LEDs change together and no period is cut. After the table's last
//! word the first follows.
//!
//! The pins are as `LedBoard`'s: an LED is lit by a low pin, and
//! `own` and `take` work as they do there.
use txhdl::comp::{mux, Clock, DefaultClock, In, Mem, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// Cycles in a PWM period: the counter's ten bits.
pub const PERIOD: usize = 1024;
/// The cycles code `n` lights of each period: none for 0, else
/// `4 << n`, 8 to 1024.
pub const fn duty(code: usize) -> usize {
    if code == 0 {
        0
    } else {
        4 << code
    }
}
/// Words of the memory: the address's ten bits.
pub const WORDS: usize = 1024;
/// All four LEDs are lit by a low pin.
pub const POL: usize = 0b1111;
/// Whether code `code` lights its LED at `p` cycles into the period.
#[lower]
pub fn lit(code: U<4>, p: U<10>) -> Bit {
    // The duty's cycles for each code: none, then 4 << code, 8 to 512;
    // code 8 lights every cycle.
    let n = mux(
        Bit::from(code == 1),
        U::<10>::from(8u16),
        mux(
            Bit::from(code == 2),
            U::<10>::from(16u16),
            mux(
                Bit::from(code == 3),
                U::<10>::from(32u16),
                mux(
                    Bit::from(code == 4),
                    U::<10>::from(64u16),
                    mux(
                        Bit::from(code == 5),
                        U::<10>::from(128u16),
                        mux(
                            Bit::from(code == 6),
                            U::<10>::from(256u16),
                            U::<10>::from(512u16),
                        ),
                    ),
                ),
            ),
        ),
    );
    mux(
        Bit::from(code == 0),
        Bit::Zero,
        mux(
            Bit::from(code >= U::<4>::from(8u8)),
            Bit::One,
            Bit::from(p < n),
        ),
    )
}

/// The table unit; `SYM` is the cycles of a symbol and `LEN` the
/// table's symbols, which it shows over and over.
#[derive(Trace)]
pub struct LedTable<const SYM: usize, const LEN: usize> {
    /// The table, one word a symbol.
    pub codes: Mem<U<16>, WORDS>,
    /// Cycles into the symbol.
    pub tick: Reg<U<32>>,
    /// The symbol within the table.
    pub pos: Reg<U<10>>,
    /// Cycles into the PWM period.
    pub pwm: Reg<U<10>>,
    /// The word shown, taken at the start of each period.
    pub word: Reg<U<16>>,
}

impl<const SYM: usize, const LEN: usize> LedTable<SYM, LEN> {
    /// The parameters the documents allow, checked where it is built.
    const CHECKED: () = {
        assert!(SYM >= PERIOD, "a symbol is at least one PWM period");
        assert!(SYM <= u32::MAX as usize, "a symbol fits 32 bits of cycles");
        assert!(PERIOD == 1024, "the period is the counter's ten bits");
        assert!(LEN >= 1 && LEN <= WORDS, "the table fits the memory");
    };

    /// The unit with `table` in its memory, `LEN` words.
    pub fn with(table: &[u16]) -> Self {
        let () = Self::CHECKED;
        assert_eq!(table.len(), LEN, "the table is LEN words");
        let words: Vec<U<16>> = table.iter().map(|&w| U::from(w)).collect();
        LedTable {
            codes: Mem::with(&words),
            tick: Reg::default(),
            pos: Reg::default(),
            pwm: Reg::default(),
            word: Reg::default(),
        }
    }
}

/// The unit with a table all dark, `LEN` words of nothing lit. Lowering
/// builds the unit this way; its netlist's memory then takes the table
/// with `Lowered::init("codes", ..)`, as the netlists here do. A unit to
/// run takes its table with [`LedTable::with`].
impl<const SYM: usize, const LEN: usize> Default for LedTable<SYM, LEN> {
    fn default() -> Self {
        Self::with(&vec![0; LEN])
    }
}

#[lower]
impl<const SYM: usize, const LEN: usize> Unit<(In<U<4>>, In<U<4>>), Out<U<4>>>
    for LedTable<SYM, LEN>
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
            let word = self.word.get();
            let step = Bit::from(tick == U::<32>::from((SYM - 1) as u32));
            let last = Bit::from(pos == U::<10>::from((LEN - 1) as u16));
            // The next period starts at the next edge: the word of the
            // symbol now is taken then, for all four LEDs at once.
            let wrap = Bit::from(pwm == U::<10>::from((PERIOD - 1) as u16));
            let next = self.codes.read(pos);
            let l0 = lit(word.slice::<0, 4>(), pwm);
            let l1 = lit(word.slice::<4, 4>(), pwm);
            let l2 = lit(word.slice::<8, 4>(), pwm);
            let l3 = lit(word.slice::<12, 4>(), pwm);
            let mine = l3
                .zext::<1>()
                .concat::<1, 2>(l2.zext::<1>())
                .concat::<1, 3>(l1.zext::<1>())
                .concat::<1, 4>(l0.zext::<1>());
            let t = take.get();
            let shown = (t & mine) | (!t & own.get());
            with!(self <= {
                tick: mux(step, U::<32>::from(0u32), tick + 1),
                pwm: pwm + 1,
                step ? pos: mux(last, U::<10>::from(0u16), pos + 1),
                wrap ? word: next,
            });
            pins.set(shown ^ U::<4>::from(POL as u8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use txhdl::comp::{signal, Running};

    /// A short symbol of whole PWM periods, so that a symbol's share
    /// lit is exact once the word is taken.
    const SYM: usize = 2 * PERIOD;
    /// A small table: each code on each LED, and a word of each.
    const LEN: usize = 12;

    fn table() -> Vec<u16> {
        (0..LEN as u16)
            .map(|t| {
                let c = |k: u16| (t + 3 * k) % 9;
                c(0) | c(1) << 4 | c(2) << 8 | c(3) << 12
            })
            .collect()
    }

    fn code(w: u16, k: usize) -> usize {
        (w >> (4 * k) & 15) as usize
    }

    /// Each symbol shows its word as PWM, over the table twice: the
    /// first period of a symbol still shows the word before, as the
    /// word is taken at the start of a period, and the second its own.
    #[test]
    fn each_symbol_shows_its_word_and_the_table_repeats() {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let t = table();
        let mut unit = LedTable::<SYM, LEN>::with(&t);
        let mut sim = Running::new(unit.run((own, take), pins_o));
        for i in 0..2 * LEN + 1 {
            let mut sym = [0usize; 4];
            for _ in 0..SYM {
                sim.cycle();
                let p = pins.get().raw() as usize ^ POL;
                for (k, n) in sym.iter_mut().enumerate() {
                    *n += p >> k & 1;
                }
            }
            if i == 0 {
                continue;
            }
            for (k, &got) in sym.iter().enumerate() {
                let want =
                    duty(code(t[(i - 1) % LEN], k)) + duty(code(t[i % LEN], k));
                assert!(
                    got.abs_diff(want) <= 2,
                    "symbol {i}, LED {k}: {got} cycles lit, not {want}"
                );
            }
        }
    }

    /// A symbol of no whole number of PWM periods, 213 cycles past
    /// them, as the board's 3,333,333 is: each word is taken at the
    /// first period's start after its symbol begins, so it shows for two
    /// periods or three here, and the table goes on in order over and
    /// over, no word left out or shown twice.
    #[test]
    fn a_symbol_of_no_whole_periods_shows_every_word_in_order() {
        const ODD: usize = 2 * PERIOD + 213;
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let t = table();
        let mut unit = LedTable::<ODD, LEN>::with(&t);
        let mut sim = Running::new(unit.run((own, take), pins_o));
        // Each period's word, from the cycles each LED was lit in it.
        let mut runs: Vec<(u16, usize)> = Vec::new();
        for _ in 0..3 * LEN * ODD / PERIOD {
            let mut lit = [0usize; 4];
            for _ in 0..PERIOD {
                sim.cycle();
                let p = pins.get().raw() as usize ^ POL;
                for (k, n) in lit.iter_mut().enumerate() {
                    *n += p >> k & 1;
                }
            }
            let word = (0..4).fold(0u16, |w, k| {
                let c = (0..9)
                    .min_by_key(|&c| duty(c).abs_diff(lit[k]))
                    .unwrap_or(0);
                w | (c as u16) << (4 * k)
            });
            match runs.last_mut() {
                Some(r) if r.0 == word => r.1 += 1,
                _ => runs.push((word, 1)),
            }
        }
        // The first period is all dark, before a word was taken; the
        // last run may be cut.
        assert_eq!(runs[0].0, 0, "{runs:?}");
        let words = &runs[1..runs.len() - 1];
        assert!(words.len() >= 2 * LEN, "{runs:?}");
        for (i, &(w, n)) in words.iter().enumerate() {
            assert_eq!(w, t[i % LEN], "word {i}: {runs:?}");
            assert!((2..=3).contains(&n), "word {i}, {n} periods: {runs:?}");
        }
    }

    /// A pin the design keeps, `take` low, shows `own`.
    #[test]
    fn own_shows_where_not_taken() {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0b0101u8));
        take_o.set(U::from(0b0011u8));
        let mut unit = LedTable::<SYM, LEN>::with(&table());
        let mut sim = Running::new(unit.run((own, take), pins_o));
        for _ in 0..LEN * SYM {
            sim.cycle();
            let lit = pins.get().raw() as usize ^ POL;
            assert_eq!(lit & 0b1100, 0b0100, "pins {lit:04b}");
        }
    }
}
