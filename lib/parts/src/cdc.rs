// SPDX-License-Identifier: Apache-2.0
//! A channel from one clock to another, in the lowered subset.
//!
//! Two processes, one per clock, sharing a memory and a few registers.
//! The writing side owns `wbin` and `wgray`, the reading side owns
//! `rbin` and `rgray`, and each side keeps the other's Gray pointer
//! through flip-flops of its own clock. Those flops are the crossing:
//! everything else on each side reads only its own domain.
//!
//! The pointers are Gray coded because a binary pointer changes
//! several bits at once and the other side samples it at an unrelated
//! moment. `7 -> 8` is `0111 -> 1000`, four bits at once, and a sample
//! caught between them can read any of sixteen values, including ones
//! the pointer never held. A Gray code changes one bit per step, so a
//! sample caught mid-change reads either the old value or the new one,
//! and both are safe: the reader concludes the queue is emptier than
//! it is, the writer that it is fuller, and each is wrong in the
//! direction that refuses work rather than corrupting it.
//!
//! The pointers are one bit wider than the address so that full and
//! empty can be told apart. Empty is the two pointers equal. Full is
//! the two pointers equal in every bit but the top two, which in Gray
//! is what one lap apart means.
//!
//! A reset (issue 2290). One line resets both sides, each at the edges of
//! its own clock, and one of the clocks may stand still all the while, as a
//! debug cable's does between its scans. That side keeps its pointer while
//! the other's goes back to zero, and the reader would take words again that
//! it took long ago. So from a reset on a side holds: its pointers are zero,
//! it takes nothing and gives nothing. It says so to the other by a level,
//! `shut`, and the other holds as well while it sees that, whenever its clock
//! runs, which clears its pointers too.
//!
//! The side may let go once it knows that the other has held. It sends a bit,
//! waits until the other sends it back, and turns it over, eight times. The bit
//! is the lowest of a count of the rounds.
//!
//! One round is not enough. A second reset may come in the middle, or one clock
//! may miss the reset, so old values may lie in the flip-flops between the two
//! sides. There are five of those: the two stages there, the register that
//! sends back, and the two stages here. So at most five of the eight answers
//! are old. A new one has gone through three registers of the other clock, one
//! with each edge, beside the level, so the last three show that the other side
//! has held. A search through every order of the edges and the resets, for a
//! crossing of two words, finds none with eight rounds that brings a wrong
//! word, and one with five. No test here can show that one, as a simulated
//! reset takes a register whole. The program is on the issue, #2290.
//!
//! - When a side lets go, the other's pointer has been zero for long enough to
//!   have gone through all three of its stages here.
//! - The other side sends the bit back whatever its own state, so two sides in
//!   reset never wait for each other for ever.
//! - A side whose clock stands still sends nothing back, so the first does not
//!   let go before that clock has run.
//!
//! The reset has to be synchronous to one of the two clocks and at least one
//! period of it long. The side on that clock then goes back whole and begins
//! its rounds, and they clear the other side, whether that one saw the reset,
//! did not see it, or caught it with some of its registers and not with others.
//! Until it sees the level, at its third edge, that other side may still take
//! or give a word, and in the last case any word.
//!
//! A reset takes a pointer from `n` to zero in one step, which is no Gray
//! step: many bits change at once, and the other side may catch some of them.
//! It must not look at the pointer then. So a pointer goes through a third
//! flip-flop, and the level, through two, is there an edge before it. **This
//! needs the level and the pointer to arrive less than one period of the
//! receiving clock apart.** No simulation shows it, since there they arrive
//! together.
//!
//! A second reset in the middle of this drops what the other side has sent
//! since the first, or lets it through, once. Nothing comes twice.
//!
//! The wait. A round takes three edges of each clock, so after a reset, and at
//! the start, the first word comes out after some 50 edges if the clocks are as
//! fast as each other. If one is twice as fast it is some 35 edges of the
//! slower one, and some 25 from four times on.
//!
//! The rate. A word is seen three edges after it was written, and its place is
//! free three edges after it was read, so a small crossing waits for its own
//! pointers. From a depth of eight on, a word goes over at each edge of the
//! slower clock. Four words are too few for that if the clocks are about as
//! fast as each other.
//!
//! What this cannot say: nothing here models metastability. Both
//! sides are deterministic, the sampling clock reads a register that
//! has settled, and the two flops are never seen to do anything. A
//! passing co-simulation says the two implementations agree on the
//! protocol, cycle by cycle, and says nothing at all about whether
//! the silicon is safe. What the second flop is for is exactly the
//! thing the test cannot see.
//!
//! `lib/board/chan_cdc.v` is the hand-written Verilog this is shaped
//! after, nine instances of which are in the flagship. Replacing it
//! is a separate decision (issue 370). The lowered board holds two of
//! this one, `dreq` and `dans` in `cpu/vreteno/src/board.rs`, which
//! carry the debug transport's accesses from the cable's clock to the
//! board's and its answers back.
use txhdl::comp::{join2, Clock, Data, IsData, Mem, Reg, Rx, Tx, Unit};
use txhdl::types::{Bit, Transaction, Value, U};
use txhdl::{lower, with, Trace};

/// The last of the rounds of a side that holds, counted from 0. The text above
/// says why there are eight.
pub const LAST_ROUND: u32 = 7;

/// A channel of `DEPTH` words of `Data` from clock `WriteClock` to clock
/// `ReadClock`.
///
/// `ADDR` is the address width, `DEPTH` is `1 << ADDR`, and `PTRS` is
/// `ADDR + 1`, the width of the pointers. All three are stated because an
/// expression in a const parameter's position needs nightly Rust,
/// which is the same reason [`crate::fifo::Fifo`] takes both `PTRS` and
/// `DEPTH`.
// begin{state}
#[txhdl::named_type_params(
    reuse(::txhdl::comp::named::Data),
    path = crate::cdc
)]
#[derive(Trace)]
pub struct ChanCdc<
    Data: Transaction + Value,
    const ADDR: usize,
    const DEPTH: usize,
    const PTRS: usize,
    WriteClock: Clock,
    ReadClock: Clock,
> {
    /// The words. Written on `WriteClock`, read on `ReadClock`, as a
    /// dual-port memory.
    pub mem: Mem<Data, DEPTH, WriteClock>,
    /// Where the next word lands, in binary, on the writing clock.
    pub wbin: Reg<U<PTRS>, WriteClock>,
    /// The same pointer Gray coded, which is what the other side
    /// samples.
    pub wgray: Reg<U<PTRS>, WriteClock>,
    /// The reading side's Gray pointer, caught once on the writing
    /// clock. Possibly mid-change, which is what the second flop is
    /// for.
    #[async_reg]
    pub rgray_w1: Reg<U<PTRS>, WriteClock>,
    /// The same, a cycle later and settled.
    #[async_reg]
    pub rgray_w2: Reg<U<PTRS>, WriteClock>,
    /// The same, an edge after `r_shut` could be seen here: the one
    /// the writing side reads.
    pub rgray_w3: Reg<U<PTRS>, WriteClock>,
    /// The writing side holds, from a reset until the other has seen it.
    pub w_shut: Reg<Bit, WriteClock>,
    /// The round it is in. The lowest bit is the one that is sent.
    pub w_round: Reg<U<3>, WriteClock>,
    /// What it sees of the reading side's bit, sent back.
    pub w_back: Reg<Bit, WriteClock>,
    /// The reading side's `r_shut`, caught once on the writing clock.
    #[async_reg]
    pub r_shut_w1: Reg<Bit, WriteClock>,
    /// The same, settled.
    #[async_reg]
    pub r_shut_w2: Reg<Bit, WriteClock>,
    /// The reading side's bit, caught once on the writing clock.
    #[async_reg]
    pub r_bit_w1: Reg<Bit, WriteClock>,
    /// The same, settled.
    #[async_reg]
    pub r_bit_w2: Reg<Bit, WriteClock>,
    /// The writing side's own bit come back, caught once.
    #[async_reg]
    pub r_back_w1: Reg<Bit, WriteClock>,
    /// The same, settled.
    #[async_reg]
    pub r_back_w2: Reg<Bit, WriteClock>,
    /// Where the oldest word is, in binary, on the reading clock.
    pub rbin: Reg<U<PTRS>, ReadClock>,
    /// The same pointer Gray coded.
    pub rgray: Reg<U<PTRS>, ReadClock>,
    /// The writing side's Gray pointer, caught once on the reading
    /// clock.
    #[async_reg]
    pub wgray_r1: Reg<U<PTRS>, ReadClock>,
    /// The same, settled.
    #[async_reg]
    pub wgray_r2: Reg<U<PTRS>, ReadClock>,
    /// The same, an edge after `w_shut` could be seen here: the one
    /// the reading side reads.
    pub wgray_r3: Reg<U<PTRS>, ReadClock>,
    /// The reading side holds, from a reset until the other has seen it.
    pub r_shut: Reg<Bit, ReadClock>,
    /// The round it is in. The lowest bit is the one that is sent.
    pub r_round: Reg<U<3>, ReadClock>,
    /// What it sees of the writing side's bit, sent back.
    pub r_back: Reg<Bit, ReadClock>,
    /// The writing side's `w_shut`, caught once on the reading clock.
    #[async_reg]
    pub w_shut_r1: Reg<Bit, ReadClock>,
    /// The same, settled.
    #[async_reg]
    pub w_shut_r2: Reg<Bit, ReadClock>,
    /// The writing side's bit, caught once on the reading clock.
    #[async_reg]
    pub w_bit_r1: Reg<Bit, ReadClock>,
    /// The same, settled.
    #[async_reg]
    pub w_bit_r2: Reg<Bit, ReadClock>,
    /// The reading side's own bit come back, caught once.
    #[async_reg]
    pub w_back_r1: Reg<Bit, ReadClock>,
    /// The same, settled.
    #[async_reg]
    pub w_back_r2: Reg<Bit, ReadClock>,
}
// end{state}

/// Written out rather than derived, because a derived `Default` would
/// ask the two clocks to be `Default` as well, and a clock is a type
/// with nothing in it.
impl<
        T: Transaction + Value,
        const AW: usize,
        const D: usize,
        const PW: usize,
        W: Clock,
        R: Clock,
    > Default for ChanCdc<Data<T>, AW, D, PW, WriteClock<W>, ReadClock<R>>
{
    fn default() -> Self {
        ChanCdc {
            mem: Mem::default(),
            wbin: Reg::default(),
            wgray: Reg::default(),
            rgray_w1: Reg::default(),
            rgray_w2: Reg::default(),
            rgray_w3: Reg::default(),
            // Both sides hold from the start, as after a reset.
            w_shut: Reg::new(Bit::One),
            w_round: Reg::default(),
            w_back: Reg::default(),
            r_shut_w1: Reg::default(),
            r_shut_w2: Reg::default(),
            r_bit_w1: Reg::default(),
            r_bit_w2: Reg::default(),
            r_back_w1: Reg::default(),
            r_back_w2: Reg::default(),
            rbin: Reg::default(),
            rgray: Reg::default(),
            wgray_r1: Reg::default(),
            wgray_r2: Reg::default(),
            wgray_r3: Reg::default(),
            r_shut: Reg::new(Bit::One),
            r_round: Reg::default(),
            r_back: Reg::default(),
            w_shut_r1: Reg::default(),
            w_shut_r2: Reg::default(),
            w_bit_r1: Reg::default(),
            w_bit_r2: Reg::default(),
            w_back_r1: Reg::default(),
            w_back_r2: Reg::default(),
        }
    }
}

#[lower]
impl<
        T: Transaction + Value,
        const AW: usize,
        const D: usize,
        const PW: usize,
        W: Clock,
        R: Clock,
    > Unit<Rx<T, W>, Tx<T, R>>
    for ChanCdc<Data<T>, AW, D, PW, WriteClock<W>, ReadClock<R>>
{
    async fn run(&mut self, inp: Rx<T, W>, out: Tx<T, R>) {
        join2(
            async {
                loop {
                    W::rising().await;
                    let (wbin, wgray) = (self.wbin.get(), self.wgray.get());
                    let rgray = self.rgray_w3.get();
                    // Full: every bit but the top two equal, and both
                    // of those differing. Shifting two out is how the
                    // low bits are compared without naming a width,
                    // which would want `PW - 2` in a const position.
                    let low = (wgray << 2u32) == (rgray << 2u32);
                    let top = wgray.bit(PW - 1) ^ rgray.bit(PW - 1);
                    let nxt = wgray.bit(PW - 2) ^ rgray.bit(PW - 2);
                    let full = low & top & nxt;
                    let shut = self.w_shut.get();
                    let hold = shut | self.r_shut_w2;
                    // This round's bit has come back.
                    let round = self.w_round.get();
                    let seen = shut & (self.r_back_w2.get() == round.bit(0));
                    let last = round == LAST_ROUND;
                    let open = !hold & !full;
                    let push = inp.peek().is_some() & open;
                    let word = inp.recv_if(open).unwrap_or_default();
                    let wbin1 = wbin + 1;
                    with!(self <= {
                        push ? mem.at(wbin.slice::<0, AW>()): word,
                        push ? wbin: wbin1,
                        push ? wgray: wbin1 ^ (wbin1 >> 1u32),
                        hold ? {
                            wbin: U::<PW>::from(0u32),
                            wgray: U::<PW>::from(0u32),
                        },
                        // The other side's pointer, every cycle and
                        // whether or not anything moved: a
                        // synchroniser that only ran on a push would
                        // stop telling the writer that room had
                        // appeared.
                        rgray_w1: self.rgray.get(),
                        rgray_w2: self.rgray_w1.get(),
                        rgray_w3: self.rgray_w2.get(),
                        r_shut_w1: self.r_shut.get(),
                        r_shut_w2: self.r_shut_w1.get(),
                        r_bit_w1: self.r_round.get().bit(0),
                        r_bit_w2: self.r_bit_w1.get(),
                        r_back_w1: self.r_back.get(),
                        r_back_w2: self.r_back_w1.get(),
                        w_back: self.r_bit_w2.get(),
                        seen & last ? w_shut: Bit::Zero,
                        seen & !last ? w_round: round + 1,
                    });
                }
            },
            async {
                loop {
                    R::rising().await;
                    let (rbin, rgray) = (self.rbin.get(), self.rgray.get());
                    let empty = rgray == self.wgray_r3.get();
                    let shut = self.r_shut.get();
                    let hold = shut | self.w_shut_r2;
                    let round = self.r_round.get();
                    let seen = shut & (self.w_back_r2.get() == round.bit(0));
                    let last = round == LAST_ROUND;
                    let pop = !hold & !empty & out.ready();
                    let rbin1 = rbin + 1;
                    with!(self <= {
                        pop ? rbin: rbin1,
                        pop ? rgray: rbin1 ^ (rbin1 >> 1u32),
                        hold ? {
                            rbin: U::<PW>::from(0u32),
                            rgray: U::<PW>::from(0u32),
                        },
                        wgray_r1: self.wgray.get(),
                        wgray_r2: self.wgray_r1.get(),
                        wgray_r3: self.wgray_r2.get(),
                        w_shut_r1: self.w_shut.get(),
                        w_shut_r2: self.w_shut_r1.get(),
                        w_bit_r1: self.w_round.get().bit(0),
                        w_bit_r2: self.w_bit_r1.get(),
                        w_back_r1: self.w_back.get(),
                        w_back_r2: self.w_back_r1.get(),
                        r_back: self.w_bit_r2.get(),
                        seen & last ? r_shut: Bit::Zero,
                        seen & !last ? r_round: round + 1,
                    });
                    if pop.to_bool() {
                        out.send(self.mem.read(rbin.slice::<0, AW>()));
                    }
                }
            },
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::ops::Range;
    use std::rc::Rc;
    use txhdl::comp::{chan, reset, set_reset, Running};

    struct ClkW;
    impl Clock for ClkW {
        const NAME: &'static str = "clk_w";
        const PERIOD: u64 = 4;
    }
    struct ClkR;
    impl Clock for ClkR {
        const NAME: &'static str = "clk_r";
        const PERIOD: u64 = 6;
    }
    type Cdc = ChanCdc![
        Data = U<8>,
        ADDR = 4,
        DEPTH = 16,
        PTRS = 5,
        WriteClock = ClkW,
        ReadClock = ClkR,
    ];

    const STAGES: [&str; 16] = [
        "rgray_w1",
        "rgray_w2",
        "wgray_r1",
        "wgray_r2",
        "r_shut_w1",
        "r_shut_w2",
        "r_bit_w1",
        "r_bit_w2",
        "r_back_w1",
        "r_back_w2",
        "w_shut_r1",
        "w_shut_r2",
        "w_bit_r1",
        "w_bit_r2",
        "w_back_r1",
        "w_back_r2",
    ];

    /// The sixteen synchroniser stages are marked `ASYNC_REG` in both
    /// netlists, as `chan_cdc.v` marks its own, and nothing else is
    /// (#884).
    #[test]
    fn the_synchroniser_stages_are_async_reg_in_both_netlists() {
        let v = Cdc::verilog("cdc");
        let marked: Vec<&str> =
            v.lines().filter(|l| l.contains("ASYNC_REG")).collect();
        assert_eq!(marked.len(), 16, "sixteen marked registers: {marked:?}");
        for s in STAGES {
            assert!(
                marked
                    .iter()
                    .any(|l| l.contains("(* ASYNC_REG = \"TRUE\" *) reg")
                        && l.contains(&format!(" {s} ="))),
                "`{s}` is not marked in the Verilog: {marked:?}"
            );
        }
        let h = Cdc::vhdl("cdc");
        assert!(h.contains("  attribute ASYNC_REG : string;\n"), "{h}");
        for s in STAGES {
            assert!(
                h.contains(&format!(
                    "  attribute ASYNC_REG of {s} : signal is \"TRUE\";"
                )),
                "`{s}` is not marked in the VHDL"
            );
        }
        assert_eq!(h.matches("attribute ASYNC_REG of").count(), 16);
    }

    /// A clock that stands still for as long as these tests reset: one edge
    /// in 400 ticks, where the other clocks have a hundred.
    struct Still;
    impl Clock for Still {
        const NAME: &'static str = "still";
        const PERIOD: u64 = 400;
        const PHASE: u64 = 0;
    }
    struct Fast;
    impl Clock for Fast {
        const NAME: &'static str = "fast";
        const PERIOD: u64 = 4;
    }
    /// Two of `Fast`'s.
    struct Half;
    impl Clock for Half {
        const NAME: &'static str = "half";
        const PERIOD: u64 = 8;
    }
    /// Four of `Fast`'s, and between its edges.
    struct Slow;
    impl Clock for Slow {
        const NAME: &'static str = "slow";
        const PERIOD: u64 = 16;
        const PHASE: u64 = 2;
    }

    /// What comes out of a crossing of four words. `before` go in and come
    /// out; then a reset of `len` ticks at each of the ticks `resets`, counted
    /// from there, with the words of `between` offered from the end of the
    /// first; then `after`, once nothing moves any more. Given is what came
    /// after the first reset began.
    fn through<W: Clock, R: Clock>(
        before: u8,
        resets: &[u64],
        len: u64,
        between: &[u8],
        after: &[u8],
    ) -> Vec<u8> {
        let got = full::<W, R>(before, &[], resets, len, between, after);
        got.into_iter().map(|(_, w)| w).collect()
    }

    /// The same, where the words of `left` are offered before the reset and not
    /// taken until it is over. Beside each word that came is the count of the
    /// reader's edges since the reset, from 1.
    fn full<W: Clock, R: Clock>(
        before: u8,
        left: &[u8],
        resets: &[u64],
        len: u64,
        between: &[u8],
        after: &[u8],
    ) -> Vec<(u32, u8)> {
        let (in_tx, in_rx) = chan::<U<8>, W>();
        let (out_tx, out_rx) = chan::<U<8>, R>();
        let mut cdc = ChanCdc::<
            Data<U<8>>,
            2,
            4,
            3,
            WriteClock<W>,
            ReadClock<R>,
        >::default();
        let words = Rc::new(RefCell::new(VecDeque::<u8>::new()));
        let got = Rc::new(RefCell::new(Vec::<(u32, u8)>::new()));
        let (offer, taken) = (words.clone(), got.clone());
        let (takes, edges) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(0)));
        let (may_take, count) = (takes.clone(), edges.clone());
        // Neither end does anything in a reset, as what is beside a crossing
        // is in the same one.
        let ends = join2(
            async move {
                loop {
                    W::rising().await;
                    if !reset() && in_tx.ready().to_bool() {
                        if let Some(w) = offer.borrow_mut().pop_front() {
                            in_tx.send(U::<8>::from(w));
                        }
                    }
                }
            },
            async move {
                loop {
                    R::rising().await;
                    if !reset() && may_take.get() {
                        count.set(count.get() + 1);
                        if let Some(w) = out_rx.recv() {
                            taken
                                .borrow_mut()
                                .push((count.get(), w.raw() as u8));
                        }
                    }
                }
            },
        );
        let mut sim = Running::new(join2(cdc.run(in_rx, out_tx), ends));
        // Long enough for either clock to have sixty edges: some 25 for
        // the rounds, and the words.
        let settled = 60 * W::PERIOD.max(R::PERIOD);
        words.borrow_mut().extend(1..=before);
        for _ in 0..settled {
            sim.step();
        }
        let came: Vec<u8> = got.borrow().iter().map(|&(_, w)| w).collect();
        assert_eq!(came, (1..=before).collect::<Vec<u8>>());
        got.borrow_mut().clear();
        if !left.is_empty() {
            takes.set(false);
            words.borrow_mut().extend(left);
            for _ in 0..settled {
                sim.step();
            }
        }
        for t in 0..settled {
            let on = resets.iter().any(|&r| (r..r + len).contains(&t));
            set_reset(on);
            if t == resets[0] + len {
                words.borrow_mut().extend(between);
                edges.set(0);
                takes.set(true);
            }
            sim.step();
        }
        set_reset(false);
        words.borrow_mut().extend(after);
        for _ in 0..settled {
            sim.step();
        }
        let got = got.borrow().clone();
        got
    }

    const NEW: [u8; 6] = [101, 102, 103, 104, 105, 106];

    /// After a reset nothing comes out that came out before, however many
    /// words went over, and the words after it come once and in order
    /// (issue 2290): with either clock standing still through the reset, and
    /// with both running, either four times the other. `froms` moves the reset
    /// against the edges.
    fn nothing_old_comes_back<W: Clock, R: Clock>(froms: Range<u64>) {
        for before in 0..10 {
            for from in froms.clone() {
                let got = through::<W, R>(before, &[from], 20, &[], &NEW);
                assert_eq!(got, NEW, "{before} words, a reset at {from}");
            }
        }
    }

    #[test]
    fn nothing_old_comes_back_with_the_reader_still() {
        nothing_old_comes_back::<Fast, Still>(1..5);
    }

    #[test]
    fn nothing_old_comes_back_with_the_writer_still() {
        nothing_old_comes_back::<Still, Fast>(1..5);
    }

    #[test]
    fn nothing_old_comes_back_with_both_running() {
        nothing_old_comes_back::<Fast, Slow>(1..18);
        nothing_old_comes_back::<Slow, Fast>(1..18);
    }

    /// Words are in the crossing when the reset comes, and one of the clocks
    /// stands still. That side does not know of the reset before its third
    /// edge, so it may still give or take words, but each comes once and in its
    /// turn, and those after all come.
    fn what_was_left_in<W: Clock, R: Clock>() -> Vec<(u32, u8)> {
        let mut old = Vec::new();
        for before in [0, 3, 5] {
            for n in [1, 4, 6] {
                let left: Vec<u8> = (21..21 + n).collect();
                let between = [51, 52, 53, 54, 55, 56];
                let got = full::<W, R>(before, &left, &[3], 20, &between, &NEW);
                let words: Vec<u8> = got.iter().map(|&(_, w)| w).collect();
                let new = words.len().saturating_sub(NEW.len());
                assert_eq!(words[new..], NEW, "{before} words, {n} left in");
                assert!(
                    words[..new].windows(2).all(|w| w[0] < w[1])
                        && words[..new]
                            .iter()
                            .all(|w| left.contains(w) || between.contains(w)),
                    "{before} words, {n} left in: {words:?}"
                );
                old.extend(got.into_iter().filter(|(_, w)| left.contains(w)));
            }
        }
        old
    }

    /// The reader gives what it saw before its clock stopped, for its first two
    /// edges. The channel after it holds two words more, so the last of them is
    /// taken by the fifth edge.
    #[test]
    fn words_left_in_come_once_with_the_reader_still() {
        let old = what_was_left_in::<Fast, Still>();
        assert!(!old.is_empty(), "the reader's first edges give words");
        assert!(old.iter().all(|&(edge, _)| edge <= 5), "{old:?}");
    }

    /// The writer takes words for its first two edges, and they are lost with
    /// what was in the crossing.
    #[test]
    fn words_left_in_come_once_with_the_writer_still() {
        what_was_left_in::<Still, Fast>();
    }

    /// A second reset at each tick of the first one's handshake and after it,
    /// with words offered all the while. Those in between may be lost, but
    /// none comes twice or out of its turn, and those after all come.
    fn a_second_reset_brings_nothing_twice<W: Clock, R: Clock>() {
        let between = [51, 52, 53, 54, 55, 56, 57, 58];
        for second in 5..500 {
            let got = through::<W, R>(3, &[1, 1 + second], 4, &between, &NEW);
            let middle = got.len().saturating_sub(NEW.len());
            assert_eq!(got[middle..], NEW, "a second reset at {second}");
            assert!(
                got[..middle].windows(2).all(|w| w[0] < w[1])
                    && got[..middle].iter().all(|w| between.contains(w)),
                "a second reset at {second}: {got:?}"
            );
        }
    }

    #[test]
    fn a_second_reset_brings_nothing_twice_whichever_side_is_slow() {
        a_second_reset_brings_nothing_twice::<Fast, Slow>();
        a_second_reset_brings_nothing_twice::<Slow, Fast>();
    }

    /// How long a word waits that is offered from the start, in edges of the
    /// slower clock: the numbers of the text above. Two clocks as fast as each
    /// other are the worst case.
    #[test]
    fn the_first_word_waits_for_the_rounds() {
        fn edges<W: Clock, R: Clock>() -> u64 {
            let (in_tx, in_rx) = chan::<U<8>, W>();
            let (out_tx, out_rx) = chan::<U<8>, R>();
            let mut cdc = ChanCdc::<
                Data<U<8>>,
                2,
                4,
                3,
                WriteClock<W>,
                ReadClock<R>,
            >::default();
            let got = Rc::new(RefCell::new(false));
            let taken = got.clone();
            let ends = join2(
                async move {
                    W::rising().await;
                    in_tx.send(U::<8>::from(1u8));
                },
                async move {
                    out_rx.wait().await;
                    *taken.borrow_mut() = true;
                },
            );
            let mut sim = Running::new(join2(cdc.run(in_rx, out_tx), ends));
            let period = W::PERIOD.max(R::PERIOD);
            for t in 0..100 * period {
                if *got.borrow() {
                    return t / period;
                }
                sim.step();
            }
            panic!("no word came out");
        }
        fn both<A: Clock, B: Clock>(most: u64) {
            for (from, to, n) in [
                (A::NAME, B::NAME, edges::<A, B>()),
                (B::NAME, A::NAME, edges::<B, A>()),
            ] {
                println!("{from} to {to}: {n} edges");
                assert!(n <= most, "{from} to {to}: {n} edges");
            }
        }
        both::<Fast, ClkW>(52);
        both::<ClkW, ClkR>(36);
        both::<Fast, Half>(36);
        both::<Fast, Slow>(28);
    }

    /// How many words come out of a crossing in 200 periods of the slower
    /// clock, with one always offered and always taken.
    fn words_in_200<
        const AW: usize,
        const D: usize,
        const PW: usize,
        W: Clock,
        R: Clock,
    >() -> u32 {
        let (in_tx, in_rx) = chan::<U<8>, W>();
        let (out_tx, out_rx) = chan::<U<8>, R>();
        let mut cdc = ChanCdc::<
            Data<U<8>>,
            AW,
            D,
            PW,
            WriteClock<W>,
            ReadClock<R>,
        >::default();
        let got = Rc::new(RefCell::new(0));
        let taken = got.clone();
        let ends = join2(
            async move {
                loop {
                    W::rising().await;
                    if in_tx.ready().to_bool() {
                        in_tx.send(U::<8>::from(1u8));
                    }
                }
            },
            async move {
                loop {
                    R::rising().await;
                    if out_rx.recv().is_some() {
                        *taken.borrow_mut() += 1;
                    }
                }
            },
        );
        let mut sim = Running::new(join2(cdc.run(in_rx, out_tx), ends));
        let period = W::PERIOD.max(R::PERIOD);
        for _ in 0..50 * period {
            sim.step();
        }
        let before = *got.borrow();
        for _ in 0..200 * period {
            sim.step();
        }
        let after = *got.borrow();
        after - before
    }

    /// Eight words are enough for one at each edge of the slower clock. Four
    /// are not, if the clocks are about as fast as each other.
    #[test]
    fn the_rate_is_full_from_a_depth_of_eight() {
        fn at<W: Clock, R: Clock>(alike: bool) {
            let name = format!("{} to {}", W::NAME, R::NAME);
            let eight = words_in_200::<3, 8, 4, W, R>();
            assert!((199..=201).contains(&eight), "{name}, eight: {eight}");
            let four = words_in_200::<2, 4, 3, W, R>();
            assert!(!alike || four < 180, "{name}, four: {four}");
        }
        at::<ClkW, ClkR>(true);
        at::<ClkR, ClkW>(true);
        at::<Fast, ClkW>(true);
        at::<Fast, Slow>(false);
        at::<Slow, Fast>(false);
    }
}
