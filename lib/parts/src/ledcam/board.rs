// SPDX-License-Identifier: Apache-2.0
//! The part on a board, with something to say (issue 2247).
//!
//! `LedBoard` is `LedCam` with all four LEDs taken, lit by a low pin,
//! and a feeder on each line. The feeder on line `k` sends the same
//! short text over and over, `L`, the digit `k`, a space and a count in
//! two hexadecimal digits, `L2 1f`, the count going up by one with each
//! text. A frame holds five bytes, so each frame is one text, and a
//! reader of a film sees at once which LED it read and whether it
//! missed a frame: the count goes up by one, or by more.
//!
//! A frame of five bytes is about 66 symbols, 4.4 s at a fifteenth of a
//! second a symbol. A calibration is asked for 300 symbols after the
//! last was asked for, and shows once every line has ended its frame,
//! so the calibrations come 20 to 21 s apart (307 and 309 symbols in
//! the replay), and a film of 45 s holds one whole and some nine texts
//! a line, wherever it starts.
use super::LedCam;
use txhdl::comp::{chan, mux, Clock, DefaultClock, In, Out, Reg, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Trace};

/// The bytes a frame holds: one text.
pub const TEXT: usize = 5;
/// Symbols from one request for a calibration to the next, 20 s at 15
/// a second; each shows once the lines have ended their frames.
pub const EVERY: usize = 300;
/// All four LEDs are lit by a low pin.
pub const POL: usize = 0b1111;
/// Symbols a short frame waits; the feeders never leave one short.
pub const WAIT: usize = 40;

/// The text of line `K`, a byte at a time, for ever.
#[derive(Trace, Default)]
pub struct Feed<const K: usize> {
    /// The byte within the text, 0 to 4.
    pub idx: Reg<U<3>>,
    /// The count's high digit.
    pub hi: Reg<U<4>>,
    /// The count's low digit.
    pub lo: Reg<U<4>>,
}

/// A digit of 0 to 15 as its hexadecimal character, `0` to `f`.
#[lower]
pub fn hex(d: U<4>) -> U<8> {
    let z = U::<4>::from(0u8).concat::<4, 8>(d);
    mux(Bit::from(d < 10), z + 48, z + 87)
}

#[lower]
impl<const K: usize> Unit<(), Tx<U<8>>> for Feed<K> {
    async fn run(&mut self, _i: (), out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let idx = self.idx.get();
            let hi = self.hi.get();
            let lo = self.lo.get();
            let digit = U::<8>::from(b'0' + K as u8);
            let byte = mux(
                Bit::from(idx == 0),
                U::<8>::from(b'L'),
                mux(
                    Bit::from(idx == 1),
                    digit,
                    mux(
                        Bit::from(idx == 2),
                        U::<8>::from(b' '),
                        mux(Bit::from(idx == 3), hex(hi), hex(lo)),
                    ),
                ),
            );
            // A byte goes when the channel has room, and only then does
            // the text move on: the registers read here are the ones the
            // edge left, so the next byte is chosen at the next edge.
            let go = out.ready();
            let last = Bit::from(idx == 4);
            with!(self <= {
                go ? idx: mux(last, U::<3>::from(0u8), idx + 1),
                go & last ? lo: lo + 1,
                go & last & Bit::from(lo == 15) ? hi: hi + 1,
            });
            if go.to_bool() {
                out.send(byte);
            }
        }
    }
}

/// The part and its four feeders: what the board runs.
///
/// `SYM` is the symbol time in cycles of the clock the unit runs on. A
/// design that gives every LED to the part ties `own` to zero and
/// `take` to all ones.
#[derive(Trace, Default)]
pub struct LedBoard<const SYM: usize> {
    /// The text of LED 0.
    pub feed0: Feed<0>,
    /// The text of LED 1.
    pub feed1: Feed<1>,
    /// The text of LED 2.
    pub feed2: Feed<2>,
    /// The text of LED 3.
    pub feed3: Feed<3>,
    /// The four lines and the calibration.
    pub cam: LedCam<SYM, TEXT, WAIT, EVERY, POL>,
}

#[lower]
impl<const SYM: usize> Unit<(In<U<4>>, In<U<4>>), Out<U<4>>> for LedBoard<SYM> {
    async fn run(
        &mut self,
        (own, take): (In<U<4>>, In<U<4>>),
        pins: Out<U<4>>,
    ) {
        let (t0, r0) = chan::<U<8>, DefaultClock>();
        let (t1, r1) = chan::<U<8>, DefaultClock>();
        let (t2, r2) = chan::<U<8>, DefaultClock>();
        let (t3, r3) = chan::<U<8>, DefaultClock>();
        join!(
            self.feed0.run((), t0),
            self.feed1.run((), t1),
            self.feed2.run((), t2),
            self.feed3.run((), t3),
            self.cam.run((r0, r1, r2, r3, own, take), pins),
        )
        .await;
    }
}

/// The text line `k` sends with count `n`.
pub fn text(k: usize, n: u8) -> Vec<u8> {
    format!("L{k} {n:02x}").into_bytes()
}
