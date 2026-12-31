// SPDX-License-Identifier: Apache-2.0
//! A lane's counts, and whether the lane is good.
//!
//! # What a count of zero means
//!
//! Zero errors mean nothing by themselves, since a checker that does not run
//! finds none. So the blocks that were checked are counted beside them, and
//! only while the receiver runs; its first [`SETTLE`] blocks are left out,
//! in which the checker finds its place in the pattern. Every word of a
//! block in which the line stood still, or in which no pattern was checked,
//! counts as wrong, since the checker is content with both. And a receiver
//! whose clock stops says nothing, which [`SILENCE`] clocks without a block
//! tell.
//!
//! With no error in `n` bits the line's error rate is under `3 / n`, with a
//! confidence of 95 percent. A block has 1,280 bits.
//!
//! # Good
//!
//! A lane is good after [`GOOD`] blocks without an error, which take 134 ms,
//! and until the next error, silence or reset of the receiver. The counts
//! begin again when the lane is good for the first time, so that a board
//! that starts before the other one, or before its cable is plugged, does
//! not show what it counted while it waited. From then on `seen` keeps that
//! there was an error, until it is cleared.
//!
//! # A new start
//!
//! A receiver may settle on a wrong place without a signal and stay there.
//! So a receiver that runs for [`RETRY`] clocks without a single block free
//! of errors gets a new start. A line with an error now and then is left
//! alone, as its errors are what the test is for.
use txhdl::comp::{mux, Clock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{cat, lower, with, Trace};

use crate::checking::WORDS;
use crate::Board;

/// Blocks that are left out after the receiver's start: 66 us.
pub const SETTLE: usize = 256;
/// Blocks without an error that make a lane good: 134 ms.
pub const GOOD: usize = 1 << 19;
/// Clocks without a clean block before a new start: 1.07 s.
pub const RETRY: usize = (1 << 27) - 1;
/// Clocks without a block that are a silence: 8 us, where a block takes 32.
pub const SILENCE: u32 = 1 << 10;

// begin{counting}
/// Keeps a lane's counts on the board's clock.
///
/// In, from the lane's resets: `runs`, the receiver runs; `sends`, the
/// transmitter does; `late`, as [`txhdl_parts::gtp::RxReset`] has it. In,
/// from the cage: `loss`, that there is no signal. In, from
/// [`crate::checking::Checking`]: `turn`, `wrong`, `moves`. In, from the
/// host, each high for one clock: `clear`, and `start` for a new start of the
/// receiver; and `hold`, high while there shall be none by itself.
///
/// Out: `ask`, high for one clock for a new start; `good`; `seen`, an error
/// since the counts began; `blocks` checked and `wrongs`, words with an
/// error; and `state`: bit 0 the transmitter runs, 1 the receiver runs, 2
/// good, 3 seen, 4 the counts have begun, 5 the line stood still in the last
/// block or was not checked, 6 late, 7 no signal, and from 8 the new starts
/// made here, modulo 256.
#[derive(Trace)]
pub struct Counting<const SETTLE: usize, const GOOD: usize, const RETRY: usize>
{
    /// `turn`, caught once.
    #[async_reg]
    pub turn1: Reg<Bit, Board>,
    /// The same, settled.
    #[async_reg]
    pub turn2: Reg<Bit, Board>,
    /// The same, one clock older.
    pub turn3: Reg<Bit, Board>,
    /// `loss`, caught once.
    #[async_reg]
    pub loss1: Reg<Bit, Board>,
    /// The same, settled.
    #[async_reg]
    pub loss2: Reg<Bit, Board>,
    /// Words of the last block that count as wrong.
    pub amount: Reg<U<7>, Board>,
    /// The line stood still in the last block, or was not checked.
    pub stood: Reg<Bit, Board>,
    /// `amount` and `stood` are a new block's, and it counts.
    pub take: Reg<Bit, Board>,
    /// Blocks since the receiver runs, up to `SETTLE`.
    pub settled: Reg<U<9>, Board>,
    /// Clocks since the last block, up to `SILENCE`.
    pub silent: Reg<U<11>, Board>,
    /// Blocks without an error, up to `GOOD`.
    pub quiet: Reg<U<20>, Board>,
    /// The lane is good.
    pub is_good: Reg<Bit, Board>,
    /// The counts have begun.
    pub begun: Reg<Bit, Board>,
    /// There was an error since.
    pub was_seen: Reg<Bit, Board>,
    /// Blocks checked.
    pub checked: Reg<U<48>, Board>,
    /// Words with an error.
    pub errors: Reg<U<48>, Board>,
    /// Clocks without a clean block.
    pub fruitless: Reg<U<27>, Board>,
    /// The receiver has to start anew.
    pub asks: Reg<Bit, Board>,
    /// New starts made here.
    pub starts: Reg<U<8>, Board>,
    /// The last block that counted stood still.
    pub still: Reg<Bit, Board>,
}
// end{counting}

impl<const SETTLE: usize, const GOOD: usize, const RETRY: usize>
    Counting<SETTLE, GOOD, RETRY>
{
    /// The limits fit their counters, checked where the unit is built.
    const CHECKED: () = {
        assert!(SETTLE > 0 && SETTLE < 1 << 9, "SETTLE is 1 to 511");
        assert!(GOOD > 0 && GOOD < 1 << 20, "GOOD is under 2^20");
        assert!(RETRY > 0 && RETRY < 1 << 27, "RETRY is under 2^27");
    };
}

impl<const SETTLE: usize, const GOOD: usize, const RETRY: usize> Default
    for Counting<SETTLE, GOOD, RETRY>
{
    fn default() -> Self {
        let () = Self::CHECKED;
        Counting {
            turn1: Reg::default(),
            turn2: Reg::default(),
            turn3: Reg::default(),
            loss1: Reg::default(),
            loss2: Reg::default(),
            amount: Reg::default(),
            stood: Reg::default(),
            take: Reg::default(),
            settled: Reg::default(),
            silent: Reg::default(),
            quiet: Reg::default(),
            is_good: Reg::default(),
            begun: Reg::default(),
            was_seen: Reg::default(),
            checked: Reg::default(),
            errors: Reg::default(),
            fruitless: Reg::default(),
            asks: Reg::default(),
            starts: Reg::default(),
            still: Reg::default(),
        }
    }
}

/// The lane's state, as [`Counting`] says it: the new starts, the cage's
/// signal and `late`, the line and the counts, seen and good, and what runs.
#[lower]
fn state_word(
    starts: U<8>,
    cage: U<2>,
    line: U<2>,
    lane: U<2>,
    ends: U<2>,
) -> U<16> {
    cat!(starts, cage, line, lane, ends)
}

// begin{countingrun}
#[lower]
impl<const SETTLE: usize, const GOOD: usize, const RETRY: usize> Unit
    for Counting<SETTLE, GOOD, RETRY>
{
    async fn run(
        &mut self,
        (runs, sends, late, loss, turn, wrong, moves, clear, start, hold): (
            In<Bit, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
            In<U<7>, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
            In<Bit, Board>,
        ),
        (ask, good, seen, blocks, wrongs, state): (
            Out<Bit, Board>,
            Out<Bit, Board>,
            Out<Bit, Board>,
            Out<U<48>, Board>,
            Out<U<48>, Board>,
            Out<U<16>, Board>,
        ),
    ) {
        loop {
            Board::rising().await;
            let runs = runs.get();
            let news = self.turn2.get() ^ self.turn3.get();
            let ready = self.settled.get() == SETTLE as u32;
            let silence = self.silent.get() == SILENCE;
            // `wrong` and `moves` stay for 32 clocks from the change of
            // `turn`, which is seen here after two, and are caught then.
            let counts = self.take.get() & runs;
            let clean = counts & (self.amount.get() == 0);
            let bad = counts & (self.amount.get() != 0);
            let enough = self.quiet.get() == GOOD as u32;
            let falls = bad | silence | !runs;
            let first = self.is_good.get() & !self.begun.get();
            let last = runs & (self.fruitless.get() == RETRY as u32);
            with!(self <= {
                turn1: turn.get(),
                turn2: self.turn1.get(),
                turn3: self.turn2.get(),
                loss1: loss.get(),
                loss2: self.loss1.get(),
                news ? {
                    amount: mux(moves.get(), wrong.get(), U::<7>::from(WORDS)),
                    stood: !moves.get(),
                },
                take: news & ready & runs,

                news & !ready ? settled: self.settled.get() + 1,
                !runs ? settled: 0,
                !silence ? silent: self.silent.get() + 1,
                news | !runs ? silent: 0,

                clean & !enough ? quiet: self.quiet.get() + 1,
                falls ? quiet: 0,
                is_good: enough & !falls,

                counts ? {
                    checked: self.checked.get() + 1,
                    errors: self.errors.get() + self.amount.get().zext::<48>(),
                    still: self.stood.get(),
                },
                self.begun.get() & (bad | (self.is_good.get() & falls)) ?
                    was_seen: true,
                // The counts begin, by themselves or because the host says so.
                first ? { begun: true, was_seen: falls, checked: 0, errors: 0 },
                clear.get() ? {
                    begun: true, was_seen: false, checked: 0, errors: 0,
                },

                fruitless: self.fruitless.get() + 1,
                last & !hold.get() ? starts: self.starts.get() + 1,
                clean | last | hold.get() | !runs ? fruitless: 0,
                asks: start.get() | (last & !hold.get()),
            });
            ask.set(self.asks.get());
            good.set(self.is_good.get());
            seen.set(self.was_seen.get());
            blocks.set(self.checked.get());
            wrongs.set(self.errors.get());
            let cage = cat!(self.loss2.get(), late.get());
            let line = cat!(self.still.get(), self.begun.get());
            let lane = cat!(self.was_seen.get(), self.is_good.get());
            let ends = cat!(runs, sends.get());
            state.set(state_word(self.starts.get(), cage, line, lane, ends));
        }
    }
}
// end{countingrun}
