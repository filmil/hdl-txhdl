// SPDX-License-Identifier: Apache-2.0
//! The protocol of the link alone, small enough that a few words, falls,
//! restarts and losses are tried in every order.
//!
//! A state is both ends and the frames on the way between them. A step
//! is the time of one frame: each end takes the frame that arrives, its
//! user takes a word or does not, and it sends any frame that it may
//! send. Which one is a choice, so the time limits of the part, which
//! only make that choice, are not in the model. A way takes a fixed
//! number of steps. It may stand still for as long as it likes, and then
//! what is on it stays there and what is sent meanwhile is lost.
//!
//! Each case has so few words, falls and losses that the states end, and
//! all of them are visited.
//!
//! What the model leaves out: the two ends step together, and there is
//! one channel. The host's side with its crossings is not here, nor is
//! the host: an end that is up is open. The numbers of sessions are of
//! three bits, not of sixteen with eight of them in a word, and go
//! through the part's own [`later`] and [`after`]. They start at six, so
//! that they go round. There is no CRC: a damaged frame is a lost one,
//! and the one case that is without the check takes a damaged word with
//! something else in it. The rest is for the simulation.
use super::{after, later};
use std::collections::{BTreeSet, HashSet, VecDeque};
use txhdl::types::U;

type Number = U<3>;

/// What a case may do, and how much of it.
#[derive(Clone, Copy)]
struct Case {
    /// Steps of quiet after a fall.
    quiet: u8,
    /// Whether a step counts for them only where the line from the other
    /// end moved.
    moved: bool,
    /// Words sent and not acknowledged, at the most.
    window: u8,
    /// Words are numbered modulo this.
    count: u8,
    /// Grants are counted modulo this.
    grants: u8,
    /// Places for words that the user has not taken.
    room: u8,
    /// Words that each end sends in a session.
    words: u8,
    /// Falls and restarts, in all.
    falls: u8,
    /// Frames lost, in all.
    losses: u8,
    /// How many times one way or both begin to stand still, in all.
    stills: u8,
    /// Whether a damaged frame is dropped, as the CRC of the part has it.
    /// Where it is not, a word is taken with something else in it.
    crc: bool,
    /// Whether an end that is up looks at the number in a word and in an
    /// acknowledgement.
    session: bool,
}

const SMALL: Case = Case {
    quiet: 5,
    moved: true,
    window: 1,
    count: 2,
    grants: 4,
    room: 1,
    words: 2,
    falls: 1,
    losses: 1,
    stills: 0,
    crc: true,
    session: true,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Phase {
    Quiet,
    Listening,
    Calling,
    Up,
}
use Phase::*;

/// What a word or an acknowledgement says besides the word.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Head {
    number: u8,
    expect: u8,
    grant: u8,
}

/// A word is the run of its sender and which one of that run it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Frame {
    Down(u8),
    Hello(u8),
    Ack(Head),
    Word(Head, u8, (u8, u8)),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct End {
    phase: Phase,
    wait: u8,
    /// The number of its session, or of the last one.
    number: u8,
    /// Which run of this session's user it is, unlike any other.
    run: u8,
    /// Words sent, those of them acknowledged, and the one sent last.
    next: u8,
    oldest: u8,
    again: u8,
    grant: u8,
    /// Words that came, and those of them the user took.
    came: u8,
    taken: u8,
    /// The run its words came from.
    peer: u8,
    /// The run at the other end that was up together with this one.
    mate: u8,
}

/// Something the link promises never to do.
type Wrong = String;

impl End {
    fn fallen(number: u8, case: &Case) -> End {
        End {
            phase: if case.quiet > 0 { Quiet } else { Listening },
            wait: case.quiet,
            number,
            run: 0,
            next: 0,
            oldest: 0,
            again: 0,
            grant: 0,
            came: 0,
            taken: 0,
            peer: 0,
            mate: 0,
        }
    }
    fn calling(number: u8) -> End {
        End {
            phase: Calling,
            wait: 0,
            ..End::fallen(number, &SMALL)
        }
    }
    fn tick(mut self) -> End {
        if self.phase == Quiet {
            self.wait -= 1;
            if self.wait == 0 {
                self.phase = Listening;
            }
        }
        self
    }
    fn may_send(&self, case: &Case) -> bool {
        self.next < case.words
            && self.next - self.oldest < case.window
            && self.next % case.grants != self.grant
            && self.again == self.next
    }
    /// The number and the grants of a frame, and its word.
    fn heed(
        mut self,
        head: Head,
        word: Option<(u8, (u8, u8))>,
        case: &Case,
    ) -> Result<End, Wrong> {
        let acked =
            (self.oldest..=self.next).find(|at| at % case.count == head.expect);
        if let Some(at) = acked {
            self.oldest = at;
            self.again = self.again.max(at);
        }
        self.grant = head.grant;
        let Some((count, (run, at))) = word else {
            return Ok(self);
        };
        if count != self.came % case.count {
            return Ok(self);
        }
        if self.came - self.taken >= case.room {
            return Err("a word with no place for it".into());
        }
        if at != self.came {
            return Err(format!("word {at} where {} is due", self.came));
        }
        if self.peer != 0 && self.peer != run {
            return Err("words of two runs in one session".into());
        }
        self.came += 1;
        self.peer = run;
        Ok(self)
    }
    /// What a frame does to this end. An end that comes up takes the
    /// next run, and `runs` counts them. It heeds nothing else in the
    /// frame that brings it up. It may send no word until the other end,
    /// when that is up, has granted it a place.
    fn hear(
        self,
        frame: Frame,
        runs: &mut u8,
        case: &Case,
    ) -> Result<End, Wrong> {
        let num = Number::from(self.number);
        let is_later = |a: u8, b: Number| later(a.into(), b).to_bool();
        let following = |n: Number| End::calling(after(n).raw() as u8);
        let said = match frame {
            Frame::Down(n) | Frame::Hello(n) => n,
            Frame::Ack(head) | Frame::Word(head, ..) => head.number,
        };
        let same = said == self.number;
        Ok(match (self.phase, frame) {
            (Quiet, _) => self,
            (Listening, Frame::Down(_)) if is_later(said, num) => {
                following(said.into())
            }
            (Listening, Frame::Down(_)) => following(num),
            (Listening, Frame::Hello(_))
                if is_later(said, after(num))
                    || self.number == 0 && is_later(said, num) =>
            {
                End::calling(said)
            }
            (Listening, Frame::Hello(_)) => following(num),
            (Listening, _) => self,
            (Calling, Frame::Down(_)) if same || is_later(said, num) => {
                following(said.into())
            }
            (Calling, Frame::Down(_)) => self,
            (Calling, Frame::Hello(_)) if is_later(said, num) => {
                End::calling(said)
            }
            (Calling, _) if !same => self,
            (Calling, _) => {
                let mut up = self;
                up.phase = Up;
                up.run = *runs;
                *runs += 1;
                up
            }
            (Up, Frame::Down(_)) => End::fallen(self.number, case),
            (Up, Frame::Hello(_)) if same => self,
            (Up, Frame::Hello(_)) => End::fallen(self.number, case),
            (Up, _) if !same && case.session => self,
            (Up, Frame::Ack(head)) => self.heed(head, None, case)?,
            (Up, Frame::Word(head, count, word)) => {
                self.heed(head, Some((count, word)), case)?
            }
        })
    }
    /// Every frame this end may send now, and the end after it. The last
    /// one is what the time limit does: again from the oldest word.
    fn sends(self, case: &Case) -> Vec<(End, Frame)> {
        match self.phase {
            Quiet | Listening => return vec![(self, Frame::Down(self.number))],
            Calling => return vec![(self, Frame::Hello(self.number))],
            Up => {}
        }
        let head = Head {
            number: self.number,
            expect: self.came % case.count,
            grant: (self.taken + case.room) % case.grants,
        };
        let word = |at: u8| Frame::Word(head, at % case.count, (self.run, at));
        let mut all = vec![(self, Frame::Ack(head))];
        if self.may_send(case) {
            let next = self.next + 1;
            all.push((
                End {
                    next,
                    again: next,
                    ..self
                },
                word(self.next),
            ));
        }
        if self.again < self.next {
            let again = self.again + 1;
            all.push((End { again, ..self }, word(self.again)));
        }
        if self.oldest < self.next {
            let again = self.oldest + 1;
            all.push((End { again, ..self }, word(self.oldest)));
        }
        all
    }
}

/// Two ends, with frames that take `WAY` steps from one to the other.
/// `ways[i]` holds what end `i` sent, the newest first.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct State<const WAY: usize> {
    ends: [End; 2],
    ways: [[Option<Frame>; WAY]; 2],
    /// The ways that stand still now.
    still: [bool; 2],
    falls: u8,
    losses: u8,
    stills: u8,
    runs: u8,
}

/// The words each end has are of the run the other end is in.
fn met([a, b]: &[End; 2]) -> bool {
    let of = |a: &End, b: &End| a.peer == 0 || a.peer == b.run;
    of(a, b) && of(b, a)
}

/// Each run at one end talks with one run at the other. Two ends that
/// are up with one number have no word of a run that is over, and
/// neither was up so with another run before.
fn matched(ends: &mut [End; 2]) -> Result<(), Wrong> {
    let [a, b] = &*ends;
    let one = a.phase == Up && b.phase == Up && a.number == b.number;
    if one && !met(ends) {
        return Err("a word of a run that is over".into());
    }
    for (a, b) in [(a, b), (b, a)] {
        let theirs = a.peer != 0 && a.peer == b.run;
        if theirs && b.peer != 0 && b.peer != a.run {
            return Err("two runs that talk past each other".into());
        }
    }
    let runs = [b.run, a.run];
    for (end, run) in ends.iter_mut().zip(runs).filter(|_| one) {
        if end.mate != 0 && end.mate != run {
            return Err("one session with two runs of the other end".into());
        }
        end.mate = run;
    }
    Ok(())
}

impl<const WAY: usize> State<WAY> {
    fn first(case: &Case) -> Self {
        State {
            ends: [End::fallen(6, case); 2],
            ways: [[None; WAY]; 2],
            still: [false; 2],
            falls: case.falls,
            losses: case.losses,
            stills: case.stills,
            runs: 1,
        }
    }
    fn pushed(mut self, end: usize, frame: Frame) -> Self {
        if !self.still[end] {
            self.ways[end].rotate_right(1);
            self.ways[end][0] = Some(frame);
        }
        self
    }
    /// What comes out at each end.
    fn arrives(&self) -> [Option<Frame>; 2] {
        [1, 0]
            .map(|from| self.ways[from][WAY - 1].filter(|_| !self.still[from]))
    }
    /// This state with each choice of the ways that stand still.
    fn stands(self) -> Vec<Self> {
        let mut all = Vec::new();
        for still in 0..4 {
            let still = [still & 1 != 0, still & 2 != 0];
            let begins = (0..2).any(|i| still[i] && !self.still[i]) as u8;
            if begins <= self.stills {
                let stills = self.stills - begins;
                all.push(State {
                    still,
                    stills,
                    ..self
                });
            }
        }
        all
    }
    /// Every state one step on.
    fn steps(self, case: &Case) -> Result<Vec<Self>, Wrong> {
        // A fall keeps the last number, and a restart forgets it.
        let mut before = vec![self];
        if self.falls > 0 {
            for end in 0..2 {
                for number in [0, self.ends[end].number] {
                    let mut s = self;
                    s.ends[end] = End::fallen(number, case);
                    s.falls -= 1;
                    before.push(s);
                }
            }
        }
        if self.falls > 1 {
            for forgets in 0..4 {
                let ends = [0, 1].map(|end| {
                    let kept = self.ends[end].number;
                    let forget = forgets >> end & 1 != 0;
                    End::fallen(if forget { 0 } else { kept }, case)
                });
                before.push(State {
                    ends,
                    falls: self.falls - 2,
                    ..self
                });
            }
        }
        let mut all = Vec::new();
        for start in before.into_iter().flat_map(Self::stands) {
            let arrives = start.arrives();
            for lost in 0..4 {
                let lost = [lost & 1 != 0, lost & 2 != 0];
                let n = lost.iter().filter(|l| **l).count() as u8;
                let none = (0..2).any(|i| lost[i] && arrives[i].is_none());
                if none || n > start.losses {
                    continue;
                }
                let mut s = start;
                s.losses -= n;
                for end in 0..2 {
                    let frame = match (arrives[end], lost[end]) {
                        (frame, false) => frame,
                        (Some(Frame::Word(head, count, (run, at))), true)
                            if !case.crc =>
                        {
                            Some(Frame::Word(head, count, (run, at + 90)))
                        }
                        _ => None,
                    };
                    if let Some(frame) = frame {
                        s.ends[end] =
                            s.ends[end].hear(frame, &mut s.runs, case)?;
                    }
                }
                matched(&mut s.ends)?;
                for end in 0..2 {
                    if !(case.moved && s.still[1 - end]) {
                        s.ends[end] = s.ends[end].tick();
                    }
                }
                for takes in 0..4 {
                    let takes = [takes & 1, takes >> 1];
                    let mut s = s;
                    let none = (0..2).any(|i| {
                        s.ends[i].taken += takes[i];
                        s.ends[i].taken > s.ends[i].came
                    });
                    if none {
                        continue;
                    }
                    for (a, from_a) in s.ends[0].sends(case) {
                        for (b, from_b) in s.ends[1].sends(case) {
                            let ends = [a, b];
                            all.push(
                                State { ends, ..s }
                                    .pushed(0, from_a)
                                    .pushed(1, from_b),
                            );
                        }
                    }
                }
            }
        }
        Ok(all)
    }
    /// With no more falls and losses, with both ways moving, and with the
    /// time limits: the steps until both ends are up in one session and
    /// every word is taken.
    fn settles(mut self, case: &Case) -> Option<usize> {
        self.still = [false; 2];
        let (mut silent, mut since) = ([0; 2], [0; 2]);
        for t in 0..400 {
            let arrives = self.arrives();
            for i in 0..2 {
                let mut end = self.ends[i];
                let mut frame = arrives[i];
                let heard = match frame {
                    Some(Frame::Hello(n)) => n == end.number,
                    Some(Frame::Ack(h) | Frame::Word(h, ..)) => {
                        h.number == end.number || !case.session
                    }
                    _ => false,
                };
                silent[i] += 1;
                if heard || end.phase != Up {
                    silent[i] = 0;
                } else if silent[i] > 4 * WAY + 6 {
                    end = End::fallen(end.number, case);
                    frame = None;
                    silent[i] = 0;
                }
                if let Some(frame) = frame {
                    end = end.hear(frame, &mut self.runs, case).ok()?;
                }
                end = end.tick();
                end.taken = end.came;
                let sends = end.sends(case);
                since[i] += 1;
                let new = end.again < end.next || end.may_send(case);
                let (end, frame) = if sends.len() > 1 && new {
                    since[i] = 0;
                    sends[1]
                } else if sends.len() > 1 && since[i] > 4 * WAY + 4 {
                    since[i] = 0;
                    sends[sends.len() - 1]
                } else {
                    sends[0]
                };
                self.ends[i] = end;
                self = self.pushed(i, frame);
            }
            let [a, b] = &self.ends;
            let all = |e: &End| {
                e.phase == Up && e.oldest == case.words && e.taken == case.words
            };
            if all(a) && all(b) && a.number == b.number {
                return met(&self.ends).then_some(t);
            }
        }
        None
    }
}

/// Every state of a case, and how many there are. From each one the link
/// settles.
fn every_state<const WAY: usize>(case: Case) -> Result<usize, Wrong> {
    let first = State::<WAY>::first(&case);
    let mut seen = HashSet::from([first]);
    let mut next = VecDeque::from([first]);
    let mut numbers = BTreeSet::new();
    while let Some(s) = next.pop_front() {
        for end in s.ends.iter().filter(|e| e.phase == Up) {
            numbers.insert(end.number);
        }
        for s in s.steps(&case)? {
            if seen.insert(s) {
                next.push_back(s);
            }
        }
    }
    // Only when no state is wrong, so that a wrong one is what is told.
    let mut longest = 0;
    for s in &seen {
        let steps = s.settles(&case);
        longest = longest.max(steps.ok_or(format!("stuck: {s:?}"))?);
    }
    println!(
        "a way of {WAY}, {} words, {} falls, {} losses, {} stills: \
         {} states, sessions {numbers:?}, settled in {longest} steps",
        case.words,
        case.falls,
        case.losses,
        case.stills,
        seen.len()
    );
    // The first session is seven, and the one after it is one.
    assert!(numbers.contains(&7));
    assert!(case.falls == 0 || numbers.contains(&1));
    Ok(seen.len())
}

/// Every order of the frames, with one fall or restart anywhere and one
/// frame lost anywhere.
#[test]
fn every_order_with_one_fall_and_one_loss() {
    every_state::<1>(SMALL).unwrap();
}

/// Two falls, with a loss and without. They may be of both ends at once.
#[test]
fn every_order_with_two_falls() {
    for losses in [0, 1] {
        let case = Case {
            words: 1,
            falls: 2,
            losses,
            ..SMALL
        };
        every_state::<1>(case).unwrap();
    }
}

/// A longer way, so that more is on it at a fall: one fall and one loss,
/// and then two falls.
#[test]
fn every_order_with_a_longer_way() {
    for (falls, losses) in [(1, 1), (2, 0)] {
        let case = Case {
            quiet: 6,
            words: 1,
            falls,
            losses,
            ..SMALL
        };
        every_state::<2>(case).unwrap();
    }
}

/// Two words on the way at once, one fall and one loss, so that a loss
/// sends more than one again, and the grants go round.
#[test]
fn every_order_with_two_words_on_the_way() {
    let case = Case {
        window: 2,
        count: 3,
        room: 2,
        words: 3,
        ..SMALL
    };
    every_state::<1>(case).unwrap();
}

/// A way that stands still, or both, from any step to any other, with what
/// is on it: with one fall and one loss, with two falls, and on a longer
/// way with one fall.
#[test]
fn every_order_with_a_line_that_stands_still() {
    let still = Case { stills: 1, ..SMALL };
    every_state::<1>(still).unwrap();
    let falls = Case {
        words: 1,
        falls: 2,
        losses: 0,
        ..still
    };
    every_state::<1>(falls).unwrap();
    every_state::<2>(LONG_STILL).unwrap();
}

/// A longer way that may stand still.
const LONG_STILL: Case = Case {
    quiet: 6,
    words: 1,
    losses: 0,
    stills: 1,
    ..SMALL
};

/// A quiet time that goes on while the line stands still ends with frames
/// of before the fall still on the line. The end that fell hears an old
/// Hello, and comes up in the session that the other end never left.
#[test]
fn a_quiet_time_that_does_not_wait_for_the_line_fails() {
    let case = Case {
        moved: false,
        ..LONG_STILL
    };
    let wrong = every_state::<2>(case).unwrap_err();
    assert_eq!(wrong, "one session with two runs of the other end");
}

/// An end that is up need not look at the number in a word or in an
/// acknowledgement: the quiet time alone keeps the words of two sessions
/// apart. It still looks at the number in a Hello.
#[test]
fn it_holds_without_the_number_of_the_session() {
    for (words, falls) in [(2, 1), (1, 2)] {
        let case = Case {
            words,
            falls,
            session: false,
            ..SMALL
        };
        every_state::<1>(case).unwrap();
    }
}

/// A damaged word that is taken and not dropped is seen by the check. The
/// CRC itself is not in the model; the simulation has the test of it.
#[test]
fn without_the_crc_the_check_fails() {
    let case = Case {
        crc: false,
        ..SMALL
    };
    let wrong = every_state::<1>(case).unwrap_err();
    assert!(wrong.starts_with("word 9"), "{wrong}");
}

/// Without the quiet time frames of the old session are still on their way
/// when the end that fell listens again, and it comes up in the session
/// that the other end never left. It takes a way of two frames: one
/// brings it the number, and the next brings it up.
#[test]
fn without_the_quiet_time_the_check_fails() {
    let case = Case {
        quiet: 0,
        words: 1,
        losses: 0,
        ..SMALL
    };
    let wrong = every_state::<2>(case).unwrap_err();
    assert_eq!(wrong, "one session with two runs of the other end");
}

/// A window as large as the count of numbers: a word sent again has the
/// number of the next one.
#[test]
fn with_too_large_a_window_the_check_fails() {
    let case = Case {
        window: 2,
        room: 2,
        ..SMALL
    };
    let wrong = every_state::<1>(case).unwrap_err();
    assert_eq!(wrong, "a word with no place for it");
}
