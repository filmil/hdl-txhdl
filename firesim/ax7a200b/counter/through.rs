// SPDX-License-Identifier: Apache-2.0
//! Two units with a path through one of them within a cycle, for FireAxe to
//! cut apart (issue 2245). `Sum` sends a word that changes in every cycle, and
//! `More` gives it back, one more, in the same cycle. FireAxe does not see that
//! path: it is inside of a black box, and nobody declares it. In one piece the
//! two are right. Cut apart, the half with `More` gives its value before the
//! word that it should be made of has come, and so of the word before.
use crate::Random;
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// The side that the host sees. `e` starts it over with the word `a` and a sum
/// of 0. In each other cycle `b` is added to the word, and what came back to
/// the sum.
#[derive(Trace, Default)]
pub struct Sum {
    pub held: Reg<U<16>>,
    pub sum: Reg<U<16>>,
}

#[lower]
impl Unit for Sum {
    async fn run(
        &mut self,
        (a, b, e, more): (In<U<16>>, In<U<16>>, In<Bit>, In<U<16>>),
        (z, v, word): (Out<U<16>>, Out<Bit>, Out<U<16>>),
    ) {
        loop {
            DefaultClock::rising().await;
            let start = e.get();
            self.held.set(mux(start, a.get(), self.held + b.get()));
            self.sum.set(mux(
                start,
                U::<16>::from(0u16),
                self.sum + more.get(),
            ));
            z.set(self.sum.get());
            v.set(self.held.get().bit(0));
            word.set(self.held.get());
        }
    }
}

/// The side that is cut out: one more than the word, in the same cycle.
#[derive(Trace, Default)]
pub struct More {}

#[lower]
impl Unit for More {
    async fn run(&mut self, word: In<U<16>>, more: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            more.set(word.get() + 1);
        }
    }
}

/// What the netlists of the two do in a cycle, as plain numbers.
#[derive(Default, Clone, Copy)]
struct Both {
    held: u16,
    sum: u16,
    /// The word of the cycle before.
    before: u16,
    /// Whether what comes back is made of that one, as it is when the two are
    /// cut apart and nobody has declared the path.
    late: bool,
}

impl Both {
    fn cycle(&mut self, a: u16, b: u16, start: bool) {
        let was = *self;
        let word = if was.late { was.before } else { was.held };
        self.before = was.held;
        (self.held, self.sum) = if start {
            (a, 0)
        } else {
            let more = word.wrapping_add(1);
            (was.held.wrapping_add(b), was.sum.wrapping_add(more))
        };
    }
}

/// What a host does with the two, by the lines that `main.rs` explains: each
/// of `cycles` cycles is looked at. It starts them over now and then. With
/// `late` the host does the same, and wants what the two give if the word that
/// comes back is made of the one of the cycle before.
pub fn script(cycles: u64, late: bool) -> String {
    let mut random = Random(0x5eed_2246);
    let mut both = Both {
        late,
        ..Both::default()
    };
    let mut out = String::new();
    let (mut a, mut b, mut start) = (0, 0, false);
    for k in 0..cycles {
        let again = k == 0 || random.below(97) == 0;
        if again || start {
            // Not 0 for `b`, with which the word would stand still.
            (a, b) = (random.below(1 << 16), 1 + random.below((1 << 16) - 1));
            start = again;
            out += &format!("poke {a} {b} {}\n", u8::from(start));
        }
        both.cycle(a as u16, b as u16, start);
        out += "step 1\n";
        out += &format!("want {} {}\n", both.sum, both.held % 2);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sums(late: bool) -> Vec<u16> {
        let mut both = Both {
            late,
            ..Both::default()
        };
        both.cycle(5, 3, true);
        let mut sums = vec![both.sum];
        for _ in 0..4 {
            both.cycle(0, 3, false);
            sums.push(both.sum);
        }
        sums
    }

    /// A word that is a cycle old is another one, so a host cannot miss it.
    #[test]
    fn the_word_changes_in_every_cycle() {
        // 0, then 5 + 1, 8 + 1, 11 + 1 and 14 + 1 more.
        assert_eq!(sums(false), [0, 6, 15, 27, 42]);
        // 0, then 0 + 1, the word before the start, 5 + 1, 8 + 1 and 11 + 1.
        assert_eq!(sums(true), [0, 1, 7, 16, 28]);
    }

    /// The host does the same in both scripts, and wants other values.
    #[test]
    fn the_scripts_differ_in_what_is_wanted_alone() {
        let (right, late) = (script(500, false), script(500, true));
        let of = |s: &str, want: bool| -> Vec<String> {
            let lines = s.lines().filter(|l| l.starts_with("want") == want);
            lines.map(str::to_string).collect()
        };
        assert_eq!(of(&right, false), of(&late, false));
        let (r, l) = (of(&right, true), of(&late, true));
        let same = r.iter().zip(&l).filter(|(r, l)| r == l).count();
        assert!(r.len() == 500 && same < 25, "{same} of 500 are the same");
    }

    /// The path is there: `more` is made of `word` with no register between.
    #[test]
    fn the_netlists_name_the_ports_of_the_boxes() {
        let more = More::verilog("more");
        let made = more.lines().find(|l| l.contains("assign more ="));
        assert!(made.is_some_and(|l| l.contains("word")), "{more}");
        let sum = Sum::verilog("sum");
        for p in ["input [15:0] more", "output [15:0] word", "output v"] {
            assert!(sum.contains(p), "no `{p}` in\n{sum}");
        }
    }
}
