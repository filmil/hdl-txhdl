// SPDX-License-Identifier: Apache-2.0
//! What one LED tells a phone about a FireSim build on the AX7A200B, when
//! the Ethernet says nothing (issue 2258).
//!
//! [`BoardLed`] sends one frame of eight bytes again and again on LED 4, as
//! `//tools/ledcam` reads it:
//!
//! | byte | what it holds |
//! |---|---|
//! | 0 | bits 3 to 0: the version of this table, 1; bits 7 to 4: the design, 1 GCD, 2 the counter, 3 Rocket, 4 Vreteno |
//! | 1, 2 | the build, 16 bits of a hash of its sources, the low byte first |
//! | 3 | how far, a bit each, from bit 0: the board's clock is locked; the PHY's clock is locked; the link is up, always 0 for now; the memory's clock is locked; the memory is calibrated; the simulator is out of reset; a good frame has come; an answer has gone |
//! | 4 | what has waited for a second or longer, from bit 0: a control write, a control read, a stream write, a stream read, a memory write, a memory read; bit 6 is kept for the simulated clock and 0 for now; bit 7 is 0 |
//! | 5 | bits 3 to 0: the first error since the load, below; bits 7 to 4: the runs since the load, that is how often the simulator came out of reset |
//! | 6 | frames dropped, bits 3 to 0 for want of room and bits 7 to 4 for a bad check: the most that the receiver counted from one of its resets to the next, not a sum over them |
//! | 7 | bits 3 to 0: how often the PHY's clock was lost since the load; bits 7 to 4 are 0 |
//!
//! Every count of four bits stops at 15. The errors:
//!
//! | code | error |
//! |---|---|
//! | 0 | none |
//! | 1 | the board's clock was lost |
//! | 2 | the PHY's clock was lost after a good frame had come |
//! | 3 | the memory was not calibrated for five seconds |
//! | 4 to 9 | an access waited for a second, in the order of byte 4 |
//! | 10 | an answer on a bus said failed |
//!
//! The first error stays until the next load, so a second run does not hide
//! it. A frame that was lost or damaged is no error, since the driver sends
//! again; it is counted. Nor is a PHY's clock that comes and goes while the
//! cable's link is made: before the first good frame byte 7 counts it, and the
//! one place for an error stays free for what comes later.
//!
//! All of it runs on the board's own 200 MHz, before any clock block, so it
//! goes on when every other clock has stopped. What comes from another clock
//! goes through two flip-flops, and nothing goes back.
use txhdl::comp::{chan, mux, Clock, DefaultClock, In, Out, Reg, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Trace};
use txhdl_parts::eth::ungray16;
use txhdl_parts::ledcam::one::CamOne;

/// The version of the table above.
pub const VERSION: u32 = 1;

/// The bits of [`BoardStatus`]'s `sig`, by number.
pub mod sig {
    /// The board's clock block is locked.
    pub const LOCKED: usize = 0;
    /// The PHY's clock block is locked.
    pub const PHY: usize = 1;
    /// The memory's clock block is locked.
    pub const MEM_CLOCK: usize = 2;
    /// The memory is calibrated.
    pub const CALIB: usize = 3;
    /// The simulator is out of reset.
    pub const RUN: usize = 4;
    /// A byte of a good frame is taken.
    pub const FRAME: usize = 5;
    /// An answer is sent.
    pub const ANSWER: usize = 6;
    /// The first of the six accesses that may wait: a control write, a
    /// control read, a stream write, a stream read, a memory write, a memory
    /// read.
    pub const OPEN: usize = 7;
    /// An answer on a bus said failed.
    pub const FAILED: usize = 13;
    /// The design has a memory. It does not change.
    pub const HAS_MEM: usize = 14;
}

// begin{watch}
/// Watches one bus, on the bus's clock: whether a write or a read is open.
///
/// `w_open` is up from the offer of a write until every write has its answer,
/// and down for one cycle at each answer, so an access that goes on being
/// open means that no answer comes. `r_open` is the same for reads, with the
/// last beat of an answer. `failed` is up from the first answer that says
/// failed until the bus is reset.
///
/// It looks at the address of an access and not at a write's data, so data
/// that is offered without an address is not seen to wait. The bus's clock has
/// to be slower than the one that samples the outputs, or that one could miss
/// the one cycle at an answer.
#[derive(Trace, Default)]
pub struct BusWatch {
    /// Writes taken and not answered.
    pub writes: Reg<U<8>>,
    /// Reads taken and not answered.
    pub reads: Reg<U<8>>,
    /// The three outputs, from registers, since another clock samples them.
    pub w_up: Reg<Bit>,
    /// The same for reads.
    pub r_up: Reg<Bit>,
    /// The same for a failed answer.
    pub bad: Reg<Bit>,
}

#[lower]
impl Unit for BusWatch {
    async fn run(
        &mut self,
        (
            aw_valid,
            aw_ready,
            b_valid,
            b_ready,
            b_resp,
            ar_valid,
            ar_ready,
            r_valid,
            r_ready,
            r_last,
            r_resp,
        ): (
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<U<2>>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<U<2>>,
        ),
        (w_open, r_open, failed): (Out<Bit>, Out<Bit>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            let writes = self.writes.get();
            let reads = self.reads.get();
            let aw = aw_valid.get() & aw_ready.get();
            let b = b_valid.get() & b_ready.get();
            let ar = ar_valid.get() & ar_ready.get();
            let beat = r_valid.get() & r_ready.get();
            let r = beat & r_last.get();
            // A response of 2 or 3 is an error.
            let refused =
                (b & b_resp.get().bit(1)) | (beat & r_resp.get().bit(1));
            with!(self <= {
                aw & !b ? writes: writes + 1,
                b & !aw & (writes != 0) ? writes: writes - 1,
                ar & !r ? reads: reads + 1,
                r & !ar & (reads != 0) ? reads: reads - 1,
                w_up: (aw_valid.get() | (writes != 0)) & !b,
                r_up: (ar_valid.get() | (reads != 0)) & !r,
                refused ? bad: Bit::One,
            });
            w_open.set(self.w_up.get());
            r_open.set(self.r_up.get());
            failed.set(self.bad.get());
        }
    }
}
// end{watch}

/// A count of four bits that stops at 15.
#[lower]
fn up15(n: U<4>) -> U<4> {
    mux(n == 15, n, n + 1)
}

/// A count of 16 bits as one of four that stops at 15.
#[lower]
fn low15(n: U<16>) -> U<4> {
    mux(
        n > U::<16>::from(15u8),
        U::<4>::from(15u8),
        n.slice::<0, 4>(),
    )
}

/// How many ticks an access may wait. The first may be a short one, so 16 of
/// them have gone by at the 17th.
pub const WAIT_TICKS: u32 = 17;
/// How many ticks the memory may take: five seconds of them, and one.
pub const MEM_TICKS: u32 = 81;

// begin{status}
/// The state of the build, and the bytes that tell it, on a clock of its own.
///
/// `TICK` is a sixteenth of a second in cycles. In: `id`, bytes 0 to 2 of the
/// frame; `sig`, the signals that [`sig`] names, from any clock; and `counts`,
/// two of the receiver's counts of dropped frames in Gray code, 16 bits each:
/// for want of room in the high half, for a bad check in the low one. Out: the
/// bytes, eight for each frame, as the state was when the first of them
/// was offered.
#[derive(Trace, Default)]
pub struct BoardStatus<const TICK: usize> {
    /// The signals, caught on this clock.
    #[async_reg]
    pub sig_a: Reg<U<15>>,
    /// The same, settled.
    #[async_reg]
    pub sig_b: Reg<U<15>>,
    /// The same, a cycle before.
    pub was: Reg<U<15>>,
    /// The counts, caught on this clock. A count steps at most once in a
    /// frame, so one bit of it changes at a time.
    #[async_reg]
    pub counts_a: Reg<U<32>>,
    /// The same, settled.
    #[async_reg]
    pub counts_b: Reg<U<32>>,
    /// The same, a cycle before. The receiver's reset clears its counts, and
    /// then many bits change at once and one sample may be any mixture of the
    /// two. So a count is taken only from two samples that are equal. A
    /// mixture shows in one sample only, as `board_led.xdc` holds the bits to
    /// less than a cycle of each other.
    pub counts_c: Reg<U<32>>,
    /// Cycles into the tick.
    pub cycle: Reg<U<32>>,
    /// Ticks that a control write has waited.
    pub wait0: Reg<U<5>>,
    /// The same for a control read.
    pub wait1: Reg<U<5>>,
    /// The same for a stream write.
    pub wait2: Reg<U<5>>,
    /// The same for a stream read.
    pub wait3: Reg<U<5>>,
    /// The same for a memory write.
    pub wait4: Reg<U<5>>,
    /// The same for a memory read.
    pub wait5: Reg<U<5>>,
    /// Ticks that the memory has not been calibrated.
    pub no_mem: Reg<U<7>>,
    /// The first error.
    pub error: Reg<U<4>>,
    /// Runs since the load.
    pub runs: Reg<U<4>>,
    /// How often the PHY's clock was lost.
    pub lost: Reg<U<4>>,
    /// A good frame has come.
    pub heard: Reg<Bit>,
    /// An answer has gone.
    pub spoke: Reg<Bit>,
    /// Frames dropped for want of room. It keeps 15 when the receiver's own
    /// count goes round.
    pub room: Reg<U<4>>,
    /// Frames dropped for a bad check, the same way.
    pub check: Reg<U<4>>,
    /// The bytes of the frame that are still to go, the next one lowest.
    pub frame: Reg<U<64>>,
    /// How many they are.
    pub left: Reg<U<4>>,
}

/// The ticks that an access has waited, one tick on.
#[lower]
fn waited(open: Bit, tick: Bit, n: U<5>) -> U<5> {
    let more = tick & (n != WAIT_TICKS);
    mux(open, mux(more, n + 1, n), U::<5>::from(0u8))
}

#[lower]
impl<const TICK: usize> Unit for BoardStatus<TICK> {
    async fn run(
        &mut self,
        (id, sig, counts): (In<U<24>>, In<U<15>>, In<U<32>>),
        bytes: Tx<U<8>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let now = self.sig_b.get();
            let was = self.was.get();
            let seen = self.counts_b.get();
            let cycle = self.cycle.get();
            let tick = Bit::from(cycle == U::<32>::from((TICK - 1) as u32));
            // The accesses that wait.
            let n0 = waited(now.bit(7), tick, self.wait0.get());
            let n1 = waited(now.bit(8), tick, self.wait1.get());
            let n2 = waited(now.bit(9), tick, self.wait2.get());
            let n3 = waited(now.bit(10), tick, self.wait3.get());
            let n4 = waited(now.bit(11), tick, self.wait4.get());
            let n5 = waited(now.bit(12), tick, self.wait5.get());
            let long0 = self.wait0.get() == WAIT_TICKS;
            let long1 = self.wait1.get() == WAIT_TICKS;
            let long2 = self.wait2.get() == WAIT_TICKS;
            let long3 = self.wait3.get() == WAIT_TICKS;
            let long4 = self.wait4.get() == WAIT_TICKS;
            let long5 = self.wait5.get() == WAIT_TICKS;
            // The memory, once the board's clock runs.
            let no_mem = self.no_mem.get();
            let mem_due = now.bit(14) & now.bit(0) & !now.bit(3);
            let mem_late = no_mem == MEM_TICKS;
            // The first error, the lowest code if two come at once.
            let phy_lost = was.bit(1) & !now.bit(1);
            let cut = phy_lost & self.heard.get();
            let code = mux(
                was.bit(0) & !now.bit(0),
                U::<4>::from(1u8),
                mux(
                    cut,
                    U::<4>::from(2u8),
                    mux(
                        mem_late,
                        U::<4>::from(3u8),
                        mux(
                            long0,
                            U::<4>::from(4u8),
                            mux(
                                long1,
                                U::<4>::from(5u8),
                                mux(
                                    long2,
                                    U::<4>::from(6u8),
                                    mux(
                                        long3,
                                        U::<4>::from(7u8),
                                        mux(
                                            long4,
                                            U::<4>::from(8u8),
                                            mux(
                                                long5,
                                                U::<4>::from(9u8),
                                                mux(
                                                    now.bit(13),
                                                    U::<4>::from(10u8),
                                                    U::<4>::from(0u8),
                                                ),
                                            ),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            );
            let room = low15(ungray16(seen.slice::<16, 16>()));
            let check = low15(ungray16(seen.slice::<0, 16>()));
            let steady = seen == self.counts_c.get();
            // The bytes, the first lowest. The signals are those of a cycle
            // before, as the registers beside them have not seen this one.
            let far = was.slice::<0, 2>().zext::<8>()
                | (was.slice::<2, 3>().zext::<8>() << 3u32)
                | (self.heard.get().zext::<8>() << 6u32)
                | (self.spoke.get().zext::<8>() << 7u32);
            let waits = Bit::from(long0).zext::<8>()
                | (Bit::from(long1).zext::<8>() << 1u32)
                | (Bit::from(long2).zext::<8>() << 2u32)
                | (Bit::from(long3).zext::<8>() << 3u32)
                | (Bit::from(long4).zext::<8>() << 4u32)
                | (Bit::from(long5).zext::<8>() << 5u32);
            let run = self.runs.get().concat::<4, 8>(self.error.get());
            let drops = self.check.get().concat::<4, 8>(self.room.get());
            let state = self
                .lost
                .get()
                .zext::<8>()
                .concat::<8, 16>(drops)
                .concat::<8, 24>(run)
                .concat::<8, 32>(waits)
                .concat::<8, 40>(far)
                .concat::<24, 64>(id.get());
            let left = self.left.get();
            let none = left == 0;
            let send = !none & bytes.ready();
            with!(self <= {
                sig_a: sig.get(),
                sig_b: self.sig_a.get(),
                was: now,
                counts_a: counts.get(),
                counts_b: self.counts_a.get(),
                counts_c: seen,
                cycle: mux(tick, U::<32>::from(0u32), cycle + 1),
                wait0: n0,
                wait1: n1,
                wait2: n2,
                wait3: n3,
                wait4: n4,
                wait5: n5,
                !mem_due ? no_mem: 0,
                mem_due & tick & !mem_late ? no_mem: no_mem + 1,
                self.error == 0 ? error: code,
                !was.bit(4) & now.bit(4) ? runs: up15(self.runs.get()),
                phy_lost ? lost: up15(self.lost.get()),
                now.bit(5) ? heard: Bit::One,
                now.bit(6) ? spoke: Bit::One,
                steady & (room > self.room.get()) ? room: room,
                steady & (check > self.check.get()) ? check: check,
                none ? { frame: state, left: 8 },
                send ? { frame: self.frame.get() >> 8u32, left: left - 1 },
            });
            if send.to_bool() {
                bytes.send(self.frame.get().slice::<0, 8>());
            }
        }
    }
}
// end{status}

/// The bytes of a frame, which is as many as the line takes for one.
pub const BYTES: usize = 8;
/// Symbols from one calibration to the next: 20 seconds.
pub const EVERY: usize = 300;
/// Symbols that a short frame would wait. No frame here is short, as the
/// bytes come much faster than a line takes them.
pub const PATIENCE: usize = 40;
/// The board lights an LED with a low pin.
pub const POL: usize = 0b1111;

// begin{led}
/// The board's four LEDs: the line on LED 4, and the design's own values on
/// the other three, one for lit, but for the calibration's pattern.
///
/// `TICK` is a sixteenth of a second in cycles, and `SYM` a symbol, a
/// fifteenth of a second.
#[derive(Trace, Default)]
pub struct BoardLed<const TICK: usize, const SYM: usize> {
    /// The state and its bytes.
    pub status: BoardStatus<TICK>,
    /// The line and the pins.
    pub cam: CamOne<SYM, BYTES, PATIENCE, EVERY, POL>,
}

#[lower]
impl<const TICK: usize, const SYM: usize> Unit for BoardLed<TICK, SYM> {
    async fn run(
        &mut self,
        (id, sig, counts, own): (In<U<24>>, In<U<15>>, In<U<32>>, In<U<4>>),
        pins: Out<U<4>>,
    ) {
        let (bytes_out, bytes) = chan::<U<8>, DefaultClock>();
        join!(
            self.status.run((id, sig, counts), bytes_out),
            self.cam.run((bytes, own), pins),
        )
        .await;
    }
}
// end{led}

#[cfg(test)]
mod tests {
    use super::sig::*;
    use super::*;
    use txhdl::comp::{signal, Running};
    use txhdl_parts::ledcam::read::{Deframer, Event};
    use txhdl_parts::ledcam::{CAL_EACH, CAL_LEN, CAL_OFF, CAL_ON};

    /// A tick in these tests, in cycles.
    const TICK: usize = 8;
    /// A second in them.
    const SECOND: usize = 16 * TICK;
    const ID: u32 = 0xbeef31;

    fn gray(n: u16) -> u64 {
        (n ^ (n >> 1)) as u64
    }

    /// Bits of `sig`, set.
    fn up(bits: &[usize]) -> u32 {
        bits.iter().fold(0, |s, b| s | 1 << b)
    }

    /// A build that runs well.
    fn well() -> u32 {
        up(&[LOCKED, PHY, MEM_CLOCK, CALIB, RUN, HAS_MEM])
    }

    /// Runs the unit for `cycles` with what `at` gives for each cycle, the
    /// signals and the receiver's counts for room and for a bad check, and
    /// returns the last whole frame, whose state is at most 20 cycles old.
    fn last_frame(
        cycles: usize,
        at: impl Fn(usize) -> (u32, u16, u16),
    ) -> [u8; 8] {
        last_frame_of(cycles, |c| {
            let (s, room, check) = at(c);
            (s, (gray(room) << 16) | gray(check))
        })
    }

    /// The same, with the counts' 32 bits as they are on the wire.
    fn last_frame_of(
        cycles: usize,
        at: impl Fn(usize) -> (u32, u64),
    ) -> [u8; 8] {
        let (id_o, id) = signal::<U<24>, DefaultClock>();
        let (sig_o, sig) = signal::<U<15>, DefaultClock>();
        let (counts_o, counts) = signal::<U<32>, DefaultClock>();
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let mut status = BoardStatus::<TICK>::default();
        let mut sim = Running::new(status.run((id, sig, counts), tx));
        id_o.set(U::from(ID));
        let mut got = Vec::new();
        for c in 0..cycles {
            let (s, wire) = at(c);
            sig_o.set(U::from(s));
            counts_o.set(U::from(wire));
            sim.cycle();
            got.extend(rx.recv().map(|b| b.raw() as u8));
        }
        let whole = got.len() / 8 * 8;
        got[whole - 8..whole].try_into().expect("eight bytes")
    }

    /// Bytes 3 to 7 of a frame: how far, what waits, the first error and the
    /// runs, the drops, and the PHY's clock.
    fn state(f: [u8; 8]) -> (u8, u8, (u8, u8), (u8, u8), u8) {
        assert_eq!(f[..3], [0x31, 0xef, 0xbe], "the design and the build");
        (
            f[3],
            f[4],
            (f[5] & 15, f[5] >> 4),
            (f[6] & 15, f[6] >> 4),
            f[7],
        )
    }

    /// Nothing locked, nothing there: the line speaks all the same.
    #[test]
    fn a_dead_board_says_so() {
        let f = last_frame(200, |_| (0, 0, 0));
        assert_eq!(state(f), (0, 0, (0, 0), (0, 0), 0));
    }

    /// Each step of the start has its bit, and stays when it was a pulse.
    #[test]
    fn how_far_the_start_got() {
        for (bit, want) in [
            (LOCKED, 0x01),
            (PHY, 0x02),
            (MEM_CLOCK, 0x08),
            (CALIB, 0x10),
            (RUN, 0x20),
        ] {
            let f = last_frame(100, |_| (up(&[bit]), 0, 0));
            assert_eq!(state(f).0, want, "signal {bit}");
        }
        for (bit, want) in [(FRAME, 0x40), (ANSWER, 0x80)] {
            let f = last_frame(200, |c| (up(&[bit]) * (c == 20) as u32, 0, 0));
            assert_eq!(state(f).0, want, "signal {bit}, once");
        }
        let f = last_frame(8 * SECOND, |c| {
            (well() | (up(&[FRAME, ANSWER]) * (c == 9) as u32), 0, 0)
        });
        assert_eq!(state(f), (0xfb, 0, (0, 1), (0, 0), 0), "all is well");
    }

    /// An access that stays open for a second is told, and is the first
    /// error; one that gets answers is not, however long the bus is busy; and
    /// when the answer comes at last, the access waits no more but the error
    /// stays.
    #[test]
    fn an_access_with_no_answer() {
        for k in 0..6 {
            let open = up(&[OPEN + k]);
            let code = 4 + k as u8;
            // Just under a second is no wait yet.
            let f = last_frame(40 + SECOND - 8, |c| {
                (well() | if c >= 40 { open } else { 0 }, 0, 0)
            });
            assert_eq!(state(f), (0x3b, 0, (0, 1), (0, 0), 0), "access {k}");
            let f = last_frame(40 + 2 * SECOND, |c| {
                (well() | if c >= 40 { open } else { 0 }, 0, 0)
            });
            assert_eq!(state(f), (0x3b, 1 << k, (code, 1), (0, 0), 0));
            // An answer every half second.
            let f = last_frame(6 * SECOND, |c| {
                let on = c % (SECOND / 2) != 0;
                (well() | if on { open } else { 0 }, 0, 0)
            });
            assert_eq!(state(f), (0x3b, 0, (0, 1), (0, 0), 0), "answered");
            let f = last_frame(4 * SECOND, |c| {
                let on = c < 2 * SECOND;
                (well() | if on { open } else { 0 }, 0, 0)
            });
            assert_eq!(state(f), (0x3b, 0, (code, 1), (0, 0), 0), "at last");
        }
    }

    /// The first error stays when another comes, over a new run too, and the
    /// runs are counted up to 15.
    #[test]
    fn the_first_error_stays() {
        let f = last_frame(12 * SECOND, |c| {
            let mut s = well();
            // After a good frame the PHY's clock goes and comes back, and
            // then a read waits.
            if c == 50 {
                s |= up(&[FRAME]);
            }
            if (100..150).contains(&c) {
                s &= !up(&[PHY]);
            }
            if c > SECOND * 8 {
                s |= up(&[OPEN + 1]);
            }
            // Three runs.
            if c == 300 || c == 400 {
                s &= !up(&[RUN]);
            }
            (s, 0, 0)
        });
        assert_eq!(state(f), (0x7b, 2, (2, 3), (0, 0), 1));
        let f = last_frame(2000, |c| {
            let on = c / 20 % 2 == 0;
            let frame = up(&[FRAME]) * (c == 25) as u32;
            ((well() & !(up(&[RUN, PHY]) * on as u32)) | frame, 0, 0)
        });
        let (_, _, (error, runs), _, lost) = state(f);
        assert_eq!((error, runs, lost), (2, 15, 15), "the counts stop");
    }

    /// While the cable's link is made the PHY's clock may come and go. Before
    /// the first good frame that is counted and is no error, so a hang that
    /// comes later is still the first one.
    #[test]
    fn a_link_that_is_made_is_no_error() {
        let f = last_frame(12 * SECOND, |c| {
            let mut s = well();
            if (100..150).contains(&c) || (200..220).contains(&c) {
                s &= !up(&[PHY]);
            }
            if c == 300 {
                s |= up(&[FRAME]);
            }
            if c > SECOND * 8 {
                s |= up(&[OPEN]);
            }
            (s, 0, 0)
        });
        assert_eq!(state(f), (0x7b, 1, (4, 1), (0, 0), 2));
    }

    /// The other errors: the board's clock lost, a memory that does not come
    /// up in five seconds, and an answer that says failed. A design without a
    /// memory has no such error.
    #[test]
    fn the_other_errors() {
        let error = |f| state(f).2 .0;
        let f = last_frame(300, |c| {
            (well() & !(up(&[LOCKED]) * (c == 100) as u32), 0, 0)
        });
        assert_eq!(error(f), 1);
        let f = last_frame(300, |c| {
            (well() | (up(&[FAILED]) * (c == 100) as u32), 0, 0)
        });
        assert_eq!(error(f), 10);
        let start = up(&[LOCKED, PHY, MEM_CLOCK, HAS_MEM]);
        let f = last_frame(5 * SECOND - 20, |_| (start, 0, 0));
        assert_eq!(error(f), 0, "not yet");
        let f = last_frame(6 * SECOND, |_| (start, 0, 0));
        assert_eq!(error(f), 3);
        let f = last_frame(6 * SECOND, |_| (start & !up(&[HAS_MEM]), 0, 0));
        assert_eq!(error(f), 0, "no memory to wait for");
    }

    /// The receiver's counts, up to 15, and still 15 when they go round.
    #[test]
    fn the_frames_dropped() {
        let f = last_frame(200, |c| {
            (well(), (c / 20).min(7) as u16, (c / 20).min(3) as u16)
        });
        assert_eq!(state(f).3, (7, 3));
        let f = last_frame(400, |c| {
            // Past 65535 and up to 3, which reads as a small count again.
            (well(), 0xfff0u16.wrapping_add((c / 20) as u16), 0)
        });
        assert_eq!(state(f).3, (15, 0));
    }

    /// The receiver's reset takes a count from 5 to 0 at once, 0111 to 0000 in
    /// Gray code, and one sample catches 0100 between them, which is 7. That
    /// count never was, so it is not kept.
    #[test]
    fn a_mixture_at_the_receivers_reset_is_not_a_count() {
        for at in [16, 0] {
            let f = last_frame_of(600, |c| {
                let wire: u64 = match c {
                    0..300 => 0b0111,
                    300 => 0b0100,
                    _ => 0,
                };
                (well(), wire << at)
            });
            let want = if at == 16 { (5, 0) } else { (0, 5) };
            assert_eq!(state(f).3, want);
        }
    }

    /// Runs a watch of its own through some scripts, and gives for each what
    /// was open at its cycles, and whether an answer had failed by its end.
    /// Offers and answers are letters, a cycle each: `o` offers a write and `w`
    /// has it taken, `b` answers one; `a` takes a read, `r` gives a beat and
    /// `l` the last one; `B` and `L` are answers that failed, and `R` is a beat
    /// that did. In what is given `w` is a write that is open, `r` a read, `2`
    /// both and `-` neither.
    fn watched(scripts: &[&str]) -> Vec<(String, bool)> {
        let wire = || signal::<Bit, DefaultClock>();
        let (aw_valid_o, aw_valid) = wire();
        let (aw_ready_o, aw_ready) = wire();
        let (b_valid_o, b_valid) = wire();
        let (b_ready_o, b_ready) = wire();
        let (b_resp_o, b_resp) = signal::<U<2>, DefaultClock>();
        let (ar_valid_o, ar_valid) = wire();
        let (ar_ready_o, ar_ready) = wire();
        let (r_valid_o, r_valid) = wire();
        let (r_ready_o, r_ready) = wire();
        let (r_last_o, r_last) = wire();
        let (r_resp_o, r_resp) = signal::<U<2>, DefaultClock>();
        let (w_open_o, w_open) = wire();
        let (r_open_o, r_open) = wire();
        let (failed_o, failed) = wire();
        let mut watch = BusWatch::default();
        let (w_up, r_up, bad) = (watch.w_up, watch.r_up, watch.bad);
        let mut sim = Running::new(watch.run(
            (
                aw_valid, aw_ready, b_valid, b_ready, b_resp, ar_valid,
                ar_ready, r_valid, r_ready, r_last, r_resp,
            ),
            (w_open_o, r_open_o, failed_o),
        ));
        let mut all = Vec::new();
        for script in scripts {
            let mut out = String::new();
            for c in script.chars() {
                aw_valid_o.set("ow".contains(c));
                aw_ready_o.set(c == 'w');
                b_valid_o.set("bB".contains(c));
                b_ready_o.set("bB".contains(c));
                b_resp_o.set(U::from(2 * (c == 'B') as u8));
                ar_valid_o.set(c == 'a');
                ar_ready_o.set(c == 'a');
                r_valid_o.set("rlRL".contains(c));
                r_ready_o.set("rlRL".contains(c));
                r_last_o.set("lL".contains(c));
                r_resp_o.set(U::from(2 * "RL".contains(c) as u8));
                sim.cycle();
                out.push(match (w_up.get().to_bool(), r_up.get().to_bool()) {
                    (false, false) => '-',
                    (true, false) => 'w',
                    (false, true) => 'r',
                    (true, true) => '2',
                });
            }
            all.push((out, bad.get().to_bool()));
        }
        drop((w_open, r_open, failed));
        all
    }

    /// The watch on a bus: up from the offer to the answer, down for a cycle
    /// at each answer, for writes and reads apart.
    #[test]
    fn a_bus_is_watched() {
        let scripts = [
            (".oow..b..", "-wwwww---"),
            ("www.b.b.b.", "wwww-w-w--"),
            ("a..rrl..", "rrrrr---"),
            ("wa.b.l.", "w22rr--"),
        ];
        let got = watched(&scripts.map(|(s, _)| s));
        for ((script, want), (open, failed)) in scripts.iter().zip(&got) {
            assert_eq!(open, want, "{script}");
            assert!(!failed, "{script}");
        }
    }

    /// An answer that failed is told from then on: a write's, a read's last
    /// beat, and one in the middle of a read.
    #[test]
    fn a_failed_answer_stays() {
        for script in ["wB", "aL", "aRl"] {
            let got = watched(&["wbal", script, "wb.al."]);
            let failed: Vec<bool> = got.iter().map(|(_, f)| *f).collect();
            assert_eq!(failed, [false, true, true], "{script}");
        }
    }

    /// The whole unit: the frame comes back from LED 4's pin, low for lit, and
    /// tells a state in which every other clock has stopped; the other three
    /// LEDs show the design's own values between the patterns.
    #[test]
    fn the_led_tells_a_board_with_no_clock_but_its_own() {
        const SYM: usize = 4;
        const BOTH: usize = CAL_ON + CAL_OFF;
        let (id_o, id) = signal::<U<24>, DefaultClock>();
        let (sig_o, sig) = signal::<U<15>, DefaultClock>();
        let (counts_o, counts) = signal::<U<32>, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut led = BoardLed::<TICK, SYM>::default();
        let (tick, cal) = (led.cam.line.tick, led.cam.cal.state);
        let pos = led.cam.cal.pos;
        let mut sim = Running::new(led.run((id, sig, counts, own), pins_o));
        id_o.set(U::from(ID));
        counts_o.set(U::from(gray(2) << 16));
        let mut deck = Deframer::new();
        let mut got = Vec::new();
        let (mut patterns, mut darks) = (0, 0);
        let mut shown = [false; CAL_LEN];
        for c in 0..SYM * 1500 {
            // Another value at every cycle, so that a delay would be seen.
            let mine = ((c * 5) >> 1) as u8 & 7;
            own_o.set(U::from(mine));
            let (now, at) = (cal.get().raw(), pos.get().raw() as usize);
            // The clocks go at once, with a write open.
            let gone = up(&[OPEN, RUN, HAS_MEM]);
            sig_o.set(U::from(if c < 400 { well() } else { gone }));
            sim.cycle();
            let lit = !(pins.get().raw() as u8) & 15;
            // For the pattern all four are the calibration's: dark, all on,
            // all off, and each alone.
            match now {
                0 | 1 => assert_eq!(lit & 7, mine, "LEDs 1 to 3, cycle {c}"),
                3 => {
                    assert_eq!(lit, 0, "before the pattern, cycle {c}");
                    darks += 1;
                }
                2 => {
                    let want = match at {
                        0..CAL_ON => 15,
                        CAL_ON..BOTH => 0,
                        _ => 1 << ((at - BOTH) / CAL_EACH),
                    };
                    assert_eq!(lit, want, "the pattern at {at}, cycle {c}");
                    shown[at] = true;
                }
                n => panic!("the calibration's state is {n}, cycle {c}"),
            }
            patterns += (now < 2 && cal.get().raw() >= 2) as u32;
            if cal.get().raw() >= 2 {
                continue;
            }
            if tick.get().raw() as usize == SYM / 2 {
                if let Some(Event::Frame { payload, .. }) = deck.push(lit > 7) {
                    got.push(payload);
                }
            }
        }
        assert!(got.len() >= 8, "{} frames", got.len());
        assert!(patterns >= 2, "{patterns} patterns");
        assert!(darks > 0, "it is never dark before a pattern");
        assert!(shown.iter().all(|s| *s), "not all of it: {shown:?}");
        let first: [u8; 8] = got[0][..].try_into().expect("eight bytes");
        assert_eq!(state(first), (0, 0, (0, 0), (0, 0), 0), "at the load");
        let last: [u8; 8] =
            got.last().unwrap()[..].try_into().expect("eight bytes");
        assert_eq!(state(last), (0x20, 1, (1, 1), (2, 0), 1));
    }

    /// Every frame on the line has the eight bytes, from the first of them, over
    /// forty calibrations. The unit does not know where the line begins a
    /// frame, so a short one would shift all that follow. None can be: the line
    /// sends one when it holds as many bytes as a frame takes, or when the
    /// first has waited for `PATIENCE` symbols, and the bytes come in a few
    /// cycles while the flag before a frame alone is eight symbols.
    #[test]
    fn no_frame_is_ever_short() {
        const SYM: usize = 4;
        let (id_o, id) = signal::<U<24>, DefaultClock>();
        let (_sig_o, sig) = signal::<U<15>, DefaultClock>();
        let (_counts_o, counts) = signal::<U<32>, DefaultClock>();
        let (_own_o, own) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut led = BoardLed::<TICK, SYM>::default();
        let (tick, cal) = (led.cam.line.tick, led.cam.cal.state);
        let mut sim = Running::new(led.run((id, sig, counts, own), pins_o));
        id_o.set(U::from(ID));
        let mut deck = Deframer::new();
        let (mut frames, mut patterns, mut before) = (0, 0, 0);
        for _ in 0..SYM * EVERY * 40 {
            sim.cycle();
            let state = cal.get().raw();
            patterns += (state == 2 && before != 2) as u32;
            before = state;
            if state >= 2 || tick.get().raw() as usize != SYM / 2 {
                continue;
            }
            let lit = pins.get().raw() < 8;
            if let Some(Event::Frame { payload, .. }) = deck.push(lit) {
                assert_eq!(payload.len(), BYTES, "frame {frames}");
                assert_eq!(payload[..3], [0x31, 0xef, 0xbe], "{frames}");
                frames += 1;
            }
        }
        assert!(patterns >= 38, "{patterns} calibrations");
        assert!(frames >= 80, "{frames} frames");
    }

    /// The parts lower, at the numbers of the board.
    #[test]
    fn lowers() {
        let v = BoardLed::<12_500_000, 13_333_333>::verilog("board_led");
        assert!(v.contains("module board_led"));
        assert_eq!(v.matches("(* ASYNC_REG").count(), 4, "four stages");
        assert!(BusWatch::verilog("bus_watch").contains("module bus_watch"));
    }
}
