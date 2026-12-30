// SPDX-License-Identifier: Apache-2.0
//! Every combination of five brightness levels on the board's four
//! LEDs, for measuring only (issue 2282).
//!
//! A phone camera clips an LED's core at any duty over a quarter or so,
//! and a lit LED's glow falls on its neighbours, so how many levels a
//! video can tell apart, and beside which neighbours, has to be
//! measured. `LedCombos` sends no data. It shows all 5^4 = 625
//! combinations of five levels on four LEDs, one symbol each, in a
//! fixed shuffled order, over and over.
//!
//! The levels are duties of a PWM period of [`PERIOD`] cycles. A symbol
//! word holds four codes of four bits, LED 0 in the low bits; code 0 is
//! dark and code n, 1 to 8, lights [`duty`]`(n)` = `4 << n` cycles of
//! each period, 8 to 1024. At 50 MHz the period is 20.48 us, 48.8 kHz:
//! an exposure of 1/2000 s holds 24 periods. The least pulse is 8
//! cycles, 160 ns, in the ladder; the least of the five levels is 16
//! cycles, 320 ns.
//!
//! The round is [`BLOCKS`] blocks, each with its own header in front of
//! its share of the combinations, so that a video that starts or ends
//! anywhere, or loses the LEDs for a moment, still yields every whole
//! block it holds, with thresholds from that block's own header:
//! - [`DARK`] symbols dark, then the calibration `LedCam` shows: all
//!   lit, all dark, each LED alone, all at full;
//! - the block's number, readable by lit and dark alone: LEDs 0 to 2
//!   show it in binary with LED 3 lit, then all four show its
//!   complement;
//! - each LED alone at the three middle levels of the five;
//! - all four alike at each step of a ladder from 512 down to 8 cycles,
//!   which also shows the levels between the five;
//! - the block's [`PER_BLOCK`] combinations, one symbol each.
//!
//! The whole round is one table of [`ROUND`] words, [`symbol`], which
//! fills the design's memory and which the tests, the made-up video and
//! the reader read too. A word is taken into the output at the start
//! of a PWM period, so all four LEDs change together and no period is
//! cut.
//!
//! The round is 975 symbols, 65 s at 15 a second. To see every
//! combination once, record for at least 80 seconds, starting at any
//! time: a block cut at the start is up to 13 s, and five whole blocks
//! follow within 65 s.
//!
//! The pins are as `LedBoard`'s: an LED is lit by a low pin, and
//! `own` and `take` work as they do there.
use super::{CAL_EACH, CAL_OFF, CAL_ON};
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
/// The five levels' codes: dark, 16, 64, 256 and 1024 cycles, each four
/// times the one below.
pub const LEVELS: [usize; 5] = [0, 2, 4, 6, 8];
/// The full level's code.
pub const FULL: usize = 8;
/// The ladder's codes, all four LEDs alike, 512 cycles down to 8.
pub const LADDER: [usize; 7] = [7, 6, 5, 4, 3, 2, 1];
/// Symbols of each step of the header after the calibration.
pub const EACH: usize = 2;
/// Symbols all dark before each calibration.
pub const DARK: usize = 2;
/// The number of combinations, 5^4.
pub const COMBOS: usize = 625;
/// Blocks in a round.
pub const BLOCKS: usize = 5;
/// Combinations in a block.
pub const PER_BLOCK: usize = COMBOS / BLOCKS;
/// Symbols of the calibration: all lit, all dark, each LED alone.
pub const CAL: usize = CAL_ON + CAL_OFF + 4 * CAL_EACH;
/// Symbols of the block's number.
pub const NUMBER: usize = 2;
/// Symbols of each LED alone at the three middle levels.
pub const ALONE: usize = 4 * 3 * EACH;
/// Symbols of the ladder.
pub const LADDER_LEN: usize = LADDER.len() * EACH;
/// Symbols of a block's header.
pub const HEADER: usize = DARK + CAL + NUMBER + ALONE + LADDER_LEN;
/// Symbols of a block.
pub const BLOCK: usize = HEADER + PER_BLOCK;
/// Symbols of a round.
pub const ROUND: usize = BLOCKS * BLOCK;
/// Words of the memory: the round, rounded up to the address's ten
/// bits.
pub const WORDS: usize = 1024;
/// All four LEDs are lit by a low pin.
pub const POL: usize = 0b1111;
/// The seed of the shuffle, picked so that within the blocks every LED
/// steps from each level to each other level at least 19 times, and
/// all four are never lit for more than 5 symbols in a row.
pub const SEED: u64 = 715;

const _: () = assert!(ROUND <= WORDS, "a round fits the memory");
const _: () = assert!(PER_BLOCK * BLOCKS == COMBOS, "whole blocks");
const _: () = assert!(HEADER == 70 && BLOCK == 195 && ROUND == 975);

/// The order of the 625 combinations: a Fisher-Yates shuffle by a
/// xorshift of `SEED`. Combination `c` gives LED `k` level
/// `c / 5^k mod 5`.
pub fn order() -> Vec<usize> {
    let mut x = SEED;
    let mut a: Vec<usize> = (0..COMBOS).collect();
    for i in (1..COMBOS).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let j = (x % (i as u64 + 1)) as usize;
        a.swap(i, j);
    }
    a
}

/// The levels, 0 to 4, of the four LEDs in combination `c`.
pub const fn levels_of(c: usize) -> [usize; 4] {
    [c % 5, c / 5 % 5, c / 25 % 5, c / 125 % 5]
}

/// The four codes at symbol `t` of the round, LED 0 first.
pub fn symbol(t: usize, order: &[usize]) -> [usize; 4] {
    let b = t / BLOCK;
    let p = t % BLOCK;
    let all = |c: usize| [c; 4];
    let alone = |k: usize, c: usize| {
        let mut w = [0; 4];
        w[k] = c;
        w
    };
    if p < DARK {
        return all(0);
    }
    let c = p - DARK;
    if c < CAL_ON {
        return all(FULL);
    }
    if c < CAL_ON + CAL_OFF {
        return all(0);
    }
    if c < CAL {
        return alone((c - CAL_ON - CAL_OFF) / CAL_EACH, FULL);
    }
    let n = c - CAL;
    if n < NUMBER {
        let bits = if n == 0 {
            b | 0b1000
        } else {
            !(b | 0b1000) & 0b1111
        };
        return std::array::from_fn(
            |k| if bits >> k & 1 == 1 { FULL } else { 0 },
        );
    }
    let a = n - NUMBER;
    if a < ALONE {
        let slot = a / EACH;
        return alone(slot / 3, LEVELS[3 - slot % 3]);
    }
    let l = a - ALONE;
    if l < LADDER_LEN {
        return all(LADDER[l / EACH]);
    }
    let i = l - LADDER_LEN;
    levels_of(order[b * PER_BLOCK + i]).map(|v| LEVELS[v])
}

/// The round as the memory's words: LED k's code in bits 4k to 4k+3.
pub fn table() -> Vec<u16> {
    let o = order();
    (0..ROUND)
        .map(|t| {
            symbol(t, &o)
                .iter()
                .enumerate()
                .map(|(k, &c)| (c as u16) << (4 * k))
                .sum()
        })
        .collect()
}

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

/// The combinations unit; `SYM` is the cycles of a symbol.
#[derive(Trace)]
pub struct LedCombos<const SYM: usize> {
    /// The round, one word a symbol.
    pub codes: Mem<U<16>, WORDS>,
    /// Cycles into the symbol.
    pub tick: Reg<U<32>>,
    /// The symbol within the round.
    pub pos: Reg<U<10>>,
    /// Cycles into the PWM period.
    pub pwm: Reg<U<10>>,
    /// The word shown, taken at the start of each period.
    pub word: Reg<U<16>>,
}

impl<const SYM: usize> LedCombos<SYM> {
    /// The parameters the documents allow, checked where it is built.
    const CHECKED: () = {
        assert!(SYM >= PERIOD, "a symbol is at least one PWM period");
        assert!(SYM <= u32::MAX as usize, "a symbol fits 32 bits of cycles");
        assert!(PERIOD == 1024, "the period is the counter's ten bits");
    };

    /// The memory's words as the netlist takes them, for
    /// `Lowered::init("codes", ..)`.
    pub fn words() -> Vec<u128> {
        table().iter().map(|&w| w as u128).collect()
    }
}

impl<const SYM: usize> Default for LedCombos<SYM> {
    fn default() -> Self {
        let () = Self::CHECKED;
        let words: Vec<U<16>> = table().iter().map(|&w| U::from(w)).collect();
        LedCombos {
            codes: Mem::with(&words),
            tick: Reg::default(),
            pos: Reg::default(),
            pwm: Reg::default(),
            word: Reg::default(),
        }
    }
}

#[lower]
impl<const SYM: usize> Unit<(In<U<4>>, In<U<4>>), Out<U<4>>>
    for LedCombos<SYM>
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
            let last = Bit::from(pos == U::<10>::from((ROUND - 1) as u16));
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

    /// The unit run for `symbols` symbols from reset: for each symbol,
    /// the cycles each LED was lit.
    fn run(symbols: usize) -> Vec<[usize; 4]> {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let mut unit = LedCombos::<SYM>::default();
        let mut sim = Running::new(unit.run((own, take), pins_o));
        let mut out = Vec::new();
        for _ in 0..symbols {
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

    /// The shuffle visits each combination once.
    #[test]
    fn the_order_holds_every_combination_once() {
        let mut o = order();
        o.sort();
        assert_eq!(o, (0..COMBOS).collect::<Vec<_>>());
    }

    /// Each symbol shows the table's codes as PWM: the first period of
    /// a symbol still shows the word before, as the word is taken at
    /// the start of a period, and the second shows its own. Over the
    /// round and the start of the next.
    #[test]
    fn each_symbol_shows_its_word() {
        let o = order();
        let syms = run(ROUND + BLOCK);
        for (i, sym) in syms.iter().enumerate().skip(1) {
            let now = symbol(i % ROUND, &o);
            let before = symbol((i - 1) % ROUND, &o);
            for (k, &got) in sym.iter().enumerate() {
                // The word is taken at a period's start, one cycle
                // after the symbol starts at most, so the first period
                // is the symbol before's and the second its own; a
                // cycle either way at the edges.
                let want = duty(before[k]) + duty(now[k]);
                assert!(
                    got.abs_diff(want) <= 2,
                    "symbol {i}, LED {k}: {got} cycles lit, not {want}"
                );
            }
        }
    }

    /// Within the blocks, each LED steps from each level to each level
    /// at least 19 times, about three quarters of the 24.8 expected;
    /// and beside each neighbour each pair of levels is shown 25 times.
    #[test]
    fn every_pair_of_levels_is_common() {
        let o = order();
        for k in 0..4 {
            let mut steps = [[0usize; 5]; 5];
            for b in 0..BLOCKS {
                let blk = &o[b * PER_BLOCK..(b + 1) * PER_BLOCK];
                for w in blk.windows(2) {
                    steps[levels_of(w[0])[k]][levels_of(w[1])[k]] += 1;
                }
            }
            let least = steps.iter().flatten().min().copied().unwrap_or(0);
            println!("LED {k}: level after level, least {least}: {steps:?}");
            assert!(least >= 19, "LED {k}: {steps:?}");
            for j in [k.wrapping_sub(1), k + 1].into_iter().filter(|&j| j < 4) {
                let mut beside = [[0usize; 5]; 5];
                for &c in &o {
                    beside[levels_of(c)[k]][levels_of(c)[j]] += 1;
                }
                assert!(
                    beside.iter().flatten().all(|&n| n == 25),
                    "LED {k} beside {j}: {beside:?}"
                );
            }
        }
    }

    /// Among the combinations, outside the header, all four are never
    /// lit together for 6 symbols or more, or a reader would take them
    /// for a calibration. (In the header the ladder lights all four for
    /// 14 symbols, at falling levels, and is followed by combinations,
    /// never by the long dark a calibration needs.)
    #[test]
    fn no_calibration_outside_the_header() {
        let o = order();
        let mut run = 0;
        for t in 0..2 * ROUND {
            let p = t % ROUND % BLOCK;
            let all = symbol(t % ROUND, &o).iter().all(|&c| c != 0);
            run = if all && p >= HEADER { run + 1 } else { 0 };
            assert!(run < 6, "symbol {t}: {run} all lit");
        }
    }

    /// Any 80 s of video, 1200 symbols from any start, holds five whole
    /// blocks with five different numbers.
    #[test]
    fn any_eighty_seconds_hold_every_block() {
        for start in 0..ROUND {
            let first = start.div_ceil(BLOCK);
            let mut seen: Vec<usize> = (first..)
                .take_while(|b| (b + 1) * BLOCK <= start + 1200)
                .map(|b| b % BLOCKS)
                .collect();
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), BLOCKS, "from symbol {start}");
        }
    }

    /// The block's number reads back from its two symbols by lit and
    /// dark alone.
    #[test]
    fn the_block_number_reads_back() {
        let o = order();
        for b in 0..BLOCKS {
            let at = b * BLOCK + DARK + CAL;
            let lit = |w: [usize; 4]| {
                w.iter()
                    .enumerate()
                    .map(|(k, &c)| ((c != 0) as usize) << k)
                    .sum::<usize>()
            };
            let a = lit(symbol(at, &o));
            let n = lit(symbol(at + 1, &o));
            assert_eq!(a ^ n, 0b1111, "block {b}: {a:04b} {n:04b}");
            assert_eq!(a & 0b1000, 0b1000);
            assert_eq!(a & 0b0111, b);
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
        let mut unit = LedCombos::<SYM>::default();
        let mut sim = Running::new(unit.run((own, take), pins_o));
        for _ in 0..BLOCK * SYM {
            sim.cycle();
            let lit = pins.get().raw() as usize ^ POL;
            assert_eq!(lit & 0b1100, 0b0100, "pins {lit:04b}");
        }
    }

    /// The unit lowers, with its round in the memory.
    #[test]
    fn lowers_with_its_round() {
        let mut net = LedCombos::<SYM>::lowered("ledcombos");
        net.init("codes", &LedCombos::<SYM>::words());
        let v = net.verilog();
        assert!(v.contains("module ledcombos"));
        assert!(v.contains("reg [15:0] codes [0:1023];"), "{v}");
        // The calibration's all-lit word, four codes of 8, is there.
        assert!(v.contains("16'h8888"), "no all-lit word");
    }
}
