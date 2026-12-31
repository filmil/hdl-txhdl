// SPDX-License-Identifier: Apache-2.0
//! A text in the code of [`super::ecc`], in the round of
//! [`super::round`], as a table for [`LedTable`] (issue 2282).
//!
//! The first board of the new code needs no new hardware: the round of
//! a fixed text, its prefix and its groups, is one table of symbols, and
//! the table unit shows it over and over, as it shows the combinations.
//! So a real message can be recorded in the new code before its encoder
//! exists, and the reader meets a real video at once.
//!
//! The prefix's three lit levels are a parameter, [`LIT`], codes of the
//! table unit: 4, 6 and 8 for now, 64, 256 and 1024 cycles of the PWM
//! period. The text's own symbols are dark or fully lit.
use super::ecc::{N, PAYLOAD};
use super::round::{round, FULL, PREFIX};
use super::table::{duty, LedTable};

/// The text the first board shows: 64 bytes, eight groups.
pub const MESSAGE: &[u8; 64] =
    b"TxHDL ledcam, issue 2282: a text in the new code, from a table.\n";
/// The prefix's three lit levels, as the table unit's codes, lowest
/// first: 64, 256 and 1024 cycles of the period.
pub const LIT: [usize; 3] = [4, 6, 8];
/// The round's symbols: the prefix and the text's groups.
pub const LEN: usize = PREFIX + MESSAGE.len().div_ceil(PAYLOAD) * N;

const _: () = assert!(LEN == 342, "eight groups: 94 and 8 times 31");
const _: () = assert!(duty(LIT[2]) == FULL as usize, "the top level is full");

/// The text unit; `SYM` is the cycles of a symbol.
pub type LedText<const SYM: usize> = LedTable<SYM, LEN>;

/// The table unit's code for a duty of the round, which is one of
/// `lit`'s or none.
fn code_of(d: u16, lit: [usize; 3]) -> u16 {
    if d == 0 {
        return 0;
    }
    lit.iter()
        .find(|&&c| duty(c) == d as usize)
        .map(|&c| c as u16)
        .unwrap_or_else(|| panic!("duty {d} is none of the lit levels"))
}

/// The round of `text` as the table unit's words, its prefix lit at the
/// codes `lit`: LED k's code in bits 4k to 4k+3.
pub fn table_of(text: &[u8], lit: [usize; 3]) -> Vec<u16> {
    let duties = lit.map(|c| duty(c) as u16);
    round(text, duties)
        .iter()
        .map(|s| {
            s.iter()
                .enumerate()
                .map(|(k, &d)| code_of(d, lit) << (4 * k))
                .sum()
        })
        .collect()
}

/// The round of [`MESSAGE`], at [`LIT`].
pub fn table() -> Vec<u16> {
    table_of(MESSAGE, LIT)
}

/// The text unit, its memory holding the round of [`MESSAGE`].
pub fn unit<const SYM: usize>() -> LedText<SYM> {
    LedTable::with(&table())
}

/// The round's words as the netlist takes them, for
/// `Lowered::init("codes", ..)`.
pub fn words() -> Vec<u128> {
    table().iter().map(|&w| w as u128).collect()
}

#[cfg(test)]
mod tests {
    use super::super::round::{text_of, Symbol};
    use super::super::table::{PERIOD, POL};
    use super::*;
    use txhdl::comp::{signal, DefaultClock, Running, Unit};
    use txhdl::types::U;

    /// A short symbol of whole PWM periods.
    const SYM: usize = 2 * PERIOD;

    /// The table is the round of the message, code for duty.
    #[test]
    fn the_table_is_the_round() {
        let t = table();
        assert_eq!(t.len(), LEN);
        let duties = LIT.map(|c| duty(c) as u16);
        let r: Vec<Symbol> = round(MESSAGE, duties);
        for (i, (w, s)) in t.iter().zip(&r).enumerate() {
            for (k, &want) in s.iter().enumerate() {
                let c = (w >> (4 * k) & 15) as usize;
                let d = if c == 0 { 0 } else { duty(c) };
                assert_eq!(d, want as usize, "symbol {i}, LED {k}");
            }
        }
    }

    /// The unit shows the round, and the round's reader reads the
    /// message back from what its pins showed, lit or dark, over two
    /// rounds and the next prefix.
    #[test]
    fn the_message_reads_back_from_the_pins() {
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let mut unit = unit::<SYM>();
        let mut sim = Running::new(unit.run((own, take), pins_o));
        let mut on = Vec::new();
        for _ in 0..2 * LEN + PREFIX {
            // The word is taken at a period's start, so the symbol's
            // second period is its own: lit over half of it is lit.
            let mut sym = [0usize; 4];
            for c in 0..SYM {
                sim.cycle();
                if c < PERIOD {
                    continue;
                }
                let p = pins.get().raw() as usize ^ POL;
                for (k, n) in sym.iter_mut().enumerate() {
                    *n += p >> k & 1;
                }
            }
            on.push(sym.map(|n| n > PERIOD / 2));
        }
        let got = text_of(&on).expect("groups read");
        assert!(got.end_known);
        let text: Vec<u8> = got
            .groups
            .iter()
            .flat_map(|g| g.expect("every group"))
            .collect();
        assert_eq!(&text[..], &MESSAGE[..]);
    }

    /// The unit lowers, with the round in its memory.
    #[test]
    fn lowers_with_its_round() {
        let mut net = LedText::<SYM>::lowered("ledtext");
        net.init("codes", &words());
        let v = net.verilog();
        assert!(v.contains("module ledtext"));
        assert!(v.contains("reg [15:0] codes [0:1023];"), "{v}");
    }
}
