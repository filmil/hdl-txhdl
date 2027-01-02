// SPDX-License-Identifier: Apache-2.0
//! The register that the JTAG cable reaches.
//!
//! `BSCANE2` gives the FPGA's logic a scan register of its own behind the
//! instruction `USER4`. Here it has 64 bits, and the lowest leaves first.
//!
//! A scan's word going in is a request: bits 0 to 31 a value, 32 to 35 an
//! address, and bit 36 set for a write. What comes out is the word at the
//! address of the scan before, so a read takes two scans. The first scan
//! after the FPGA's configuration gives [`IDENTITY`].
//!
//! | address | read                                          | written     |
//! |---------|-----------------------------------------------|-------------|
//! | 0       | [`IDENTITY`]                                  |             |
//! | 1       | the settings, and bits 32 and 33 as below     |             |
//! | 2       |                                               | settings    |
//! | 3       |                                               | pulses      |
//! | 4, 8    | blocks of 64 words checked, lane 0 and lane 1 |             |
//! | 5, 9    | words with an error                           |             |
//! | 6, 10   | the lane's state                              |             |
//!
//! The settings are 16 bits for each lane, lane 0 in the lower half: bits 0
//! to 2 the pattern (p. 105), 3 to invert what is sent, 4 to invert what is
//! received, 5 for the loopback inside the transceiver (p. 65), 6 to 9 the
//! transmitter's swing (p. 115), and 10 for no new start by itself. They are
//! [`SETTINGS`] after the configuration. A write of them starts both
//! receivers anew, as the loopback needs that (p. 65).
//!
//! Bit 32 beside them says that the PLL is up, and bit 33 that the counts
//! have been cleared since the last reset. Only a pulse that clears them sets
//! it. A reset takes it back, as it does the settings and the counts, and a
//! host that finds it at zero after its own clear knows that there was one.
//!
//! The pulses act once: bits 0 and 1 have lane 0 and lane 1 send a wrong
//! word, 4 and 5 start the receiver anew, 8 and 9 clear the counts.
//!
//! # From one clock to the other
//!
//! The request stays in its register from one scan's end to the next one's,
//! and `asked` turns over with each. The board's side sees that change after
//! two or three of its clocks, and the answer stands two clocks later, 40 ns
//! after the scan's end at the latest. The next scan loads it two of the
//! cable's clocks after that end at the soonest, which are 66 ns at 30 MHz.
//!
//! # The order to read in
//!
//! Each address is a scan of its own, and the counts go on between them. A
//! host reads a lane's state, then its blocks, then its wrong words: these
//! then cover at least the blocks that it was told.
use txhdl::comp::{Clock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{cat, join, lower, select, with, Trace};

use crate::{Board, Cable};

/// The word at address 0: "SFP1" and the registers' version.
pub const IDENTITY: u64 = 0x5346_5031_0000_0001;
/// The settings after the configuration, for both lanes: PRBS-31, a swing of
/// 743 mV, no loopback, nothing inverted.
pub const SETTINGS: u32 = 0x0204_0204;

// begin{readout}
/// The scan register, the settings, and what the host reads.
///
/// In, from `BSCANE2`: `sel`, `shift`, `capture`, `update`, `tdi`. In, on the
/// board's clock: `up`, the PLL has locked; and for each lane `blocks`,
/// `wrongs` and `states` as [`crate::counting::Counting`] has them.
///
/// Out: `tdo`; the settings of each lane, `pattern`, `invert_tx`,
/// `invert_rx`, `near`, `swing` and `hold`; and `spoil`, `start` and `clear`,
/// high for one clock.
#[derive(Trace)]
pub struct Readout {
    /// The scan register.
    pub sr: Reg<U<64>, Cable>,
    /// The last request.
    pub command: Reg<U<37>, Cable>,
    /// Turns over with each request.
    pub asked: Reg<Bit, Cable>,
    /// `asked`, caught once.
    #[async_reg]
    pub asked1: Reg<Bit, Board>,
    /// The same, settled.
    #[async_reg]
    pub asked2: Reg<Bit, Board>,
    /// The same, one clock older.
    pub asked3: Reg<Bit, Board>,
    /// The request has been done, and its word is due.
    pub due: Reg<Bit, Board>,
    /// The word for the next scan.
    pub answer: Reg<U<64>, Board>,
    /// The settings of both lanes.
    pub settings: Reg<U<32>, Board>,
    /// Which lane sends a wrong word.
    pub spoils: Reg<U<2>, Board>,
    /// Which receiver starts anew.
    pub starts: Reg<U<2>, Board>,
    /// Which lane's counts begin again.
    pub clears: Reg<U<2>, Board>,
    /// The counts have been cleared since the last reset.
    pub marked: Reg<Bit, Board>,
}
// end{readout}

impl Default for Readout {
    fn default() -> Self {
        Readout {
            sr: Reg::default(),
            command: Reg::default(),
            asked: Reg::default(),
            asked1: Reg::default(),
            asked2: Reg::default(),
            asked3: Reg::default(),
            due: Reg::default(),
            answer: Reg::new(U::from(IDENTITY)),
            settings: Reg::new(U::from(SETTINGS)),
            spoils: Reg::default(),
            starts: Reg::default(),
            clears: Reg::default(),
            marked: Reg::default(),
        }
    }
}

// begin{readoutrun}
#[lower]
impl Unit for Readout {
    async fn run(
        &mut self,
        (sel, shift, capture, update, tdi, up, blocks, wrongs, states): (
            In<Bit, Cable>,
            In<Bit, Cable>,
            In<Bit, Cable>,
            In<Bit, Cable>,
            In<Bit, Cable>,
            In<Bit, Board>,
            [In<U<48>, Board>; 2],
            [In<U<48>, Board>; 2],
            [In<U<16>, Board>; 2],
        ),
        (
            tdo,
            pattern,
            invert_tx,
            invert_rx,
            near,
            swing,
            hold,
            spoil,
            start,
            clear,
        ): (
            Out<Bit, Cable>,
            [Out<U<3>, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<U<4>, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<Bit, Board>; 2],
            [Out<Bit, Board>; 2],
        ),
    ) {
        join!(
            async {
                loop {
                    Cable::rising().await;
                    let sel = sel.get();
                    let sr = self.sr.get();
                    let moved = cat!(tdi.get(), sr.slice::<1, 63>());
                    with!(self <= {
                        sel & capture.get() ? sr: self.answer.get(),
                        sel & shift.get() ? sr: moved,
                        sel & update.get() ? {
                            command: sr.slice::<0, 37>(),
                            asked: !self.asked.get(),
                        },
                    });
                    // The device puts it on its own pin at the falling edge.
                    tdo.set(sr.bit(0));
                }
            },
            async {
                loop {
                    Board::rising().await;
                    let command = self.command.get();
                    let value = command.slice::<0, 32>();
                    let place = command.slice::<32, 4>();
                    let acts = self.asked2.get() ^ self.asked3.get();
                    let writes = acts & command.bit(36);
                    let sets = writes & (place == 2);
                    let pulses = writes & (place == 3);
                    let cleared = pulses & (value.bit(8) | value.bit(9));
                    let settings = self.settings.get();
                    let mark = self.marked.get();
                    let word = select!(place.raw() => {
                        0 => U::<64>::from(IDENTITY),
                        1 => cat!(U::<30>::from(0u8), mark, up.get(), settings),
                        4 => blocks[0].get().zext::<64>(),
                        5 => wrongs[0].get().zext::<64>(),
                        6 => states[0].get().zext::<64>(),
                        8 => blocks[1].get().zext::<64>(),
                        9 => wrongs[1].get().zext::<64>(),
                        10 => states[1].get().zext::<64>(),
                        _ => U::<64>::from(0u8),
                    });
                    with!(self <= {
                        asked1: self.asked.get(),
                        asked2: self.asked1.get(),
                        asked3: self.asked2.get(),
                        due: acts,
                        self.due.get() ? answer: word,
                        spoils: 0,
                        starts: 0,
                        clears: 0,
                        sets ? { settings: value, starts: 3 },
                        pulses ? {
                            spoils: value.slice::<0, 2>(),
                            starts: value.slice::<4, 2>(),
                            clears: value.slice::<8, 2>(),
                        },
                        cleared ? marked: true,
                    });
                    pattern[0].set(settings.slice::<0, 3>());
                    pattern[1].set(settings.slice::<16, 3>());
                    invert_tx[0].set(settings.bit(3));
                    invert_tx[1].set(settings.bit(19));
                    invert_rx[0].set(settings.bit(4));
                    invert_rx[1].set(settings.bit(20));
                    near[0].set(settings.bit(5));
                    near[1].set(settings.bit(21));
                    swing[0].set(settings.slice::<6, 4>());
                    swing[1].set(settings.slice::<22, 4>());
                    hold[0].set(settings.bit(10));
                    hold[1].set(settings.bit(26));
                    spoil[0].set(self.spoils.get().bit(0));
                    spoil[1].set(self.spoils.get().bit(1));
                    start[0].set(self.starts.get().bit(0));
                    start[1].set(self.starts.get().bit(1));
                    clear[0].set(self.clears.get().bit(0));
                    clear[1].set(self.clears.get().bit(1));
                }
            },
        )
        .await;
    }
}
// end{readoutrun}
