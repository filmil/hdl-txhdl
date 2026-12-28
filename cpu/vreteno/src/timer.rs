// SPDX-License-Identifier: Apache-2.0
//! The core's interrupt controller, an AXI peripheral: the count and
//! the compare, each in two halves, and the software interrupt's one
//! bit, at the offsets every RISC-V platform puts them at, which is
//! what a stock port of an operating system looks for. It writes the
//! lanes a
//! write's strobe covers into the word addressed, answers a read with
//! the word in the cycle it takes the burst, and raises its interrupt
//! while the count has reached the compare, through a register, so
//! that the line is a register's output and the core sees in a cycle
//! what the timer decided the cycle before. The count runs from the
//! reset, one a cycle.
//!
//! The map is `regmap!`'s `clint`, below: `msip` at `0x0000`, the
//! compare at `0x4000` and the count at `0xbff8`, each in two halves,
//! low first. It writes the read mux and the write enables, and the
//! offsets `isa` and the tests address by (issue 668).
//!
//! The window is 64 KiB, which those offsets need, and the router
//! sends it only the bursts in it, so the decode is on the offset and
//! not on the whole address.
//!
//! It answers single beats, which is all the core and a stock driver
//! make. A burst of more than one beat is refused rather than cut
//! short: a read gets every beat it asked for, each `SlvErr`, and a
//! write has every beat taken and nothing written, then one `SlvErr`,
//! so a burst host's burst ends and the bus goes on (issue 1208).
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::regmap;
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};
use txhdl_parts::bus::axi::{Answer, PerPort, Resp, R};

// begin{map}
// The map: the words at the offsets every RISC-V platform puts them
// at, a software interrupt and a compare for each of two harts and one
// count, as word indices, fourteen address bits above the byte bits
// selecting one of the window's 16384 words (issues 499 and 668); and
// the mailbox, two words at 0xc000 by which one hart tells the other
// where to start and with what (issue 1408).
regmap! { clint (clint_read, clint_we), 14: [
    (0x0000, msip, rw, "hart 0's software interrupt", [
        (msip, 0, 1, rw, 0, "one raises hart 0's software interrupt"),
    ]),
    (0x0001, msip1, rw, "hart 1's software interrupt", [
        (msip1, 0, 1, rw, 0, "one raises hart 1's software interrupt"),
    ]),
    (0x1000, mtimecmp_lo, rw, "hart 0's compare, low half"),
    (0x1001, mtimecmp_hi, rw, "hart 0's compare, high half"),
    (0x1002, mtimecmp1_lo, rw, "hart 1's compare, low half"),
    (0x1003, mtimecmp1_hi, rw, "hart 1's compare, high half"),
    (0x2ffe, mtime_lo, rw, "the count, low half"),
    (0x2fff, mtime_hi, rw, "the count, high half"),
    (0x3000, mbox_entry, rw, "the mailbox: where hart 1 starts"),
    (0x3001, mbox_arg, rw, "the mailbox: what it starts with"),
] }
// end{map}

/// The word an address selects in the map. A word is addressed only
/// at its first byte: an address with either low bit set selects
/// word 1, which the map does not name, so it reads zero and takes no
/// write, as the reference model has it. A store of a byte or a half
/// to the second lane of a register is dropped, and a stock driver
/// only ever reads and writes whole words.
#[lower]
fn sel_of(addr: U<32>) -> U<14> {
    mux(
        addr.slice::<0, 2>() == 0,
        addr.slice::<2, 14>(),
        U::<14>::from(1u8),
    )
}

/// The word a write's beat merges into, by the enables held since its
/// request, in the map's order: at most one is set, and none for a word
/// the map does not name, which merges into zero.
#[allow(clippy::too_many_arguments)]
#[lower]
fn clint_read_we(
    we: U<10>,
    msip: U<32>,
    msip1: U<32>,
    cmp_lo: U<32>,
    cmp_hi: U<32>,
    cmp1_lo: U<32>,
    cmp1_hi: U<32>,
    time_lo: U<32>,
    time_hi: U<32>,
    entry: U<32>,
    arg: U<32>,
) -> U<32> {
    let z = U::<32>::from(0u8);
    mux(we.bit(0), msip, z)
        | mux(we.bit(1), msip1, z)
        | mux(we.bit(2), cmp_lo, z)
        | mux(we.bit(3), cmp_hi, z)
        | mux(we.bit(4), cmp1_lo, z)
        | mux(we.bit(5), cmp1_hi, z)
        | mux(we.bit(6), time_lo, z)
        | mux(we.bit(7), time_hi, z)
        | mux(we.bit(8), entry, z)
        | mux(we.bit(9), arg, z)
}

#[derive(Trace, Default)]
pub struct Timer<const I: usize> {
    pub mtime: Reg<U<64>>,
    pub mtimecmp: Reg<U<64>>,
    /// The software interrupt: bit 0 of the word at `msip`.
    pub msip: Reg<Bit>,
    pub pending: Reg<Bit>,
    /// Hart 1's (issue 1408): its compare, its software interrupt and
    /// whether its count has reached its compare.
    pub mtimecmp1: Reg<U<64>>,
    pub msip1: Reg<Bit>,
    pub pending1: Reg<Bit>,
    /// The mailbox: two words a program writes and the other hart reads.
    pub mbox_entry: Reg<U<32>>,
    pub mbox_arg: Reg<U<32>>,
    /// A write taken and waiting for its beat: the write enables its
    /// word sets, decoded by the map when the request was taken, and
    /// which identifier answers it. Five bits rather than the
    /// fourteen of the word's select, which the beat does not need.
    pub pend: Reg<U<1>>,
    pub pwe: Reg<U<10>>,
    pub pid: Reg<U<I>>,
    /// The write waiting is a burst of more than one beat, refused.
    pub pburst: Reg<Bit>,
    /// A refused read burst's beats left to answer, and its
    /// identifier.
    pub rleft: Reg<U<8>>,
    pub rid: Reg<U<I>>,
}

#[lower]
impl<const I: usize> Unit for Timer<I> {
    async fn run(
        &mut self,
        bus: PerPort<32, 32, 4, I>,
        // The count goes to the core too, which `time` reads (issue 1012),
        // and hart 1 has a timer line and a software line of its own
        // (issue 1408).
        (rst, tirq, sirq, time, tirq1, sirq1): (
            In<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<U<64>>,
            Out<Bit>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let rst = rst.get();
            // The two words are sliced below, so they are read once.
            let (mtime, mtimecmp) = (self.mtime.get(), self.mtimecmp.get());
            let mtimecmp1 = self.mtimecmp1.get();
            time.set(mtime);
            let q = bus.req.head();
            let qoff = bus.req.peek().is_some();
            let held = self.pend.get() == 1;
            // A burst of more than one beat is refused, since these are
            // registers and a stock driver only reads and writes whole
            // words: a read gets every beat it asked for, each `SlvErr`,
            // and a write has every beat taken and nothing written, then
            // one `SlvErr` (issue 1208).
            let rleft = self.rleft.get();
            let refusing = Bit::from(rleft != 0);
            let take_read = qoff & q.read & bus.r.ready() & !held & !refusing;
            let take_write = qoff & !q.read & !held;
            let _ = bus.req.recv_if(take_read | take_write);
            let burst = Bit::from(q.len != 0);
            let more = refusing & bus.r.ready();
            let wh = bus.w.head();
            let wlast = wh.last;
            let wgo =
                held & bus.w.peek().is_some() & (bus.ans.ready() | !wlast);
            let _ = bus.w.recv_if(wgo);
            let pburst = self.pburst.get();
            // The word a request selects in the map; the map answers zero
            // for a word it does not name, and no write enable is set for
            // one (issue 681).
            let sel = sel_of(q.addr);
            let msip = clint_msip_pack(self.msip.get());
            let msip1 = clint_msip1_pack(self.msip1.get());
            let (cmp_lo, cmp_hi) =
                (mtimecmp.slice::<0, 32>(), mtimecmp.slice::<32, 32>());
            let (cmp1_lo, cmp1_hi) =
                (mtimecmp1.slice::<0, 32>(), mtimecmp1.slice::<32, 32>());
            let (time_lo, time_hi) =
                (mtime.slice::<0, 32>(), mtime.slice::<32, 32>());
            let (entry, arg) = (self.mbox_entry.get(), self.mbox_arg.get());
            let word = clint_read(
                sel, msip, msip1, cmp_lo, cmp_hi, cmp1_lo, cmp1_hi, time_lo,
                time_hi, entry, arg,
            );
            // The word a write's beat merges into, chosen by the enables
            // held since its request: at most one is set, and none for a
            // word the map does not name, which merges into zero and is
            // written nowhere.
            let pwe = self.pwe.get();
            let old = clint_read_we(
                pwe, msip, msip1, cmp_lo, cmp_hi, cmp1_lo, cmp1_hi, time_lo,
                time_hi, entry, arg,
            );
            let we = mux(wgo & !pburst, pwe, U::<10>::from(0u8));
            // A write puts the lanes its strobe covers into the word.
            let wdata = wh.data;
            let strb = wh.strb;
            let merged =
                mux(strb.bit(3), wdata.slice::<24, 8>(), old.slice::<24, 8>())
                    .concat::<_, 16>(mux(
                        strb.bit(2),
                        wdata.slice::<16, 8>(),
                        old.slice::<16, 8>(),
                    ))
                    .concat::<_, 24>(mux(
                        strb.bit(1),
                        wdata.slice::<8, 8>(),
                        old.slice::<8, 8>(),
                    ))
                    .concat::<_, 32>(mux(
                        strb.bit(0),
                        wdata.slice::<0, 8>(),
                        old.slice::<0, 8>(),
                    ));
            self.mtime.set(mux(rst, U::<64>::from(0u32), mtime + 1));
            with!(self <= {
                take_write ? {
                    pend: U::<1>::from(1u8),
                    pwe: clint_we(Bit::One, sel),
                    pid: q.id,
                    pburst: burst,
                },
                wgo & wlast ? pend: U::<1>::from(0u8),
                take_read & burst ? { rleft: q.len, rid: q.id },
                more ? rleft: rleft - 1,
                we.bit(0) ? msip: clint_msip_msip(merged),
                we.bit(1) ? msip1: clint_msip1_msip1(merged),
                we.bit(2) ? mtimecmp: mtimecmp
                    .slice::<32, 32>()
                    .concat::<_, 64>(merged),
                we.bit(3) ? mtimecmp: merged
                    .concat::<_, 64>(mtimecmp.slice::<0, 32>()),
                we.bit(4) ? mtimecmp1: mtimecmp1
                    .slice::<32, 32>()
                    .concat::<_, 64>(merged),
                we.bit(5) ? mtimecmp1: merged
                    .concat::<_, 64>(mtimecmp1.slice::<0, 32>()),
                we.bit(6) ?
                    mtime: mtime.slice::<32, 32>().concat::<_, 64>(merged),
                we.bit(7) ?
                    mtime: merged.concat::<_, 64>(mtime.slice::<0, 32>()),
                we.bit(8) ? mbox_entry: merged,
                we.bit(9) ? mbox_arg: merged,
                // The compare goes to all ones with the count to zero:
                // a compare left by the previous program would fire from
                // nowhere once the count reached it, and a compare of
                // zero would fire at once (issue 419).
                rst ? mtimecmp: U::<64>::from(u64::MAX),
                rst ? mtimecmp1: U::<64>::from(u64::MAX),
                // The reset empties the bus's channels, so the beat of a
                // write taken before it never comes, and nobody waits for
                // the rest of a refused read (issue 2289).
                rst ? { pend: U::<1>::from(0u8), rleft: U::<8>::from(0u8) },
            });
            // A read's first beat as it is taken, or a refused burst's
            // next: never both, since a burst being refused takes no
            // read.
            let single = take_read & !burst;
            if (take_read | more).to_bool() {
                bus.r.send(R {
                    id: mux(take_read, q.id, self.rid.get()),
                    data: mux(single, word, U::<32>::from(0u8)),
                    resp: mux(single, Resp::Okay, Resp::SlvErr),
                    last: mux(take_read, !burst, Bit::from(rleft == 1)),
                });
            }
            if (wgo & wlast).to_bool() {
                bus.ans.send(Answer {
                    id: self.pid.get(),
                    resp: mux(pburst, Resp::SlvErr, Resp::Okay),
                });
            }
            self.pending.set(mtime >= mtimecmp);
            self.pending1.set(mtime >= mtimecmp1);
            tirq.set(self.pending);
            tirq1.set(self.pending1);
            // The software line is the register itself: a program
            // raises it and clears it, and nothing else touches it.
            sirq.set(self.msip.get());
            sirq1.set(self.msip1.get());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Timer;
    use txhdl::comp::{chan, set_reset, signal, DefaultClock, Running, Unit};
    use txhdl::types::{Bit, U};
    use txhdl_parts::bus::axi::{PerPort, PerReq, Resp, W};

    /// Write `data` at `off` in the timer's window, then read `off`:
    /// what the read answered, and `msip` after both.
    fn write_then_read(off: u32, data: u32) -> (u32, bool) {
        let (got, msip, _) = write_then_read_both(off, data);
        (got, msip)
    }

    /// The same, with hart 1's `msip` too.
    fn write_then_read_both(off: u32, data: u32) -> (u32, bool, bool) {
        let mut t = Timer::<2>::default();
        let (msip, msip1) = (t.msip, t.msip1);
        let (req_tx, req) = chan::<PerReq![ADDR = 32, ID = 2], DefaultClock>();
        let (w_tx, w) = chan();
        let (ans, ans_rx) = chan();
        let (r, r_rx) = chan();
        let (_rst_out, rst) = signal::<Bit, DefaultClock>();
        let (tirq, _tirq) = signal::<Bit, DefaultClock>();
        let (sirq, _sirq) = signal::<Bit, DefaultClock>();
        let (time, _time) = signal::<U<64>, DefaultClock>();
        let (tirq1, _tirq1) = signal::<Bit, DefaultClock>();
        let (sirq1, _sirq1) = signal::<Bit, DefaultClock>();
        let port = PerPort { req, w, ans, r };
        let mut sim =
            Running::new(t.run(port, (rst, tirq, sirq, time, tirq1, sirq1)));
        let at = U::<32>::from(0x0200_0000 + off);
        let req_at = |read| PerReq {
            read,
            id: U::from(1u8),
            addr: at,
            size: U::from(2u8),
            ..PerReq::default()
        };
        req_tx.send(req_at(Bit::Zero));
        w_tx.send(W {
            data: U::from(data),
            strb: U::from(0xfu8),
            last: Bit::One,
        });
        for _ in 0..4 {
            sim.cycle();
            let _ = ans_rx.recv();
        }
        req_tx.send(req_at(Bit::One));
        let mut got = None;
        for _ in 0..4 {
            sim.cycle();
            if let Some(beat) = r_rx.recv() {
                got = Some(beat.data.raw() as u32);
            }
        }
        (
            got.expect("the read was answered"),
            msip.get().to_bool(),
            msip1.get().to_bool(),
        )
    }

    /// `msip` itself: written one, it reads one and is set. This is
    /// what shows the bench reaches the register at all.
    #[test]
    fn a_write_of_one_to_msip_raises_it() {
        assert_eq!(write_then_read(0x0000, 1), (1, true));
    }

    /// A word of the window that names nothing reads zero and takes a
    /// write nobody sees, as the reference model has it; it used to be
    /// taken as `msip`, so a stray store raised the software interrupt
    /// (issue 681).
    #[test]
    fn a_write_to_an_unused_offset_leaves_msip_alone() {
        assert_eq!(write_then_read(0x0008, 1), (0, false));
    }

    /// Hart 1's words (issue 1408): its `msip` at `0x0004` raises its line
    /// and not hart 0's; its compare at `0x4008` and the mailbox's two
    /// words at `0xc000` read back what was written.
    #[test]
    fn hart_ones_words_and_the_mailbox() {
        assert_eq!(write_then_read_both(0x0004, 1), (1, false, true));
        assert_eq!(write_then_read_both(0x0000, 1), (1, true, false));
        for (off, v) in [
            (0x4008, 0x1234_5678),
            (0x400c, 0x9abc_def0),
            (0xc000, 0x4000_0000),
            (0xc004, 0x0000_002a),
        ] {
            assert_eq!(write_then_read_both(off, v), (v, false, false));
        }
    }

    /// What the timer is in the middle of when a reset comes.
    #[derive(Clone, Copy, Debug)]
    enum Before {
        /// A write of hart 0's compare, its beat two steps after its address.
        Write,
        /// A write burst of two beats, two steps apart, which is refused.
        WriteBurst,
        /// A read burst of four beats, which is refused beat by beat.
        ReadBurst,
    }

    /// What the timer answers after a reset that begins at step `from` and
    /// lasts `len` steps: each answer's identifier, and a read's word if it
    /// was not refused. After the reset the timer gets a read of the count as
    /// 2, a read of the compare as 1, a write of it as 3 and a read as 0.
    fn after_a_reset(
        before: Before,
        from: usize,
        len: usize,
    ) -> Vec<(u8, Option<u32>)> {
        const COMPARE: u32 = 0x0200_4000;
        const COUNT: u32 = 0x0200_bff8;
        let mut t = Timer::<2>::default();
        let (req_tx, req) = chan::<PerReq![ADDR = 32, ID = 2], DefaultClock>();
        let (w_tx, w) = chan();
        let (ans, ans_rx) = chan();
        let (r, r_rx) = chan();
        let (rst_out, rst) = signal::<Bit, DefaultClock>();
        let (tirq, _tirq) = signal::<Bit, DefaultClock>();
        let (sirq, _sirq) = signal::<Bit, DefaultClock>();
        let (time, _time) = signal::<U<64>, DefaultClock>();
        let (tirq1, _tirq1) = signal::<Bit, DefaultClock>();
        let (sirq1, _sirq1) = signal::<Bit, DefaultClock>();
        let port = PerPort { req, w, ans, r };
        let mut sim =
            Running::new(t.run(port, (rst, tirq, sirq, time, tirq1, sirq1)));
        let ask = |read, id: u8, addr: u32, len: u8| PerReq {
            read: Bit::from_bool(read),
            id: U::from(id),
            addr: U::from(addr),
            len: U::from(len),
            size: U::from(2u8),
            ..PerReq::default()
        };
        let beat = |data: u32, last| W {
            data: U::from(data),
            strb: U::from(0xfu8),
            last: Bit::from_bool(last),
        };
        for step in 0..from {
            match (before, step) {
                (Before::Write, 2) => req_tx.send(ask(false, 1, COMPARE, 0)),
                (Before::Write, 4) => w_tx.send(beat(5, true)),
                (Before::WriteBurst, 2) => {
                    req_tx.send(ask(false, 1, COMPARE, 1))
                }
                (Before::WriteBurst, 4) => w_tx.send(beat(5, false)),
                (Before::WriteBurst, 6) => w_tx.send(beat(6, true)),
                (Before::ReadBurst, 2) => req_tx.send(ask(true, 1, COUNT, 3)),
                _ => {}
            }
            sim.cycle();
            let _ = (ans_rx.recv(), r_rx.recv());
        }
        // The line and the run's own reset, which empties the channels, as
        // the one line does in the netlist. The run's is this thread's alone.
        rst_out.set(Bit::One);
        set_reset(true);
        for _ in 0..len {
            sim.cycle();
        }
        rst_out.set(Bit::Zero);
        set_reset(false);
        let mut got = Vec::new();
        for step in 0..50 {
            match step {
                10 => req_tx.send(ask(true, 2, COUNT, 0)),
                20 => req_tx.send(ask(true, 1, COMPARE, 0)),
                30 => {
                    req_tx.send(ask(false, 3, COMPARE, 0));
                    w_tx.send(beat(7, true));
                }
                40 => req_tx.send(ask(true, 0, COMPARE, 0)),
                _ => {}
            }
            sim.cycle();
            if let Some(a) = ans_rx.recv() {
                assert!(a.resp == Resp::Okay, "the write was refused");
                got.push((a.id.raw() as u8, None));
            }
            if let Some(b) = r_rx.recv() {
                let word = (b.resp == Resp::Okay).then(|| b.data.raw() as u32);
                got.push((b.id.raw() as u8, word));
            }
        }
        got
    }

    /// A reset leaves nothing waiting in the timer, wherever it meets a
    /// write or a refused burst, and however long it is (issue 2289): a
    /// write that waited for its beat waited for ever, and no read was
    /// taken after it.
    #[test]
    fn a_reset_leaves_nothing_waiting() {
        for before in [Before::Write, Before::WriteBurst, Before::ReadBurst] {
            for len in [1, 2, 1000] {
                for from in 0..12 {
                    let got = after_a_reset(before, from, len);
                    // The count began again, and the compare is all ones.
                    assert!(
                        matches!(
                            got[..],
                            [
                                (2, Some(0..20)),
                                (1, Some(u32::MAX)),
                                (3, None),
                                (0, Some(7))
                            ]
                        ),
                        "{before:?}, {len} steps from {from}: {got:?}"
                    );
                }
            }
        }
    }
}
