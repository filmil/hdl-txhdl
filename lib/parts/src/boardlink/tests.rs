// SPDX-License-Identifier: Apache-2.0
//! Two ends of the link with a cable between them, a host that opens it
//! and users that check every word.
use super::*;
use crate::lineorder::LineOrder;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use txhdl::comp::{
    chan, chans, now, rising, settle, signal, tie, Running, Tick,
};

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
    /// True once in `n` times, and never for zero.
    fn one_in(&mut self, n: u64) -> bool {
        n != 0 && self.next().is_multiple_of(n)
    }
}

macro_rules! clocks {
    ($($clock:ident: $name:literal, $period:literal, $phase:literal;)*) => {
        $(
            struct $clock;
            impl Clock for $clock {
                const NAME: &'static str = $name;
                const PERIOD: u64 = $period;
                const PHASE: u64 = $phase;
            }
        )*
    };
}

// Two boards' clocks are never the same, so the second is a little
// slower, and a host is slower than its board, or faster.
clocks! {
    First: "first", 4, 0;
    Second: "second", 5, 1;
    Slow: "slow", 14, 3;
    Fast: "fast", 3, 2;
    Slowest: "slowest", 41, 7;
    Later: "later", 6_000, 2;
}

thread_local! {
    /// [`Halting`] stands still from its next edge on.
    static HALTED: Cell<bool> = const { Cell::new(false) };
}

/// The clock `Second`, which can be stopped. It goes on at the next edge
/// of `Later`, which is none of its own edges.
struct Halting;
impl Clock for Halting {
    const NAME: &'static str = "halting";
    const PERIOD: u64 = Second::PERIOD;
    const PHASE: u64 = Second::PHASE;
    fn rising() -> Tick {
        if HALTED.get() {
            rising::<Later>()
        } else {
            rising::<Self>()
        }
    }
}

/// Times for a short cable, so that a fall and what follows are short.
struct Short;
impl LinkConfig for Short {
    const TRIES: usize = 4;
    const RESEND: usize = 88;
    const ACK_EVERY: usize = 16;
    const DOWN_EVERY: usize = 8;
    const SILENCE: usize = 160;
    const QUIET: usize = 88;
    const WAY: usize = 14;
}

/// The same, with the least times there may be for a frame of `FRAME`
/// clocks.
struct Least<const FRAME: usize>;
impl<const FRAME: usize> LinkConfig for Least<FRAME> {
    const TRIES: usize = Short::TRIES;
    const RESEND: usize = least_times::<Self>(FRAME)[0];
    const ACK_EVERY: usize = Short::ACK_EVERY;
    const DOWN_EVERY: usize = Short::DOWN_EVERY;
    const SILENCE: usize = least_times::<Self>(FRAME)[2];
    const QUIET: usize = least_times::<Self>(FRAME)[1];
    const WAY: usize = Short::WAY;
}

/// The least times for a frame of five clocks, on a way that is longer by
/// [`LineOrder`]: by its register, and by the part of a beat that waits.
struct Ordered;
impl LinkConfig for Ordered {
    const TRIES: usize = Short::TRIES;
    const RESEND: usize = least_times::<Self>(5)[0];
    const ACK_EVERY: usize = Short::ACK_EVERY;
    const DOWN_EVERY: usize = Short::DOWN_EVERY;
    const SILENCE: usize = least_times::<Self>(5)[2];
    const QUIET: usize = least_times::<Self>(5)[1];
    const WAY: usize = Short::WAY + 2;
}

/// Those of `Short`, but an end waits long on a line that says nothing.
struct Patient;
impl LinkConfig for Patient {
    const TRIES: usize = Short::TRIES;
    const RESEND: usize = Short::RESEND;
    const ACK_EVERY: usize = Short::ACK_EVERY;
    const DOWN_EVERY: usize = Short::DOWN_EVERY;
    const SILENCE: usize = 2_000;
    const QUIET: usize = Short::QUIET;
    const WAY: usize = Short::WAY;
}

/// Those of `Short`, with frames taken whatever their CRC.
struct Blind;
impl LinkConfig for Blind {
    const TRIES: usize = Short::TRIES;
    const RESEND: usize = Short::RESEND;
    const ACK_EVERY: usize = Short::ACK_EVERY;
    const DOWN_EVERY: usize = Short::DOWN_EVERY;
    const SILENCE: usize = Short::SILENCE;
    const QUIET: usize = Short::QUIET;
    const WAY: usize = Short::WAY;
    const BLIND: bool = true;
}

/// What the cable and the receiver's clock do. A simulated clock has one
/// rate, so one that stands still is `line_valid` low, on which every
/// register of the recovered clock holds. [`Halting`] does stop.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Every beat arrives.
    Good,
    /// Every beat arrives, but one clock in this many brings none, and
    /// the beats behind it wait. They catch up between two frames.
    Held(u64),
    /// The recovered clock stands still, and what is sent is lost.
    Stopped,
    /// The same, but what is on the way stays there, and arrives when
    /// the line goes on.
    Frozen,
    /// The recovered clock has `.0` edges for `.1` beats, so that the
    /// others are lost.
    Rate(u64, u64),
}

/// What is done to a beat that is damaged.
#[derive(Clone, Copy, PartialEq)]
enum Damage {
    /// Any of the others, or a mark.
    Any,
    /// To its characters, and the receiver does not say so.
    Unseen,
    /// To its characters, and the receiver says so.
    Seen,
    /// The same, but only to the first beat of a frame with a word.
    Words,
}

/// One lane of the cable.
struct Lane {
    way: VecDeque<(u128, u128)>,
    rng: Rng,
    mode: Mode,
    /// A beat is damaged once in this many, or never for zero.
    errors: u64,
    damage: Damage,
    count: u64,
}

impl Lane {
    fn new(seed: u64) -> Self {
        Lane {
            way: vec![(0, 0); 4].into(),
            rng: Rng(seed),
            mode: Mode::Good,
            errors: 0,
            damage: Damage::Any,
            count: 0,
        }
    }
    /// A beat into the cable, and the beat that comes out: its
    /// characters, their marks, and whether the receiver saw an error.
    /// None is a clock without a beat.
    fn pass(
        &mut self,
        beat: (u128, u128),
        line: usize,
    ) -> Option<(u128, u128, bool)> {
        if self.mode == Mode::Frozen {
            return None;
        }
        self.way.push_back(beat);
        self.count += 1;
        match self.mode {
            Mode::Held(of) if self.rng.one_in(of) => return None,
            Mode::Held(_) => {
                while self.way.len() > 5
                    && self.way[0].1 == 1
                    && self.way[0].0 & 0xff == IDLE as u128 & 0xff
                {
                    self.way.pop_front();
                }
            }
            _ => {}
        }
        let (mut data, mut marks) = self.way.pop_front().unwrap();
        match self.mode {
            Mode::Good | Mode::Held(_) | Mode::Frozen => {}
            Mode::Stopped => return None,
            Mode::Rate(up, of) => {
                if self.count % of >= up {
                    return None;
                }
            }
        }
        let first = marks == 1 && data & 0x3ff == (WORD << 8 | START) as u128;
        let spared = self.damage == Damage::Words && !first;
        let mut bad = false;
        if !spared && self.rng.one_in(self.errors) {
            let flip = 1 << (self.rng.next() % line as u64);
            match self.damage {
                Damage::Any => match self.rng.next() % 4 {
                    0 | 1 => data ^= flip,
                    2 => marks ^= 1 << (self.rng.next() % (line as u64 / 8)),
                    _ => bad = true,
                },
                Damage::Unseen => data ^= flip,
                Damage::Seen | Damage::Words => {
                    data ^= flip;
                    bad = true;
                }
            }
        }
        Some((data, marks, bad))
    }
    /// What the receiver's lines hold in a clock without a beat, which
    /// nothing may look at: a start, an idle, or anything.
    fn junk(&mut self, line: usize) -> (u128, u128, bool) {
        let (data, marks) = match self.rng.next() % 4 {
            0 => (START as u64, 1),
            1 => (IDLE as u64, 1),
            _ => (self.rng.next(), self.rng.next()),
        };
        let low = |n: u64, bits: usize| (n & ((1 << bits) - 1)) as u128;
        (low(data, line), low(marks, line / 8), self.rng.one_in(2))
    }
}

/// One user, and what it saw.
#[derive(Default)]
struct User {
    /// The session it runs in, or zero while it is in reset.
    session: u64,
    /// The last session it ran in.
    last: u64,
    /// Words sent and taken in this session, by channel.
    sent: [u32; 2],
    taken: [u32; 2],
    /// Words taken in all, for each channel there is.
    all: Vec<u64>,
    /// It takes no more from a channel.
    stalled: [bool; 2],
    /// It sends no more.
    full: bool,
    /// Clocks since `channel_up` was last high.
    low: u64,
    /// The first thing that was wrong.
    wrong: Option<String>,
}

/// What a test sees of a pair of ends, and does to them.
struct World {
    lanes: [RefCell<Lane>; 2],
    users: [RefCell<User>; 2],
    /// The receiver of this lane puts the first character on this one.
    /// Only [`ordered`] has such a receiver.
    place: [Cell<usize>; 2],
    /// The two characters of each half are exchanged: of the halves that were
    /// sent, and of those that the receiver gives.
    swapped: [Cell<bool>; 2],
    /// The characters are in order.
    ordered: [Cell<bool>; 2],
    /// Restart this end.
    restart: [Cell<bool>; 2],
    session: [Cell<u64>; 2],
    up: [Cell<bool>; 2],
    open: [Cell<bool>; 2],
    reason: [Cell<u32>; 2],
    resends: [Cell<u32>; 2],
    channel_up: [Cell<bool>; 2],
    /// The host opens the link by itself.
    host: Cell<bool>,
    /// Write this number at one end.
    write: [Cell<Option<u64>>; 2],
    /// A number was written since both ends were last up.
    written: Cell<bool>,
    /// Sessions in which the users ran.
    runs: Cell<u32>,
}

impl World {
    fn new(seed: u64) -> Rc<Self> {
        Rc::new(World {
            lanes: [seed, !seed].map(|s| RefCell::new(Lane::new(s))),
            users: Default::default(),
            place: Default::default(),
            swapped: Default::default(),
            ordered: Default::default(),
            restart: Default::default(),
            session: Default::default(),
            up: Default::default(),
            open: Default::default(),
            reason: Default::default(),
            resends: Default::default(),
            channel_up: Default::default(),
            host: Cell::new(true),
            write: Default::default(),
            written: Default::default(),
            runs: Cell::new(0),
        })
    }
    fn mode(&self, lane: usize, mode: Mode) {
        self.lanes[lane].borrow_mut().mode = mode;
    }
    fn errors(&self, one_in: u64) {
        for lane in &self.lanes {
            lane.borrow_mut().errors = one_in;
        }
    }
    /// Both users run in one session.
    fn running(&self) -> bool {
        let [a, b] = [0, 1].map(|i| self.users[i].borrow().session);
        a != 0 && a == b && self.channel_up.iter().all(|c| c.get())
    }
    fn full(&self, full: bool) {
        for user in &self.users {
            user.borrow_mut().full = full;
        }
    }
    /// Every word sent in this session was taken.
    fn even(&self) -> bool {
        let (a, b) = (self.users[0].borrow(), self.users[1].borrow());
        a.sent == b.taken && b.sent == a.taken
    }
    fn wrong(&self) -> Option<String> {
        self.users.iter().find_map(|u| u.borrow().wrong.clone())
    }
    /// Words taken in all, at each end and on each channel.
    fn all(&self) -> Vec<u64> {
        self.users
            .iter()
            .flat_map(|u| u.borrow().all.clone())
            .collect()
    }
    /// Every channel, each way, took more than `n` words since `from`.
    fn passed(&self, from: &[u64], n: u64) -> bool {
        self.all()
            .iter()
            .zip(from)
            .all(|(now, from)| *now > from + n)
    }
    fn resends(&self) -> u32 {
        self.resends.iter().map(|r| r.get()).sum()
    }
}

/// A word that says who sent it, in which session and which one it is,
/// with the rest of it made from that, so that damage anywhere shows.
fn word<const W: usize, const L: usize>(tag: u64) -> U<W, L> {
    U::from_limbs(std::array::from_fn(|i| {
        let mut rng = Rng(tag ^ i as u64);
        let low = if i == 0 { tag } else { rng.next() };
        low as u128 | (rng.next() as u128) << 64
    }))
}

/// The tag of a word: session, sender, channel, and number.
fn tag(session: u64, end: usize, channel: usize, n: u32) -> u64 {
    session << 40 | (end as u64) << 33 | (channel as u64) << 32 | n as u64
}

/// The session of a word sent with no session.
const DEAD: u64 = 0xdead;

/// The user of end `end`. It runs from when the host lets it go until
/// `channel_up` falls. While that is low it takes and drops every word,
/// and while it is high and the user is still in reset it takes none.
async fn user<C: Clock, const N: usize, const W: usize, const L: usize>(
    world: Rc<World>,
    end: usize,
    tx: [Tx<U<W, L>, C>; N],
    rx: [Rx<U<W, L>, C>; N],
    channel_up: In<Bit, C>,
) {
    let mut rng = Rng(world.lanes[0].borrow().rng.0 ^ (end as u64 + 5));
    world.users[end].borrow_mut().all = vec![0; N];
    loop {
        C::rising().await;
        let up = channel_up.get().to_bool();
        world.channel_up[end].set(up);
        let mut me = world.users[end].borrow_mut();
        if up {
            me.low = 0;
        } else {
            me.low += 1;
            me.session = 0;
        }
        for i in 0..N {
            let pause = rng.one_in(3);
            if !up {
                // A word may have been given just before the fall, and it
                // is the one that was due.
                if let Some(got) = rx[i].recv_if(true) {
                    let want = tag(me.last, 1 - end, i, me.taken[i]);
                    if me.low > 2 && me.wrong.is_none() {
                        me.wrong = Some("a word from a closed link".into());
                    } else if got != word(want) && me.wrong.is_none() {
                        let got = got.raw() as u64;
                        me.wrong =
                            Some(format!("late {got:x} is not {want:x}"));
                    }
                    me.taken[i] += 1;
                }
                // It goes on offering words, as a user does that has not
                // seen the fall, and until the host opens the next
                // session they are dropped.
                let shut = me.low < 8 || !world.written.get();
                if shut && tx[i].ready().to_bool() {
                    tx[i].send(word(tag(DEAD, end, i, 0)));
                }
                continue;
            }
            if me.session == 0 {
                continue;
            }
            if !me.full && !pause && tx[i].ready().to_bool() {
                tx[i].send(word(tag(me.session, end, i, me.sent[i])));
                me.sent[i] += 1;
            }
            if me.stalled[i] || rng.one_in(3) {
                continue;
            }
            if let Some(got) = rx[i].recv_if(true) {
                let want = tag(me.session, 1 - end, i, me.taken[i]);
                if got != word(want) && me.wrong.is_none() {
                    let got = got.raw() as u64;
                    me.wrong = Some(format!("{got:x} is not {want:x}"));
                }
                me.taken[i] += 1;
                me.all[i] += 1;
            }
        }
    }
}

/// The host of both ends, which opens the link in the order the module's
/// text gives.
async fn host<C: Clock, const S: usize>(
    world: Rc<World>,
    command: [Tx<U<S>, C>; 2],
    status: [In<LinkStatus<S>, C>; 2],
) {
    let mut wrote = 0;
    // The users go once for each write. After a fall `channel_up` is low
    // some clocks before `status` says so, and they must not go again.
    let mut gone = false;
    loop {
        C::rising().await;
        for i in 0..2 {
            let s = status[i].get();
            world.session[i].set(s.session.raw() as u64);
            world.up[i].set(s.up.to_bool());
            world.open[i].set(s.open.to_bool());
            world.reason[i].set(s.reason.raw() as u32);
            world.resends[i].set(s.resends.raw() as u32);
            if !command[i].ready().to_bool() {
                continue;
            }
            if let Some(by_hand) = world.write[i].take() {
                command[i].send(by_hand as u32);
                world.written.set(true);
            }
        }
        if !world.host.get() {
            continue;
        }
        let [a, b] =
            [0, 1].map(|i| world.up[i].get() as u64 * world.session[i].get());
        if a == 0 || a != b {
            wrote = 0;
            world.written.set(false);
            // A user whose own end is still up is put in reset too.
            for user in &world.users {
                user.borrow_mut().session = 0;
            }
        } else if wrote != a {
            if command.iter().all(|c| c.ready().to_bool()) {
                command.iter().for_each(|c| c.send(a as u32));
                wrote = a;
                gone = false;
                world.written.set(true);
            }
        } else if !gone && world.open.iter().all(|o| o.get()) {
            gone = true;
            for user in &world.users {
                let mut user = user.borrow_mut();
                user.session = a;
                user.last = a;
                user.sent = [0; 2];
                user.taken = [0; 2];
            }
            world.runs.set(world.runs.get() + 1);
        }
    }
}

/// One lane, from the clock of the end that sends, `C`, to the clock
/// the other end recovers, `D`. The two are one but for a [`Halting`].
async fn lane<C: Clock, D: Clock, const LINE: usize, const CHARS: usize>(
    world: Rc<World>,
    end: usize,
    sent: (In<U<LINE>, C>, In<U<CHARS>, C>),
    line: (Out<U<LINE>, D>, Out<U<CHARS>, D>, Out<Bit, D>, Out<Bit, D>),
) {
    loop {
        D::rising().await;
        let beat = (sent.0.get().raw(), sent.1.get().raw());
        let mut lane = world.lanes[end].borrow_mut();
        let came = lane.pass(beat, LINE);
        line.3.set(Bit::from_bool(came.is_some()));
        let (data, marks, bad) = came.unwrap_or_else(|| lane.junk(LINE));
        line.0.set(U::<LINE>::from(data));
        line.1.set(U::<CHARS>::from(marks));
        line.2.set(Bit::from_bool(bad));
    }
}

/// The same with four characters a clock and a receiver that does not know
/// which of them is the first, and with [`LineOrder`] behind it. A beat has
/// to come in every clock.
async fn ordered<C: Clock, D: Clock>(
    world: Rc<World>,
    end: usize,
    sent: (In<U<32>, C>, In<U<4>, C>),
    line: (Out<U<32>, D>, Out<U<4>, D>, Out<Bit, D>, Out<Bit, D>),
) {
    let (data, data_in) = signal::<U<32>, D>();
    let (k, k_in) = signal::<U<4>, D>();
    let (bad, bad_in) = signal::<Bit, D>();
    let (on, on_in) = signal::<Bit, D>();
    let (at, at_in) = signal::<U<32>, D>();
    let (at_k, at_k_in) = signal::<U<4>, D>();
    let (at_bad, at_bad_in) = signal::<U<4>, D>();
    let (search, search_in) = signal::<Bit, D>();
    let (turn, _turn_in) = signal::<Bit, D>();
    let mut order = <LineOrder![LOST = 64, Domain = D]>::default();
    let receiver = async {
        // Each of the three has a part for every character.
        let mut held = [0; 3];
        loop {
            D::rising().await;
            assert!(on_in.get().to_bool(), "a beat in every clock");
            world.ordered[end].set(!search_in.get().to_bool());
            let bad = 15 * bad_in.get().to_bool() as u128;
            let beat = [data_in.get().raw(), k_in.get().raw(), bad];
            // The bits of a character in each, and the lower one of a half.
            let (size, low) = ([8, 1, 1], [0x00ff_00ff, 5, 5]);
            let halves = |which: usize, beat: [u128; 3]| -> [u128; 3] {
                std::array::from_fn(|i| {
                    if world.swapped[which].get() {
                        (beat[i] & low[i]) << size[i]
                            | beat[i] >> size[i] & low[i]
                    } else {
                        beat[i]
                    }
                })
            };
            let beat = halves(0, beat);
            let place = world.place[end].get();
            let given = std::array::from_fn(|i| {
                let all = beat[i] << (size[i] * place)
                    | held[i] >> (size[i] * (4 - place));
                all & ((1 << (4 * size[i])) - 1)
            });
            held = beat;
            let [d, k, b] = halves(1, given);
            at.set(U::<32>::from(d));
            at_k.set(U::<4>::from(k));
            at_bad.set(U::<4>::from(b));
        }
    };
    join!(
        lane(world.clone(), end, sent, (data, k, bad, on)),
        receiver,
        order.run(
            (at_in, at_k_in, at_bad_in, tie(Bit::One)),
            (line.0, line.1, line.2, line.3, search, turn),
        ),
    )
    .await;
}

/// The restart of one end, held for one clock.
async fn restart<C: Clock>(world: Rc<World>, end: usize, out: Out<Bit, C>) {
    loop {
        C::rising().await;
        out.set(Bit::from_bool(world.restart[end].take()));
    }
}

/// The sizes of a link: channels, a word, a frame's body and their
/// limbs, characters a clock and their bits, a session's number.
macro_rules! link {
    ($times:ty, $channels:literal, $width:literal, $body:literal,
     $chars:literal, $session:literal, $host:ty, $board:ty, $line:ty) => {
        BoardLink![
            Config = $times,
            CHANNELS = $channels,
            WIDTH = $width,
            LIMBS = { ($width as usize).div_ceil(128) },
            BODY = $body,
            BODY_LIMBS = { ($body as usize).div_ceil(128) },
            CHARS = $chars,
            LINE = { 8 * $chars },
            SESSION = $session,
            ADDR = 3,
            DEPTH = 8,
            PTRS = 4,
            HostClock = $host,
            BoardClock = $board,
            LineClock = $line,
        ]
    };
}

/// A pair of ends of the sizes given, with a cable, a host and users.
/// The clock end 0 recovers may be given, and after it the function that
/// is a lane.
macro_rules! pair {
    ($world:expr, $times:ty, $channels:literal, $width:literal,
     $body:literal, $chars:literal, $session:literal, $host:ty) => {
        pair!(
            $world,
            $times,
            $channels,
            $width,
            $body,
            $chars,
            $session,
            $host,
            Second
        )
    };
    ($world:expr, $times:ty, $channels:literal, $width:literal,
     $body:literal, $chars:literal, $session:literal, $host:ty,
     $heard:ty) => {
        pair!(
            $world,
            $times,
            $channels,
            $width,
            $body,
            $chars,
            $session,
            $host,
            $heard,
            lane
        )
    };
    ($world:expr, $times:ty, $channels:literal, $width:literal,
     $body:literal, $chars:literal, $session:literal, $host:ty,
     $heard:ty, $lane:ident) => {{
        let world: Rc<World> = $world.clone();
        async move {
            const N: usize = $channels;
            type Word = U<$width, { ($width as usize).div_ceil(128) }>;
            type Number = U<$session>;
            type Line = U<{ 8 * $chars }>;
            type Marks = U<$chars>;
            type Host = $host;
            type Heard = $heard;
            let mut a = <link!($times, $channels, $width, $body, $chars,
                $session, Host, First, Heard)>::default();
            let mut b = <link!($times, $channels, $width, $body, $chars,
                $session, Host, Second, First)>::default();
            let (a_cmd, a_cmd_in) = chan::<Number, Host>();
            let (b_cmd, b_cmd_in) = chan::<Number, Host>();
            let (mut a_tx, mut a_tx_in) = chans::<Word, Host, N>();
            let (mut b_tx, mut b_tx_in) = chans::<Word, Host, N>();
            let (mut a_rx, mut a_rx_in) = chans::<Word, Host, N>();
            let (mut b_rx, mut b_rx_in) = chans::<Word, Host, N>();
            let (a_status, a_status_in) =
                signal::<LinkStatus<$session>, Host>();
            let (b_status, b_status_in) =
                signal::<LinkStatus<$session>, Host>();
            let (a_up, a_up_in) = signal::<Bit, Host>();
            let (b_up, b_up_in) = signal::<Bit, Host>();
            let (a_restart, a_restart_in) = signal::<Bit, First>();
            let (b_restart, b_restart_in) = signal::<Bit, Second>();
            let (a_data, a_data_in) = signal::<Line, First>();
            let (a_k, a_k_in) = signal::<Marks, First>();
            let (b_data, b_data_in) = signal::<Line, Second>();
            let (b_k, b_k_in) = signal::<Marks, Second>();
            let (at_b, at_b_in) = signal::<Line, First>();
            let (at_b_k, at_b_k_in) = signal::<Marks, First>();
            let (at_b_bad, at_b_bad_in) = signal::<Bit, First>();
            let (at_b_on, at_b_on_in) = signal::<Bit, First>();
            let (at_a, at_a_in) = signal::<Line, Heard>();
            let (at_a_k, at_a_k_in) = signal::<Marks, Heard>();
            let (at_a_bad, at_a_bad_in) = signal::<Bit, Heard>();
            let (at_a_on, at_a_on_in) = signal::<Bit, Heard>();
            macro_rules! all {
                ($ends:ident) => {
                    std::array::from_fn(|i| $ends.take(i))
                };
            }
            join!(
                a.run(
                    (
                        a_cmd_in, all!(a_tx_in), a_restart_in, at_a_in,
                        at_a_k_in, at_a_bad_in, at_a_on_in,
                    ),
                    (all!(a_rx), a_status, a_up, a_data, a_k),
                ),
                b.run(
                    (
                        b_cmd_in, all!(b_tx_in), b_restart_in, at_b_in,
                        at_b_k_in, at_b_bad_in, at_b_on_in,
                    ),
                    (all!(b_rx), b_status, b_up, b_data, b_k),
                ),
                $lane(
                    world.clone(), 0, (a_data_in, a_k_in),
                    (at_b, at_b_k, at_b_bad, at_b_on),
                ),
                $lane(
                    world.clone(), 1, (b_data_in, b_k_in),
                    (at_a, at_a_k, at_a_bad, at_a_on),
                ),
                user::<Host, N, $width, { ($width as usize).div_ceil(128) }>(
                    world.clone(), 0, all!(a_tx), all!(a_rx_in), a_up_in,
                ),
                user::<Host, N, $width, { ($width as usize).div_ceil(128) }>(
                    world.clone(), 1, all!(b_tx), all!(b_rx_in), b_up_in,
                ),
                host(
                    world.clone(), [a_cmd, b_cmd], [a_status_in, b_status_in],
                ),
                restart(world.clone(), 0, a_restart),
                restart(world.clone(), 1, b_restart),
            )
            .await;
        }
    }};
}

/// Run until something holds, and say how many ticks it took. Fails
/// after `limit` ticks, and on a wrong word.
fn until<F: std::future::Future<Output = ()>>(
    run: &mut Running<F>,
    world: &World,
    limit: u64,
    what: &str,
    mut holds: impl FnMut() -> bool,
) -> u64 {
    for t in 0..limit {
        if holds() {
            return t;
        }
        run.step();
        if let Some(wrong) = world.wrong() {
            panic!("{wrong}, waiting for: {what}");
        }
    }
    panic!("not in {limit} ticks: {what}");
}

/// Run some ticks, with every word right.
fn ticks<F: std::future::Future<Output = ()>>(
    run: &mut Running<F>,
    world: &World,
    n: u64,
) {
    for _ in 0..n {
        run.step();
        assert_eq!(world.wrong(), None);
    }
}

/// No more errors: a session comes up or goes on, words pass on every
/// channel both ways, and every one that was sent is taken, all in that
/// one session.
fn settles<F: std::future::Future<Output = ()>>(
    run: &mut Running<F>,
    world: &World,
) {
    world.mode(0, Mode::Good);
    world.mode(1, Mode::Good);
    world.errors(0);
    // A fall that has begun is seen first.
    ticks(run, world, 1_000);
    until(run, world, 60_000, "a session", || world.running());
    let runs = world.runs.get();
    let from = world.all();
    until(run, world, 60_000, "words", || world.passed(&from, 10));
    world.full(true);
    until(run, world, 60_000, "the last words", || world.even());
    assert!(world.running() && world.runs.get() == runs, "it went on");
    world.full(false);
}

/// Words pass both ways at the sizes given, and with no error none is
/// sent twice.
macro_rules! words_pass {
    ($name:ident, $times:ty, $channels:literal, $width:literal,
     $body:literal, $chars:literal, $host:ty) => {
        #[test]
        fn $name() {
            let world = World::new(1);
            let mut run = Running::new(pair!(
                world, $times, $channels, $width, $body, $chars, 16, $host
            ));
            settles(&mut run, &world);
            ticks(&mut run, &world, 20_000);
            settles(&mut run, &world);
            assert_eq!(world.runs.get(), 1, "the link stayed up");
            assert_eq!(world.resends(), 0, "nothing was lost");
        }
    };
}

words_pass!(one_channel_two_characters, Short, 1, 64, 96, 2, Slow);
words_pass!(one_channel_four_characters, Short, 1, 64, 96, 4, Fast);
words_pass!(two_channels_two_characters, Short, 2, 64, 96, 2, Fast);
words_pass!(two_channels_four_characters, Short, 2, 64, 96, 4, Slow);
words_pass!(a_word_of_two_limbs, Short, 2, 224, 256, 4, Slow);
words_pass!(a_very_slow_host, Short, 2, 64, 96, 4, Slowest);
words_pass!(
    the_least_times_for_a_short_frame,
    Least<5>,
    2,
    64,
    96,
    4,
    Fast
);
words_pass!(
    the_least_times_for_a_long_frame,
    Least<19>,
    2,
    224,
    256,
    2,
    Fast
);

/// With [`LineOrder`] before each end words pass wherever the receivers put
/// the first character, and nothing is sent twice. They pass again after
/// both places have changed in a session, and with damage.
#[test]
fn words_pass_from_every_place() {
    for places in 0..16 {
        let world = World::new(40 + places as u64);
        let place = [places % 4, places / 4];
        world.place[0].set(place[0]);
        world.place[1].set(place[1]);
        let mut run = Running::new(pair!(
            world, Ordered, 2, 64, 96, 4, 16, Slow, Second, ordered
        ));
        settles(&mut run, &world);
        ticks(&mut run, &world, 20_000);
        settles(&mut run, &world);
        assert_eq!(world.runs.get(), 1, "the link stayed up");
        assert_eq!(world.resends(), 0, "nothing was lost");
        // Each end goes from each place to each other one.
        world.place[0].set((place[0] + 1 + place[1] % 3) % 4);
        world.place[1].set((place[1] + 1 + place[0] % 3) % 4);
        settles(&mut run, &world);
        world.errors(200);
        ticks(&mut run, &world, 20_000);
        settles(&mut run, &world);
    }
}

/// A line with the characters of each half exchanged comes in order too, on
/// another character, and no frame in it is right. So no session begins and
/// no word is taken, until the line is as it was sent.
#[test]
fn no_word_passes_with_the_characters_exchanged() {
    for (which, place) in (0..8).map(|i| (i / 4, i % 4)) {
        let world = World::new(60 + place as u64);
        world.place[0].set(place);
        world.place[1].set(3 - place);
        world.swapped[which].set(true);
        let mut run = Running::new(pair!(
            world, Ordered, 2, 64, 96, 4, 16, Slow, Second, ordered
        ));
        for _ in 0..60_000 {
            ticks(&mut run, &world, 1);
            assert!(!world.up.iter().any(|up| up.get()), "no session");
        }
        assert!(world.ordered.iter().all(|o| o.get()), "both are in order");
        assert!(world.all().iter().all(|n| *n == 0), "no word is taken");
        world.swapped[which].set(false);
        settles(&mut run, &world);
    }
}

/// Damage of every kind, at rates from one beat in twenty, where the
/// link hardly stays up, to one in two thousand, where it never falls.
/// Every word that is taken is the right one, and when the damage ends
/// the link settles.
macro_rules! random_errors {
    ($name:ident, $channels:literal, $width:literal, $body:literal,
     $chars:literal, $host:ty) => {
        #[test]
        fn $name() {
            for (seed, errors) in [20, 60, 200, 600, 2000].iter().enumerate() {
                let world = World::new(seed as u64);
                let mut run = Running::new(pair!(
                    world, Short, $channels, $width, $body, $chars, 4, $host
                ));
                settles(&mut run, &world);
                let from = world.all();
                world.errors(*errors);
                ticks(&mut run, &world, 60_000);
                assert!(world.resends() > 0, "a frame was lost");
                if *errors == 2000 {
                    assert!(world.passed(&from, 100), "words passed");
                    assert_eq!(world.runs.get(), 1, "the link stayed up");
                }
                settles(&mut run, &world);
            }
        }
    };
}

random_errors!(errors_two_characters, 2, 64, 96, 2, Slow);
random_errors!(errors_four_characters, 2, 64, 96, 4, Fast);
random_errors!(errors_one_channel, 1, 64, 96, 4, Slow);
random_errors!(errors_a_word_of_two_limbs, 2, 224, 256, 4, Slow);

/// A user that takes no more from one channel stops that channel at the
/// sender, and nothing is lost or sent again. The other channel goes on.
#[test]
fn a_user_that_takes_no_more_stops_one_channel() {
    let world = World::new(6);
    let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    let stall = |on| world.users[1].borrow_mut().stalled[0] = on;
    stall(true);
    ticks(&mut run, &world, 10_000);
    let (sent, from) = (world.users[0].borrow().sent, world.all());
    ticks(&mut run, &world, 10_000);
    let now = world.all();
    assert_eq!(world.users[0].borrow().sent[0], sent[0], "it is stopped");
    assert_eq!(now[2], from[2]);
    assert!([0, 1, 3].iter().all(|i| now[*i] > from[*i] + 40), "{now:?}");
    stall(false);
    settles(&mut run, &world);
    assert_eq!(world.runs.get(), 1, "the link stayed up");
    assert_eq!(world.resends(), 0, "nothing was lost");
}

/// Users that take nothing, for much longer than `SILENCE`, stop every
/// channel and not the link: frames without a word keep the session.
#[test]
fn users_that_take_nothing_keep_the_session() {
    let world = World::new(11);
    let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    let stall = |on| {
        for user in &world.users {
            user.borrow_mut().stalled = [on; 2];
        }
    };
    stall(true);
    ticks(&mut run, &world, 10_000);
    let sent = [0, 1].map(|end| world.users[end].borrow().sent);
    ticks(&mut run, &world, 20_000);
    let now = [0, 1].map(|end| world.users[end].borrow().sent);
    assert_eq!(now, sent, "every channel is stopped");
    stall(false);
    settles(&mut run, &world);
    assert_eq!(world.runs.get(), 1, "the link stayed up");
    assert_eq!(world.resends(), 0, "nothing was lost");
}

/// With the CRC not looked at, the same damage gives a wrong word. So
/// the test above can fail, and it is the CRC that makes it pass.
#[test]
fn without_the_crc_a_wrong_word_comes() {
    let world = World::new(3);
    let mut run = Running::new(pair!(world, Blind, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    for lane in &world.lanes {
        lane.borrow_mut().damage = Damage::Unseen;
    }
    world.errors(60);
    let wrong = (0..60_000).find_map(|_| {
        run.step();
        world.wrong()
    });
    let wrong = wrong.expect("no wrong word came");
    assert!(wrong.contains(" is not "), "{wrong}");
}

/// With the CRC not looked at either, damage that the receiver says
/// something of gives no wrong word: `line_bad` alone drops the frame.
#[test]
fn a_character_that_cannot_be_read_drops_the_frame() {
    let world = World::new(7);
    let mut run = Running::new(pair!(world, Blind, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    for lane in &world.lanes {
        lane.borrow_mut().damage = Damage::Seen;
    }
    world.errors(200);
    ticks(&mut run, &world, 60_000);
    assert!(world.resends() > 0, "a frame was lost");
    settles(&mut run, &world);
}

/// Clocks without a beat, in a frame and between two, change nothing,
/// whatever the lines hold in them.
#[test]
fn clocks_without_a_beat_lose_nothing() {
    let world = World::new(8);
    let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    let from = world.all();
    for lane in 0..2 {
        world.mode(lane, Mode::Held(20));
    }
    ticks(&mut run, &world, 40_000);
    assert!(world.passed(&from, 100), "words passed");
    settles(&mut run, &world);
    assert_eq!(world.runs.get(), 1, "the link stayed up");
    assert_eq!(world.resends(), 0, "nothing was lost");
}

/// Where no frame with a word arrives, and all others do, the end that
/// sends the words gives up after `TRIES` times, and tells the other.
#[test]
fn words_that_never_arrive_end_the_session() {
    let world = World::new(10);
    let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
    settles(&mut run, &world);
    {
        let mut lane = world.lanes[0].borrow_mut();
        lane.damage = Damage::Words;
        lane.errors = 1;
    }
    let from = world.resends[0].get();
    for end in 0..2 {
        until(&mut run, &world, 9_000, "the fall", || !world.up[end].get());
        assert_eq!(world.reason[end].get(), [WORN, TOLD][end]);
    }
    assert_eq!(world.resends[0].get() - from, Short::TRIES as u32);
    settles(&mut run, &world);
}

/// The recovered clock stops in the middle of a word, for longer than
/// `SILENCE`, comes back too slow for the line, and then right. The fall
/// is counted on the board's own clock, so it comes while the recovered
/// one stands.
#[test]
fn the_recovered_clock_stops_and_comes_back() {
    for after in 0..12 {
        let world = World::new(after);
        let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
        settles(&mut run, &world);
        ticks(&mut run, &world, 400 + 4 * after);
        world.mode(0, Mode::Stopped);
        until(&mut run, &world, 2_000, "the fall", || {
            !world.channel_up[1].get()
        });
        until(&mut run, &world, 2_000, "the reason", || !world.up[1].get());
        assert_eq!(world.reason[1].get(), SILENT);
        until(&mut run, &world, 2_000, "the news", || !world.up[0].get());
        assert_eq!(world.reason[0].get(), TOLD);
        no_word_passes_at_the_wrong_rate(&mut run, &world);
        settles(&mut run, &world);
    }
}

/// The recovered clock is too slow for the line from one beat to the
/// next, in a session.
#[test]
fn the_recovered_clock_goes_wrong_in_a_session() {
    for after in 0..12 {
        let world = World::new(after);
        let mut run = Running::new(pair!(world, Short, 2, 64, 96, 4, 4, Slow));
        settles(&mut run, &world);
        ticks(&mut run, &world, 400 + 4 * after);
        world.mode(0, Mode::Rate(2, 3));
        until(&mut run, &world, 9_000, "the fall", || {
            world.up.iter().any(|up| !up.get())
        });
        no_word_passes_at_the_wrong_rate(&mut run, &world);
        settles(&mut run, &world);
    }
}

/// Where one beat in three is lost a short frame may arrive, so a session
/// may come up and fall again. A frame with a word is four beats, and
/// none arrives.
fn no_word_passes_at_the_wrong_rate<F: std::future::Future<Output = ()>>(
    run: &mut Running<F>,
    world: &World,
) {
    world.mode(0, Mode::Rate(2, 3));
    let from = world.all();
    ticks(run, world, 6_000);
    assert_eq!(world.all()[2..], from[2..], "a word at the wrong rate");
}

/// The moments a sweep takes, of 60: every fourth, a different one for
/// each `first`, or every one with `BOARDLINK_STEP` at 1, which is what
/// `//lib/parts:boardlink_sweep_test` runs.
fn moments(first: u64) -> impl Iterator<Item = u64> {
    let step: usize = std::env::var("BOARDLINK_STEP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    (first % step as u64..60).step_by(step)
}

/// A fall at each of [`moments`] on a word's way: from the user, through the
/// crossing, the frame, the cable, the other crossing and out. Either
/// end restarts there, or the line stops there and the fall follows. The
/// users do the same each time, so that only the clock differs. The host
/// is slower than the boards and then faster. A word of the old session
/// that came out in the new one would be a wrong word.
macro_rules! fall_at_each_clock {
    ($name:ident, $times:ty, $width:literal, $body:literal,
     $chars:literal, $host:ty) => {
        #[test]
        fn $name() {
            for what in 0..3 {
                for at in moments(what) {
                    let world = World::new(12);
                    let mut run = Running::new(pair!(
                        world, $times, 1, $width, $body, $chars, 4, $host
                    ));
                    until(&mut run, &world, 9_000, "a session", || {
                        world.running()
                    });
                    until(&mut run, &world, 9_000, "a word", || {
                        world.users[0].borrow().sent[0] > 3
                    });
                    ticks(&mut run, &world, 4 * at + 1);
                    match what {
                        0 => world.restart[0].set(true),
                        1 => world.restart[1].set(true),
                        _ => {
                            world.mode(0, Mode::Stopped);
                            until(&mut run, &world, 9_000, "a fall", || {
                                !world.channel_up[1].get()
                            });
                        }
                    }
                    until(&mut run, &world, 9_000, "both down", || {
                        world.channel_up.iter().all(|up| !up.get())
                    });
                    settles(&mut run, &world);
                    assert_eq!(world.runs.get(), 2, "one fall");
                }
            }
        }
    };
}

fall_at_each_clock!(falls_with_a_slow_host, Least<5>, 64, 96, 4, Slow);
fall_at_each_clock!(falls_with_a_fast_host, Least<5>, 64, 96, 4, Fast);
fall_at_each_clock!(falls_with_a_long_frame, Least<19>, 224, 256, 2, Slow);

/// A link that falls at each of [`moments`] while it opens, with a host so slow
/// that the opening takes long: from when both ends are up until after
/// the first words.
#[test]
fn a_fall_at_each_moment_of_the_opening() {
    for what in 0..2 {
        for at in moments(what as u64) {
            let world = World::new(at);
            let mut run =
                Running::new(pair!(world, Short, 1, 64, 96, 4, 4, Slowest));
            until(&mut run, &world, 9_000, "both up", || {
                world.up.iter().all(|u| u.get())
            });
            ticks(&mut run, &world, 13 * at);
            let other = 1 - what;
            let old = world.session[other].get();
            world.restart[what].set(true);
            until(&mut run, &world, 9_000, "the fall", || {
                !world.up[what].get()
            });
            until(&mut run, &world, 9_000, "the other's", || {
                !world.up[other].get() || world.session[other].get() != old
            });
            settles(&mut run, &world);
        }
    }
}

/// A line that stands still keeps what is on it for longer than `QUIET`
/// of the board's clocks, and gives it out when it goes on. End 1 calls,
/// and end 0 comes up on its Hello. Then the line to end 0 stands still,
/// at each clock from one Hello to the next, with one on it or none. End
/// 1 comes up too, and end 0 restarts, while the other line gives nothing
/// either. When both go on, end 0 must not come up in the old session on
/// that Hello: end 1 is still in it, with the state of before.
fn an_old_hello<F: std::future::Future<Output = ()>>(
    run: &mut Running<F>,
    world: &World,
    at: u64,
    stand: impl FnOnce(),
    go: impl FnOnce(&mut Running<F>),
) {
    world.host.set(false);
    // End 0 hears nothing yet, so end 1 calls alone.
    world.mode(1, Mode::Frozen);
    until(run, world, 9_000, "the call", || {
        world.session[1].get() == 1
    });
    world.mode(0, Mode::Frozen);
    world.mode(1, Mode::Good);
    until(run, world, 9_000, "one end up", || world.up[0].get());
    ticks(run, world, Second::PERIOD * at);
    assert!(!world.up[1].get(), "the other calls");
    stand();
    world.mode(0, Mode::Good);
    until(run, world, 9_000, "the other end up", || world.up[1].get());
    world.mode(0, Mode::Frozen);
    world.restart[0].set(true);
    until(run, world, 9_000, "the restart", || !world.up[0].get());
    ticks(run, world, 2 * First::PERIOD * Patient::QUIET as u64);
    go(run);
    ticks(run, world, 200);
    world.mode(0, Mode::Good);
    until(run, world, 4_000, "the other's fall", || !world.up[1].get());
    world.host.set(true);
    settles(run, world);
    assert_eq!([0, 1].map(|end| world.session[end].get()), [2, 2]);
}

/// The line stands still with `line_valid` low.
#[test]
fn a_line_that_stands_still_brings_no_old_session() {
    for at in 0..12 {
        let world = World::new(at);
        let mut run =
            Running::new(pair!(world, Patient, 1, 64, 96, 4, 16, Fast));
        let stand = || world.mode(1, Mode::Frozen);
        let go = |_: &mut Running<_>| world.mode(1, Mode::Good);
        an_old_hello(&mut run, &world, at, stand, go);
    }
}

/// The line stands still with its clock, and `line_valid` stays high.
#[test]
fn a_clock_that_stops_brings_no_old_session() {
    for at in 0..12 {
        // From an edge of `Later` it is long to the next, but not as long
        // as end 1 waits.
        while !Later::rising_at(now()) {
            settle();
        }
        let world = World::new(at);
        let mut run = Running::new(pair!(
            world, Patient, 1, 64, 96, 4, 16, Fast, Halting
        ));
        let end = now() + Later::PERIOD;
        let stand = || HALTED.set(true);
        let go = |run: &mut Running<_>| {
            assert!(now() < end, "the clock stood all the while");
            // It waits for `Later` already, and for itself after that.
            HALTED.set(false);
            until(run, &world, Later::PERIOD, "the clock", || now() > end);
        };
        an_old_hello(&mut run, &world, at, stand, go);
    }
}

/// After a fall one end restarts, or the other, or both at once, at each
/// of [`moments`] while the link is quiet, listens, calls and comes up.
#[test]
fn restarts_while_the_link_comes_up() {
    for which in 1..4 {
        for at in moments(which) {
            let world = World::new(13);
            let mut run =
                Running::new(pair!(world, Short, 1, 64, 96, 4, 4, Slow));
            until(&mut run, &world, 9_000, "a session", || world.running());
            world.restart[0].set(true);
            ticks(&mut run, &world, 11 * at + 8);
            for end in 0..2 {
                world.restart[end].set((which >> end) & 1 != 0);
            }
            settles(&mut run, &world);
        }
    }
}

/// An end that restarts while the other calls takes the number it hears,
/// also one more than half the way round from the first.
#[test]
fn a_restarted_end_takes_the_number_proposed() {
    let world = World::new(14);
    let mut run = Running::new(pair!(world, Short, 1, 64, 96, 4, 3, Slow));
    for _ in 0..6 {
        settles(&mut run, &world);
        world.mode(0, Mode::Stopped);
        until(&mut run, &world, 9_000, "the fall", || !world.running());
    }
    // End 1 hears nothing yet, so end 0 calls alone.
    until(&mut run, &world, 9_000, "the call", || {
        world.session[0].get() == 7
    });
    world.restart[1].set(true);
    until(&mut run, &world, 9_000, "the restart", || {
        world.session[1].get() == 0
    });
    settles(&mut run, &world);
    assert_eq!([0, 1].map(|end| world.session[end].get()), [7, 7]);
}

/// A number of three bits goes round at every seventh fall, and the
/// sessions go on being told apart.
#[test]
fn the_sessions_number_goes_round() {
    let world = World::new(9);
    let mut run = Running::new(pair!(world, Short, 1, 64, 96, 4, 3, Slow));
    let mut numbers = Vec::new();
    for i in 0..9 {
        settles(&mut run, &world);
        numbers.push(world.session[0].get());
        // Silence at one end, so that both keep their last number.
        world.mode(i % 2, Mode::Stopped);
        until(&mut run, &world, 9_000, "the fall", || !world.running());
    }
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7, 1, 2]);
}

/// A number written after its session fell opens nothing, and neither
/// does zero. A host that reads the status back sees that one end alone
/// is open.
#[test]
fn a_late_write_opens_nothing() {
    let world = World::new(2);
    world.host.set(false);
    let mut run = Running::new(pair!(world, Short, 1, 64, 96, 4, 16, Slow));
    let both_up = || {
        world.up.iter().all(|u| u.get())
            && world.session[0].get() == world.session[1].get()
    };
    let shut =
        |end: usize| !world.open[end].get() && !world.channel_up[end].get();
    // Zero is what a restarted end has for its last number.
    for end in 0..2 {
        world.write[end].set(Some(0));
    }
    ticks(&mut run, &world, 200);
    assert!(!world.up[0].get() && shut(0) && shut(1), "none is open");
    until(&mut run, &world, 9_000, "both up", both_up);
    world.write[1].set(Some(0));
    let old = world.session[0].get();
    world.write[0].set(Some(old));
    until(&mut run, &world, 9_000, "one end open", || {
        world.open[0].get()
    });
    ticks(&mut run, &world, 2_000);
    assert!(world.channel_up[0].get() && shut(1), "the other is not");
    world.restart[1].set(true);
    until(&mut run, &world, 9_000, "the fall", || !world.up[0].get());
    until(&mut run, &world, 9_000, "both up again", || {
        both_up() && world.session[0].get() != old
    });
    // The write for the old session comes only now.
    world.write[1].set(Some(old));
    ticks(&mut run, &world, 2_000);
    assert!(shut(0) && shut(1), "none is open");
    assert!(both_up(), "and the session goes on");
    world.host.set(true);
    settles(&mut run, &world);
}

/// Two links in one design: one falls, again and again, and the other
/// goes on with no word sent twice.
#[test]
fn one_link_falls_and_the_other_goes_on() {
    let (falls, stays) = (World::new(4), World::new(5));
    let mut run = Running::new(async {
        join!(
            pair!(falls, Short, 2, 64, 96, 4, 16, Slow),
            pair!(stays, Short, 2, 64, 96, 4, 16, Slow),
        )
        .await;
    });
    settles(&mut run, &stays);
    settles(&mut run, &falls);
    for i in 0..6 {
        let from = stays.all();
        match i % 3 {
            0 => falls.restart[0].set(true),
            1 => falls.restart[1].set(true),
            _ => falls.mode(0, Mode::Stopped),
        }
        until(&mut run, &stays, 9_000, "the fall", || !falls.running());
        assert!(stays.running(), "the other link is up");
        settles(&mut run, &falls);
        assert!(stays.passed(&from, 10), "and words passed on it");
    }
    settles(&mut run, &stays);
    assert_eq!(falls.runs.get(), 7);
    assert_eq!(stays.runs.get(), 1);
    assert_eq!(stays.resends(), 0);
    assert_eq!(falls.wrong(), None);
}

/// The least times of the document's link, whose frame is 18 clocks
/// where two characters go a clock, and one more between two frames.
#[test]
fn the_least_times() {
    assert_eq!(least_times::<Standard>(19), [240, 189, 382]);
}

/// Every first and second stage of a synchroniser is marked in both
/// netlists, for each channel, and nothing else is.
#[test]
fn the_synchroniser_stages_are_marked() {
    type End = link!(Standard, 2, 224, 256, 2, 16, Slow, First, Second);
    let mut stages = Vec::new();
    for name in ["h_free", "h_store", "b_put", "b_get"] {
        for i in 0..2 {
            stages.push(format!("{name}1_{i}"));
            stages.push(format!("{name}2_{i}"));
        }
    }
    for name in "h_gate h_ans r_get b_in b_beat b_ack b_req".split(' ') {
        stages.push(format!("{name}1"));
        stages.push(format!("{name}2"));
    }
    let v = End::verilog("board_link");
    let marked: Vec<&str> =
        v.lines().filter(|l| l.contains("ASYNC_REG")).collect();
    assert_eq!(marked.len(), stages.len(), "{marked:?}");
    let h = End::vhdl("board_link");
    assert_eq!(h.matches("attribute ASYNC_REG of").count(), stages.len());
    for s in &stages {
        assert!(
            marked.iter().any(|l| l.contains(&format!(" {s} ="))),
            "`{s}` is not marked in the Verilog: {marked:?}"
        );
        assert!(
            h.contains(&format!("ASYNC_REG of {s} : signal")),
            "`{s}` is not marked in the VHDL"
        );
    }
}
