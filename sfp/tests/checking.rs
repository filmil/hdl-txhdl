// SPDX-License-Identifier: Apache-2.0
//! `Checking`: every word with an error is counted once, in its own block.
use crate::cable::Rng;
use sfp::checking::{Checking, WORDS};
use sfp::Recovered;
use txhdl::comp::{signal, Clock, Running, Unit};
use txhdl::types::{Bit, U};

/// What a block said.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Block {
    wrong: u32,
    moves: bool,
}

/// Runs the unit over `words`, each an error or not and its data, under a
/// pattern's code, and gives every block that it finished.
fn blocks(words: &[(bool, u16)], code: u32) -> Vec<Block> {
    let (err, err_in) = signal::<Bit, Recovered>();
    let (data, data_in) = signal::<U<16>, Recovered>();
    let (pattern, pattern_in) = signal::<U<3>, Recovered>();
    let (_invert, invert_in) = signal::<Bit, Recovered>();
    let (prbs, _prbs) = signal::<U<3>, Recovered>();
    let (polarity, _polarity) = signal::<Bit, Recovered>();
    let (wrong_out, wrong) = signal::<U<7>, Recovered>();
    let (moves_out, moves) = signal::<Bit, Recovered>();
    let (turn_out, turn) = signal::<Bit, Recovered>();
    let mut unit = Checking::default();
    let mut run = Running::new(unit.run(
        (err_in, data_in, pattern_in, invert_in),
        (prbs, polarity, wrong_out, moves_out, turn_out),
    ));
    pattern.set(code);
    let mut before = Bit::Zero;
    let mut since = 0;
    let mut got = Vec::new();
    for &(bad, word) in words {
        err.set(bad);
        data.set(word);
        for _ in 0..Recovered::PERIOD {
            run.step();
        }
        since += 1;
        if turn.get() != before {
            if !got.is_empty() {
                assert_eq!(since, WORDS, "a block of another length");
            }
            before = turn.get();
            since = 0;
            got.push(Block {
                wrong: wrong.get().raw() as u32,
                moves: moves.get() == Bit::One,
            });
        }
    }
    got
}

/// What the blocks should say: a word is looked at one clock after it came,
/// and `n` words fill the blocks before the last one.
fn wanted(words: &[(bool, u16)], n: usize) -> Vec<Block> {
    let mut want = vec![Block::default(); words.len() / WORDS as usize + 1];
    let mut before = 0;
    for (i, &(bad, word)) in words.iter().enumerate() {
        let block = &mut want[(i + 1) / WORDS as usize];
        block.wrong += u32::from(bad);
        block.moves |= word != before;
        before = word;
    }
    want.truncate(n);
    want
}

#[test]
fn an_error_counts_once_wherever_it_is() {
    let mut rng = Rng(0x2372);
    let words: Vec<(bool, u16)> = (0..64 * 40)
        .map(|_| (rng.below(9) == 0, rng.below(1 << 16) as u16))
        .collect();
    let got = blocks(&words, 4);
    assert!(got.len() >= 38, "only {} blocks", got.len());
    assert_eq!(got, wanted(&words, got.len()));
}

#[test]
fn a_block_that_is_all_wrong_says_so() {
    let words: Vec<(bool, u16)> = (0..640).map(|i| (true, i)).collect();
    let got = blocks(&words, 4);
    assert!(got.len() >= 9, "only {} blocks", got.len());
    assert!(got[1..].iter().all(|b| b.wrong == WORDS), "{got:?}");
}

/// A line that stands still has no error, and is told all the same; one word
/// that is different is enough to say that the line moves.
#[test]
fn a_line_that_stands_still_does_not_move() {
    let mut words = vec![(false, 0xffff); 64 * 12];
    words[300].1 = 0xfffe;
    let got = blocks(&words, 4);
    assert!(got.len() >= 11, "only {} blocks", got.len());
    assert_eq!(got, wanted(&words, got.len()));
    let moving = got.iter().filter(|b| b.moves).count();
    assert_eq!(moving, 2, "the first word and the 300th: {got:?}");
}

/// The checker is off with a code that is no pattern, so that a line without
/// an error says nothing.
#[test]
fn without_a_pattern_no_line_moves() {
    let words: Vec<(bool, u16)> = (0..640).map(|i| (false, i)).collect();
    for code in 0..8 {
        let got = blocks(&words, code);
        assert!(got.len() >= 9, "only {} blocks", got.len());
        let checks = (1..=4).contains(&code);
        assert!(got.iter().all(|b| b.moves == checks), "{code}: {got:?}");
    }
}

#[test]
fn the_pattern_goes_to_the_transceiver() {
    let (_err, err_in) = signal::<Bit, Recovered>();
    let (_data, data_in) = signal::<U<16>, Recovered>();
    let (pattern, pattern_in) = signal::<U<3>, Recovered>();
    let (invert, invert_in) = signal::<Bit, Recovered>();
    let (prbs_out, prbs) = signal::<U<3>, Recovered>();
    let (polarity_out, polarity) = signal::<Bit, Recovered>();
    let (wrong, _wrong) = signal::<U<7>, Recovered>();
    let (moves, _moves) = signal::<Bit, Recovered>();
    let (turn, _turn) = signal::<Bit, Recovered>();
    let mut unit = Checking::default();
    let mut run = Running::new(unit.run(
        (err_in, data_in, pattern_in, invert_in),
        (prbs_out, polarity_out, wrong, moves, turn),
    ));
    for code in 0..8u32 {
        pattern.set(code);
        invert.set(code % 2 == 1);
        for _ in 0..4 * Recovered::PERIOD {
            run.step();
        }
        assert_eq!(prbs.get().raw(), u128::from(code));
        assert_eq!(polarity.get() == Bit::One, code % 2 == 1);
    }
}
