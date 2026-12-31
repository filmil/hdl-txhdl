// SPDX-License-Identifier: Apache-2.0
//! A lane's errors, added up on the recovered clock.
//!
//! The transceiver's own checker says with each word of 20 bits whether it
//! had an error (p. 159). It has a counter too, but that stops at 65,535 and
//! is read through the port that [`txhdl_parts::gtp::RxReset`] uses. So the
//! words are counted here.
//!
//! # A line that stands still
//!
//! A checker of this kind works out from the bits before what the next one
//! should be. After zeros it expects a zero, so a line that never moves can
//! look free of errors. The word itself therefore comes in too: it is
//! different from the one before with every word of a pattern, and a block
//! in which it never was is told as one that stood still.
//!
//! The checker is off, and finds no error either, with the codes that are
//! no pattern of its own, which are 0 and 5 to 7. A block under one of them
//! is told as one that stood still, whatever the line did.
//!
//! # From one clock to the other
//!
//! The result of 64 words is held while the next 64 are counted, which is
//! 256 ns or 32 of the board's clocks, and `turn` turns over with each
//! result. The board's side sees `turn` change and has time enough to take
//! the rest as it stands.
use txhdl::comp::{Clock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

use crate::Recovered;

/// Words in a block.
pub const WORDS: u32 = 64;

// begin{checking}
/// Counts the words with an error, a block of 64 at a time.
///
/// In, from the transceiver: `err`, that the word had an error; `data`, 16
/// bits of the word. In, from the board's side, where they stay as they are
/// for long: `pattern` and `invert`. Out, to the transceiver: `prbs`, the
/// pattern to check, and `polarity`. Out, to the board's side: `wrong`, the
/// words with an error in the last block; `moves`, that the line moved in
/// it and that there was a pattern to check; and `turn`, which turns over
/// with each block.
#[derive(Trace, Default)]
pub struct Checking {
    /// The pattern, caught once.
    #[async_reg]
    pub pattern1: Reg<U<3>, Recovered>,
    /// The same, settled.
    #[async_reg]
    pub pattern2: Reg<U<3>, Recovered>,
    /// Whether to invert, caught once.
    #[async_reg]
    pub invert1: Reg<Bit, Recovered>,
    /// The same, settled.
    #[async_reg]
    pub invert2: Reg<Bit, Recovered>,
    /// The last word had an error.
    pub err1: Reg<Bit, Recovered>,
    /// The last word.
    pub data1: Reg<U<16>, Recovered>,
    /// The last word was not as the one before.
    pub differs: Reg<Bit, Recovered>,
    /// The place in the block.
    pub place: Reg<U<6>, Recovered>,
    /// Words with an error in this block so far.
    pub count: Reg<U<7>, Recovered>,
    /// The line has moved in this block.
    pub moved: Reg<Bit, Recovered>,
    /// The last block's words with an error.
    pub held: Reg<U<7>, Recovered>,
    /// The line moved in the last block, and was checked.
    pub held_moves: Reg<Bit, Recovered>,
    /// Turns over with each block.
    pub round: Reg<Bit, Recovered>,
}
// end{checking}

// begin{checkingrun}
#[lower]
impl Unit for Checking {
    async fn run(
        &mut self,
        (err, data, pattern, invert): (
            In<Bit, Recovered>,
            In<U<16>, Recovered>,
            In<U<3>, Recovered>,
            In<Bit, Recovered>,
        ),
        (prbs, polarity, wrong, moves, turn): (
            Out<U<3>, Recovered>,
            Out<Bit, Recovered>,
            Out<U<7>, Recovered>,
            Out<Bit, Recovered>,
            Out<Bit, Recovered>,
        ),
    ) {
        loop {
            Recovered::rising().await;
            let last = self.place.get() == WORDS - 1;
            let count = self.count.get() + self.err1.get().zext::<7>();
            let moved = self.moved.get() | self.differs.get();
            let code = self.pattern2.get();
            let known = (code != 0) & (code < 5);
            with!(self <= {
                pattern1: pattern.get(),
                pattern2: self.pattern1.get(),
                invert1: invert.get(),
                invert2: self.invert1.get(),
                err1: err.get(),
                data1: data.get(),
                differs: data.get() != self.data1.get(),
                place: self.place.get() + 1,
                count: count,
                moved: moved,
                last ? {
                    count: 0,
                    moved: false,
                    held: count,
                    held_moves: moved & known,
                    round: !self.round.get(),
                },
            });
            prbs.set(code);
            polarity.set(self.invert2.get());
            wrong.set(self.held.get());
            moves.set(self.held_moves.get());
            turn.set(self.round.get());
        }
    }
}
// end{checkingrun}
