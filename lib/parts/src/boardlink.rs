// SPDX-License-Identifier: Apache-2.0
//! One end of a link between two boards, over one lane of a serial
//! transceiver each way.
//!
//! Each end takes the host's words on one or two channels and gives them
//! to the host at the other end, once each and in order, or says that the
//! link has fallen. There is no third case: a word is never lost,
//! doubled, changed or out of order while `channel_up` is high at both
//! ends.
//!
//! # Frames
//!
//! The line is characters of eight bits, `CHARS` of them a clock, with
//! the 8b/10b control characters for the start of a frame and for the
//! idle time between two. A frame is the start character, three bytes of
//! header, the word if it has one, and a CRC-32 over all of these. There
//! are four:
//!
//! * a word, with its channel, its number, the number expected next from
//!   the other end, the grants of both channels, and the low eight bits
//!   of the session's number;
//! * an acknowledgement, which is the same without the word;
//! * Down, with the number of the last session this end had;
//! * Hello, with the number this end proposes for the next.
//!
//! A frame is dropped where its CRC is wrong, where it ends early, or
//! where it has a character that could not be read, and nothing says so
//! to the other end: the words are kept until they are acknowledged and
//! sent again after `RESEND` clocks. A number counts
//! modulo eight and both channels share the count, since they share the
//! line. A sender sends no word the other end has no place for: a grant
//! is the count of the words it may have sent in all, so one frame lost
//! costs nothing, and the next has the same news.
//!
//! # Sessions
//!
//! A session is the time between two falls, and both ends know it by one
//! number. An end is in one of four states.
//!
//! * Quiet, for `QUIET` beats of the line after a fall. It sends Down
//!   and heeds nothing.
//! * Listening. It sends Down. A Down from the other end tells it the
//!   last number used there, and it takes the one after the later of the
//!   two. A Hello proposes a number, and it takes that one, or the one
//!   after its own last if that is later. An end that has no last number
//!   takes the one proposed.
//! * Calling. It sends Hello with that number, and takes a later one it
//!   hears proposed. A Down with the same number or a later one says that
//!   number is used up, and it takes the one after.
//! * Up, when it has heard its own number from the other end.
//!
//! It is the quiet time, and not the number, that keeps the words of an
//! old session out of a new one: when it ends, all that was on the way at
//! the fall has arrived and was not heeded. So it is counted in the
//! beats that come from the line, and not in the board's clocks. A line
//! that stands still keeps what is on it, in the cable, the transceiver
//! or the receiver, and gives it out when it goes on. An end with such a
//! line stays quiet and goes on sending Down. If each Down was lost, the
//! other end is still in the old session and sends more of its words. An
//! end that is not up takes none of them, and the line keeps the order,
//! so they are all gone when that end's own Down comes, with which it
//! left the session. The number is for the host, which sees by it
//! that a session ended and another began while it looked elsewhere, and
//! for the two ends, which agree by it on which session they are in.
//! Zero is no session. After the largest number comes one, and of two
//! numbers the later is the one less than half the way round ahead.
//!
//! The link falls when either end restarts, when nothing good is heard
//! for `SILENCE` clocks, when the other end sends Down or another
//! session's Hello, and after `TRIES` times of sending again with no
//! answer. The times of a fall are counted on the board's own clock,
//! since the clock recovered from the line stops when the line does.
//!
//! # The host
//!
//! After a fall the link comes up again by itself, but closed: words pass
//! only when the host has written the session's number to `command`, at
//! both ends. A number that is not the session's opens nothing. So a
//! write that comes late, after another fall, opens nothing either. The
//! order is: hold the users of the link at both ends in reset; read
//! `status` at both until both are up with the same number; write it to
//! both; read `status` again until both are open; let the users go. When
//! both ends have restarted the numbers begin at one again, and a write
//! of one from before opens the new session. So after a restart of both
//! the host first sees that none of its writes is still on the way. The
//! host has to reach `command` and `status` while the users are in reset.
//! It lets the users go once for each write: `channel_up` falls some
//! clocks before `status` says so, and a host that looks in between still
//! reads that both are open, in the session that is over.
//! Two ends that are up with different numbers do not mend by
//! themselves, and the host restarts one of them. It takes a number of
//! more than eight bits: a frame has the low eight of it, so an end that
//! calls takes the frames of one that is up 256 sessions on for its own.
//! No word passes, since the host opens neither.
//! Where one end alone is open no word passes, since the other has
//! granted no place for one. An end may also be up alone, where the line
//! fails one way just as the session begins: the other end goes on
//! calling, and comes up when it hears.
//!
//! While `channel_up` is low the link takes every word it is offered and
//! drops it, and gives none. The user must take, and drop, a word that
//! was given in the clocks before it fell. So a user in reset drops what
//! it is given while `channel_up` is low, and takes nothing while it is
//! high: the two boards do not let their users go in the same clock, and
//! what comes then is the first word of a user that was let go before.
//! `channel_up` stays low until the host has opened the next session, and
//! the quiet time does not end while a crossing holds a word. So when it
//! is high again neither the channels nor the crossings hold a word of
//! before. A word dropped with `channel_up` low is not a word lost: the
//! session it was for is over. A link that falls in the clocks after the
//! host opened it may raise `channel_up` for a short while, and its
//! number has changed when it is next up.
//!
//! # Clocks
//!
//! There are three: the host's, the board's own, which is the
//! transmitter's, and the one the receiver recovers from the line. The
//! recovered clock only puts frames together and checks them. Words cross
//! in memories with Gray coded pointers, as in [`crate::cdc`], and the
//! quiet time does not end while either crossing to or from the host
//! holds a word, however slow the host's clock is.
//!
//! # Limits
//!
//! `RESEND`, `QUIET` and `SILENCE` have least values that follow from the
//! length of the way and of a frame, and an end built with less is an
//! error of the compiler; see [`LinkConfig`]. It is `default()` that
//! looks: a netlist written by a program that builds no end is not
//! checked. The least values take the clocks of the two boards for equal.
//! Both have the same line rate, so these differ by some hundred parts in
//! a million, and a time wants a margin over its least value. An end
//! whose own clock and the recovered one differ by more than a factor of
//! two is refused: the beats and the frames would cross too fast.
//! A channel has one width, `WIDTH`, the same for both; a user with a
//! narrower word fills it up.
//!
//! # Speed
//!
//! One end by itself, with two channels of 256 bits and a host's clock
//! of 50 MHz, was placed and routed in Vivado for an xc7a200tfbg484-2,
//! without a transceiver and with nothing else on the device. With four
//! characters a clock it meets a clock of 125 MHz, by 0.424 ns. With two
//! it does not meet one of 250 MHz. The targets are `boardlink_125_pnr`
//! and `boardlink_250_pnr`, and `boardlink.xdc.tmpl` has the limits for
//! the paths between its clocks. The host's channels each have a way
//! through with no register in it, `command` and `tx` from valid to ready
//! and `rx` from ready to valid, and a design has to count it.
use std::marker::PhantomData;
use txhdl::comp::{mux, Clock, In, Mem, Mems, Out, Reg, Regs, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{cat, join, lower, with, Trace};
use txhdl::{Transaction as TransactionDerive, Value as ValueDerive};

use crate::eth::{crc_byte, CRC_INIT, CRC_RESIDUE};

/// The character a frame starts with, K27.7.
pub const START: u32 = 0xfb;
/// What the line has between two frames: K28.5 first, which the receiver
/// finds the characters' edges by, and D16.2 after it.
pub const IDLE: u32 = 0x5050_50bc;

/// A frame with a word.
pub const WORD: u32 = 0;
/// A frame with the header of one and no word.
pub const ACK: u32 = 1;
/// A frame that says the sender's last session is over.
pub const DOWN: u32 = 2;
/// A frame that proposes a session.
pub const HELLO: u32 = 3;

/// Waiting for the old session's frames to be gone.
pub const QUIET: u32 = 0;
/// Waiting to hear the other end's last number.
pub const LISTENING: u32 = 1;
/// Proposing a number.
pub const CALLING: u32 = 2;
/// In a session.
pub const UP: u32 = 3;

/// The last fall was a restart, or there was none.
pub const RESTARTED: u32 = 0;
/// The last fall was for silence.
pub const SILENT: u32 = 1;
/// The other end said so.
pub const TOLD: u32 = 2;
/// A word was sent again too many times.
pub const WORN: u32 = 3;

/// The clocks of a way that are the part's own: `t_data`, `r_data`,
/// `r_done`, `r_put_gray`, `b_in1`, `b_in2` and `b_have`, and one more for
/// the crossing between two clocks.
pub const OWN_WAY: usize = 8;

/// The link's times, in clocks of the board's own but for `QUIET`, and
/// its counts. Both ends have the same.
pub trait LinkConfig {
    /// The most words sent and not acknowledged, of both channels, up to
    /// seven.
    const WINDOW: usize = 4;
    /// How many times in a row words are sent again before the link
    /// falls.
    const TRIES: usize = 16;
    /// How long the oldest word not acknowledged waits before it and all
    /// after it are sent again. At least two ways, four frames and
    /// `ACK_EVERY`, or words would be sent again that were not lost: the
    /// frame this end had begun, the word, the frame the other end had
    /// begun when it came, and the one that acknowledges it. `ACK_EVERY`
    /// is for one acknowledgement that is lost, and a frame counts in its
    /// place where that is longer.
    const RESEND: usize = 256;
    /// How often an end in a session sends a frame at the least.
    const ACK_EVERY: usize = 64;
    /// How often an end out of one sends Down or Hello. At most
    /// `ACK_EVERY`, since an end alone in a session hears only these.
    const DOWN_EVERY: usize = 16;
    /// How long an end hears nothing good before it falls. At least one
    /// way and four times a frame and `ACK_EVERY`, so that it takes four
    /// frames lost in a row.
    const SILENCE: usize = 1024;
    /// How long an end is quiet after a fall, in beats of the line, one
    /// for each clock the receiver takes. At least two ways, three frames,
    /// `DOWN_EVERY` and 16: the frame it had begun and its first Down have
    /// arrived, and so has what the other end sent until then. The 16 are
    /// for the count, which goes by eights. At the fall one eight may be
    /// in the crossing and seven beats more counted, so that it is up to
    /// 15 ahead.
    const QUIET: usize = 1024;
    /// The longest way from one end's serialiser to the other end's
    /// protocol, through both transceivers and the cable. The part's own
    /// registers on it are in it, so it is at least [`OWN_WAY`].
    const WAY: usize = 50;
    /// Whether a frame is taken with a CRC that is wrong. It is so only
    /// in the test that shows what the CRC is for.
    const BLIND: bool = false;
}

/// The times the documents give.
pub struct Standard;
impl LinkConfig for Standard {}

/// The clocks a frame with a word of `width` bits takes on a line of
/// `line` bits a clock, with the idle one after it. It is the longest
/// frame of a link with that word.
pub const fn frame_clocks(width: usize, line: usize) -> usize {
    (width + 64).div_ceil(line) + 1
}

/// The least `RESEND`, `QUIET` and `SILENCE` of a link whose longest frame
/// takes `frame` clocks. An end built with less does not compile.
pub const fn least_times<L: LinkConfig>(frame: usize) -> [usize; 3] {
    let next_ack = if L::ACK_EVERY > frame {
        L::ACK_EVERY
    } else {
        frame
    };
    [
        2 * L::WAY + 4 * frame + next_ack,
        2 * L::WAY + 3 * frame + L::DOWN_EVERY + 16,
        L::WAY + 4 * (L::ACK_EVERY + frame),
    ]
}

/// What an end tells its host.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, PartialEq, Debug,
)]
pub struct LinkStatus<const SESSION: usize> {
    /// The session's number when `up`, else the last one's or the next
    /// one's.
    pub session: U<SESSION>,
    /// The end is in a session.
    pub up: Bit,
    /// The host has opened it at this end.
    pub open: Bit,
    /// Why the last session ended: `RESTARTED`, `SILENT`, `TOLD` or
    /// `WORN`.
    pub reason: U<2>,
    /// How many times words were sent again since the last restart,
    /// modulo 2^16.
    pub resends: U<16>,
}

// begin{numbers}
/// Whether session `a` came after session `b`. Zero is no session, and
/// every session came after it. Of two that are half the way round
/// apart the larger number is the later, so that of any two one is, and
/// the two ends never each wait for the other to give way. The session
/// after the largest number is one, two ahead of it, so a number has
/// three bits at the least.
#[lower]
fn later<const S: usize>(a: U<S>, b: U<S>) -> Bit {
    let ahead = a - b;
    let behind = ahead.bit(S - 1);
    let half = (ahead << 1u32) == 0;
    let ahead_of = !behind | (half & a.bit(S - 1));
    (a != 0) & ((b == 0) | ((ahead != 0) & ahead_of))
}

/// The session after `n`.
#[lower]
fn after<const S: usize>(n: U<S>) -> U<S> {
    let more = n + 1;
    mux(more == 0, more + 1, more)
}
// end{numbers}

/// A pointer Gray coded, for the other clock to sample.
#[lower]
fn gray<const P: usize>(at: U<P>) -> U<P> {
    at ^ (at >> 1u32)
}

/// The channel of the word numbered `at`.
#[lower]
fn channel_of(chans: U<8>, at: U<3>) -> U<1> {
    (chans >> (at.raw() as usize)).slice::<0, 1>()
}

/// The numbers of a word or an acknowledgement: the grants, the number
/// that is due, the word's own, and its channel.
#[lower]
fn numbers(grants: U<6>, exp: U<3>, snd: U<3>, chan: U<1>) -> U<13> {
    cat!(grants, exp, snd, chan)
}

/// The first 32 bits of a frame, its kind lowest after the start.
#[lower]
fn first_beat(kind: U<2>, rest: U<22>) -> U<32> {
    cat!(rest, kind, U::<8>::from(START))
}

/// One end of the link. The module's text says what it does.
///
/// `CHANNELS` is one or two. A word is `WIDTH` bits in `LIMBS` limbs, and
/// `BODY` is `WIDTH + 32` in `BODY_LIMBS`: a frame without its CRC.
/// `CHARS` is the characters a clock, two or four, and `LINE` is eight
/// times that. `SESSION` is the bits of a session's number, 3 to 16. A
/// channel holds `DEPTH` words each way, four or eight, which is
/// `1 << ADDR`, and `PTRS` is `ADDR + 1`. Every one is stated, since
/// stable Rust cannot write one from another in a type.
// begin{state}
#[txhdl::named_type_params(path = crate::boardlink)]
#[derive(Trace)]
pub struct BoardLink<
    Config: LinkConfig,
    const CHANNELS: usize,
    const WIDTH: usize,
    const LIMBS: usize,
    const BODY: usize,
    const BODY_LIMBS: usize,
    const CHARS: usize,
    const LINE: usize,
    const SESSION: usize,
    const ADDR: usize,
    const DEPTH: usize,
    const PTRS: usize,
    HostClock: Clock,
    BoardClock: Clock,
    LineClock: Clock,
> {
    /// The times and the counts.
    pub times: PhantomData<Config>,

    /// The host's words, kept until they are acknowledged.
    #[ram_style("distributed")]
    pub tx_words: Mems<U<WIDTH, LIMBS>, DEPTH, CHANNELS, HostClock>,
    /// The other end's words, until the host takes them.
    #[ram_style("distributed")]
    pub rx_words: Mems<U<WIDTH, LIMBS>, DEPTH, CHANNELS, BoardClock>,
    /// The headers of the frames that came whole.
    #[ram_style("distributed")]
    pub in_heads: Mem<U<24>, 4, LineClock>,
    /// Their words.
    #[ram_style("distributed")]
    pub in_words: Mem<U<WIDTH, LIMBS>, 4, LineClock>,

    /// Where the host's next word goes, on the host's clock.
    pub h_put: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The same Gray coded.
    pub h_put_gray: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The words the board has let go of, caught once.
    #[async_reg]
    pub h_free1: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The same, settled.
    #[async_reg]
    pub h_free2: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The word the host takes next.
    pub h_get: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The same Gray coded.
    pub h_get_gray: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The words the board has stored, caught once.
    #[async_reg]
    pub h_store1: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The same, settled.
    #[async_reg]
    pub h_store2: Regs<U<PTRS>, CHANNELS, HostClock>,
    /// The board's gate, caught once.
    #[async_reg]
    pub h_gate1: Reg<Bit, HostClock>,
    /// The same, settled, which is `channel_up`.
    #[async_reg]
    pub h_gate2: Reg<Bit, HostClock>,
    /// The gate as the host's side has acted on it.
    pub h_ack: Reg<Bit, HostClock>,
    /// Changes when `h_cmd` is new.
    pub h_req: Reg<Bit, HostClock>,
    /// The number the host wrote, or zero to ask for the status alone.
    pub h_cmd: Reg<U<SESSION>, HostClock>,
    /// The board's answer, caught once.
    #[async_reg]
    pub h_ans1: Reg<Bit, HostClock>,
    /// The same, settled.
    #[async_reg]
    pub h_ans2: Reg<Bit, HostClock>,
    /// The status last answered.
    pub h_status: Reg<LinkStatus<SESSION>, HostClock>,

    /// The line's characters as they came.
    pub r_data: Reg<U<LINE>, LineClock>,
    /// Which of them are control characters.
    pub r_k: Reg<U<CHARS>, LineClock>,
    /// The transceiver could not read one.
    pub r_bad: Reg<Bit, LineClock>,
    /// Beats of the frame still to come.
    pub r_left: Reg<U<8>, LineClock>,
    /// Beats of its header still to come.
    pub r_heads: Reg<U<8>, LineClock>,
    /// The start character and the header.
    pub r_head: Reg<U<32>, LineClock>,
    /// The word.
    pub r_word: Reg<U<WIDTH, LIMBS>, LineClock>,
    /// The CRC so far.
    pub r_crc: Reg<U<32>, LineClock>,
    /// A frame ended with the last beat.
    pub r_done: Reg<Bit, LineClock>,
    /// Where the next good frame goes.
    pub r_put: Reg<U<3>, LineClock>,
    /// The same Gray coded.
    pub r_put_gray: Reg<U<3>, LineClock>,
    /// The frames the board has taken, caught once.
    #[async_reg]
    pub r_get1: Reg<U<3>, LineClock>,
    /// The same, settled.
    #[async_reg]
    pub r_get2: Reg<U<3>, LineClock>,
    /// The beats that came. The board sees by the top bit that the line
    /// moves.
    pub r_beats: Reg<U<4>, LineClock>,

    /// The host's words, caught once on the board's clock.
    #[async_reg]
    pub b_put1: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_put2: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The words the host has taken, caught once.
    #[async_reg]
    pub b_get1: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_get2: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The frames that came, caught once.
    #[async_reg]
    pub b_in1: Reg<U<3>, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_in2: Reg<U<3>, BoardClock>,
    /// The top bit of the beats that came, caught once.
    #[async_reg]
    pub b_beat1: Reg<Bit, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_beat2: Reg<Bit, BoardClock>,
    /// The same, a clock ago.
    pub b_beat3: Reg<Bit, BoardClock>,
    /// The host side's word on the gate, caught once.
    #[async_reg]
    pub b_ack1: Reg<Bit, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_ack2: Reg<Bit, BoardClock>,
    /// One more, so that it comes after the pointer the host side moved
    /// last.
    pub b_ack3: Reg<Bit, BoardClock>,
    /// The host's request, caught once.
    #[async_reg]
    pub b_req1: Reg<Bit, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub b_req2: Reg<Bit, BoardClock>,
    /// The request answered last.
    pub b_ans: Reg<Bit, BoardClock>,
    /// The status answered, which stands still until the next.
    pub b_say: Reg<LinkStatus<SESSION>, BoardClock>,
    /// The host's side may pass words.
    pub b_gate: Reg<Bit, BoardClock>,

    /// The frame taken next.
    pub b_take: Reg<U<3>, BoardClock>,
    /// The same Gray coded.
    pub b_take_gray: Reg<U<3>, BoardClock>,
    /// There is a frame in `b_head` and `b_word`.
    pub b_have: Reg<Bit, BoardClock>,
    /// Its header.
    pub b_head: Reg<U<24>, BoardClock>,
    /// Its word.
    pub b_word: Reg<U<WIDTH, LIMBS>, BoardClock>,

    /// `QUIET`, `LISTENING`, `CALLING` or `UP`.
    pub b_state: Reg<U<2>, BoardClock>,
    /// The session's number: this one's in a session, the last one's
    /// after it, the next one's when calling.
    pub b_num: Reg<U<SESSION>, BoardClock>,
    /// The quiet time so far, in beats of the line, by eights.
    pub b_timer: Reg<U<16>, BoardClock>,
    /// The time since a good frame came.
    pub b_silent: Reg<U<16>, BoardClock>,
    /// The host has opened the session.
    pub b_open: Reg<Bit, BoardClock>,
    /// Why the last one ended.
    pub b_reason: Reg<U<2>, BoardClock>,
    /// Times of sending again.
    pub b_resends: Reg<U<16>, BoardClock>,

    /// The oldest of the host's words kept.
    pub b_free: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The same Gray coded.
    pub b_free_gray: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The word sent next.
    pub b_next: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The words sent before that one in the session, modulo eight.
    pub b_sent: Regs<U<3>, CHANNELS, BoardClock>,
    /// The words let go of in the session, modulo eight.
    pub b_gone: Regs<U<3>, CHANNELS, BoardClock>,
    /// How many the other end lets this one have sent.
    pub b_granted: Regs<U<3>, CHANNELS, BoardClock>,
    /// Where the other end's next word goes.
    pub b_store: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The same Gray coded.
    pub b_store_gray: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// The words the host is known to have taken.
    pub b_seen: Regs<U<PTRS>, CHANNELS, BoardClock>,
    /// How many this end lets the other have sent.
    pub b_give: Regs<U<3>, CHANNELS, BoardClock>,

    /// The oldest number whose word is kept.
    pub b_una: Reg<U<3>, BoardClock>,
    /// The number the other end expects, as it last said. `b_una` comes
    /// after it, one a clock.
    pub b_acked: Reg<U<3>, BoardClock>,
    /// The number sent next.
    pub b_snd: Reg<U<3>, BoardClock>,
    /// The number the next new word has.
    pub b_top: Reg<U<3>, BoardClock>,
    /// The number expected next from the other end.
    pub b_exp: Reg<U<3>, BoardClock>,
    /// The channel of each number.
    pub b_chans: Reg<U<8>, BoardClock>,
    /// The channel that goes first if both have a word.
    pub b_turn: Reg<U<1>, BoardClock>,
    /// Times in a row words were sent again.
    pub b_tries: Reg<U<8>, BoardClock>,
    /// The time the oldest word sent has waited.
    pub b_age: Reg<U<16>, BoardClock>,
    /// There is something to acknowledge.
    pub b_news: Reg<Bit, BoardClock>,
    /// The time since a frame began.
    pub b_since: Reg<U<16>, BoardClock>,

    /// The rest of the frame being sent, without its CRC.
    pub t_body: Reg<U<BODY, BODY_LIMBS>, BoardClock>,
    /// Beats of it still to send, with the CRC's.
    pub t_left: Reg<U<8>, BoardClock>,
    /// Its CRC so far, and then what is left of it to send.
    pub t_crc: Reg<U<32>, BoardClock>,
    /// The next beat is its first.
    pub t_first: Reg<Bit, BoardClock>,
    /// The characters on the line.
    pub t_data: Reg<U<LINE>, BoardClock>,
    /// Which of them are control characters.
    pub t_k: Reg<U<CHARS>, BoardClock>,
}
// end{state}

impl<
        L: LinkConfig,
        const CHANNELS: usize,
        const WIDTH: usize,
        const LIMBS: usize,
        const BODY: usize,
        const BODY_LIMBS: usize,
        const CHARS: usize,
        const LINE: usize,
        const SESSION: usize,
        const ADDR: usize,
        const DEPTH: usize,
        const PTRS: usize,
        H: Clock,
        B: Clock,
        R: Clock,
    >
    BoardLink<
        Config<L>,
        CHANNELS,
        WIDTH,
        LIMBS,
        BODY,
        BODY_LIMBS,
        CHARS,
        LINE,
        SESSION,
        ADDR,
        DEPTH,
        PTRS,
        HostClock<H>,
        BoardClock<B>,
        LineClock<R>,
    >
{
    /// The clocks a word's frame takes, with the idle one after it.
    const FRAME: usize = frame_clocks(WIDTH, LINE);

    /// The parameters that fit together and the times that are long
    /// enough, checked where an end is built, so that a wrong one is an
    /// error of the compiler.
    const CHECKED: () = {
        assert!(CHANNELS == 1 || CHANNELS == 2, "one channel or two");
        assert!(CHARS == 2 || CHARS == 4, "two characters a clock or four");
        assert!(LINE == 8 * CHARS, "LINE is 8 * CHARS");
        assert!(
            WIDTH >= LINE && WIDTH.is_multiple_of(LINE),
            "a word is whole beats"
        );
        assert!(BODY == WIDTH + 32, "BODY is WIDTH + 32");
        assert!(LIMBS == WIDTH.div_ceil(128), "LIMBS is WIDTH / 128, up");
        assert!(BODY_LIMBS == BODY.div_ceil(128), "BODY_LIMBS is BODY / 128");
        assert!(Self::FRAME <= 255, "a frame is at most 254 beats");
        assert!(SESSION >= 3 && SESSION <= 16, "SESSION is 3 to 16");
        assert!(
            ADDR == 2 || ADDR == 3,
            "a channel holds four words or eight"
        );
        assert!(DEPTH == 1 << ADDR, "DEPTH is 1 << ADDR");
        assert!(PTRS == ADDR + 1, "PTRS is ADDR + 1");
        assert!(L::WINDOW >= 1 && L::WINDOW <= 7, "WINDOW is 1 to 7");
        assert!(L::TRIES >= 1 && L::TRIES <= 255, "TRIES is 1 to 255");
        assert!(L::DOWN_EVERY >= 1, "DOWN_EVERY is at least 1");
        assert!(
            L::DOWN_EVERY <= L::ACK_EVERY,
            "DOWN_EVERY is at most ACK_EVERY"
        );
        assert!(
            R::PERIOD <= 2 * B::PERIOD && B::PERIOD <= 2 * R::PERIOD,
            "the line's clock is within twice the board's"
        );
        assert!(L::WAY >= OWN_WAY, "WAY is under the part's own registers");
        let least = least_times::<L>(Self::FRAME);
        assert!(L::RESEND >= least[0], "RESEND is under its least value");
        assert!(L::QUIET >= least[1], "QUIET is under its least value");
        assert!(L::SILENCE >= least[2], "SILENCE is under its least value");
        assert!(L::RESEND < 1 << 16, "RESEND fits 16 bits");
        assert!(L::QUIET <= (1 << 16) - 8, "QUIET fits 16 bits by eights");
        assert!(L::SILENCE < 1 << 16, "SILENCE fits 16 bits");
    };
}

/// Written out for the check, and since a derived `Default` would ask the
/// clocks to be `Default` too.
impl<
        L: LinkConfig,
        const CHANNELS: usize,
        const WIDTH: usize,
        const LIMBS: usize,
        const BODY: usize,
        const BODY_LIMBS: usize,
        const CHARS: usize,
        const LINE: usize,
        const SESSION: usize,
        const ADDR: usize,
        const DEPTH: usize,
        const PTRS: usize,
        H: Clock,
        B: Clock,
        R: Clock,
    > Default
    for BoardLink<
        Config<L>,
        CHANNELS,
        WIDTH,
        LIMBS,
        BODY,
        BODY_LIMBS,
        CHARS,
        LINE,
        SESSION,
        ADDR,
        DEPTH,
        PTRS,
        HostClock<H>,
        BoardClock<B>,
        LineClock<R>,
    >
{
    fn default() -> Self {
        let () = Self::CHECKED;
        BoardLink {
            times: PhantomData,
            tx_words: Mems::default(),
            rx_words: Mems::default(),
            in_heads: Mem::default(),
            in_words: Mem::default(),
            h_put: Regs::default(),
            h_put_gray: Regs::default(),
            h_free1: Regs::default(),
            h_free2: Regs::default(),
            h_get: Regs::default(),
            h_get_gray: Regs::default(),
            h_store1: Regs::default(),
            h_store2: Regs::default(),
            h_gate1: Reg::default(),
            h_gate2: Reg::default(),
            h_ack: Reg::default(),
            h_req: Reg::default(),
            h_cmd: Reg::default(),
            h_ans1: Reg::default(),
            h_ans2: Reg::default(),
            h_status: Reg::default(),
            r_data: Reg::default(),
            r_k: Reg::default(),
            r_bad: Reg::default(),
            r_left: Reg::default(),
            r_heads: Reg::default(),
            r_head: Reg::default(),
            r_word: Reg::default(),
            r_crc: Reg::default(),
            r_done: Reg::default(),
            r_put: Reg::default(),
            r_put_gray: Reg::default(),
            r_get1: Reg::default(),
            r_get2: Reg::default(),
            r_beats: Reg::default(),
            b_put1: Regs::default(),
            b_put2: Regs::default(),
            b_get1: Regs::default(),
            b_get2: Regs::default(),
            b_in1: Reg::default(),
            b_in2: Reg::default(),
            b_beat1: Reg::default(),
            b_beat2: Reg::default(),
            b_beat3: Reg::default(),
            b_ack1: Reg::default(),
            b_ack2: Reg::default(),
            b_ack3: Reg::default(),
            b_req1: Reg::default(),
            b_req2: Reg::default(),
            b_ans: Reg::default(),
            b_say: Reg::default(),
            b_gate: Reg::default(),
            b_take: Reg::default(),
            b_take_gray: Reg::default(),
            b_have: Reg::default(),
            b_head: Reg::default(),
            b_word: Reg::default(),
            b_state: Reg::default(),
            b_num: Reg::default(),
            b_timer: Reg::default(),
            b_silent: Reg::default(),
            b_open: Reg::default(),
            b_reason: Reg::default(),
            b_resends: Reg::default(),
            b_free: Regs::default(),
            b_free_gray: Regs::default(),
            b_next: Regs::default(),
            b_sent: Regs::default(),
            b_gone: Regs::default(),
            b_granted: Regs::default(),
            b_store: Regs::default(),
            b_store_gray: Regs::default(),
            b_seen: Regs::default(),
            b_give: Regs::default(),
            b_una: Reg::default(),
            b_acked: Reg::default(),
            b_snd: Reg::default(),
            b_top: Reg::default(),
            b_exp: Reg::default(),
            b_chans: Reg::default(),
            b_turn: Reg::default(),
            b_tries: Reg::default(),
            b_age: Reg::default(),
            b_news: Reg::default(),
            b_since: Reg::default(),
            t_body: Reg::default(),
            t_left: Reg::default(),
            t_crc: Reg::default(),
            t_first: Reg::default(),
            t_data: Reg::default(),
            t_k: Reg::default(),
        }
    }
}

/// The host's end is `command` and the words of `tx` in, the words of
/// `rx`, `status` and `channel_up` out. `restart` in, on the board's
/// clock, ends the session and forgets its number. The transceiver's end
/// is `sent_data`
/// and `sent_k` out on the board's clock, and `line_data`, `line_k`,
/// `line_bad`, a character that could not be read, and `line_valid` in on
/// the recovered one. `line_valid` is high where every clock has
/// `CHARS` new characters, and low where the clock runs on without.
// The lowering reads a loop over an array of ports as `tx[i]`, so the
// index is what it is written with, and Clippy would rather it were an
// iterator.
#[allow(clippy::needless_range_loop)]
#[lower]
impl<
        L: LinkConfig,
        const CHANNELS: usize,
        const WIDTH: usize,
        const LIMBS: usize,
        const BODY: usize,
        const BODY_LIMBS: usize,
        const CHARS: usize,
        const LINE: usize,
        const SESSION: usize,
        const ADDR: usize,
        const DEPTH: usize,
        const PTRS: usize,
        H: Clock,
        B: Clock,
        R: Clock,
    >
    Unit<
        (
            Rx<U<SESSION>, H>,
            [Rx<U<WIDTH, LIMBS>, H>; CHANNELS],
            In<Bit, B>,
            In<U<LINE>, R>,
            In<U<CHARS>, R>,
            In<Bit, R>,
            In<Bit, R>,
        ),
        (
            [Tx<U<WIDTH, LIMBS>, H>; CHANNELS],
            Out<LinkStatus<SESSION>, H>,
            Out<Bit, H>,
            Out<U<LINE>, B>,
            Out<U<CHARS>, B>,
        ),
    >
    for BoardLink<
        Config<L>,
        CHANNELS,
        WIDTH,
        LIMBS,
        BODY,
        BODY_LIMBS,
        CHARS,
        LINE,
        SESSION,
        ADDR,
        DEPTH,
        PTRS,
        HostClock<H>,
        BoardClock<B>,
        LineClock<R>,
    >
{
    async fn run(
        &mut self,
        (command, tx, restart, line_data, line_k, line_bad, line_valid): (
            Rx<U<SESSION>, H>,
            [Rx<U<WIDTH, LIMBS>, H>; CHANNELS],
            In<Bit, B>,
            In<U<LINE>, R>,
            In<U<CHARS>, R>,
            In<Bit, R>,
            In<Bit, R>,
        ),
        (rx, status, channel_up, sent_data, sent_k): (
            [Tx<U<WIDTH, LIMBS>, H>; CHANNELS],
            Out<LinkStatus<SESSION>, H>,
            Out<Bit, H>,
            Out<U<LINE>, B>,
            Out<U<CHARS>, B>,
        ),
    ) {
        join!(
            // begin{host}
            // The host's side: words into and out of the crossings, and the
            // session's number to the board and its status back.
            async {
                loop {
                    H::rising().await;
                    let pass = self.h_gate2.get();
                    // One question goes to the board at a time, with the number
                    // the host wrote if it wrote one, and the answer is the
                    // status. So the status is asked for all the time.
                    let answered = !(self.h_req.get() ^ self.h_ans2.get());
                    let some = command.valid();
                    let wrote = command.recv_if(answered).unwrap_or_default();
                    with!(self <= {
                        h_gate1: self.b_gate.get(),
                        h_gate2: self.h_gate1.get(),
                        h_ack: pass,
                        h_ans1: self.b_ans.get(),
                        h_ans2: self.h_ans1.get(),
                        answered ? {
                            h_status: self.b_say.get(),
                            h_cmd: mux(some, wrote, U::<SESSION>::from(0u8)),
                            h_req: !self.h_req.get(),
                        },
                    });
                    for i in 0..CHANNELS {
                        let put = self.h_put[i].get();
                        let put1 = put + 1;
                        let put_gray = self.h_put_gray[i].get();
                        let free = self.h_free2[i].get();
                        // Full is one lap apart, as in `cdc`.
                        let low = (put_gray << 2u32) == (free << 2u32);
                        let top1 = put_gray.bit(PTRS - 1) ^ free.bit(PTRS - 1);
                        let top2 = put_gray.bit(PTRS - 2) ^ free.bit(PTRS - 2);
                        let full = low & top1 & top2;
                        // With the gate shut a word is taken and dropped.
                        let push = tx[i].valid() & pass & !full;
                        let word =
                            tx[i].recv_if(!pass | !full).unwrap_or_default();
                        let get = self.h_get[i].get();
                        let get1 = get + 1;
                        let store = self.h_store2[i].get();
                        let some = self.h_get_gray[i].get() != store;
                        let pop = some & (!pass | rx[i].ready());
                        let give = pop & pass;
                        with!(self <= {
                            push ? {
                                tx_words[i].at(put.slice::<0, ADDR>()): word,
                                h_put[i]: put1,
                                h_put_gray[i]: gray::<PTRS>(put1),
                            },
                            pop ? {
                                h_get[i]: get1,
                                h_get_gray[i]: gray::<PTRS>(get1),
                            },
                            h_free1[i]: self.b_free_gray[i].get(),
                            h_free2[i]: self.h_free1[i].get(),
                            h_store1[i]: self.b_store_gray[i].get(),
                            h_store2[i]: self.h_store1[i].get(),
                        });
                        if give.to_bool() {
                            let at = get.slice::<0, ADDR>();
                            rx[i].send(self.rx_words[i].read(at));
                        }
                    }
                    status.set(self.h_status.get());
                    channel_up.set(pass);
                }
            },
            // end{host}
            // begin{receive}
            // The receiver's side: characters into frames, and the good ones
            // over to the board's clock. Where `line_valid` is low it stands
            // still, as if its clock had stopped, all but the synchroniser.
            async {
                loop {
                    R::rising().await;
                    let on = line_valid.get();
                    let beat = self.r_data.get();
                    let marks = self.r_k.get();
                    let clean = !self.r_bad.get();
                    let lead = beat.slice::<0, 8>();
                    // A start is a start wherever it comes. Any other control
                    // character, or an error, ends the frame unread.
                    let starts = clean & (marks == 1) & (lead == START);
                    let left = self.r_left.get();
                    let heads = self.r_heads.get();
                    let more = clean & (marks == 0) & (left != 0);
                    let in_head = starts | (more & (heads != 0));
                    let in_word = more & (heads == 0) & (left > 32 / LINE);
                    // The kind is in the first beat, and says how many follow.
                    let beats = mux(
                        beat.slice::<8, 2>() == WORD,
                        U::<8>::from(((BODY + 32) / LINE - 1) as u32),
                        U::<8>::from((64 / LINE - 1) as u32),
                    );
                    let mut crc =
                        mux(starts, U::<32>::from(CRC_INIT), self.r_crc.get());
                    for i in 0..CHARS {
                        crc = crc_byte(crc, (beat >> (8 * i)).slice::<0, 8>());
                    }
                    let head = (self.r_head.get() >> LINE)
                        | (beat.resize::<32>() << (32 - LINE));
                    let last = beat.resize_wide::<WIDTH, LIMBS>();
                    let word =
                        (self.r_word.get() >> LINE) | (last << (WIDTH - LINE));

                    // The clock after a frame's last beat its CRC is known.
                    let put = self.r_put.get();
                    let put1 = put + 1;
                    let put_gray = self.r_put_gray.get();
                    let got = self.r_get2.get();
                    let low = put_gray.bit(0) == got.bit(0);
                    let top1 = put_gray.bit(2) ^ got.bit(2);
                    let top2 = put_gray.bit(1) ^ got.bit(1);
                    let full = low & top1 & top2;
                    let whole = (self.r_crc.get() == CRC_RESIDUE) | L::BLIND;
                    let keep = on & self.r_done.get() & whole & !full;
                    with!(self <= {
                        r_get1: self.b_take_gray.get(),
                        r_get2: self.r_get1.get(),
                        on ? {
                            r_data: line_data.get(),
                            r_k: line_k.get(),
                            r_bad: line_bad.get(),
                            r_crc: crc,
                            r_beats: self.r_beats.get() + 1,
                            r_done: more & (left == 1),
                            r_left: 0,
                            r_heads: 0,
                        },
                        on & more ? r_left: left - 1,
                        on & more & (heads != 0) ? r_heads: heads - 1,
                        on & starts ? {
                            r_left: beats,
                            r_heads: (32 / LINE - 1) as u32,
                        },
                        on & in_head ? r_head: head,
                        on & in_word ? r_word: word,
                        keep ? {
                            in_heads.at(put.slice::<0, 2>()):
                                self.r_head.get().slice::<8, 24>(),
                            in_words.at(put.slice::<0, 2>()): self.r_word.get(),
                            r_put: put1,
                            r_put_gray: gray::<3>(put1),
                        },
                    });
                }
            },
            // end{receive}
            // begin{board}
            // The board's own side: the sessions, the numbers and the grants,
            // and frames into characters.
            async {
                loop {
                    B::rising().await;
                    let state = self.b_state.get();
                    let num = self.b_num.get();
                    let open = self.b_open.get();
                    let quiet = state == QUIET;
                    let listening = state == LISTENING;
                    let calling = state == CALLING;
                    let up = state == UP;

                    // One frame a clock out of the receiver's crossing.
                    let take = self.b_take.get();
                    let take1 = take + 1;
                    let came = self.b_take_gray.get() != self.b_in2.get();
                    with!(self <= {
                        b_in1: self.r_put_gray.get(),
                        b_in2: self.b_in1.get(),
                        b_beat1: self.r_beats.get().bit(3),
                        b_beat2: self.b_beat1.get(),
                        b_beat3: self.b_beat2.get(),
                        b_have: came,
                        came ? {
                            b_head: self.in_heads.read(take.slice::<0, 2>()),
                            b_word: self.in_words.read(take.slice::<0, 2>()),
                            b_take: take1,
                            b_take_gray: gray::<3>(take1),
                        },
                    });

                    // What the frame is.
                    let have = self.b_have.get();
                    let head = self.b_head.get();
                    let kind = head.slice::<0, 2>();
                    let told = head.slice::<2, SESSION>();
                    let down = have & (kind == DOWN);
                    let hello = have & (kind == HELLO);
                    let ours = head.slice::<15, 8>() == num.resize::<8>();
                    let of_session = have & !kind.bit(1) & ours;
                    let data = up & of_session;
                    let word = data & (kind == WORD);

                    // The numbers. `una` comes after `acked` one a clock, and
                    // each step lets go of one word.
                    let una = self.b_una.get();
                    let acked = self.b_acked.get();
                    let snd = self.b_snd.get();
                    let top = self.b_top.get();
                    let exp = self.b_exp.get();
                    let chans = self.b_chans.get();
                    let ack = head.slice::<6, 3>();
                    let on_way = top - acked;
                    let heard = data & (ack != acked) & (ack - acked <= on_way);
                    let settled = una == acked;
                    let release = up & !settled;
                    let old_chan = channel_of(chans, una);
                    let behind = release & (snd == una);
                    let age = self.b_age.get();
                    let tries = self.b_tries.get();
                    let late = up & settled & (una != top) & (age >= L::RESEND);
                    let go_back = late & !heard;

                    // Whether the session ends here, and why.
                    let silent = self.b_silent.get();
                    let still = up & (silent >= L::SILENCE);
                    let told_so = up & (down | (hello & (told != num)));
                    let worn = go_back & (tries == L::TRIES);
                    let fall = still | told_so | worn;
                    let alone =
                        mux(still, U::<2>::from(SILENT), U::<2>::from(WORN));

                    // The host's question.
                    let asked = self.b_req2.get() ^ self.b_ans.get();
                    let cmd = self.h_cmd.get();
                    let named = (cmd != 0) & (cmd == num);
                    let opens = asked & named & up & !fall & !open;
                    let ack3 = self.b_ack3.get();
                    // Open is said when the host's side lets words pass, so a
                    // host that has read it finds `channel_up` high. The
                    // places are granted at once: the first word comes a way
                    // there and back after the gate has changed, and crosses
                    // to the host in as many flops, so it finds it open.
                    let say = LinkStatus {
                        session: num,
                        up: up.into(),
                        open: open & ack3,
                        reason: self.b_reason.get(),
                        resends: self.b_resends.get(),
                    };
                    let gate = self.b_gate.get();
                    with!(self <= {
                        b_req1: self.h_req.get(),
                        b_req2: self.b_req1.get(),
                        b_ack1: self.h_ack.get(),
                        b_ack2: self.b_ack1.get(),
                        b_ack3: self.b_ack2.get(),
                        asked ? { b_ans: self.b_req2.get(), b_say: say },
                        open & !ack3 ? b_gate: Bit::One,
                        !open & ack3 ? b_gate: Bit::Zero,
                    });

                    // The next frame: a word again, a new one, or none.
                    let left = self.t_left.get();
                    let free_line = left == 0;
                    let again = snd != top;
                    let turn = self.b_turn.get();
                    let mut here = Bit::Zero;
                    let mut there = Bit::Zero;
                    let mut held = Bit::Zero;
                    let mut grants = U::<6>::from(0u8);
                    for i in 0..CHANNELS {
                        let put = self.b_put2[i].get();
                        let some = gray::<PTRS>(self.b_next[i].get()) != put;
                        let granted = self.b_granted[i].get();
                        let may = self.b_sent[i].get() != granted;
                        here = here | (some & may & (turn == i));
                        there = there | (some & may & (turn != i));
                        let full = gray::<PTRS>(self.b_free[i].get()) != put;
                        let store = self.b_store[i].get();
                        let kept = self.b_seen[i].get() != store;
                        held = held | full | kept;
                        let give = self.b_give[i].get().zext::<6>();
                        grants = grants | (give << (3 * i));
                    }
                    let fresh = (top - una < L::WINDOW) & (here | there);
                    let send = open & up & free_line & settled & !late;
                    let send_word = send & (again | fresh);
                    let next_chan = mux(here, turn, !turn);
                    let chan = mux(again, channel_of(chans, snd), next_chan);
                    let mut text = U::<WIDTH, LIMBS>::from(0u8);
                    for i in 0..CHANNELS {
                        let at = self.b_next[i].get().slice::<0, ADDR>();
                        text = mux(chan == i, self.tx_words[i].read(at), text);
                    }
                    let since = self.b_since.get();
                    let news = self.b_news.get();
                    let ack_due = news | (since >= L::ACK_EVERY);
                    let send_ack = free_line & up & !send_word & ack_due;
                    let send_num = free_line & !up & (since >= L::DOWN_EVERY);
                    let load = send_word | send_ack | send_num;
                    let kind_out = mux(
                        up,
                        mux(send_word, U::<2>::from(WORD), U::<2>::from(ACK)),
                        mux(calling, U::<2>::from(HELLO), U::<2>::from(DOWN)),
                    );
                    let line = numbers(grants, exp, snd, chan);
                    let first = first_beat(
                        kind_out,
                        mux(
                            up,
                            U::<1>::from(0u8)
                                .concat::<8, 9>(num.resize::<8>())
                                .concat::<13, 22>(line),
                            num.resize::<16>().zext::<22>(),
                        ),
                    );
                    let body = (text.resize_wide::<BODY, BODY_LIMBS>()
                        << 32u32)
                        | first.resize_wide::<BODY, BODY_LIMBS>();
                    let beats = mux(
                        send_word,
                        U::<8>::from(((BODY + 32) / LINE) as u32),
                        U::<8>::from((64 / LINE) as u32),
                    );

                    // Frames into characters: the body, its CRC, and idle.
                    let sum = self.t_crc.get();
                    let part = self.t_body.get().slice::<0, LINE>();
                    let mut crc = sum;
                    for i in 0..CHARS {
                        crc = crc_byte(crc, (part >> (8 * i)).slice::<0, 8>());
                    }
                    let tail = left <= 32 / LINE;
                    with!(self <= {
                        t_data: U::<32>::from(IDLE).slice::<0, LINE>(),
                        t_k: 1,
                        !free_line ? {
                            t_data: mux(tail, (!sum).slice::<0, LINE>(), part),
                            t_k: mux(self.t_first.get(), U::<CHARS>::from(1u8),
                                     U::<CHARS>::from(0u8)),
                            t_crc: mux(tail, sum >> LINE, crc),
                            t_body: self.t_body.get() >> LINE,
                            t_left: left - 1,
                            t_first: Bit::Zero,
                        },
                        load ? {
                            t_body: body,
                            t_left: beats,
                            t_crc: CRC_INIT,
                            t_first: Bit::One,
                        },
                    });

                    // The words, channel by channel.
                    let to = head.slice::<2, 1>();
                    let accept = word & open & (head.slice::<3, 3>() == exp);
                    for i in 0..CHANNELS {
                        let free = self.b_free[i].get();
                        let free1 = free + 1;
                        let next = self.b_next[i].get();
                        let sent = self.b_sent[i].get();
                        let gone = self.b_gone[i].get();
                        let store = self.b_store[i].get();
                        let store1 = store + 1;
                        let seen = self.b_seen[i].get();
                        let give = self.b_give[i].get();
                        // Closed, what the host's side still had is dropped.
                        let put = self.b_put2[i].get();
                        let drop = !open & (gray::<PTRS>(free) != put);
                        let grant = head >> (9 + 3 * i);
                        let lets_go = release & (old_chan == i);
                        let sends = send_word & (chan == i);
                        let stores = accept & (to == i);
                        let taken = gray::<PTRS>(seen) != self.b_get2[i].get();
                        with!(self <= {
                            b_put1[i]: self.h_put_gray[i].get(),
                            b_put2[i]: self.b_put1[i].get(),
                            b_get1[i]: self.h_get_gray[i].get(),
                            b_get2[i]: self.b_get1[i].get(),
                            drop | lets_go ? {
                                b_free[i]: free1,
                                b_free_gray[i]: gray::<PTRS>(free1),
                            },
                            lets_go ? b_gone[i]: gone + 1,
                            sends | (lets_go & behind) ? {
                                b_next[i]: next + 1,
                                b_sent[i]: sent + 1,
                            },
                            go_back ? { b_next[i]: free, b_sent[i]: gone },
                            !open ? b_next[i]: mux(drop, free1, free),
                            data ? b_granted[i]: grant.slice::<0, 3>(),
                            stores ? {
                                rx_words[i].at(store.slice::<0, ADDR>()):
                                    self.b_word.get(),
                                b_store[i]: store1,
                                b_store_gray[i]: gray::<PTRS>(store1),
                            },
                            taken ? b_seen[i]: seen + 1,
                            open & taken ? b_give[i]: give + 1,
                            // Every place, or seven of eight, since a grant
                            // counts modulo eight.
                            opens ? b_give[i]: (DEPTH - DEPTH / 8) as u32,
                            !up ? {
                                b_sent[i]: 0,
                                b_gone[i]: 0,
                                b_granted[i]: 0,
                                b_give[i]: 0,
                            },
                        });
                    }

                    let new_word = send_word & !again;
                    with!(self <= {
                        heard ? b_acked: ack,
                        release ? b_una: una + 1,
                        send_word | behind ? b_snd: snd + 1,
                        go_back ? b_snd: una,
                        new_word ? {
                            b_top: top + 1,
                            b_turn: !chan,
                            b_chans: (chans & !(U::<8>::from(1u8)
                                << (top.raw() as usize)))
                                | (chan.zext::<8>() << (top.raw() as usize)),
                        },
                        accept ? b_exp: exp + 1,
                        b_age: age + 1,
                        (una == top) | heard | go_back ? b_age: 0,
                        heard ? b_tries: 0,
                        go_back ? b_tries: tries + 1,
                        go_back & !fall ?
                            b_resends: self.b_resends.get() + 1,
                        b_since: mux(since == 0xffff, since, since + 1),
                        load ? { b_since: 0, b_news: Bit::Zero },
                        word ? b_news: Bit::One,
                        !up ? {
                            b_acked: 0,
                            b_una: 0,
                            b_snd: 0,
                            b_top: 0,
                            b_exp: 0,
                            b_age: 0,
                            b_tries: 0,
                            b_news: Bit::Zero,
                        },
                    });

                    // The sessions.
                    let next_num = after::<SESSION>(num);
                    let after_told = after::<SESSION>(told);
                    let ahead_of_next = later::<SESSION>(told, next_num);
                    let timer = self.b_timer.get();
                    let over = timer >= L::QUIET;
                    // Eight beats have come. Counted so, the quiet time
                    // stands still with the line and what is on it.
                    let moved = self.b_beat2.get() ^ self.b_beat3.get();
                    let clear = !gate & !ack3 & !held;
                    let same = told == num;
                    let ahead = later::<SESSION>(told, num);
                    let proposed = ahead_of_next | ((num == 0) & ahead);
                    // Eight bits of the number do here. An end 256 sessions
                    // on is taken for this one's, and the host, which
                    // compares them whole, opens neither and restarts one.
                    let agreed = (hello & same) | of_session;
                    with!(self <= {
                        b_silent: silent + 1,
                        !up | data | (hello & same) ? b_silent: 0,
                        b_timer: mux(moved & !over, timer + 8, timer),
                        quiet & over & clear ? b_state: LISTENING,
                        listening & (down | hello) ? b_state: CALLING,
                        listening & down ?
                            b_num: mux(ahead, after_told, next_num),
                        listening & hello ?
                            b_num: mux(proposed, told, next_num),
                        calling & down & (ahead | same) ? b_num: after_told,
                        calling & hello & ahead ? b_num: told,
                        calling & agreed ? b_state: UP,
                        opens ? b_open: Bit::One,
                        fall ? {
                            b_state: QUIET,
                            b_timer: 0,
                            b_open: Bit::Zero,
                            b_reason: mux(told_so, U::<2>::from(TOLD), alone),
                        },
                        restart.get() ? {
                            b_state: QUIET,
                            b_num: 0,
                            b_timer: 0,
                            b_open: Bit::Zero,
                            b_reason: RESTARTED,
                            b_resends: 0,
                        },
                    });
                    sent_data.set(self.t_data.get());
                    sent_k.set(self.t_k.get());
                }
            },
            // end{board}
        )
        .await;
    }
}

#[cfg(test)]
mod model;
#[cfg(test)]
mod tests;
