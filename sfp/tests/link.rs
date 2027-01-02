// SPDX-License-Identifier: Apache-2.0
//! All the units together, as the board's top joins them, around a model of
//! two transceivers. A cable joins the two cages, so that each lane sends to
//! the other. The model's checker works as the guide says (p. 159): it takes
//! what it expects from the bits that came before, and it is off with a code
//! that is no pattern.
use crate::cable::{host, wires, write, Host};
use sfp::checking::Checking;
use sfp::counting::Counting;
use sfp::readout::{Readout, IDENTITY, SETTINGS};
use sfp::sending::Sending;
use sfp::{Board, Line, Recovered};
use std::cell::{Cell, RefCell};
use std::future::Future;
use txhdl::comp::{join2, now, signal, Clock, In, Out, Running, Unit};
use txhdl::join;
use txhdl::types::{Bit, U};

/// The lanes' times, in the order of the real ones.
const SETTLE: usize = 4;
const GOOD: usize = 16;
const RETRY: usize = 4000;
/// The board's clocks that a receiver's reset takes.
const RESET: u32 = 100;
/// Ticks in which a lane gets good, with two resets and time to spare.
const SOON: u64 = 60_000;

/// A sender's generator or a receiver's checker, bit by bit.
#[derive(Clone, Copy)]
struct Prbs {
    /// The bits before, the last one lowest.
    bits: u32,
}

impl Prbs {
    /// The bit that follows from those before, for a pattern's code (p. 105).
    fn next(&self, code: u128) -> u32 {
        let (a, b) = match code {
            1 => (7, 6),
            2 => (15, 14),
            3 => (23, 18),
            4 => (31, 28),
            _ => panic!("no pattern {code}"),
        };
        (self.bits >> (a - 1) ^ self.bits >> (b - 1)) & 1
    }

    fn take(&mut self, bit: u32) {
        self.bits = self.bits << 1 | bit;
    }
}

/// The transceiver's side of a lane.
struct Lane {
    // The transmitter.
    prbs_tx: In<U<3>, Line>,
    polarity_tx: In<Bit, Line>,
    spoil: In<Bit, Line>,
    sender: RefCell<Prbs>,
    // The receiver.
    prbs_rx: In<U<3>, Recovered>,
    polarity_rx: In<Bit, Recovered>,
    err: Out<Bit, Recovered>,
    data: Out<U<16>, Recovered>,
    checker: RefCell<Prbs>,
    // Its reset.
    ask: In<Bit, Board>,
    runs: Out<Bit, Board>,
    left: Cell<u32>,
    asked: Cell<u32>,
    near: In<Bit, Board>,
    /// The cable is out: the receiver sees zeros.
    cut: Cell<bool>,
    // From the board's clock to the line's and back, which are plain wires.
    pattern: (In<U<3>, Board>, Out<U<3>, Line>, Out<U<3>, Recovered>),
    invert_tx: (In<Bit, Board>, Out<Bit, Line>),
    invert_rx: (In<Bit, Board>, Out<Bit, Recovered>),
    fault: (In<Bit, Board>, Out<Bit, Line>),
    wrong: (In<U<7>, Recovered>, Out<U<7>, Board>),
    moves: (In<Bit, Recovered>, Out<Bit, Board>),
    turn: (In<Bit, Recovered>, Out<Bit, Board>),
}

impl Lane {
    /// The word that the transmitter sends, 20 bits, the first one highest.
    /// Without a pattern the line moves all the same.
    fn sends(&self) -> u32 {
        let code = self.prbs_tx.get().raw();
        let code = if (1..=4).contains(&code) { code } else { 4 };
        let mut sender = self.sender.borrow_mut();
        let mut word = 0;
        for _ in 0..20 {
            let bit = sender.next(code);
            sender.take(bit);
            word = word << 1 | bit;
        }
        let spoilt = u32::from(self.spoil.get() == Bit::One) << 9;
        let turned = u32::from(self.polarity_tx.get() == Bit::One) * 0xf_ffff;
        word ^ spoilt ^ turned
    }

    /// The receiver takes a word and checks it.
    fn takes(&self, word: u32) {
        let turned = u32::from(self.polarity_rx.get() == Bit::One) * 0xf_ffff;
        let word = word ^ turned;
        let code = self.prbs_rx.get().raw();
        let checks = (1..=4).contains(&code);
        let mut checker = self.checker.borrow_mut();
        let mut wrong = false;
        for i in (0..20).rev() {
            let bit = word >> i & 1;
            wrong |= checks && bit != checker.next(code);
            checker.take(bit);
        }
        self.err.set(wrong);
        self.data.set(U::from(word & 0xffff));
    }

    /// The wires between the clocks, and the receiver's reset.
    fn wires(&self) {
        self.pattern.1.set(self.pattern.0.get());
        self.pattern.2.set(self.pattern.0.get());
        self.invert_tx.1.set(self.invert_tx.0.get());
        self.invert_rx.1.set(self.invert_rx.0.get());
        self.fault.1.set(self.fault.0.get());
        self.wrong.1.set(self.wrong.0.get());
        self.moves.1.set(self.moves.0.get());
        self.turn.1.set(self.turn.0.get());
        if now() % Board::PERIOD == Board::PERIOD / 2 {
            if self.ask.get() == Bit::One {
                self.left.set(RESET);
                self.asked.set(self.asked.get() + 1);
            }
            self.runs.set(self.left.get() == 0);
            self.left.set(self.left.get().saturating_sub(1));
        }
    }
}

/// The two lanes, the host, and the units.
struct World {
    host: Host,
    lanes: [Lane; 2],
    good: [In<Bit, Board>; 2],
}

fn world() -> (World, Running<impl Future<Output = ()>>) {
    let (host, port) = host();
    let (up, up_in) = signal::<Bit, Board>();
    let (blocks, blocks_in) = wires();
    let (wrongs, wrongs_in) = wires();
    let (states, states_in) = wires();
    let (pattern, pattern_in) = wires();
    let (invert_tx, invert_tx_in) = wires();
    let (invert_rx, invert_rx_in) = wires();
    let (near, near_in) = wires();
    let (swing, _swing) = wires();
    let (hold, hold_in) = wires();
    let (spoil, spoil_in) = wires();
    let (start, start_in) = wires();
    let (clear, clear_in) = wires();
    let readout = async move {
        up.set(true);
        let mut unit = Readout::default();
        unit.run(
            (
                port.sel,
                port.shift,
                port.capture,
                port.update,
                port.tdi,
                up_in,
                blocks_in,
                wrongs_in,
                states_in,
            ),
            (
                port.tdo, pattern, invert_tx, invert_rx, near, swing, hold,
                spoil, start, clear,
            ),
        )
        .await;
    };
    let mut lanes = Vec::new();
    let mut good = Vec::new();
    let mut units = Vec::new();
    let outs = blocks.into_iter().zip(wrongs).zip(states);
    for (i, ((blocks, wrongs), states)) in outs.enumerate() {
        let (lane, is_good, unit) = lane(
            Settings {
                pattern: pattern_in[i].clone(),
                invert_tx: invert_tx_in[i].clone(),
                invert_rx: invert_rx_in[i].clone(),
                near: near_in[i].clone(),
                hold: hold_in[i].clone(),
                spoil: spoil_in[i].clone(),
                start: start_in[i].clone(),
                clear: clear_in[i].clone(),
            },
            (blocks, wrongs, states),
        );
        lanes.push(lane);
        good.push(is_good);
        units.push(unit);
    }
    let second = units.pop().expect("lane 1");
    let first = units.pop().expect("lane 0");
    let world = World {
        host,
        lanes: lanes.try_into().ok().expect("two lanes"),
        good: good.try_into().ok().expect("two lanes"),
    };
    (world, Running::new(join2(readout, join2(first, second))))
}

/// What `Readout` says to a lane.
struct Settings {
    pattern: In<U<3>, Board>,
    invert_tx: In<Bit, Board>,
    invert_rx: In<Bit, Board>,
    near: In<Bit, Board>,
    hold: In<Bit, Board>,
    spoil: In<Bit, Board>,
    start: In<Bit, Board>,
    clear: In<Bit, Board>,
}

/// What `Readout` reads of a lane: `blocks`, `wrongs` and `states`.
type Counts = (Out<U<48>, Board>, Out<U<48>, Board>, Out<U<16>, Board>);

/// A lane's three units and its model, and whether it is good.
fn lane(
    settings: Settings,
    counts: Counts,
) -> (Lane, In<Bit, Board>, impl Future<Output = ()>) {
    let (pattern_tx, pattern_tx_in) = signal::<U<3>, Line>();
    let (pattern_rx, pattern_rx_in) = signal::<U<3>, Recovered>();
    let (invert_tx, invert_tx_in) = signal::<Bit, Line>();
    let (invert_rx, invert_rx_in) = signal::<Bit, Recovered>();
    let (fault, fault_in) = signal::<Bit, Line>();
    let (prbs_tx_out, prbs_tx) = signal::<U<3>, Line>();
    let (polarity_tx_out, polarity_tx) = signal::<Bit, Line>();
    let (spoil_out, spoil) = signal::<Bit, Line>();
    let (err, err_in) = signal::<Bit, Recovered>();
    let (data, data_in) = signal::<U<16>, Recovered>();
    let (prbs_rx_out, prbs_rx) = signal::<U<3>, Recovered>();
    let (polarity_rx_out, polarity_rx) = signal::<Bit, Recovered>();
    let (wrong_out, wrong) = signal::<U<7>, Recovered>();
    let (moves_out, moves) = signal::<Bit, Recovered>();
    let (turn_out, turn) = signal::<Bit, Recovered>();
    let (wrong_far, wrong_in) = signal::<U<7>, Board>();
    let (moves_far, moves_in) = signal::<Bit, Board>();
    let (turn_far, turn_in) = signal::<Bit, Board>();
    let (runs, runs_in) = signal::<Bit, Board>();
    let (sends, sends_in) = signal::<Bit, Board>();
    let (late, late_in) = signal::<Bit, Board>();
    let (loss, loss_in) = signal::<Bit, Board>();
    let (ask_out, ask) = signal::<Bit, Board>();
    let (good_out, good) = signal::<Bit, Board>();
    let (seen_out, _seen) = signal::<Bit, Board>();
    let (hold, start, clear) = (settings.hold, settings.start, settings.clear);
    let units = async move {
        sends.set(true);
        late.set(false);
        loss.set(false);
        let mut sending = Sending::default();
        let mut checking = Checking::default();
        let mut counting = Counting::<SETTLE, GOOD, RETRY>::default();
        join!(
            sending.run(
                (pattern_tx_in, invert_tx_in, fault_in),
                (prbs_tx_out, polarity_tx_out, spoil_out),
            ),
            checking.run(
                (err_in, data_in, pattern_rx_in, invert_rx_in),
                (prbs_rx_out, polarity_rx_out, wrong_out, moves_out, turn_out),
            ),
            counting.run(
                (
                    runs_in, sends_in, late_in, loss_in, turn_in, wrong_in,
                    moves_in, clear, start, hold,
                ),
                (ask_out, good_out, seen_out, counts.0, counts.1, counts.2),
            ),
        )
        .await;
    };
    let model = Lane {
        prbs_tx,
        polarity_tx,
        spoil,
        sender: RefCell::new(Prbs { bits: 0x2372 }),
        prbs_rx,
        polarity_rx,
        err,
        data,
        checker: RefCell::new(Prbs { bits: 0 }),
        ask,
        runs,
        left: Cell::new(RESET),
        asked: Cell::new(0),
        near: settings.near,
        cut: Cell::new(false),
        pattern: (settings.pattern, pattern_tx, pattern_rx),
        invert_tx: (settings.invert_tx, invert_tx),
        invert_rx: (settings.invert_rx, invert_rx),
        fault: (settings.spoil, fault),
        wrong: (wrong, wrong_far),
        moves: (moves, moves_far),
        turn: (turn, turn_far),
    };
    (model, good, units)
}

impl World {
    /// The model's part of a tick.
    fn each(&self) {
        let [first, second] = &self.lanes;
        first.wires();
        second.wires();
        // Between the edges of both clocks. The patterns are not there yet
        // in the first few.
        if now() % Line::PERIOD != 3 || now() < 40 {
            return;
        }
        let sent = [first.sends(), second.sends()];
        for (i, lane) in self.lanes.iter().enumerate() {
            let near = lane.near.get() == Bit::One;
            let from = if near { i } else { 1 - i };
            let cut = lane.cut.get() && !near;
            lane.takes(if cut { 0 } else { sent[from] });
        }
    }

    fn ticks<F: Future<Output = ()>>(&self, run: &mut Running<F>, n: u64) {
        for _ in 0..n {
            run.step();
            self.each();
        }
    }

    fn read<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        address: u64,
    ) -> u64 {
        self.host.read(run, &mut || self.each(), address)
    }

    fn write<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        address: u64,
        value: u32,
    ) {
        self.host
            .scan(run, &mut || self.each(), write(address, value));
    }

    fn good(&self) -> [bool; 2] {
        [0, 1].map(|i| self.good[i].get() == Bit::One)
    }

    /// Blocks checked and words with an error, as the host reads them.
    fn counts<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        lane: u64,
    ) -> (u64, u64) {
        let blocks = self.read(run, 4 + 4 * lane);
        (blocks, self.read(run, 5 + 4 * lane))
    }

    /// Takes the cable out or puts it back.
    fn cut(&self, cut: bool) {
        self.lanes[0].cut.set(cut);
        self.lanes[1].cut.set(cut);
    }
}

/// Settings for both lanes, from each lane's own.
fn both(first: u32, second: u32) -> u32 {
    first | second << 16
}

/// A lane's settings after the configuration.
const PLAIN: u32 = SETTINGS & 0xffff;
/// No new start by itself. The host reads the blocks and the wrong words one
/// after the other, and a new start between the two leaves blocks out of one
/// count and not of the other.
const HOLD: u32 = 1 << 10;

#[test]
fn a_wrong_word_is_seen_at_the_other_end() {
    let (world, mut run) = world();
    assert_eq!(world.read(&mut run, 0), IDENTITY);
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, true]);
    for lane in [0, 1] {
        let (blocks, wrongs) = world.counts(&mut run, lane);
        assert_eq!(wrongs, 0);
        world.ticks(&mut run, 2560);
        let (later, wrongs) = world.counts(&mut run, lane);
        assert!(later >= blocks + 10, "{blocks}, then {later}");
        assert_eq!(wrongs, 0);
    }
    for lane in [0, 1] {
        let other = 1 - lane;
        world.write(&mut run, 3, 1 << lane);
        world.ticks(&mut run, 2000);
        // One wrong bit spoils what is expected of the 28th and the 31st
        // bit after it too.
        let (_, wrongs) = world.counts(&mut run, other);
        assert!((1..=3).contains(&wrongs), "{wrongs} words");
        let state = world.read(&mut run, 6 + 4 * other);
        assert_eq!(state >> 3 & 1, 1, "seen");
        assert_eq!(world.counts(&mut run, lane).1, 0, "the lane that sent it");
        world.write(&mut run, 3, 1 << (8 + other));
        world.ticks(&mut run, 2000);
        assert_eq!(world.counts(&mut run, other).1, 0, "cleared");
    }
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, true]);
}

/// A receiver that sees only zeros expects zeros, and finds no error.
#[test]
fn a_cable_that_is_out_is_not_good() {
    let (world, mut run) = world();
    world.write(&mut run, 2, both(PLAIN | HOLD, PLAIN | HOLD));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, true]);
    world.cut(true);
    world.ticks(&mut run, 2000);
    assert_eq!(world.good(), [false, false]);
    let before = world.counts(&mut run, 1);
    world.ticks(&mut run, 25_600);
    let after = world.counts(&mut run, 1);
    let (blocks, wrongs) = (after.0 - before.0, after.1 - before.1);
    assert!(blocks >= 90, "{blocks} blocks");
    assert!(wrongs >= 63 * blocks, "{wrongs} words in {blocks} blocks");
    assert_eq!(world.read(&mut run, 10) >> 5 & 1, 1, "stands still");
    let asked = world.lanes[0].asked.get();
    world.write(&mut run, 2, both(PLAIN, PLAIN));
    world.ticks(&mut run, 10 * RETRY as u64 * Board::PERIOD);
    let asked = world.lanes[0].asked.get() - asked;
    assert!(
        asked >= 8,
        "it tries again and again, and not {asked} times"
    );
    assert_eq!(world.good(), [false, false]);
    // Zeros that the receiver turns round are ones.
    let turned = PLAIN | 1 << 4;
    world.write(&mut run, 2, both(turned, turned));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [false, false]);
    world.write(&mut run, 2, both(PLAIN, PLAIN));
    world.cut(false);
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, true]);
    assert_eq!(world.read(&mut run, 10) >> 3 & 1, 1, "it stays seen");
}

/// A checker that is off finds no error on the best of lines.
#[test]
fn a_checker_that_is_off_is_not_good() {
    let (world, mut run) = world();
    world.write(&mut run, 2, both(PLAIN, PLAIN & !7 | HOLD));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, false]);
    let before = world.counts(&mut run, 1);
    world.ticks(&mut run, 25_600);
    let after = world.counts(&mut run, 1);
    let (blocks, wrongs) = (after.0 - before.0, after.1 - before.1);
    assert!(blocks >= 90, "{blocks} blocks");
    assert!(wrongs >= 63 * blocks, "{wrongs} words in {blocks} blocks");
}

#[test]
fn the_loopback_needs_no_cable() {
    let (world, mut run) = world();
    world.cut(true);
    world.write(&mut run, 2, both(PLAIN | 1 << 5, PLAIN));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, false]);
    world.write(&mut run, 2, both(PLAIN, PLAIN | 1 << 5));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [false, true]);
}

#[test]
fn a_line_that_is_turned_round_is_all_wrong() {
    let (world, mut run) = world();
    // Lane 0 sends inverted, and lane 1 does not know.
    world.write(&mut run, 2, both(PLAIN | 1 << 3, PLAIN));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, false]);
    world.write(&mut run, 2, both(PLAIN | 1 << 3, PLAIN | 1 << 4));
    world.ticks(&mut run, SOON);
    assert_eq!(world.good(), [true, true]);
}

#[test]
fn every_pattern_and_only_its_own() {
    let (world, mut run) = world();
    let swing = PLAIN & !7;
    for code in 1..=4 {
        world.write(&mut run, 2, both(swing | code, swing | code));
        world.ticks(&mut run, SOON);
        assert_eq!(world.good(), [true, true], "pattern {code}");
        let other = code % 4 + 1;
        world.write(&mut run, 2, both(swing | code, swing | other));
        world.ticks(&mut run, SOON);
        assert_eq!(world.good(), [false, false], "{code} and {other}");
    }
}
