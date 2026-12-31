// SPDX-License-Identifier: Apache-2.0
//! `Counting`, with short times, block by block.
use sfp::counting::{Counting, SILENCE};
use sfp::Board;
use std::cell::Cell;
use std::future::Future;
use txhdl::comp::{signal, Clock, In, Out, Running, Unit};
use txhdl::types::{Bit, U};

/// Blocks left out after a start, blocks to be good, and clocks without a
/// clean block before a new start.
const SETTLE: usize = 4;
const GOOD: usize = 8;
const RETRY: usize = 600;
/// The board's clocks in a block: 64 words at two a clock.
const BLOCK: u32 = 32;

/// The pins, the last value of `turn`, and how often `ask` was high.
struct Lane {
    runs: Out<Bit, Board>,
    sends: Out<Bit, Board>,
    late: Out<Bit, Board>,
    loss: Out<Bit, Board>,
    turn: Out<Bit, Board>,
    wrong: Out<U<7>, Board>,
    moves: Out<Bit, Board>,
    clear: Out<Bit, Board>,
    start: Out<Bit, Board>,
    hold: Out<Bit, Board>,
    ask: In<Bit, Board>,
    good: In<Bit, Board>,
    seen: In<Bit, Board>,
    blocks: In<U<48>, Board>,
    wrongs: In<U<48>, Board>,
    state: In<U<16>, Board>,
    round: Cell<bool>,
    asked: Cell<u32>,
}

/// The unit, running, and its pins.
fn lane() -> (Lane, Running<impl Future<Output = ()>>) {
    let (runs, runs_in) = signal();
    let (sends, sends_in) = signal();
    let (late, late_in) = signal();
    let (loss, loss_in) = signal();
    let (turn, turn_in) = signal();
    let (wrong, wrong_in) = signal();
    let (moves, moves_in) = signal();
    let (clear, clear_in) = signal();
    let (start, start_in) = signal();
    let (hold, hold_in) = signal();
    let (ask_out, ask) = signal();
    let (good_out, good) = signal();
    let (seen_out, seen) = signal();
    let (blocks_out, blocks) = signal();
    let (wrongs_out, wrongs) = signal();
    let (state_out, state) = signal();
    let unit = async move {
        let mut unit = Counting::<SETTLE, GOOD, RETRY>::default();
        unit.run(
            (
                runs_in, sends_in, late_in, loss_in, turn_in, wrong_in,
                moves_in, clear_in, start_in, hold_in,
            ),
            (
                ask_out, good_out, seen_out, blocks_out, wrongs_out, state_out,
            ),
        )
        .await;
    };
    let lane = Lane {
        runs,
        sends,
        late,
        loss,
        turn,
        wrong,
        moves,
        clear,
        start,
        hold,
        ask,
        good,
        seen,
        blocks,
        wrongs,
        state,
        round: Cell::new(false),
        asked: Cell::new(0),
    };
    (lane, Running::new(unit))
}

impl Lane {
    /// `n` clocks in which no block comes.
    fn clocks<F: Future<Output = ()>>(&self, run: &mut Running<F>, n: u32) {
        for _ in 0..n {
            for _ in 0..Board::PERIOD {
                run.step();
            }
            let high = self.ask.get() == Bit::One;
            self.asked.set(self.asked.get() + u32::from(high));
        }
    }

    /// `n` blocks, each with `wrong` words wrong on a line that moves.
    fn send<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        n: u32,
        wrong: u32,
    ) {
        for _ in 0..n {
            self.moves.set(true);
            self.block(run, wrong);
        }
    }

    /// A block with `wrong` words wrong.
    fn block<F: Future<Output = ()>>(&self, run: &mut Running<F>, wrong: u32) {
        self.round.set(!self.round.get());
        self.turn.set(self.round.get());
        self.wrong.set(wrong);
        self.clocks(run, BLOCK);
    }

    /// A pulse of one clock.
    fn pulse<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        pin: &Out<Bit, Board>,
    ) {
        pin.set(true);
        self.clocks(run, 1);
        pin.set(false);
        self.clocks(run, 3);
    }

    fn is_good(&self) -> bool {
        self.good.get() == Bit::One
    }

    fn is_seen(&self) -> bool {
        self.seen.get() == Bit::One
    }

    /// Blocks checked and words with an error.
    fn counts(&self) -> (u128, u128) {
        (self.blocks.get().raw(), self.wrongs.get().raw())
    }

    fn state(&self) -> u128 {
        self.state.get().raw()
    }

    /// Starts the receiver and brings the lane to good.
    fn good<F: Future<Output = ()>>(&self, run: &mut Running<F>) {
        self.runs.set(true);
        self.send(run, (SETTLE + GOOD) as u32, 0);
        assert!(self.is_good());
    }
}

#[test]
fn a_lane_gets_good_and_loses_it() {
    let (lane, mut run) = lane();
    lane.runs.set(true);
    // The checker finds its place, and nothing of that counts.
    lane.send(&mut run, SETTLE as u32, 64);
    assert_eq!(lane.counts(), (0, 0));
    lane.send(&mut run, 1, 7);
    assert_eq!(lane.counts(), (1, 7));
    assert!(!lane.is_seen(), "the counts have not begun");
    lane.send(&mut run, GOOD as u32 - 1, 0);
    assert!(!lane.is_good(), "one block too soon");
    lane.send(&mut run, 1, 0);
    assert!(lane.is_good());
    assert_eq!(lane.counts(), (0, 0), "they begin when it is good");
    lane.send(&mut run, 3, 0);
    assert_eq!(lane.counts(), (3, 0));
    assert!(!lane.is_seen());
    lane.send(&mut run, 1, 5);
    assert_eq!(lane.counts(), (4, 5));
    assert!(!lane.is_good() && lane.is_seen());
    lane.send(&mut run, GOOD as u32, 0);
    assert!(lane.is_good() && lane.is_seen(), "an error stays seen");
    assert_eq!(lane.counts(), (4 + GOOD as u128, 5));
    lane.pulse(&mut run, &lane.clear);
    assert!(lane.is_good() && !lane.is_seen());
    assert_eq!(lane.counts(), (0, 0));
    assert_eq!(lane.asked.get(), 0);
}

/// The checker finds nothing wrong with a line that stands still.
#[test]
fn a_line_that_stands_still_is_all_wrong() {
    let (lane, mut run) = lane();
    lane.good(&mut run);
    lane.moves.set(false);
    lane.block(&mut run, 0);
    assert_eq!(lane.counts(), (1, 64));
    assert!(!lane.is_good() && lane.is_seen());
    assert_eq!(lane.state() >> 5 & 1, 1);
    lane.send(&mut run, 1, 0);
    assert_eq!(lane.state() >> 5 & 1, 0);
}

/// No blocks come when the recovered clock stops.
#[test]
fn silence_is_not_good() {
    let (lane, mut run) = lane();
    lane.good(&mut run);
    lane.clocks(&mut run, SILENCE - 2 * BLOCK);
    assert!(lane.is_good(), "too soon");
    lane.clocks(&mut run, 2 * BLOCK);
    assert!(!lane.is_good() && lane.is_seen());
    assert_eq!(lane.counts(), (0, 0));
}

#[test]
fn a_reset_of_the_receiver_is_seen() {
    let (lane, mut run) = lane();
    lane.good(&mut run);
    lane.send(&mut run, 2, 0);
    lane.runs.set(false);
    lane.send(&mut run, 2, 64);
    assert!(!lane.is_good() && lane.is_seen());
    assert_eq!(lane.counts(), (2, 0), "nothing counts in a reset");
    lane.runs.set(true);
    lane.send(&mut run, SETTLE as u32, 64);
    assert_eq!(lane.counts(), (2, 0), "nor while the checker settles");
    lane.send(&mut run, 1, 0);
    assert_eq!(lane.counts(), (3, 0));
}

/// The host may have the counts begin before the lane is good.
#[test]
fn a_clear_begins_the_counts() {
    let (lane, mut run) = lane();
    lane.runs.set(true);
    lane.send(&mut run, SETTLE as u32 + 2, 1);
    assert_eq!(lane.counts(), (2, 2));
    lane.pulse(&mut run, &lane.clear);
    assert_eq!(lane.counts(), (0, 0));
    assert!(!lane.is_seen());
    lane.send(&mut run, 1, 1);
    assert!(lane.is_seen());
    // Being good does not have them begin once more.
    lane.send(&mut run, GOOD as u32, 0);
    assert!(lane.is_good() && lane.is_seen());
    assert_eq!(lane.counts(), (1 + GOOD as u128, 1));
}

#[test]
fn a_receiver_that_finds_nothing_starts_anew() {
    let (lane, mut run) = lane();
    let blocks = 3 * RETRY as u32 / BLOCK;
    lane.send(&mut run, blocks, 1);
    assert_eq!(lane.asked.get(), 0, "it does not run");
    lane.runs.set(true);
    lane.send(&mut run, blocks, 1);
    assert_eq!(lane.asked.get(), 2, "each for one clock");
    assert_eq!(lane.state() >> 8, 2);
    // One clean block now and then is enough to be left alone.
    for _ in 0..6 {
        lane.send(&mut run, 1, 0);
        lane.send(&mut run, RETRY as u32 / BLOCK - 2, 1);
    }
    assert_eq!(lane.asked.get(), 2);
    lane.hold.set(true);
    lane.send(&mut run, blocks, 1);
    assert_eq!(lane.asked.get(), 2, "the host holds it");
    lane.pulse(&mut run, &lane.start);
    assert_eq!(lane.asked.get(), 3, "the host may ask all the same");
    assert_eq!(lane.state() >> 8, 2, "which is no start of the lane's own");
}

#[test]
fn the_state_has_each_bit_in_its_place() {
    let (lane, mut run) = lane();
    lane.clocks(&mut run, 4);
    assert_eq!(lane.state(), 0);
    lane.sends.set(true);
    lane.clocks(&mut run, 4);
    assert_eq!(lane.state(), 1);
    lane.late.set(true);
    lane.clocks(&mut run, 4);
    assert_eq!(lane.state(), 1 << 6 | 1);
    lane.late.set(false);
    lane.loss.set(true);
    lane.clocks(&mut run, 4);
    assert_eq!(lane.state(), 1 << 7 | 1);
    lane.loss.set(false);
    lane.good(&mut run);
    assert_eq!(lane.state(), 0b1_0111, "begun, good, both ends run");
    lane.send(&mut run, 1, 1);
    assert_eq!(lane.state(), 0b1_1011, "seen, and not good");
}
