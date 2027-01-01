// SPDX-License-Identifier: Apache-2.0
//! Two units with a loop between them, for FireAxe to cut apart (issue 2245).
//! `Near` asks with a word, `Far` answers after some cycles, and the answer
//! makes the next ask. Both ways go by valid and ready. So each unit's state
//! rests on what came back from the other, and a cycle too many or too few
//! over the cut changes the order of things and not only their time.
//!
//! Every output comes from registers, so no path crosses the cut within a
//! cycle.
use crate::Random;
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// The side that the host sees. `e` starts it over with `a`; each answer plus
/// `b` is the next word. `z` is the word, and `v` says that it is on offer.
#[derive(Trace, Default)]
pub struct Near {
    pub asks: Reg<Bit>,
    pub waits: Reg<Bit>,
    pub word: Reg<U<16>>,
}

#[lower]
impl Unit for Near {
    async fn run(
        &mut self,
        (a, b, e, ask_ready, answer_valid, answer): (
            In<U<16>>,
            In<U<16>>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<U<16>>,
        ),
        (z, v, ask_valid, ask, answer_ready): (
            Out<U<16>>,
            Out<Bit>,
            Out<Bit>,
            Out<U<16>>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let start = e.get();
            let sent = self.asks.get() & ask_ready.get();
            let got = self.waits.get() & answer_valid.get();
            let next = answer.get() + b.get();
            self.asks.set(start | got | (self.asks.get() & !sent));
            self.waits.set(!start & (sent | (self.waits.get() & !got)));
            self.word
                .set(mux(start, a.get(), mux(got, next, self.word.get())));
            z.set(self.word.get());
            v.set(self.asks.get());
            ask_valid.set(self.asks.get());
            ask.set(self.word.get());
            answer_ready.set(self.waits.get());
        }
    }
}

/// The side that is cut out. An answer is the word plus the number of words
/// before it, and takes as many more cycles as the word's low two bits say. An
/// answer that is not waited for any more is dropped at the next ask.
#[derive(Trace, Default)]
pub struct Far {
    pub busy: Reg<Bit>,
    pub holds: Reg<Bit>,
    pub pause: Reg<U<2>>,
    pub word: Reg<U<16>>,
    pub seen: Reg<U<16>>,
}

#[lower]
impl Unit for Far {
    async fn run(
        &mut self,
        (ask_valid, ask, answer_ready): (In<Bit>, In<U<16>>, In<Bit>),
        (ask_ready, answer_valid, answer): (Out<Bit>, Out<Bit>, Out<U<16>>),
    ) {
        loop {
            DefaultClock::rising().await;
            let took = !self.busy.get() & ask_valid.get();
            // A new ask while an answer is held: the near side has started
            // over and does not wait for it, so it is dropped.
            let heard = answer_ready.get() | ask_valid.get();
            let gone = self.holds.get() & heard;
            let works = self.busy.get() & !self.holds.get();
            let over = Bit::from(self.pause == 0);
            let less = mux(works & !over, self.pause - 1, self.pause.get());
            self.busy.set(took | (self.busy.get() & !gone));
            self.holds.set((works & over) | (self.holds.get() & !gone));
            self.pause.set(mux(took, ask.get().slice::<0, 2>(), less));
            self.word
                .set(mux(took, ask.get() + self.seen, self.word.get()));
            self.seen.set(mux(took, self.seen + 1, self.seen.get()));
            ask_ready.set(!self.busy.get());
            answer_valid.set(self.holds.get());
            answer.set(self.word.get());
        }
    }
}

/// The two together, as plain numbers: what the netlists do in each cycle. A
/// run of the units does not say it, since a wire between two units has no
/// promise as to which of them ran first.
#[derive(Default, Clone, Copy)]
struct Both {
    asks: bool,
    waits: bool,
    word: u16,
    busy: bool,
    holds: bool,
    pause: u16,
    answer: u16,
    seen: u16,
}

impl Both {
    fn cycle(&mut self, a: u16, b: u16, start: bool, reset: bool) {
        let was = *self;
        if reset {
            *self = Both::default();
            return;
        }
        // The far side: a word is taken, worked on, held and given.
        if !was.busy {
            if was.asks {
                self.busy = true;
                self.pause = was.word % 4;
                self.answer = was.word.wrapping_add(was.seen);
                self.seen = was.seen.wrapping_add(1);
            }
        } else if !was.holds {
            if was.pause == 0 {
                self.holds = true;
            } else {
                self.pause = was.pause - 1;
            }
        } else if was.waits || was.asks {
            self.busy = false;
            self.holds = false;
        }
        // The near side.
        if start {
            (self.asks, self.waits, self.word) = (true, false, a);
        } else if was.asks && !was.busy {
            (self.asks, self.waits) = (false, true);
        } else if was.waits && was.holds {
            (self.asks, self.waits) = (true, false);
            self.word = was.answer.wrapping_add(b);
        }
    }
}

/// What a host does with the two, by the lines that `main.rs` explains: every
/// one of `cycles` cycles is looked at. It starts over now and then, also in
/// the middle of an exchange, and resets both sides twice.
///
/// With `again` it is for a design that has run before, and begins with a
/// reset: FireSim's own empties the simulator and not the design. That puts
/// this design back whole, since it resets each of its registers and has no
/// memory.
pub fn script(cycles: u64, again: bool) -> String {
    let mut random = Random(0x5eed_2245);
    let (mut both, mut out) = (Both::default(), String::new());
    if again {
        out += "reset 1\nstep 1\nreset 0\n";
    }
    let (mut a, mut b, mut start, mut reset) = (0, 0, false, false);
    for k in 0..cycles {
        let again = k == 0 || random.below(97) == 0;
        if again || start {
            (a, b) = (random.below(1 << 16), random.below(1 << 16));
            start = again;
            out += &format!("poke {a} {b} {}\n", u8::from(start));
        }
        let want = k == cycles / 3 || k == cycles / 3 * 2;
        if want != reset {
            reset = want;
            out += &format!("reset {}\n", u8::from(reset));
        }
        both.cycle(a as u16, b as u16, start, reset);
        out += "step 1\n";
        out += &format!("want {} {}\n", both.word, u8::from(both.asks));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A design that has run before is put back first, and then all is as for
    /// one that was just loaded.
    #[test]
    fn a_script_for_another_run_begins_with_a_reset() {
        let again = script(50, true);
        let rest = again.strip_prefix("reset 1\nstep 1\nreset 0\n");
        assert_eq!(rest, Some(script(50, false).as_str()));
    }

    /// The loop does go round: many words are answered, after different
    /// waits, and the number of the word is in the answer.
    #[test]
    fn the_two_answer_each_other() {
        let mut both = Both::default();
        both.cycle(5, 3, true, false);
        let mut words = vec![both.word];
        for _ in 0..200 {
            both.cycle(0, 3, false, false);
            if words.last() != Some(&both.word) {
                words.push(both.word);
            }
        }
        // 5, then 5 + 0 + 3, 8 + 1 + 3, 12 + 2 + 3, 17 + 3 + 3.
        assert_eq!(words[..5], [5, 8, 12, 17, 23]);
        assert!(words.len() > 25, "{}", words.len());
    }

    /// Started over at any point of an exchange, with an old answer still on
    /// its way or held, the two go on: the old answer is not taken for the
    /// new one, and the next word comes soon.
    #[test]
    fn a_start_in_the_middle_of_an_exchange_goes_on() {
        for late in 1..40 {
            let mut both = Both::default();
            both.cycle(7, 3, true, false);
            for _ in 0..late {
                both.cycle(0, 3, false, false);
            }
            both.cycle(1000, 3, true, false);
            assert_eq!((both.word, both.asks), (1000, true));
            let mut waited = 0;
            while both.word == 1000 {
                both.cycle(0, 3, false, false);
                waited += 1;
                assert!(waited < 20, "no word after a start at {late}");
            }
            // The answer is to 1000, by the number of words before it.
            assert_eq!(both.word, 1000 + both.seen - 1 + 3, "at {late}");
        }
    }

    #[test]
    fn the_netlists_name_the_ports_of_the_boxes() {
        let near = Near::verilog("near");
        for p in ["input [15:0] answer", "output ask_valid", "output v"] {
            assert!(near.contains(p), "no `{p}` in\n{near}");
        }
        let far = Far::verilog("far");
        for p in [
            "input [15:0] ask",
            "output ask_ready",
            "output answer_valid",
        ] {
            assert!(far.contains(p), "no `{p}` in\n{far}");
        }
    }
}
