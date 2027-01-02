// SPDX-License-Identifier: Apache-2.0
//! The resets of a pair of GTP transceivers, and of the link on each.
//!
//! A seven-series GTP transceiver starts only when its resets come in a
//! fixed order. These units give them, for two lanes that share one PLL,
//! as AMD's UG482 (v1.9) asks; the page numbers here are its pages. A
//! [`crate::boardlink::BoardLink`] on a lane needs a reset that both its
//! clocks have seen, and [`LinkReset`] makes that one.
//!
//! - [`PllReset`], one for the pair: the PLL's power down and its reset.
//! - [`TxReset`], one for each lane: its transmitter.
//! - [`RxReset`], one for each lane: its receiver, with the two writes to
//!   a register of the transceiver that the reset has in its middle, and a
//!   watchdog.
//! - [`LinkReset`], one for each link.
//!
//! All but the host's side of [`LinkReset`] are on the board's clock of
//! 125 MHz, which is the transceivers' `DRPCLK` too. The times below are
//! clocks of it.
//!
//! # Who resets what
//!
//! The PLL belongs to both lanes, so nothing but the start, a lost lock and
//! a clock generator that is not steady resets it. A lane's receiver and
//! transmitter are reset apart, and no reset of one lane changes the other.
//! While `up` is low, both lanes wait in reset. No reset begins while the
//! PLL is powered down, since right after configuration that is too early
//! (p. 44). The receiver's begins 16 clocks after the lock is lost, when
//! its gate has been closed for so long.
//!
//! No unit here resets the line's side of a link alone. Its crossings
//! would lose their count, and `restart` of the link moves no pointer. So
//! [`RxReset`] asks for one `restart` after `up` fell, be it the PLL's lock
//! that was lost or the clock generator's, when the line is in order again.
//! It asks for none after another reset: a receiver's reset is long enough
//! for the link to see silence.
//!
//! # The order of the units
//!
//! In a simulation a wire reaches in the same clock only what is polled
//! after its driver, and `down` is low before the first turn of
//! [`PllReset`]. So [`PllReset`] comes first in the `join!` that runs the
//! units. Behind it the others see from the first clock on that the PLL is
//! powered down. In a netlist there is no such order.
//!
//! # The gate of the line's clock
//!
//! The recovered clock may do anything while its receiver is in reset. So
//! `gate` lets it through only while it is steady. It is low for 16 clocks
//! before the receiver's reset begins, and high for 16 before the receiver
//! is told that its clocks are good. A lock that is lost by itself gives
//! no such warning. The gate then closes too late, and the design around
//! these units has to see to that.
//!
//! # The watchdog
//!
//! A level that says "in order" stands still when its clock does. So the
//! watchdog of [`RxReset`] listens to a bit that changes with every eighth
//! good idle beat of the line, and begins the reset again after `LATEST`
//! clocks without a change. A change counts only once `runs` has been high
//! for three clocks, so none from before it does. `runs` alone does not say
//! that the clock goes on.
//!
//! A line full of the longest frames, 255 clocks each, changes the bit every
//! 2,040 clocks, and a few times later than that where idle beats arrive
//! bad. [`LATEST`] is 131,072. Whoever makes it shorter has to stay well
//! above those, and above the recovery time.
//!
//! Each reset begins the recovery of the clock and the equalizer's
//! adaptation anew, so a receiver that needs longer than `LATEST` for them
//! would never get there. [`LINE_LATEST`] is for a receiver whose bit stands
//! still until the line is in order, and gives it 100 ms.
use txhdl::comp::{Clock, Domain, In, IsDomain, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Trace};

/// Clocks that the PLL stays powered down: 512 ns. The guide wants the
/// power down until the reference clock runs (p. 41), and no reset in the
/// first 500 ns after configuration (p. 44). Here the one lasts until the
/// other is over.
pub const AWAKE: u32 = 64;

/// Clocks that a reset lasts at least, and that the gate is closed before
/// one. The guide asks for one period of the reference clock (p. 39).
pub const HOLD: u32 = 16;

/// The `LOCK` of a [`PllReset`]: 2 ms, twice the longest time the data
/// sheet, DS181, gives the PLL to lock.
pub const LOCK: usize = 250_000;

/// The `RECOVERY` of a [`RxReset`] at 5 Gb/s: 460 us, the longest time
/// DS181 gives the receiver to recover its clock, 2.3 million bits.
pub const RECOVERY: usize = 57_500;

/// The `LATEST` of a [`TxReset`] and a [`RxReset`]: 1 ms.
pub const LATEST: usize = 1 << 17;

/// The `LATEST` of a [`RxReset`] whose `turn` waits for the order of the
/// line's characters: 100 ms.
pub const LINE_LATEST: usize = 12_500_000;

/// The register of the transceiver that [`RxReset`] writes, its address on
/// the reconfiguration port (p. 267).
pub const WIDTH_ADDRESS: u32 = 0x011;

/// Bit 11 of that register, which is low during a receiver's reset. It is
/// the lowest bit of the width's code, and high in the codes of 20 and of
/// 40 bits, two and four characters of ten.
pub const WIDTH_BIT: u32 = 1 << 11;

/// A time that fits the counters of [`PllReset`] and [`TxReset`], which
/// count to 2^18.
const fn counted(clocks: usize) -> bool {
    clocks > 2 * HOLD as usize && clocks <= 1 << 18
}

// begin{pll}
/// The reset of the PLL that two lanes share. In: `steady`, the clock
/// generator's lock, and `lock`, the PLL's. Both may change at any time.
/// Out: `(down, reset, up)`, the PLL's power down, its reset, and that it
/// is locked. No lock within `LOCK` clocks begins the reset again.
#[txhdl::named_type_params(
    reuse(::txhdl::comp::named::Domain),
    path = crate::gtp
)]
#[derive(Trace)]
pub struct PllReset<const LOCK: usize, Domain: Clock> {
    /// The clock generator's lock, caught once.
    #[async_reg]
    pub steady1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub steady2: Reg<Bit, Domain>,
    /// The PLL's lock, caught once.
    #[async_reg]
    pub lock1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub lock2: Reg<Bit, Domain>,
    /// Clocks of this step.
    pub count: Reg<U<18>, Domain>,
    /// The PLL is powered down.
    pub is_down: Reg<Bit, Domain>,
    /// The PLL is in reset.
    pub in_reset: Reg<Bit, Domain>,
    /// The PLL is locked.
    pub is_up: Reg<Bit, Domain>,
}
// end{pll}

impl<const LOCK: usize, C: Clock> PllReset<LOCK, Domain<C>> {
    /// The limit fits its counter, checked where the unit is built.
    const CHECKED: () = assert!(counted(LOCK), "LOCK is 33 to 2^18");
}

impl<const LOCK: usize, C: Clock> Default for PllReset<LOCK, Domain<C>> {
    fn default() -> Self {
        let () = Self::CHECKED;
        PllReset {
            steady1: Reg::default(),
            steady2: Reg::default(),
            lock1: Reg::default(),
            lock2: Reg::default(),
            count: Reg::default(),
            is_down: Reg::new(Bit::One),
            in_reset: Reg::default(),
            is_up: Reg::default(),
        }
    }
}

#[lower]
impl<const LOCK: usize, C: Clock>
    Unit<(In<Bit, C>, In<Bit, C>), (Out<Bit, C>, Out<Bit, C>, Out<Bit, C>)>
    for PllReset<LOCK, Domain<C>>
{
    async fn run(
        &mut self,
        (steady, lock): (In<Bit, C>, In<Bit, C>),
        (down, reset, up): (Out<Bit, C>, Out<Bit, C>, Out<Bit, C>),
    ) {
        loop {
            C::rising().await;
            with!(self <= {
                steady1: steady.get(),
                steady2: self.steady1.get(),
                lock1: lock.get(),
                lock2: self.lock1.get(),
                count: self.count + 1,
            });
            if !self.steady2.get() {
                self.count.set(0);
                self.is_down.set(true);
                self.in_reset.set(false);
                self.is_up.set(false);
            } else if self.is_down.get() {
                if self.count == AWAKE - 1 {
                    self.count.set(0);
                    self.is_down.set(false);
                    self.in_reset.set(true);
                }
            } else if self.in_reset.get() {
                if self.count == HOLD - 1 {
                    self.count.set(0);
                    self.in_reset.set(false);
                }
            } else if self.lock2.get() {
                self.count.set(0);
                self.is_up.set(true);
            } else if self.is_up.get() | (self.count == (LOCK - 1) as u32) {
                self.count.set(0);
                self.in_reset.set(true);
                self.is_up.set(false);
            }
            down.set(self.is_down.get());
            reset.set(self.in_reset.get());
            up.set(self.is_up.get());
        }
    }
}

// begin{tx}
/// The reset of one lane's transmitter (p. 41-44). In: `down` and `up`
/// from [`PllReset`]; `ask`, the host's wish for a reset; and `done`, the
/// transceiver's `TXRESETDONE`, on a clock of its own. Out: `(reset,
/// ready, runs)`: `GTTXRESET`, `TXUSERRDY`, and that the transmitter runs.
/// `LATEST` clocks without `done` begin the reset again.
///
/// The guide has `TXRESETDONE` fall with the reset (p. 43), on `TXUSRCLK2`.
/// So that clock has to run while the transmitter is in reset, and an old
/// `done` is then gone before `ready` rises. This unit does not check it.
#[txhdl::named_type_params(
    reuse(::txhdl::comp::named::Domain),
    path = crate::gtp
)]
#[derive(Trace)]
pub struct TxReset<const LATEST: usize, Domain: Clock> {
    /// The transceiver's word that its reset is done, caught once.
    #[async_reg]
    pub done1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub done2: Reg<Bit, Domain>,
    /// Clocks of this step.
    pub count: Reg<U<18>, Domain>,
    /// The transmitter is in reset.
    pub in_reset: Reg<Bit, Domain>,
    /// The transmitter knows that its clocks are steady.
    pub is_ready: Reg<Bit, Domain>,
    /// The transmitter runs.
    pub running: Reg<Bit, Domain>,
}
// end{tx}

impl<const LATEST: usize, C: Clock> TxReset<LATEST, Domain<C>> {
    /// The limit fits its counter, checked where the unit is built.
    const CHECKED: () = assert!(counted(LATEST), "LATEST is 33 to 2^18");
}

impl<const LATEST: usize, C: Clock> Default for TxReset<LATEST, Domain<C>> {
    fn default() -> Self {
        let () = Self::CHECKED;
        TxReset {
            done1: Reg::default(),
            done2: Reg::default(),
            count: Reg::default(),
            in_reset: Reg::default(),
            is_ready: Reg::default(),
            running: Reg::default(),
        }
    }
}

#[lower]
impl<const LATEST: usize, C: Clock>
    Unit<
        (In<Bit, C>, In<Bit, C>, In<Bit, C>, In<Bit, C>),
        (Out<Bit, C>, Out<Bit, C>, Out<Bit, C>),
    > for TxReset<LATEST, Domain<C>>
{
    async fn run(
        &mut self,
        (down, up, ask, done): (In<Bit, C>, In<Bit, C>, In<Bit, C>, In<Bit, C>),
        (reset, ready, runs): (Out<Bit, C>, Out<Bit, C>, Out<Bit, C>),
    ) {
        loop {
            C::rising().await;
            let done_now = self.done2.get();
            let late = self.count == (LATEST - 1) as u32;
            with!(self <= {
                done1: done.get(),
                done2: self.done1.get(),
                count: self.count + 1,
            });
            if !up.get() | ask.get() | (late & !done_now) {
                self.count.set(0);
                self.is_ready.set(false);
                self.running.set(false);
                // Right after configuration it is too early for a reset.
                if !down.get() {
                    self.in_reset.set(true);
                }
            } else if self.is_ready.get() {
                self.running.set(done_now);
                if done_now {
                    self.count.set(0);
                }
            } else if self.count == HOLD - 1 {
                self.in_reset.set(false);
            } else if self.count == 2 * HOLD - 1 {
                self.count.set(0);
                self.is_ready.set(true);
            }
            reset.set(self.in_reset.get());
            ready.set(self.is_ready.get());
            runs.set(self.running.get());
        }
    }
}

/// [`RxReset`] waits with its gate closed. The value of its `state`.
pub const CLOSED: u32 = 0;
/// It reads the register of the width, with the receiver in reset.
pub const READ: u32 = 1;
/// It writes the register with the bit low.
pub const CLEAR: u32 = 2;
/// It waits for the PLL, to let the reset go.
pub const LOCKED: u32 = 3;
/// It waits for `RXPMARESETDONE` to fall.
pub const FALL: u32 = 4;
/// It writes the register with the bit high again.
pub const RESTORE: u32 = 5;
/// It waits for `RXPMARESETDONE` to rise.
pub const RISE: u32 = 6;
/// The receiver recovers its clock.
pub const RECOVER: u32 = 7;
/// The gate is open, and the clock's users see its first edges.
pub const OPEN: u32 = 8;
/// The receiver runs, and the watchdog listens.
pub const RUN: u32 = 9;

// begin{rx}
/// The reset of one lane's receiver (p. 51-56), and its watchdog. In, in
/// this order:
///
/// - `down` and `up` from [`PllReset`]; `ask`, the host's wish for a reset.
/// - `pma`, `RXPMARESETDONE`, on no clock, and `done`, `RXRESETDONE`, on
///   the line's.
/// - `turn`, a bit on the line's clock that changes with every eighth good
///   idle beat while the line is in order.
/// - `answered` and `read`, `DRPRDY` and `DRPDO` of the lane's
///   reconfiguration port, which nobody else uses.
///
/// Out, in this order:
///
/// - `gate`, that lets the line's clock through; `reset`, `GTRXRESET`;
///   `ready`, `RXUSERRDY`.
/// - `runs`, that the receiver is done, and the line's beats are good to
///   look at while its clock runs.
/// - `restart`, high for one clock, for the lane's link.
/// - `late`, that the bit was not back in time once since the last `ask`.
/// - `enable`, `write` and `written`, `DRPEN`, `DRPWE` and `DRPDI`, the
///   first two for one clock at each access, `write` never without
///   `enable`. The address is always [`WIDTH_ADDRESS`].
///
/// `RECOVERY` is the time the receiver gets to recover its clock. Each
/// step has `LATEST` clocks, and so has each change of `turn` after the
/// first, which shares them with `done`. Only the wait for the PLL has no
/// limit, since [`PllReset`] begins again by itself.
///
/// A pass that is cut off may leave an access under way, and the next one
/// waits for its answer. An answer that does not come within `LATEST`
/// clocks is taken as one that never comes.
///
/// The bit is set after the reset, and not put back as it was read. The
/// PLL can lose its lock, and the logic can be reset, while the bit is
/// low. The next reset would then read the low bit and take it for the
/// receiver's own.
#[txhdl::named_type_params(
    reuse(::txhdl::comp::named::Domain),
    path = crate::gtp
)]
#[derive(Trace)]
pub struct RxReset<const RECOVERY: usize, const LATEST: usize, Domain: Clock> {
    /// `RXPMARESETDONE`, caught once.
    #[async_reg]
    pub pma1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub pma2: Reg<Bit, Domain>,
    /// The same, one clock before.
    pub pma3: Reg<Bit, Domain>,
    /// `RXRESETDONE`, caught once.
    #[async_reg]
    pub done1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub done2: Reg<Bit, Domain>,
    /// The line's bit, caught once.
    #[async_reg]
    pub turn1: Reg<Bit, Domain>,
    /// The same, settled.
    #[async_reg]
    pub turn2: Reg<Bit, Domain>,
    /// The same, one clock before.
    pub turn3: Reg<Bit, Domain>,
    /// The step, one of [`CLOSED`] to [`RUN`].
    pub state: Reg<U<4>, Domain>,
    /// Clocks of this step, or since the last change of the line's bit.
    pub count: Reg<U<24>, Domain>,
    /// The PLL was locked one clock before.
    pub was_up: Reg<Bit, Domain>,
    /// `up` fell, and the link does not know it yet.
    pub lost: Reg<Bit, Domain>,
    /// The line's clock goes through.
    pub is_open: Reg<Bit, Domain>,
    /// The receiver is in reset.
    pub in_reset: Reg<Bit, Domain>,
    /// The receiver knows that its clocks are steady.
    pub is_ready: Reg<Bit, Domain>,
    /// The receiver runs.
    pub running: Reg<Bit, Domain>,
    /// Clocks that it has run, up to three. The line's bit has gone through
    /// its registers then, and a change of it counts.
    pub listens: Reg<U<2>, Domain>,
    /// The link has to restart.
    pub again: Reg<Bit, Domain>,
    /// The bit was not back in time.
    pub was_late: Reg<Bit, Domain>,
    /// An access to the register begins.
    pub access: Reg<Bit, Domain>,
    /// An access is under way.
    pub under_way: Reg<Bit, Domain>,
    /// It is a write. High for that one clock only, as the guide has it
    /// (p. 68); the vendor's model stops at a longer one.
    pub writes: Reg<Bit, Domain>,
    /// What it writes.
    pub word: Reg<U<16>, Domain>,
}
// end{rx}

impl<const RECOVERY: usize, const LATEST: usize, C: Clock>
    RxReset<RECOVERY, LATEST, Domain<C>>
{
    /// The times fit their counter, checked where the unit is built.
    const CHECKED: () = {
        assert!(
            LATEST > 2 * HOLD as usize && LATEST <= 1 << 24,
            "LATEST is 33 to 2^24"
        );
        assert!(RECOVERY >= 1, "RECOVERY is at least 1");
        assert!(RECOVERY < LATEST, "RECOVERY is shorter than LATEST");
    };
}

impl<const RECOVERY: usize, const LATEST: usize, C: Clock> Default
    for RxReset<RECOVERY, LATEST, Domain<C>>
{
    fn default() -> Self {
        let () = Self::CHECKED;
        RxReset {
            pma1: Reg::default(),
            pma2: Reg::default(),
            pma3: Reg::default(),
            done1: Reg::default(),
            done2: Reg::default(),
            turn1: Reg::default(),
            turn2: Reg::default(),
            turn3: Reg::default(),
            state: Reg::default(),
            count: Reg::default(),
            was_up: Reg::default(),
            lost: Reg::default(),
            is_open: Reg::default(),
            in_reset: Reg::default(),
            is_ready: Reg::default(),
            running: Reg::default(),
            listens: Reg::default(),
            again: Reg::default(),
            was_late: Reg::default(),
            access: Reg::default(),
            under_way: Reg::default(),
            writes: Reg::default(),
            word: Reg::default(),
        }
    }
}

// begin{rxrun}
#[lower]
impl<const RECOVERY: usize, const LATEST: usize, C: Clock>
    Unit<
        (
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<U<16>, C>,
        ),
        (
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<U<16>, C>,
        ),
    > for RxReset<RECOVERY, LATEST, Domain<C>>
{
    async fn run(
        &mut self,
        (down, up, ask, pma, done, turn, answered, read): (
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<Bit, C>,
            In<U<16>, C>,
        ),
        (gate, reset, ready, runs, restart, late, enable, write, written): (
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<U<16>, C>,
        ),
    ) {
        loop {
            C::rising().await;
            let (up, ask) = (up.get(), ask.get());
            let state = self.state.get();
            let pma_now = self.pma2.get();
            let turned = (self.turn2.get() ^ self.turn3.get())
                & self.running.get()
                & (self.listens == 3);
            // The PLL's own reset sees to a lock that does not come.
            let overdue = (self.count == (LATEST - 1) as u32)
                & (state != LOCKED)
                & !turned;
            let released = state >= FALL;
            with!(self <= {
                pma1: pma.get(),
                pma2: self.pma1.get(),
                pma3: pma_now,
                done1: done.get(),
                done2: self.done1.get(),
                turn1: turn.get(),
                turn2: self.turn1.get(),
                turn3: self.turn2.get(),
                count: self.count + 1,
                was_up: up,
                access: false,
                writes: false,
                again: false,
            });
            if !self.running.get() {
                self.listens.set(0);
            } else if self.listens < 3 {
                self.listens.set(self.listens + 1);
            }
            if answered.get() {
                self.under_way.set(false);
            }
            if ask | overdue | (released & !up) {
                // The reset stays as it is, and so does the register: the
                // next pass writes both of its values again. It waits in
                // `CLOSED` for an access that is under way, so that no old
                // answer passes for its own.
                if overdue {
                    self.under_way.set(false);
                }
                self.state.set(CLOSED);
                self.count.set(0);
                self.is_open.set(false);
                self.is_ready.set(false);
                self.running.set(false);
            } else if state == CLOSED {
                // After a reset of the logic itself the unit knows of no
                // access. There alone the 16 clocks have to be enough for
                // one, which takes five in the drawing on p. 69.
                if (self.count >= HOLD - 1)
                    & !down.get()
                    & !self.under_way.get()
                {
                    self.state.set(READ);
                    self.count.set(0);
                    self.in_reset.set(true);
                    self.access.set(true);
                    self.under_way.set(true);
                }
            } else if state == READ {
                if answered.get() {
                    self.state.set(CLEAR);
                    self.count.set(0);
                    self.word.set(read.get() & !U::<16>::from(WIDTH_BIT));
                    self.access.set(true);
                    self.under_way.set(true);
                    self.writes.set(true);
                }
            } else if state == CLEAR {
                if answered.get() {
                    self.state.set(LOCKED);
                    self.count.set(0);
                }
            } else if state == LOCKED {
                if up & (self.count >= HOLD - 1) {
                    self.state.set(FALL);
                    self.count.set(0);
                    self.in_reset.set(false);
                }
            } else if state == FALL {
                // The guide has the signal fall with the reset, and has us
                // wait for its fall after it. Either will do: a fall now, or
                // a signal that is low when 18 clocks have passed. A rise
                // before that is too early, and `RISE` finds it late.
                if (pma_now ^ self.pma3.get())
                    | (!pma_now & (self.count == HOLD + 1))
                {
                    self.state.set(RESTORE);
                    self.count.set(0);
                    self.word.set(self.word.get() | WIDTH_BIT);
                    self.access.set(true);
                    self.under_way.set(true);
                    self.writes.set(true);
                }
            } else if state == RESTORE {
                if answered.get() {
                    self.state.set(RISE);
                    self.count.set(0);
                }
            } else if state == RISE {
                if pma_now {
                    self.state.set(RECOVER);
                    self.count.set(0);
                    // Two clocks old, so it rose before the answer.
                    if self.count < 2 {
                        self.was_late.set(true);
                    }
                }
            } else if state == RECOVER {
                if self.count == (RECOVERY - 1) as u32 {
                    self.state.set(OPEN);
                    self.count.set(0);
                    self.is_open.set(true);
                }
            } else if state == OPEN {
                // `done` is high from before the reset until the line's
                // clock has run, so it has to be low first.
                if (self.count >= HOLD - 1) & !self.done2.get() {
                    self.state.set(RUN);
                    self.count.set(0);
                    self.is_ready.set(true);
                }
            } else {
                self.running.set(self.done2.get());
                if turned {
                    self.count.set(0);
                    self.again.set(self.lost.get());
                    self.lost.set(false);
                }
            }
            if self.was_up.get() & !up {
                self.lost.set(true);
            }
            if ask {
                self.was_late.set(false);
            }
            gate.set(self.is_open.get());
            reset.set(self.in_reset.get());
            ready.set(self.is_ready.get());
            runs.set(self.running.get());
            restart.set(self.again.get());
            late.set(self.was_late.get());
            enable.set(self.access.get());
            write.set(self.writes.get());
            written.set(self.word.get());
        }
    }
}
// end{rxrun}

/// The last value of the counter of [`LinkReset`].
const ROUNDS: u32 = 7;

// begin{link}
/// The reset of one [`crate::boardlink::BoardLink`]. In: `ask`, on the
/// board's clock. Out: `link_rst`, the link's `rst`, from a register on the
/// board's clock; and `begin_ok`, on the host's, that its users may offer
/// words and commands.
///
/// `link_rst` is high from the start and with each `ask`, until three
/// rising edges of the host's clock and three of the board's have seen it.
/// If the host's clock stands still, `link_rst` waits. `begin_ok` follows
/// it two clocks of the host's later, so it may still be high while the
/// first clocks of a reset pass. It is low again before the reset ends. For
/// the host's side a fall of `begin_ok` is a reset, also when it was high
/// for a single clock.
///
/// # The rounds
///
/// The board sends a bit to the host, waits until the host sends it back,
/// and turns it over, eight times. This unit may itself be reset at any
/// moment, and the host's clock may miss that, so old values may lie in
/// the flip-flops between the two sides. There are five of those, so at
/// most five of the eight answers are old. A new one has gone through three
/// registers of the host's clock, one with each edge, and by then so many
/// edges have seen `link_rst` high.
#[txhdl::named_type_params(path = crate::gtp)]
#[derive(Trace)]
pub struct LinkReset<HostClock: Clock, BoardClock: Clock> {
    /// The link is in reset.
    pub in_reset: Reg<Bit, BoardClock>,
    /// Answers so far. The lowest bit is the one that is sent.
    pub round: Reg<U<3>, BoardClock>,
    /// The host's answer, caught once.
    #[async_reg]
    pub answer1: Reg<Bit, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub answer2: Reg<Bit, BoardClock>,
    /// The board's bit, caught once.
    #[async_reg]
    pub asked1: Reg<Bit, HostClock>,
    /// The same, settled.
    #[async_reg]
    pub asked2: Reg<Bit, HostClock>,
    /// The answer.
    pub answer: Reg<Bit, HostClock>,
    /// The link's reset, caught once.
    #[async_reg]
    pub held1: Reg<Bit, HostClock>,
    /// The same, settled.
    #[async_reg]
    pub held2: Reg<Bit, HostClock>,
}
// end{link}

impl<H: Clock, B: Clock> Default for LinkReset<HostClock<H>, BoardClock<B>> {
    fn default() -> Self {
        LinkReset {
            in_reset: Reg::new(Bit::One),
            round: Reg::default(),
            answer1: Reg::default(),
            answer2: Reg::default(),
            asked1: Reg::default(),
            asked2: Reg::default(),
            answer: Reg::default(),
            held1: Reg::new(Bit::One),
            held2: Reg::new(Bit::One),
        }
    }
}

// begin{linkrun}
#[lower]
impl<H: Clock, B: Clock> Unit<In<Bit, B>, (Out<Bit, B>, Out<Bit, H>)>
    for LinkReset<HostClock<H>, BoardClock<B>>
{
    async fn run(
        &mut self,
        ask: In<Bit, B>,
        (link_rst, begin_ok): (Out<Bit, B>, Out<Bit, H>),
    ) {
        join!(
            async {
                loop {
                    B::rising().await;
                    let round = self.round.get();
                    with!(self <= {
                        answer1: self.answer.get(),
                        answer2: self.answer1.get(),
                    });
                    if ask.get() {
                        self.in_reset.set(true);
                        self.round.set(0);
                    } else if self.in_reset.get()
                        & (self.answer2.get() == round.bit(0))
                    {
                        if round == ROUNDS {
                            self.in_reset.set(false);
                        } else {
                            self.round.set(round + 1);
                        }
                    }
                    link_rst.set(self.in_reset.get());
                }
            },
            async {
                loop {
                    H::rising().await;
                    with!(self <= {
                        asked1: self.round.get().bit(0),
                        asked2: self.asked1.get(),
                        answer: self.asked2.get(),
                        held1: self.in_reset.get(),
                        held2: self.held1.get(),
                    });
                    begin_ok.set(!self.held2.get());
                }
            },
        )
        .await;
    }
}
// end{linkrun}

#[cfg(test)]
mod tests;
