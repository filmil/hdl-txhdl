// SPDX-License-Identifier: Apache-2.0
//! A line whose first character is on any of the four, given to the unit
//! beat by beat.
use super::*;
use crate::boardlink::{frame_clocks, START};
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use txhdl::comp::{now, rising, settle, signal, DefaultClock, Running, Tick};

/// Four characters, with a mark and an error for each.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Beat {
    data: u32,
    k: u8,
    bad: u8,
}

/// A good idle beat.
const GOOD: Beat = Beat {
    data: IDLE,
    k: 1,
    bad: 0,
};

/// A small random source with a fixed seed, xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// A beat that is no idle one.
    fn beat(&mut self) -> Beat {
        Beat {
            data: self.next() as u32,
            k: 0,
            bad: 0,
        }
    }
    /// A frame of `clocks` clocks, the last of them idle.
    fn frame(&mut self, clocks: usize) -> Vec<Beat> {
        let mut beats: Vec<_> = (0..clocks).map(|_| self.beat()).collect();
        beats[0].data = beats[0].data << 8 | START;
        beats[0].k = 1;
        beats[clocks - 1] = GOOD;
        beats
    }
    /// Several of them, of eleven clocks each.
    fn frames(&mut self, n: usize) -> Vec<Beat> {
        (0..n).flat_map(|_| self.frame(11)).collect()
    }
}

/// What the unit gives in a clock.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seen {
    /// The characters, their marks and whether one was bad, where
    /// `line_valid` is high.
    word: Option<(u32, u8, bool)>,
    turn: bool,
}

/// The unit with a receiver before it.
struct Bench {
    run: Running<Pin<Box<dyn Future<Output = ()>>>>,
    /// The character that the receiver puts the first one on.
    place: u32,
    /// The beat sent before.
    held: Beat,
    /// Sets the characters, the marks and the errors.
    set: Box<dyn Fn(Beat)>,
    /// Sets `runs`.
    runs: Box<dyn Fn(bool)>,
    /// Reads the outputs.
    get: Box<dyn Fn() -> Seen>,
}

impl Bench {
    fn new<const LOST: usize, C: Clock + 'static>(place: u32) -> Self {
        while !C::rising_at(now()) {
            settle();
        }
        let (data, data_in) = signal::<U<32>, C>();
        let (k, k_in) = signal::<U<4>, C>();
        let (bad, bad_in) = signal::<U<4>, C>();
        let (runs, runs_in) = signal::<Bit, C>();
        let (word, word_in) = signal::<U<32>, C>();
        let (marks, marks_in) = signal::<U<4>, C>();
        let (wrong, wrong_in) = signal::<Bit, C>();
        let (valid, valid_in) = signal::<Bit, C>();
        let (search, search_in) = signal::<Bit, C>();
        let (turn, turn_in) = signal::<Bit, C>();
        runs.set(true);
        Bench {
            run: Running::new(Box::pin(async move {
                let mut unit = <LineOrder![LOST = LOST, Domain = C]>::default();
                unit.run(
                    (data_in, k_in, bad_in, runs_in),
                    (word, marks, wrong, valid, search, turn),
                )
                .await;
            })),
            place,
            held: Beat {
                data: 0,
                k: 0,
                bad: 0,
            },
            set: Box::new(move |beat| {
                data.set(U::from(beat.data));
                k.set(U::from(beat.k));
                bad.set(U::from(beat.bad));
            }),
            runs: Box::new(move |on| runs.set(on)),
            get: Box::new(move || {
                let valid = valid_in.get().to_bool();
                assert_ne!(search_in.get().to_bool(), valid);
                let word = (
                    word_in.get().raw() as u32,
                    marks_in.get().raw() as u8,
                    wrong_in.get().to_bool(),
                );
                Seen {
                    word: valid.then_some(word),
                    turn: turn_in.get().to_bool(),
                }
            }),
        }
    }
    /// A bench that has not seen a clock yet, on the usual one.
    fn usual(place: u32) -> Self {
        Self::new::<64, DefaultClock>(place)
    }
    /// How many clocks after a beat its word is seen: one for the unit's
    /// register, and one more where a part of it waits for the next beat.
    fn late(&self) -> usize {
        1 + (self.place != 0) as usize
    }
    /// One clock, with what another unit would read at its edge.
    fn beat(&mut self, sent: Beat) -> Seen {
        let held = std::mem::replace(&mut self.held, sent);
        let bits = self.place;
        let four =
            |sent: u8, held: u8| (sent << bits | held >> (4 - bits)) & 15;
        let data = (sent.data as u64) << 32 | held.data as u64;
        (self.set)(Beat {
            data: (data >> (32 - 8 * bits)) as u32,
            k: four(sent.k, held.k),
            bad: four(sent.bad, held.bad),
        });
        self.run.cycle();
        (self.get)()
    }
    fn send(&mut self, sent: &[Beat]) -> Vec<Seen> {
        sent.iter().map(|beat| self.beat(*beat)).collect()
    }
}

/// The word of a beat, as the unit gives it.
fn word(beat: Beat) -> Option<(u32, u8, bool)> {
    Some((beat.data, beat.k, beat.bad != 0))
}

/// The places of the first character.
const PLACES: [u32; 4] = [0, 1, 2, 3];

/// From the eighth idle beat on every beat comes out as it was sent, with
/// its bad characters told, and a bad one does not lose the line.
#[test]
fn every_place_is_put_in_order() {
    for place in PLACES {
        let mut rng = Rng(7);
        let mut bench = Bench::usual(place);
        let mut sent = vec![GOOD; 8];
        sent.extend(rng.frames(60));
        for beat in &mut sent[8..] {
            if rng.next().is_multiple_of(7) {
                beat.bad = 1 << (rng.next() % 4);
            }
        }
        assert!(sent.iter().any(|b| b.bad != 0 && b.data == IDLE));
        let seen = bench.send(&sent);
        for (i, seen) in seen.iter().enumerate() {
            let from = i.checked_sub(bench.late()).filter(|from| *from >= 7);
            assert_eq!(seen.word, from.and_then(|from| word(sent[from])));
        }
    }
}

/// The first character moves to each other place, with a reset of the
/// receiver and without one. The line is lost, and then in order again.
#[test]
fn the_place_changes() {
    for (place, by) in PLACES.iter().flat_map(|p| [1, 2, 3].map(|by| (*p, by)))
    {
        for reset in [false, true] {
            let mut rng = Rng(11);
            let mut bench = Bench::usual(place);
            bench.send(&[GOOD; 10]);
            let seen = bench.send(&rng.frames(9));
            assert!(seen.iter().all(|s| s.word.is_some()));
            bench.place = (place + by) % 4;
            if reset {
                (bench.runs)(false);
                bench.beat(rng.beat());
                (bench.runs)(true);
            }
            let sent = rng.frames(30);
            let seen = bench.send(&sent);
            let last = seen.iter().rposition(|s| s.word.is_none()).unwrap();
            // Eight frames with an idle beat each, after the limit where
            // nobody said that the receiver began again.
            let limit = 8 * 11 + if reset { 0 } else { 64 + 11 };
            assert!(last < limit + 2, "{last} with reset {reset}");
            let late = bench.late();
            for (i, seen) in seen.iter().enumerate().skip(last + 1) {
                assert_eq!(seen.word, word(sent[i - late]));
            }
        }
    }
}

/// A bad character in any of the eight idle beats begins the count again,
/// and so does one in a beat between them.
#[test]
fn a_bad_character_begins_the_count_again() {
    for place in PLACES {
        for at in 0..8 {
            for character in 0..4 {
                let mut bench = Bench::usual(place);
                let mut sent = [GOOD; 20];
                sent[at].bad = 1 << character;
                let seen = bench.send(&sent);
                let first = seen.iter().position(|s| s.word.is_some());
                assert_eq!(first, Some(at + 8 + bench.late()));
                // Every other beat is an idle one, and those between are
                // not. Eight idle beats have seven others between them.
                if at == 7 {
                    continue;
                }
                let mut rng = Rng(23);
                let mut bench = Bench::usual(place);
                let mut sent = [GOOD; 40];
                for beat in sent.iter_mut().skip(1).step_by(2) {
                    *beat = rng.beat();
                }
                let at = 2 * at + 1;
                sent[at].bad = 1 << character;
                let seen = bench.send(&sent);
                let first = seen.iter().position(|s| s.word.is_some());
                assert_eq!(first, Some(at + 15 + bench.late()));
            }
        }
    }
}

/// The first idle beat in another place counts, also where the word of the
/// place before has a bad character in the same clock. That word has the last
/// characters of the beat before the idle one.
#[test]
fn the_first_idle_beat_of_a_place_counts() {
    for (old, new) in [(1, 2), (1, 3), (1, 0), (2, 3), (2, 0), (3, 0)] {
        let mut bench = Bench::usual(old);
        bench.send(&[GOOD; 4]);
        bench.place = new;
        let mut sent = [GOOD; 12];
        sent[0].bad = 8;
        let seen = bench.send(&sent);
        let first = seen.iter().position(|s| s.word.is_some());
        assert_eq!(first, Some(8 + bench.late()));
    }
}

/// The characters of an idle beat with other marks are data, and data does
/// not bring the order or keep it.
#[test]
fn an_idle_beat_has_its_mark() {
    for place in PLACES {
        for k in (0..16).filter(|k| *k != GOOD.k) {
            let mut bench = Bench::usual(place);
            let data = [Beat { k, ..GOOD }; 80];
            let seen = bench.send(&data);
            assert!(seen.iter().all(|s| s.word.is_none() && !s.turn));
            assert!(bench.send(&[GOOD; 10])[9].word.is_some());
            let seen = bench.send(&data);
            assert!(seen[79].word.is_none() && seen[79].turn);
        }
    }
}

/// Idle beats with `between` other ones between them bring the order at the
/// eighth, or never where they are too far apart.
fn sparse(between: usize, comes: bool) {
    for place in PLACES {
        let mut rng = Rng(29);
        let mut bench = Bench::usual(place);
        let mut sent = vec![];
        for _ in 0..20 {
            sent.extend((0..between).map(|_| rng.beat()));
            sent.push(GOOD);
        }
        let seen = bench.send(&sent);
        let first = seen.iter().position(|s| s.word.is_some());
        let eighth = 8 * (between + 1) - 1 + bench.late();
        assert_eq!(first, comes.then_some(eighth));
        assert_eq!(seen.iter().any(|s| s.turn), comes);
    }
}

#[test]
fn idle_beats_too_far_apart_are_not_counted_together() {
    sparse(10, true);
    sparse(63, true);
    sparse(64, false);
    sparse(100, false);
}

/// However many idle beats were counted when the order ended, eight more
/// bring it back in the same place, and the bit turns with the last.
#[test]
fn the_count_begins_again_after_the_order() {
    for place in PLACES {
        for reset in [false, true] {
            for more in 0..8 {
                let mut rng = Rng(31);
                let mut bench = Bench::usual(place);
                bench.send(&vec![GOOD; 8 + more]);
                // None of these beats is bad.
                let lost: Vec<_> = (0..70).map(|_| rng.beat()).collect();
                if reset {
                    bench.send(&lost[..2]);
                    (bench.runs)(false);
                    bench.beat(lost[2]);
                    (bench.runs)(true);
                } else {
                    bench.send(&lost);
                }
                let seen = bench.send(&[GOOD; 12]);
                for (i, seen) in seen.iter().enumerate() {
                    let again = i >= 7 + bench.late();
                    assert_eq!(seen.word.is_some(), again, "beat {i}");
                    assert_eq!(seen.turn, !again, "beat {i}");
                }
            }
        }
    }
}

/// Seven idle beats on one place and seven on another, again and again,
/// are never eight.
#[test]
fn idle_beats_that_move_are_not_counted_together() {
    for (place, by) in PLACES.iter().flat_map(|p| [1, 2, 3].map(|by| (*p, by)))
    {
        let mut rng = Rng(37);
        let mut bench = Bench::usual(place);
        for _ in 0..40 {
            // The last one is whole before the place changes.
            let mut sent = [GOOD; 8];
            sent[7] = rng.beat();
            let seen = bench.send(&sent);
            assert!(seen.iter().all(|s| s.word.is_none() && !s.turn));
            bench.place = (bench.place + by) % 4;
        }
        assert!(bench.send(&[GOOD; 11])[10].word.is_some());
    }
}

/// A line full of frames of `clocks` clocks, with every other of the idle
/// beats between them bad, stays in order.
fn full<const LOST: usize>(clocks: usize) {
    for place in PLACES {
        let mut rng = Rng(13);
        let mut bench = Bench::new::<LOST, DefaultClock>(place);
        bench.send(&[GOOD; 10]);
        for n in 0..8 {
            let mut frame = rng.frame(clocks);
            frame[clocks - 1].bad = n % 2;
            assert!(bench.send(&frame).iter().all(|s| s.word.is_some()));
        }
    }
}

#[test]
fn a_line_full_of_the_longest_frames_stays_in_order() {
    const USUAL: usize = frame_clocks(256, 32);
    const WIDEST: usize = frame_clocks(8_064, 32);
    assert_eq!((USUAL, WIDEST), (11, 255));
    assert_eq!((lost_after(USUAL), lost_after(WIDEST)), (64, 510));
    full::<{ lost_after(USUAL) }>(USUAL);
    full::<{ lost_after(WIDEST) }>(WIDEST);
    // The longest for which 64 is enough.
    full::<64>(32);
}

/// After `LOST` beats without a good idle one the line is lost, and after
/// one less it is not. The beats are of a line that is silent, or noise.
fn lost<const LOST: usize>() {
    for place in PLACES {
        for noise in [false, true] {
            let mut rng = Rng(17);
            let mut junk = |n: usize| -> Vec<Beat> {
                let one = |_| {
                    let of = |r: u64| if noise { r } else { 0 };
                    Beat {
                        data: of(rng.next()) as u32,
                        k: of(rng.next()) as u8 & 15,
                        bad: if noise { rng.next() as u8 & 15 } else { 15 },
                    }
                };
                (0..n).map(one).collect()
            };
            let mut bench = Bench::new::<LOST, DefaultClock>(place);
            bench.send(&[GOOD; 10]);
            let mut sent = junk(LOST - 1);
            sent.push(GOOD);
            sent.extend(junk(LOST + 10));
            let seen = bench.send(&sent);
            let end = 2 * LOST - 1 + bench.late();
            for (i, seen) in seen.iter().enumerate() {
                assert_eq!(seen.word.is_some(), i < end, "beat {i}");
                // The end of the order is no turn.
                assert!(seen.turn, "beat {i}");
            }
        }
    }
}

#[test]
fn a_line_with_no_idle_beat_is_lost_at_the_limit() {
    lost::<64>();
    lost::<510>();
    lost::<512>();
}

/// `turn` changes with every eighth good idle beat and nowhere else, and a
/// receiver in reset leaves it as it is.
#[test]
fn the_bit_turns_at_every_eighth_idle_beat() {
    for place in PLACES {
        let mut rng = Rng(19);
        let mut bench = Bench::usual(place);
        let mut sent = vec![GOOD; 8];
        sent.extend(rng.frames(17));
        sent.push(GOOD);
        let seen = bench.send(&sent);
        for (i, seen) in seen.iter().enumerate() {
            let came = (i + 1).saturating_sub(bench.late());
            let idle = sent[..came].iter().filter(|b| **b == GOOD).count();
            assert_eq!(seen.turn, idle / 8 % 2 == 1, "beat {i}");
        }
        // Three turns were seen. In a reset there is none.
        assert!(seen.last().unwrap().turn);
        (bench.runs)(false);
        let seen = bench.send(&[GOOD; 40]);
        assert!(seen[1..].iter().all(|s| s.turn && s.word.is_none()));
    }
}

thread_local! {
    /// [`Halting`] stands still from its next edge on.
    static HALTED: Cell<bool> = const { Cell::new(false) };
}

/// A clock with edges that are none of `Halting`'s.
struct Later;
impl Clock for Later {
    const NAME: &'static str = "later";
    const PERIOD: u64 = 1_000;
    const PHASE: u64 = 1;
}

/// A clock that can be stopped. It goes on at the next edge of [`Later`].
struct Halting;
impl Clock for Halting {
    const NAME: &'static str = "halting";
    fn rising() -> Tick {
        if HALTED.get() {
            rising::<Later>()
        } else {
            rising::<Self>()
        }
    }
}

/// The clock stops while the line is in order. The level says nothing
/// about it, and the bit stands still.
#[test]
fn a_clock_that_stops_leaves_the_bit() {
    while !Later::rising_at(now()) {
        settle();
    }
    let end = now() + Later::PERIOD;
    let mut bench = Bench::new::<64, Halting>(0);
    let moves = |bench: &mut Bench| {
        let seen = bench.send(&[GOOD; 40]);
        assert!(seen[10..].iter().all(|s| s.word.is_some()));
        seen[10..].windows(2).any(|two| two[0].turn != two[1].turn)
    };
    assert!(moves(&mut bench));
    HALTED.set(true);
    // It waits for its next edge already.
    bench.beat(GOOD);
    assert!(!moves(&mut bench));
    assert!(now() < end, "the clock stood all the while");
    HALTED.set(false);
    while now() <= end {
        bench.beat(GOOD);
    }
    assert!(moves(&mut bench));
}
