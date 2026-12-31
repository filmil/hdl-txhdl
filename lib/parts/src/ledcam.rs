// SPDX-License-Identifier: Apache-2.0
//! Four LEDs as four serial lines that a camera can read (issue 2247).
//!
//! A board with no working cable still has its LEDs, and a phone films
//! them. Each LED here is a line of its own: bytes go in on a channel,
//! and the LED sends them in frames slow enough for a video, two
//! pictures a symbol at 30 pictures a second when `SYM` is a fifteenth
//! of a second in cycles.
//!
//! The line code is NRZ with stuffing. After five equal bits the sender
//! puts in one opposite bit, which the reader takes out, so the LED
//! changes at least every six symbols and a reader with no clock of its
//! own keeps the phase. A frame is the flag `01111110`, which stuffed
//! data never holds, then a header byte with the sequence number in its
//! low four bits and the length in its high four, then the payload,
//! then a CRC-8 of polynomial 0x07 over the header and the payload.
//! Every byte goes low bit first. A closing flag is the next frame's
//! opening flag, and a line with nothing to send sends flags.
//!
//! A frame holds at most `MAX` bytes, 13 at the highest, since the CRC
//! finds every error of up to three bits only in up to 119 bits of
//! checked data. A frame shorter than that leaves when its first byte
//! has waited `WAIT` symbols. The bytes of the next frame wait in the
//! channel while one is sent.
//!
//! `LedCam` holds the four lines and the calibration. Once after reset,
//! and then every `EVERY` symbols, it asks every line to stop at the end
//! of its flag, waits for the last of them, and shows a pattern: all
//! four LEDs on for ten symbols, all off for ten, then each alone for
//! two, in order. A run of ten is longer than anything a line sends, so
//! a reader finds the pattern without a flag, and learns from it where
//! each LED is and how bright it is when on and when off.
//!
//! `POL` is a bit per LED that inverts it at the pin, for a board that
//! lights an LED on a low output. `take` is a bit per LED that gives it
//! to this part; an LED not taken shows the design's own value, `own`,
//! where a one is lit, before `POL` inverts it. A line whose LED is not
//! taken still takes its bytes and sends them, to nobody: they are
//! gone, so a design that gives an LED back stops sending on its line.
//!
//! A design that wants one line only, and its other LEDs for itself, takes
//! `one::CamOne`. The reader finds the LEDs by the pattern on all four, so
//! the other three show it too while it runs, as the calibration's `guests`.
//!
//! The reader is `//tools/ledcam`, and `read` below is the half of it
//! that turns symbols back into frames, so that the tests here and the
//! tool decode alike.
use txhdl::comp::{
    chan, mux, signal, tie, Clock, DefaultClock, In, Mem, Out, Reg, Rx, Tx,
    Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{check, join, lower, with, Trace};

/// The flag, in the order it is sent.
pub const FLAG: [bool; 8] = [false, true, true, true, true, true, true, false];

/// The most bytes a frame can hold with every three-bit error found.
pub const MAX_PAYLOAD: usize = 13;

/// How many symbols each part of the calibration lasts: all on, all
/// off, then each LED alone.
pub const CAL_ON: usize = 10;
/// All off, after all on.
pub const CAL_OFF: usize = 10;
/// Each LED alone, in order, after all off.
pub const CAL_EACH: usize = 2;
/// The whole pattern, in symbols.
pub const CAL_LEN: usize = CAL_ON + CAL_OFF + 4 * CAL_EACH;
/// Symbols that every LED is dark before the pattern, if there are guests.
pub const CAL_LEAD: usize = 5;
/// The fewest symbols from one calibration asked for to the next. The
/// count runs while the lines finish their frames, up to 166 symbols,
/// and while the pattern shows, with `CAL_LEAD` before it if there are
/// guests; a period shorter than all of it would ask again as soon as it
/// ends, and no line would ever send.
pub const MIN_EVERY: usize = 256;

/// One step of the CRC-8, x^8 + x^2 + x + 1, on one bit.
#[lower]
pub fn crc8_step(crc: U<8>, bit: Bit) -> U<8> {
    let inv = bit ^ crc.bit(7);
    (crc << 1u32) ^ mux(inv, U::<8>::from(0x07u8), U::<8>::from(0u8))
}

// begin{line}
/// One LED as a serial line.
///
/// `SYM` is the symbol time in cycles, `MAX` the most bytes a frame
/// holds (1 to 13), and `WAIT` how many symbols the first byte of a
/// short frame waits before the frame leaves. A `SYM` of zero, or a
/// `MAX` outside 1 to 13, is refused when the line is built.
#[derive(Trace)]
pub struct CamLine<const SYM: usize, const MAX: usize, const WAIT: usize> {
    /// Cycles into the symbol.
    pub tick: Reg<U<32>>,
    /// 0 sends a flag, 1 sends a frame, 3 shows the last bit of the
    /// flag before stopping for calibration, 2 is stopped.
    pub phase: Reg<U<2>>,
    /// The bit within the flag or the byte.
    pub bitn: Reg<U<3>>,
    /// The byte within the frame: 0 the header, then the payload, then
    /// the CRC.
    pub idx: Reg<U<4>>,
    /// The bytes held for the next frame, which is its length.
    pub cnt: Reg<U<4>>,
    /// Symbols the first held byte has waited, up to `WAIT`.
    pub waited: Reg<U<32>>,
    /// The sequence number of the next frame.
    pub seq: Reg<U<4>>,
    /// The CRC so far.
    pub crc: Reg<U<8>>,
    /// The byte being sent, shifted right a bit a symbol.
    pub sh: Reg<U<8>>,
    /// The last bit sent.
    pub last: Reg<Bit>,
    /// How many equal bits in a row have been sent, where they count;
    /// zero inside a flag.
    pub run: Reg<U<3>>,
    /// The LED, as the line drives it. The port is `led`.
    pub lit: Reg<Bit>,
    /// Whether the calibration has asked the line to stop: the last
    /// value it sent on `hold`, kept until it sends another.
    pub stop: Reg<Bit>,
    /// The payload of the next frame.
    pub mem: Mem<U<8>, 16>,
}

impl<const SYM: usize, const MAX: usize, const WAIT: usize>
    CamLine<SYM, MAX, WAIT>
{
    /// The parameters the documents allow, checked where a line is
    /// built, so that a wrong one is an error of the compiler.
    const CHECKED: () = {
        assert!(SYM >= 1, "a symbol is at least one cycle");
        assert!(SYM <= u32::MAX as usize, "a symbol fits 32 bits of cycles");
        assert!(WAIT <= u32::MAX as usize, "a wait fits 32 bits");
        assert!(
            MAX >= 1 && MAX <= MAX_PAYLOAD,
            "a frame holds 1 to 13 bytes"
        );
    };
}

impl<const SYM: usize, const MAX: usize, const WAIT: usize> Default
    for CamLine<SYM, MAX, WAIT>
{
    fn default() -> Self {
        let () = Self::CHECKED;
        CamLine {
            tick: Reg::default(),
            phase: Reg::default(),
            bitn: Reg::default(),
            idx: Reg::default(),
            cnt: Reg::default(),
            waited: Reg::default(),
            seq: Reg::default(),
            crc: Reg::default(),
            sh: Reg::default(),
            last: Reg::default(),
            run: Reg::default(),
            lit: Reg::default(),
            stop: Reg::default(),
            mem: Mem::default(),
        }
    }
}

#[lower]
impl<const SYM: usize, const MAX: usize, const WAIT: usize> Unit
    for CamLine<SYM, MAX, WAIT>
{
    async fn run(
        &mut self,
        (bytes, hold): (Rx<U<8>>, Rx<Bit>),
        (led, held): (Out<Bit>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            let tick = self.tick.get();
            let phase = self.phase.get();
            let bitn = self.bitn.get();
            let idx = self.idx.get();
            let cnt = self.cnt.get();
            let waited = self.waited.get();
            let seq = self.seq.get();
            let crc = self.crc.get();
            let sh = self.sh.get();
            let last = self.last.get();
            let run = self.run.get();
            // `hold` is a channel, not a wire: the calibration runs after
            // the lines in `LedCam`, and a wire from it read here would
            // be a cycle late in the run and not in the netlist (#2262).
            // A channel is seen by both sides as the edge left it.
            let stop = self.stop.get();
            let told = hold.peek().is_some();
            let to = hold.recv_if(Bit::One).unwrap_or_default();
            let step = Bit::from(tick == U::<32>::from((SYM - 1) as u32));
            let flag = Bit::from(phase == 0);
            let frame = Bit::from(phase == 1);
            let parked = Bit::from(phase == 2);
            let parking = Bit::from(phase == 3);
            let quiet = parked | parking;
            let first = Bit::from(bitn == 0);
            let bit_end = Bit::from(bitn == 7);
            let flag_end = flag & bit_end;
            let in_crc = Bit::from(idx == cnt + 1);
            // Bytes are taken while no frame is under way, up to `MAX`,
            // and not in the step that starts a frame, so that the
            // header's length is the count the frame sends.
            let full = Bit::from(cnt == U::<4>::from(MAX as u8));
            let room = !frame & !full & !(step & flag_end);
            let take = room & bytes.peek().is_some();
            let byte = bytes.recv_if(room).unwrap_or_default();
            let held_some = Bit::from(cnt != 0);
            let patient = Bit::from(waited != U::<32>::from(WAIT as u32));
            let due = full | (held_some & !patient);
            let counting = held_some & !frame & patient;
            // The bit this symbol: a stuffed bit after five equal ones
            // in a frame or before a flag, else the frame's next bit or
            // the flag's.
            let stuff = Bit::from(run == 5) & (frame | (flag & first));
            let fbit = !(first | bit_end);
            let bit = mux(stuff, !last, mux(frame, sh.bit(0), fbit));
            let same = !(bit ^ last);
            let counted = mux(same, run + 1, U::<3>::from(1u8));
            let run_n = mux(
                stuff | frame | first,
                counted,
                mux(bit_end, U::<3>::from(1u8), U::<3>::from(0u8)),
            );
            let adv = step & !stuff & !quiet;
            let byte_end = frame & bit_end;
            let crc_n = crc8_step(crc, sh.bit(0));
            let next = mux(Bit::from(idx == cnt), crc_n, self.mem.read(idx));
            let header = cnt.concat::<4, 8>(seq);
            with!(self <= {
                tick: mux(step, U::<32>::from(0u32), tick + 1),
                take ? mem.at(cnt): byte,
                take ? cnt: cnt + 1,
                step & counting ? waited: waited + 1,
                step & !quiet ? { lit: bit, last: bit, run: run_n },
                adv ? bitn: bitn + 1,
                adv & frame ? sh: sh >> 1u32,
                adv & frame & !in_crc ? crc: crc_n,
                adv & byte_end & !in_crc ? { idx: idx + 1, sh: next },
                adv & byte_end & in_crc ? {
                    phase: 0,
                    cnt: 0,
                    idx: 0,
                    seq: seq + 1,
                },
                // The flag's last zero is shown for a whole symbol
                // before the line reports that it has stopped.
                adv & flag_end & stop ? phase: 3,
                step & parking ? phase: 2,
                adv & flag_end & !stop & due ? {
                    phase: 1,
                    idx: 0,
                    sh: header,
                    crc: 0,
                    waited: 0,
                },
                // Back from the calibration, a symbol starts afresh.
                parked & !stop ? { phase: 0, bitn: 0, tick: 0 },
                told ? stop: to,
            });
            led.set(self.lit.get());
            held.set(parked);
        }
    }
}
// end{line}

// begin{cal}
/// The calibration, and the pins: stops the four lines, shows the
/// pattern, and passes each LED its line's value, or the design's own
/// where it is not taken, inverted where `POL` says.
///
/// An LED in `guests` shows the pattern while it runs, and otherwise what it
/// would without. A line is dark when it stops, but a guest may be lit, and
/// the reader finds the pattern by four LEDs that light together. So if there
/// are guests, all four are dark for `CAL_LEAD` symbols before it.
///
/// A `SYM` of zero, an `EVERY` under `MIN_EVERY`, or a `POL` of more than four
/// bits is refused when it is built.
#[derive(Trace)]
pub struct CamCal<const SYM: usize, const EVERY: usize, const POL: usize> {
    /// Cycles into the symbol.
    pub tick: Reg<U<32>>,
    /// Symbols since the last calibration was asked for, up to `EVERY`;
    /// it counts while the pattern waits and shows too, so that one
    /// is asked for every `EVERY` symbols.
    pub timer: Reg<U<32>>,
    /// 0 lets the lines run, 1 waits for them to stop, 3 keeps all four
    /// dark before the pattern if there are guests, 2 shows the pattern.
    pub state: Reg<U<2>>,
    /// The symbol within the pattern, or within the dark before it.
    pub pos: Reg<U<5>>,
    /// The first calibration after reset has been asked for.
    pub begun: Reg<Bit>,
    /// The stop last sent to the lines.
    pub told: Reg<Bit>,
}

impl<const SYM: usize, const EVERY: usize, const POL: usize>
    CamCal<SYM, EVERY, POL>
{
    /// The parameters the documents allow, checked where the
    /// calibration is built.
    const CHECKED: () = {
        assert!(SYM >= 1, "a symbol is at least one cycle");
        assert!(SYM <= u32::MAX as usize, "a symbol fits 32 bits of cycles");
        assert!(
            EVERY >= MIN_EVERY && EVERY <= u32::MAX as usize,
            "calibrations at least MIN_EVERY symbols apart"
        );
        assert!(POL < 16, "a bit per LED, four LEDs");
    };
}

impl<const SYM: usize, const EVERY: usize, const POL: usize> Default
    for CamCal<SYM, EVERY, POL>
{
    fn default() -> Self {
        let () = Self::CHECKED;
        CamCal {
            tick: Reg::default(),
            timer: Reg::default(),
            state: Reg::default(),
            pos: Reg::default(),
            begun: Reg::default(),
            told: Reg::default(),
        }
    }
}

#[lower]
impl<const SYM: usize, const EVERY: usize, const POL: usize> Unit
    for CamCal<SYM, EVERY, POL>
{
    async fn run(
        &mut self,
        (h0, h1, h2, h3, l0, l1, l2, l3, own, take, guests): (
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<Bit>,
            In<U<4>>,
            In<U<4>>,
            In<U<4>>,
        ),
        (s0, s1, s2, s3, pins): (Tx<Bit>, Tx<Bit>, Tx<Bit>, Tx<Bit>, Out<U<4>>),
    ) {
        loop {
            DefaultClock::rising().await;
            let tick = self.tick.get();
            let timer = self.timer.get();
            let state = self.state.get();
            let pos = self.pos.get();
            let step = Bit::from(tick == U::<32>::from((SYM - 1) as u32));
            let running = Bit::from(state == 0);
            let waiting = Bit::from(state == 1);
            let showing = Bit::from(state == 2);
            let leading = Bit::from(state == 3);
            let ripe = Bit::from(timer == U::<32>::from(EVERY as u32));
            let all = h0.get() & h1.get() & h2.get() & h3.get();
            let none = !(h0.get() | h1.get() | h2.get() | h3.get());
            // A calibration is asked for only while no line says it is
            // stopped, so that a `held` left over from the last one
            // cannot answer the next: the lines leave a few cycles after
            // the stop is lifted, through the channel, and until then
            // the request waits, whatever `EVERY` is. After a reset no
            // line is stopped, so the first comes at once. It waits as
            // well until the lift has been sent and the channels have
            // room for the next stop, so that a request never comes
            // before the lines can be told.
            let room = s0.ready() & s1.ready() & s2.ready() & s3.ready();
            let told = self.told.get();
            let ask =
                running & (!self.begun.get() | ripe) & none & !told & room;
            let done = Bit::from(pos == U::<5>::from((CAL_LEN - 1) as u8));
            // The pattern at `pos`: all on, all off, then each alone.
            let on = Bit::from(pos < U::<5>::from(CAL_ON as u8));
            let one = Bit::from(pos >= U::<5>::from((CAL_ON + CAL_OFF) as u8));
            let k = (pos - U::<5>::from((CAL_ON + CAL_OFF) as u8)) >> 1u32;
            let kk = k.slice::<0, 2>();
            let solo = mux(
                Bit::from(kk == 0),
                U::<4>::from(1u8),
                mux(
                    Bit::from(kk == 1),
                    U::<4>::from(2u8),
                    mux(
                        Bit::from(kk == 2),
                        U::<4>::from(4u8),
                        U::<4>::from(8u8),
                    ),
                ),
            );
            let pattern =
                mux(on, U::<4>::from(15u8), mux(one, solo, U::<4>::from(0u8)));
            let lines = l3
                .get()
                .zext::<1>()
                .concat::<1, 2>(l2.get().zext::<1>())
                .concat::<1, 3>(l1.get().zext::<1>())
                .concat::<1, 4>(l0.get().zext::<1>());
            let dark = U::<4>::from(0u8);
            let led = Bit::from(pos == U::<5>::from((CAL_LEAD - 1) as u8));
            let mine = mux(showing, pattern, mux(leading, dark, lines));
            let guests = guests.get();
            let t = take.get() | mux(showing | leading, guests, dark);
            let shown = (t & mine) | (!t & own.get());
            // The stop goes to the lines when it changes. It is raised by
            // a request, which waits for room, and lifted after the whole
            // pattern, by which time a receiver that takes what it is
            // offered within a calibration's length has made room: each
            // line in `LedCam` takes it at the next edge. The check says
            // so, and no change is dropped while it holds.
            let stop = !running;
            let change = stop ^ told;
            check!(
                !change | room,
                "the lines have room for every change of the stop"
            );
            let tell = change & room;
            with!(self <= {
                tick: mux(step, U::<32>::from(0u32), tick + 1),
                step & !ripe ? timer: timer + 1,
                ask ? { state: 1, timer: 0, begun: Bit::One },
                // The pattern starts only once the stop has been sent, so
                // a `held` cannot answer a stop the lines never had.
                waiting & told & all ? {
                    state: mux(
                        guests == 0,
                        U::<2>::from(2u8),
                        U::<2>::from(3u8),
                    ),
                    pos: 0,
                    tick: 0,
                },
                step & leading ? pos: pos + 1,
                step & leading & led ? {
                    state: 2,
                    pos: 0,
                },
                step & showing ? pos: pos + 1,
                step & showing & done ? state: 0,
                tell ? told: stop,
            });
            pins.set(shown ^ U::<4>::from(POL as u8));
            if tell.to_bool() {
                s0.send(stop);
                s1.send(stop);
                s2.send(stop);
                s3.send(stop);
            }
        }
    }
}
// end{cal}

// begin{top}
/// Four LEDs as four serial lines, with the calibration.
///
/// `SYM`, `MAX` and `WAIT` are each line's, as in [`CamLine`]; `EVERY`
/// is the symbols from one calibration asked for to the next, and `POL`
/// a bit per LED that inverts it at the pin.
#[derive(Trace, Default)]
pub struct LedCam<
    const SYM: usize,
    const MAX: usize,
    const WAIT: usize,
    const EVERY: usize,
    const POL: usize,
> {
    /// The line on LED 0.
    pub line0: CamLine<SYM, MAX, WAIT>,
    /// The line on LED 1.
    pub line1: CamLine<SYM, MAX, WAIT>,
    /// The line on LED 2.
    pub line2: CamLine<SYM, MAX, WAIT>,
    /// The line on LED 3.
    pub line3: CamLine<SYM, MAX, WAIT>,
    /// The calibration and the pins.
    pub cal: CamCal<SYM, EVERY, POL>,
}

#[lower]
impl<
        const SYM: usize,
        const MAX: usize,
        const WAIT: usize,
        const EVERY: usize,
        const POL: usize,
    > Unit for LedCam<SYM, MAX, WAIT, EVERY, POL>
{
    async fn run(
        &mut self,
        (b0, b1, b2, b3, own, take): (
            Rx<U<8>>,
            Rx<U<8>>,
            Rx<U<8>>,
            Rx<U<8>>,
            In<U<4>>,
            In<U<4>>,
        ),
        pins: Out<U<4>>,
    ) {
        let (stop0_out, stop0) = chan::<Bit, DefaultClock>();
        let (stop1_out, stop1) = chan::<Bit, DefaultClock>();
        let (stop2_out, stop2) = chan::<Bit, DefaultClock>();
        let (stop3_out, stop3) = chan::<Bit, DefaultClock>();
        let (held0_out, held0) = signal::<Bit, DefaultClock>();
        let (held1_out, held1) = signal::<Bit, DefaultClock>();
        let (held2_out, held2) = signal::<Bit, DefaultClock>();
        let (held3_out, held3) = signal::<Bit, DefaultClock>();
        let (led0_out, led0) = signal::<Bit, DefaultClock>();
        let (led1_out, led1) = signal::<Bit, DefaultClock>();
        let (led2_out, led2) = signal::<Bit, DefaultClock>();
        let (led3_out, led3) = signal::<Bit, DefaultClock>();
        join!(
            self.line0.run((b0, stop0), (led0_out, held0_out)),
            self.line1.run((b1, stop1), (led1_out, held1_out)),
            self.line2.run((b2, stop2), (led2_out, held2_out)),
            self.line3.run((b3, stop3), (led3_out, held3_out)),
            self.cal.run(
                (
                    held0,
                    held1,
                    held2,
                    held3,
                    led0,
                    led1,
                    led2,
                    led3,
                    own,
                    take,
                    tie(U::<4>::from(0u8))
                ),
                (stop0_out, stop1_out, stop2_out, stop3_out, pins),
            ),
        )
        .await;
    }
}
// end{top}

/// The part on the AX7A200B, with a text on each line.
pub mod board;
pub mod ecc;
pub mod pictures;
pub mod round;

/// Every combination of five brightness levels on the four LEDs, in
/// blocks with their own calibration, for measuring only (issue 2282).
pub mod combos;

/// One line on LED 3, and the other three LEDs the design's own.
pub mod one;

/// Four steady brightness levels on the AX7A200B's LEDs, after the
/// calibration, for measuring only (issue 2282).
pub mod levels;
/// A table of symbols on the four LEDs, shown over and over: the
/// hardware of the combinations and of the text (issue 2282).
pub mod table;
/// A text in the code of [`ecc`] and [`round`], as a table for
/// [`table::LedTable`] (issue 2282).
pub mod text;

/// The reader's half that needs no pictures: symbols in, frames out.
///
/// A symbol is a bool, true for a lit LED. The reader of pictures finds
/// the symbols in time; this finds the flags in them, takes the stuffed
/// bits out, and checks each frame.
pub mod read {
    use super::FLAG;

    /// One step of the CRC-8 over one bit, as the line computes it.
    pub fn crc8_step(crc: u8, bit: bool) -> u8 {
        let inv = bit ^ (crc & 0x80 != 0);
        (crc << 1) ^ if inv { 0x07 } else { 0 }
    }

    /// The CRC-8 of bytes sent low bit first.
    pub fn crc8(bytes: &[u8]) -> u8 {
        let mut crc = 0u8;
        for b in bytes {
            for i in 0..8 {
                crc = crc8_step(crc, (b >> i) & 1 != 0);
            }
        }
        crc
    }

    /// What the reader made of one stretch between two flags.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Event {
        /// A frame whose length and CRC were right.
        Frame {
            /// Its sequence number, 0 to 15.
            seq: u8,
            /// Its payload.
            payload: Vec<u8>,
        },
        /// Bits between two flags that were not a frame: a wrong CRC, a
        /// wrong length, a run of six zeros, or a count of bits that is
        /// not whole bytes.
        Bad,
    }

    /// The most raw symbols a frame of `MAX_PAYLOAD` bytes can take,
    /// and its flag, and a margin: a reader that sees more without a
    /// flag has lost the line. A stuffed bit starts a run of one, so at
    /// worst one bit in four is stuffed after the first five.
    const RAW_MAX: usize = 8 * (super::MAX_PAYLOAD + 2) * 5 / 4 + 16;

    /// Frames from symbols, one symbol at a time.
    #[derive(Default)]
    pub struct Deframer {
        /// The last eight symbols, oldest in the high bit.
        window: u8,
        /// How many symbols the window holds, up to eight.
        filled: u8,
        /// Whether a flag has been seen, so that a frame can start.
        synced: bool,
        /// The raw symbols since the last flag, stuffing still in.
        raw: Vec<bool>,
    }

    impl Deframer {
        /// A reader that has seen nothing.
        pub fn new() -> Self {
            Self::default()
        }

        /// Forget everything: after a calibration, or a gap in the
        /// pictures too long to bridge.
        pub fn reset(&mut self) {
            *self = Self::default();
        }

        /// Takes one symbol, and gives back an event when it ends a
        /// flag that closes some bits. Two flags with nothing between
        /// them, as an idle line sends, give nothing.
        pub fn push(&mut self, s: bool) -> Option<Event> {
            self.window = (self.window << 1) | s as u8;
            self.filled = (self.filled + 1).min(8);
            self.raw.push(s);
            let flag_byte = FLAG.iter().fold(0u8, |a, &b| (a << 1) | b as u8);
            if self.filled == 8 && self.window == flag_byte {
                // The flag is the last eight raw symbols; what came
                // before it is the frame, stuffing and all. The window
                // outlives a clearing of `raw`, so a flag can complete
                // with fewer than eight raw symbols, two flags sharing
                // a zero or a clearing inside a flag; it is a flag all
                // the same, and closes nothing.
                let ev = if self.synced && self.raw.len() > 8 {
                    Some(frame(&self.raw[..self.raw.len() - 8]))
                } else {
                    None
                };
                self.synced = true;
                self.raw.clear();
                return ev;
            }
            if self.raw.len() > RAW_MAX {
                // No flag for longer than any frame: a calibration, or
                // a constant LED. Wait for the next flag.
                self.synced = false;
                self.raw.clear();
            }
            None
        }
    }

    /// The bits of raw symbols between two flags, stuffing taken out:
    /// after five equal symbols the next must differ, and is dropped.
    /// The run starts as the flag left it, one zero. `None` where the
    /// sixth symbol does not differ.
    fn destuff(raw: &[bool]) -> Option<Vec<bool>> {
        let mut bits = Vec::with_capacity(raw.len());
        let (mut last, mut run) = (false, 1u8);
        for &s in raw {
            if run == 5 {
                if s == last {
                    return None;
                }
                last = s;
                run = 1;
                continue;
            }
            bits.push(s);
            run = if s == last { run + 1 } else { 1 };
            last = s;
        }
        // A sender stuffs after five equal bits even before a flag, so
        // a frame never ends on a run of five.
        (run < 5).then_some(bits)
    }

    /// The raw symbols between two flags, as a frame or not.
    fn frame(raw: &[bool]) -> Event {
        let Some(bits) = destuff(raw) else {
            return Event::Bad;
        };
        if bits.len() % 8 != 0 || bits.len() < 24 {
            return Event::Bad;
        }
        let bytes: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().rev().fold(0u8, |a, &b| (a << 1) | b as u8))
            .collect();
        let (head, rest) = bytes.split_first().expect("three bytes");
        let (crc, payload) = rest.split_last().expect("two bytes");
        let len = (head >> 4) as usize;
        if len == 0 || len > super::MAX_PAYLOAD || payload.len() != len {
            return Event::Bad;
        }
        if crc8(&bytes[..bytes.len() - 1]) != *crc {
            return Event::Bad;
        }
        Event::Frame {
            seq: head & 15,
            payload: payload.to_vec(),
        }
    }

    /// The symbols a line sends for one frame, flag first, stuffing in:
    /// the model of the sender the tests check the unit against, and
    /// that the reader's tests start from.
    pub fn encode(seq: u8, payload: &[u8], run: &mut (bool, u8)) -> Vec<bool> {
        assert!(
            (1..=super::MAX_PAYLOAD).contains(&payload.len()),
            "a frame holds 1 to 13 bytes"
        );
        let mut out = Vec::new();
        let put = |b: bool, run: &mut (bool, u8), out: &mut Vec<bool>| {
            if run.1 == 5 {
                out.push(!run.0);
                *run = (!run.0, 1);
            }
            out.push(b);
            *run = if b == run.0 { (b, run.1 + 1) } else { (b, 1) };
        };
        // The flag's first bit counts with what came before; its ones
        // do not count, and its last zero starts a run.
        put(false, run, &mut out);
        out.extend_from_slice(&FLAG[1..]);
        *run = (false, 1);
        let mut bytes = vec![(payload.len() as u8) << 4 | (seq & 15)];
        bytes.extend_from_slice(payload);
        bytes.push(crc8(&bytes));
        for b in bytes {
            for i in 0..8 {
                put((b >> i) & 1 != 0, run, &mut out);
            }
        }
        out
    }

    /// One flag alone, as an idle line sends it.
    pub fn idle(run: &mut (bool, u8)) -> Vec<bool> {
        let mut out = Vec::new();
        if run.1 == 5 {
            out.push(!run.0);
        }
        out.extend_from_slice(&FLAG);
        *run = (false, 1);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::read::{encode, idle, Deframer, Event};
    use super::*;
    use txhdl::comp::{chan, signal, Running};

    /// A small random source with a fixed seed, splitmix64.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
    }

    /// Every event the reader gives for some symbols.
    fn events(syms: &[bool]) -> Vec<Event> {
        let mut d = Deframer::new();
        syms.iter().filter_map(|&s| d.push(s)).collect()
    }

    fn frame_of(seq: u8, payload: &[u8]) -> Event {
        Event::Frame {
            seq: seq & 15,
            payload: payload.to_vec(),
        }
    }

    /// Frames come back from their own symbols, exactly, with nothing
    /// for idle flags, wherever the reader starts.
    #[test]
    fn deframer_reads_encoded_frames() {
        let mut run = (false, 0u8);
        let mut syms = idle(&mut run);
        let frames: Vec<Vec<u8>> = vec![
            vec![0xff; 13],
            vec![0x00; 13],
            vec![0x7e, 0x7e, 0x3f],
            vec![0xf0],
            (0..8u8).collect(),
        ];
        for (k, f) in frames.iter().enumerate() {
            syms.extend(encode(k as u8, f, &mut run));
            for _ in 0..k {
                syms.extend(idle(&mut run));
            }
        }
        syms.extend(idle(&mut run));
        let all: Vec<Event> = frames
            .iter()
            .enumerate()
            .map(|(k, f)| frame_of(k as u8, f))
            .collect();
        // The first frame's flag starts at symbol 8; a reader that
        // starts after that joins at the second frame.
        for start in 0..20 {
            let want = if start <= 8 { &all[..] } else { &all[1..] };
            assert_eq!(events(&syms[start..]), want, "start {start}");
        }
    }

    /// Ten thousand random frames of random lengths, with random idle
    /// flags between them, come back exactly.
    #[test]
    fn deframer_reads_random_frames() {
        let mut rng = Rng(2247);
        let mut run = (false, 0u8);
        let mut syms = idle(&mut run);
        let mut want = Vec::new();
        for k in 0..10_000u32 {
            let len = 1 + (rng.next() % MAX_PAYLOAD as u64) as usize;
            let p: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            syms.extend(encode(k as u8, &p, &mut run));
            want.push(frame_of(k as u8, &p));
            for _ in 0..rng.next() % 3 {
                syms.extend(idle(&mut run));
            }
        }
        syms.extend(idle(&mut run));
        assert_eq!(events(&syms), want);
    }

    /// Each symbol of a frame flipped in turn, for fifty random frames:
    /// the next frame is always whole, and a wrong payload comes out
    /// under once in a hundred flips. A flip that adds or takes away a
    /// stuffed bit moves the rest of the frame, and the CRC then passes
    /// it about once in 256, which is the rate the design states.
    #[test]
    fn deframer_flips_one_symbol_at_a_time() {
        let mut rng = Rng(2248);
        let b: Vec<u8> = vec![1, 2, 3];
        let (mut flips, mut wrong) = (0usize, 0usize);
        for _ in 0..50 {
            let a: Vec<u8> = (0..8).map(|_| rng.next() as u8).collect();
            let mut run = (false, 0u8);
            let mut syms = idle(&mut run);
            let from = syms.len() + 8;
            syms.extend(encode(0, &a, &mut run));
            let to = syms.len();
            syms.extend(encode(1, &b, &mut run));
            syms.extend(idle(&mut run));
            for i in from..to {
                let mut bad = syms.clone();
                bad[i] = !bad[i];
                let got = events(&bad);
                flips += 1;
                if got.iter().any(|e| {
                    !matches!(e, Event::Bad)
                        && *e != frame_of(0, &a)
                        && *e != frame_of(1, &b)
                }) {
                    wrong += 1;
                }
                assert_eq!(got.last(), Some(&frame_of(1, &b)), "symbol {i}");
            }
        }
        assert!(wrong * 100 < flips, "{wrong} wrong in {flips} flips");
    }

    /// Two flags that share a zero, which one wrong symbol before a
    /// flag makes: a flag each, and no panic.
    #[test]
    fn deframer_two_flags_share_a_zero() {
        let mut syms: Vec<bool> = FLAG.to_vec();
        syms.extend_from_slice(&FLAG[1..]);
        let mut run = (false, 1u8);
        syms.extend(encode(5, &[1, 2], &mut run));
        syms.extend(idle(&mut run));
        assert_eq!(events(&syms), vec![frame_of(5, &[1, 2])]);
    }

    /// A lit LED of every length around where the reader gives up on
    /// the line, then a flag, a frame and a flag: read every time.
    #[test]
    fn deframer_after_every_length_of_light() {
        for n in 150..=330 {
            let mut syms = vec![true; n];
            let mut run = (false, 0u8);
            syms.extend(idle(&mut run));
            syms.extend(encode(7, &[0x42, 0x24], &mut run));
            syms.extend(idle(&mut run));
            let got = events(&syms);
            assert_eq!(got.last(), Some(&frame_of(7, &[0x42, 0x24])), "{n}");
        }
    }

    /// A constant LED, for longer than a frame, is no frame and no
    /// panic, and the reader finds the line again after it.
    #[test]
    fn deframer_survives_a_constant_led() {
        let mut run = (false, 0u8);
        let mut syms = idle(&mut run);
        syms.extend(vec![true; 100_000]);
        syms.extend(vec![false; 100]);
        let mut run = (false, 0u8);
        syms.extend(idle(&mut run));
        syms.extend(encode(3, &[9, 8, 7], &mut run));
        syms.extend(idle(&mut run));
        assert_eq!(events(&syms), vec![frame_of(3, &[9, 8, 7])]);
    }

    /// The CRC of the line is the reader's.
    #[test]
    fn crc_agrees() {
        let mut hw = U::<8>::from(0u8);
        let bytes = [0x35u8, 0x00, 0xff, 0x80];
        for b in bytes {
            for i in 0..8 {
                hw = crc8_step(hw, Bit::from((b >> i) & 1 != 0));
            }
        }
        assert_eq!(hw.raw() as u8, read::crc8(&bytes));
    }

    /// One line run with bytes always ready: its symbols are the
    /// model's, `encode` of each frame in turn, sampled in the middle of
    /// each of the line's own symbols.
    fn line_symbols<const MAX: usize>(
        sent: &[u8],
        symbols: usize,
    ) -> Vec<bool> {
        const SYM: usize = 3;
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let (_hold_tx, hold) = chan::<Bit, DefaultClock>();
        let (led_o, led) = signal::<Bit, DefaultClock>();
        let (held_o, held) = signal::<Bit, DefaultClock>();
        let mut line = CamLine::<SYM, MAX, 1000>::default();
        let tick = line.tick;
        let mut sim = Running::new(line.run((rx, hold), (led_o, held_o)));
        let mut next = 0;
        let mut out = Vec::new();
        // The first symbol starts after the first step.
        let mut started = false;
        while out.len() < symbols {
            if next < sent.len() && tx.ready().to_bool() {
                tx.send(U::from(sent[next]));
                next += 1;
            }
            sim.cycle();
            assert_eq!(held.get(), Bit::Zero);
            let t = tick.get().raw() as usize;
            if t == 0 {
                started = true;
            }
            if started && t == SYM / 2 {
                out.push(led.get().to_bool());
            }
        }
        out
    }

    /// The line sends exactly what the model sends: frames of `MAX`
    /// bytes, the worst bytes for stuffing among them, and a sequence
    /// number that wraps past 15.
    #[test]
    fn line_matches_the_model() {
        let sent: Vec<u8> =
            vec![0x00, 0xff, 0x7e, 0xf0, 0x0f, 0xaa, 0x55, 0x81, 0x7f, 0xfe];
        let mut run = (false, 0u8);
        let mut want = Vec::new();
        for (k, f) in sent.chunks(5).enumerate() {
            want.extend(encode(k as u8, f, &mut run));
        }
        // Then an idle flag, with a stuffed bit first if the frame ended
        // on five equal bits.
        let tail = idle(&mut run.clone());
        let got = line_symbols::<5>(&sent, want.len() + tail.len());
        assert_eq!(&got[..want.len()], &want[..]);
        assert_eq!(&got[want.len()..], &tail[..]);
        let sent: Vec<u8> = (0..20u8).collect();
        let mut run = (false, 0u8);
        let mut want = Vec::new();
        for (k, f) in sent.chunks(1).enumerate() {
            want.extend(encode(k as u8, f, &mut run));
        }
        let got = line_symbols::<1>(&sent, want.len());
        assert_eq!(got, want);
    }

    /// One line with a short frame: bytes that stop coming leave after
    /// `WAIT` symbols, and the line stops at a flag's end when told to,
    /// showing that flag's last zero for a whole symbol first.
    #[test]
    fn line_waits_and_stops() {
        const SYM: usize = 3;
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let (hold_tx, hold) = chan::<Bit, DefaultClock>();
        let (led_o, led) = signal::<Bit, DefaultClock>();
        let (held_o, held) = signal::<Bit, DefaultClock>();
        let mut line = CamLine::<SYM, 5, 40>::default();
        let mut sim = Running::new(line.run((rx, hold), (led_o, held_o)));
        let sent: Vec<u8> = (0..23u8).map(|i| i.wrapping_mul(37)).collect();
        let mut next = 0;
        let mut d = Deframer::new();
        let mut got = Vec::new();
        for t in 0..SYM * 4000 {
            if next < sent.len() && tx.ready().to_bool() {
                tx.send(U::from(sent[next]));
                next += 1;
            }
            sim.cycle();
            if t % SYM == SYM / 2 {
                if let Some(Event::Frame { payload, .. }) =
                    d.push(led.get().to_bool())
                {
                    assert!(payload.len() <= 5);
                    got.extend(payload);
                }
            }
        }
        assert_eq!(got, sent);
        // Told to stop, it stops within a flag and a symbol, and the LED
        // has been dark for at least a symbol when it says so.
        let mut dark = 0;
        let mut stopped_at = None;
        hold_tx.send(Bit::One);
        for t in 0..SYM * 40 {
            sim.cycle();
            dark = if led.get().to_bool() { 0 } else { dark + 1 };
            if held.get().to_bool() {
                stopped_at = Some(t);
                break;
            }
        }
        assert!(stopped_at.is_some_and(|t| t <= SYM * 10), "{stopped_at:?}");
        assert!(dark >= SYM, "dark for {dark} cycles");
        // Let go, it says so within a few edges, and sends again.
        for _ in 0..SYM * 5 {
            sim.cycle();
        }
        assert!(held.get().to_bool(), "it stays stopped until let go");
        hold_tx.send(Bit::Zero);
        let mut left = None;
        for t in 0..4 {
            sim.cycle();
            if !held.get().to_bool() {
                left = Some(t);
                break;
            }
        }
        assert!(left.is_some(), "it did not leave when let go");
        let more: Vec<u8> = vec![0x11, 0x22, 0x33];
        let mut next = 0;
        let mut again = Vec::new();
        for t in 0..SYM * 400 {
            if next < more.len() && tx.ready().to_bool() {
                tx.send(U::from(more[next]));
                next += 1;
            }
            sim.cycle();
            assert!(!held.get().to_bool(), "stopped again at {t}");
            if t % SYM == SYM / 2 {
                if let Some(Event::Frame { payload, .. }) =
                    d.push(led.get().to_bool())
                {
                    again.extend(payload);
                }
            }
        }
        assert_eq!(again, more, "the bytes after the stop");
    }

    /// The whole part, run long enough for calibrations to fall in the
    /// middle of the traffic: every line's bytes come back, each
    /// pattern is ten on, ten off and each LED alone, and `POL` inverts
    /// the pins it names.
    #[test]
    fn four_lines_and_the_pattern() {
        four_lines::<300>();
    }

    /// The same at the shortest period the part allows, where a request
    /// comes soonest after the lines are let go.
    #[test]
    fn four_lines_at_the_shortest_period() {
        four_lines::<MIN_EVERY>();
    }

    fn four_lines<const EVERY: usize>() {
        const SYM: usize = 3;
        const POL: usize = 0b0101;
        let (tx0, rx0) = chan::<U<8>, DefaultClock>();
        let (tx1, rx1) = chan::<U<8>, DefaultClock>();
        let (tx2, rx2) = chan::<U<8>, DefaultClock>();
        let (tx3, rx3) = chan::<U<8>, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut cam = LedCam::<SYM, 8, 20, EVERY, POL>::default();
        let ticks = [
            cam.line0.tick,
            cam.line1.tick,
            cam.line2.tick,
            cam.line3.tick,
        ];
        let (cal_tick, cal_state) = (cam.cal.tick, cam.cal.state);
        let mut sim =
            Running::new(cam.run((rx0, rx1, rx2, rx3, own, take), pins_o));
        let txs = [tx0, tx1, tx2, tx3];
        let sent: Vec<Vec<u8>> = (0..4u8)
            .map(|k| (0..60u8).map(|i| i.wrapping_mul(29) ^ (k << 6)).collect())
            .collect();
        let mut next = [0usize; 4];
        let mut decks: Vec<Deframer> =
            (0..4).map(|_| Deframer::new()).collect();
        let mut got: Vec<Vec<u8>> = vec![Vec::new(); 4];
        let mut patterns: Vec<Vec<u8>> = Vec::new();
        let mut showing = false;
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        for c in 0..SYM * 4000 {
            for k in 0..4 {
                if next[k] < sent[k].len() && txs[k].ready().to_bool() {
                    txs[k].send(U::from(sent[k][next[k]]));
                    next[k] += 1;
                }
            }
            sim.cycle();
            // The first calibration is asked for at the first edge.
            if c == 0 {
                assert_eq!(cal_state.get().raw(), 1, "asked at once");
            }
            let p = pins.get().raw() as u8 ^ POL as u8;
            let now = cal_state.get().raw() == 2;
            if now && !showing {
                patterns.push(Vec::new());
            }
            showing = now;
            if showing && cal_tick.get().raw() as usize == SYM / 2 {
                patterns.last_mut().expect("begun").push(p);
            }
            for k in 0..4 {
                if !showing && ticks[k].get().raw() as usize == SYM / 2 {
                    if let Some(Event::Frame { payload, .. }) =
                        decks[k].push(p >> k & 1 != 0)
                    {
                        got[k].extend(payload);
                    }
                }
            }
        }
        for k in 0..4 {
            assert_eq!(got[k], sent[k], "line {k}");
        }
        let mut want = vec![15u8; CAL_ON];
        want.extend(vec![0u8; CAL_OFF]);
        for k in 0..4 {
            want.extend(vec![1u8 << k; CAL_EACH]);
        }
        assert!(patterns.len() >= 3, "{} calibrations", patterns.len());
        for (i, pat) in patterns.iter().enumerate() {
            assert_eq!(pat, &want, "calibration {i}");
        }
    }

    /// A line that never lets go of `held` holds back the calibrations,
    /// and nothing else: none is asked for while it says it is stopped,
    /// the stop is never raised, so the other lines are never stopped,
    /// and the pins go on showing them.
    #[test]
    fn a_line_stuck_stopped_holds_back_only_the_calibration() {
        let (h0o, h0) = signal::<Bit, DefaultClock>();
        let (h1o, h1) = signal::<Bit, DefaultClock>();
        let (h2o, h2) = signal::<Bit, DefaultClock>();
        let (h3o, h3) = signal::<Bit, DefaultClock>();
        let (l0o, l0) = signal::<Bit, DefaultClock>();
        let (l1o, l1) = signal::<Bit, DefaultClock>();
        let (l2o, l2) = signal::<Bit, DefaultClock>();
        let (l3o, l3) = signal::<Bit, DefaultClock>();
        let (s0, r0) = chan::<Bit, DefaultClock>();
        let (s1, r1) = chan::<Bit, DefaultClock>();
        let (s2, r2) = chan::<Bit, DefaultClock>();
        let (s3, r3) = chan::<Bit, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut cal = CamCal::<2, MIN_EVERY, 0>::default();
        let state = cal.state;
        let mut sim = Running::new(cal.run(
            (h0, h1, h2, h3, l0, l1, l2, l3, own, take, tie(U::from(0u8))),
            (s0, s1, s2, s3, pins_o),
        ));
        let lines = [l0o, l1o, l2o, l3o];
        let stops = [r0, r1, r2, r3];
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        h0o.set(Bit::Zero);
        h1o.set(Bit::Zero);
        h2o.set(Bit::One);
        h3o.set(Bit::Zero);
        for t in 0..2 * MIN_EVERY * 4 {
            let lit = (t / 3 % 16) as u8;
            for (k, o) in lines.iter().enumerate() {
                o.set(Bit::from_bool(lit >> k & 1 != 0));
            }
            sim.cycle();
            for (k, rx) in stops.iter().enumerate() {
                assert_eq!(rx.recv(), None, "a stop to line {k} at {t}");
            }
            assert_eq!(state.get().raw(), 0, "a calibration at {t}");
            // The pins follow the lines' LEDs at the same edge.
            let p = pins.get().raw() as u8;
            assert_eq!(p, lit, "pins at {t}");
        }
    }

    /// A `held` left over from a calibration does not answer the next
    /// request: with the period already up when a pattern ends, the stop
    /// is lifted, no request comes while any line still says it is
    /// stopped, and the next comes, with its stop, once all have left.
    #[test]
    fn a_held_left_over_waits_for_the_next_request() {
        let (h0o, h0) = signal::<Bit, DefaultClock>();
        let (h1o, h1) = signal::<Bit, DefaultClock>();
        let (h2o, h2) = signal::<Bit, DefaultClock>();
        let (h3o, h3) = signal::<Bit, DefaultClock>();
        let (_l0o, l0) = signal::<Bit, DefaultClock>();
        let (_l1o, l1) = signal::<Bit, DefaultClock>();
        let (_l2o, l2) = signal::<Bit, DefaultClock>();
        let (_l3o, l3) = signal::<Bit, DefaultClock>();
        let (s0, r0) = chan::<Bit, DefaultClock>();
        let (s1, r1) = chan::<Bit, DefaultClock>();
        let (s2, r2) = chan::<Bit, DefaultClock>();
        let (s3, r3) = chan::<Bit, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, _pins) = signal::<U<4>, DefaultClock>();
        let mut cal = CamCal::<1, MIN_EVERY, 0>::default();
        let state = cal.state;
        let mut sim = Running::new(cal.run(
            (h0, h1, h2, h3, l0, l1, l2, l3, own, take, tie(U::from(0u8))),
            (s0, s1, s2, s3, pins_o),
        ));
        let helds = [h0o, h1o, h2o, h3o];
        let stops = [r0, r1, r2, r3];
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let set = |v: bool| {
            for h in &helds {
                h.set(Bit::from_bool(v));
            }
        };
        // What each line was last sent, as the lines would keep it.
        let mut kept = [None; 4];
        macro_rules! step {
            () => {
                sim.cycle();
                for (k, rx) in stops.iter().enumerate() {
                    if let Some(v) = rx.recv() {
                        kept[k] = Some(v);
                    }
                }
            };
        }
        set(false);
        // The first request, at once; the lines are slow to stop, past
        // the period, so that it is up when the pattern ends.
        step!();
        assert_eq!(state.get().raw(), 1, "asked at once");
        for _ in 0..MIN_EVERY + 4 {
            step!();
        }
        assert_eq!(kept, [Some(Bit::One); 4], "told to stop");
        assert_eq!(state.get().raw(), 1, "waits for the lines");
        set(true);
        let mut t = 0;
        while state.get().raw() != 0 || t < 3 {
            step!();
            t += 1;
            assert!(t < 4 * CAL_LEN, "the pattern did not end");
        }
        // The pattern is over and the period up, but the lines still
        // say they are stopped: the stop is lifted, and nothing is
        // asked for.
        for t in 0..20 {
            step!();
            assert_eq!(state.get().raw(), 0, "asked at {t} with held high");
        }
        assert_eq!(kept, [Some(Bit::Zero); 4], "let go");
        // Three lines leave, one stays: still nothing is asked for.
        for h in &helds[..3] {
            h.set(Bit::Zero);
        }
        for t in 0..10 {
            step!();
            assert_eq!(state.get().raw(), 0, "asked at {t} with one held");
        }
        helds[3].set(Bit::Zero);
        let mut asked = None;
        for t in 0..4 {
            step!();
            if state.get().raw() == 1 {
                asked = Some(t);
                break;
            }
        }
        assert!(asked.is_some(), "no request once the lines left");
        step!();
        step!();
        assert_eq!(kept, [Some(Bit::One); 4], "told to stop again");
    }

    /// The order of the stop, held to by `CamCal` itself: the pattern
    /// does not start before the stop has been sent, even with every
    /// `held` already high; and after the pattern, with the period up
    /// and no line stopped, the next request waits while the channels
    /// are full. A channel holds two: here the lines take nothing, so
    /// the stop and the lift fill it, and the request waits until they
    /// are taken. Every change is delivered, in order, and the check on
    /// room never fails.
    #[test]
    fn the_gates_keep_the_order() {
        let (h0o, h0) = signal::<Bit, DefaultClock>();
        let (h1o, h1) = signal::<Bit, DefaultClock>();
        let (h2o, h2) = signal::<Bit, DefaultClock>();
        let (h3o, h3) = signal::<Bit, DefaultClock>();
        let (_l0o, l0) = signal::<Bit, DefaultClock>();
        let (_l1o, l1) = signal::<Bit, DefaultClock>();
        let (_l2o, l2) = signal::<Bit, DefaultClock>();
        let (_l3o, l3) = signal::<Bit, DefaultClock>();
        let (s0, r0) = chan::<Bit, DefaultClock>();
        let (s1, r1) = chan::<Bit, DefaultClock>();
        let (s2, r2) = chan::<Bit, DefaultClock>();
        let (s3, r3) = chan::<Bit, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, _pins) = signal::<U<4>, DefaultClock>();
        let mut cal = CamCal::<1, MIN_EVERY, 0>::default();
        let state = cal.state;
        let mut sim = Running::new(cal.run(
            (h0, h1, h2, h3, l0, l1, l2, l3, own, take, tie(U::from(0u8))),
            (s0, s1, s2, s3, pins_o),
        ));
        let helds = [h0o, h1o, h2o, h3o];
        let stops = [r0, r1, r2, r3];
        own_o.set(U::from(0u8));
        take_o.set(U::from(15u8));
        let set = |v: bool| {
            for h in &helds {
                h.set(Bit::from_bool(v));
            }
        };
        // Everything each line was sent, in order; the lines take what
        // is offered only while `take_now` is set, and not at first.
        let mut got: [Vec<Bit>; 4] = Default::default();
        let mut take_now = false;
        macro_rules! step {
            () => {
                sim.cycle();
                if take_now {
                    for (k, rx) in stops.iter().enumerate() {
                        if let Some(v) = rx.recv() {
                            got[k].push(v);
                        }
                    }
                }
            };
        }
        set(false);
        step!();
        assert_eq!(state.get().raw(), 1, "asked at once");
        // Every line says at once that it is stopped, before the stop
        // has gone out: the pattern still waits for the stop.
        set(true);
        step!();
        assert_eq!(state.get().raw(), 1, "shown before the stop was sent");
        step!();
        assert_eq!(state.get().raw(), 2, "the pattern once the stop is sent");
        // The lines leave while the pattern shows, so once the period
        // is up nothing but the gates holds the next request.
        set(false);
        let mut t = 0;
        while state.get().raw() != 0 {
            step!();
            t += 1;
            assert!(t < 2 * CAL_LEN, "the pattern did not end");
        }
        // Run on until the period is up: the stop and the lift fill the
        // channels, and nothing is asked for.
        for t in 0..MIN_EVERY {
            step!();
            assert_eq!(state.get().raw(), 0, "asked at {t} with no room");
        }
        // The lines take the stop and the lift: the next request comes,
        // and its stop.
        take_now = true;
        let mut asked = None;
        for t in 0..6 {
            step!();
            if state.get().raw() == 1 {
                asked = Some(t);
                break;
            }
        }
        assert!(asked.is_some(), "no request once the lines took both");
        for _ in 0..3 {
            step!();
        }
        for (k, g) in got.iter().enumerate() {
            assert_eq!(
                g,
                &vec![Bit::One, Bit::Zero, Bit::One],
                "what line {k} was sent"
            );
        }
    }

    /// An LED not taken shows the design's own value, before `POL`.
    #[test]
    fn own_and_take() {
        let (_tx0, rx0) = chan::<U<8>, DefaultClock>();
        let (_tx1, rx1) = chan::<U<8>, DefaultClock>();
        let (_tx2, rx2) = chan::<U<8>, DefaultClock>();
        let (_tx3, rx3) = chan::<U<8>, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (take_o, take) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut cam = LedCam::<2, 8, 20, 300, 0b1000>::default();
        let mut sim =
            Running::new(cam.run((rx0, rx1, rx2, rx3, own, take), pins_o));
        take_o.set(U::from(0b0111u8));
        for t in 0..400u32 {
            let mine = (t / 7 % 2) as u8;
            own_o.set(U::from(mine << 3));
            sim.cycle();
            let p = pins.get().raw() as u8;
            if t > 2 {
                let was = ((t - 1) / 7 % 2) as u8;
                let seen = p >> 3 & 1;
                assert!(seen == 1 - mine || seen == 1 - was, "cycle {t}");
            }
        }
    }

    /// The reader's rejections, one by one, and its reset.
    #[test]
    fn deframer_rejects() {
        // Bytes sent low bit first with stuffing, between two flags,
        // whatever they say.
        fn raw(bytes: &[u8]) -> Vec<bool> {
            let mut out = FLAG.to_vec();
            let (mut last, mut run) = (false, 1u8);
            for b in bytes {
                for i in 0..8 {
                    let s = (b >> i) & 1 != 0;
                    if run == 5 {
                        out.push(!last);
                        last = !last;
                        run = 1;
                    }
                    out.push(s);
                    run = if s == last { run + 1 } else { 1 };
                    last = s;
                }
            }
            if run == 5 {
                out.push(!last);
            }
            out.extend_from_slice(&FLAG);
            out
        }
        let ok = |len: u8, p: &[u8]| {
            let mut v = vec![len << 4 | 3];
            v.extend_from_slice(p);
            v.push(read::crc8(&v));
            v
        };
        assert_eq!(events(&raw(&ok(2, &[5, 6]))), vec![frame_of(3, &[5, 6])]);
        let mut wrong_crc = ok(2, &[5, 6]);
        wrong_crc[3] ^= 1;
        assert_eq!(events(&raw(&wrong_crc)), vec![Event::Bad]);
        assert_eq!(events(&raw(&ok(3, &[5, 6]))), vec![Event::Bad]);
        assert_eq!(events(&raw(&ok(0, &[]))), vec![Event::Bad]);
        let long: Vec<u8> = vec![1; 14];
        let mut v = vec![14u8 << 4];
        v.extend_from_slice(&long);
        v.push(read::crc8(&v));
        assert_eq!(events(&raw(&v)), vec![Event::Bad]);
        assert_eq!(events(&raw(&[0x10, 0x01])), vec![Event::Bad]);
        // Six zeros in a row, and a count of bits that is not bytes.
        let mut six = FLAG.to_vec();
        six.extend([true, false, false, false, false, false, false, true]);
        six.extend_from_slice(&FLAG);
        assert_eq!(events(&six), vec![Event::Bad]);
        let mut odd = FLAG.to_vec();
        odd.extend(std::iter::repeat_n([true, false], 13).flatten());
        odd.extend_from_slice(&FLAG);
        assert_eq!(events(&odd), vec![Event::Bad]);
        // A reset forgets the flag it had seen.
        let mut d = Deframer::new();
        let good = raw(&ok(1, &[9]));
        let (head, tail) = good.split_at(12);
        for &s in head {
            d.push(s);
        }
        d.reset();
        let after: Vec<Event> =
            tail.iter().filter_map(|&s| d.push(s)).collect();
        assert!(after.is_empty(), "{after:?}");
    }

    /// The part lowers, with an instance per line.
    #[test]
    fn lowers() {
        let net = LedCam::<4, 8, 40, 600, 15>::lowered("ledcam");
        let v = net.verilog();
        assert!(v.contains("module ledcam"));
        for k in 0..4 {
            assert!(v.contains(&format!("line{k}")), "line{k}");
        }
    }
}
