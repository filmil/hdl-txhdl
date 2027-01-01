// SPDX-License-Identifier: Apache-2.0
//! The gate between one half of a design that FireAxe has cut and the link
//! to the board with the other half (issue 2386).
//!
//! FireAxe's words have no number. If the link falls and comes up again,
//! words are gone, the halves go on a word short, and a value may be wrong
//! with no message (issue 2378). [`BoardLink`](txhdl_parts::boardlink)
//! says when it falls, and FireSim does not look. So the gate looks: a fall
//! in the middle of a run stops this half for good, and [`CutGate`] keeps
//! that for the host, which asks both gates before it believes a value.
//!
//! The host starts a run in this order, at both boards for each step:
//!
//! 1. hold the half;
//! 2. read the session's number until both links are up with the same one;
//! 3. write that number to `open`, again if it is refused, since the link
//!    takes one number at a time, and read until both links are open;
//! 4. start the half. A link says that it is open once `channel_up` is high,
//!    so a start is refused only if the link has fallen since.
//!
//! For another run it needs another session: it ends the old one at one
//! board, which holds the half there too, reads until the link is down, and
//! begins at step 1. After the last value it reads `whole` at both boards
//! before it holds either.
//!
//! **Holding a half does not put the design in it back to its beginning.** It
//! empties the simulator: FireSim's queues, its control, and the words on their
//! way. The design's registers keep their values, and its memories too. So each
//! run but the first since the board was loaded begins with the design's own
//! reset, which the host's program gives it as it gives any input. A memory
//! keeps its words over that as well, and so does a register that the design
//! does not reset. A design that has such, a processor with its caches and its
//! RAM, needs them written again, or the board loaded anew.
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, regmap, with, Trace};
use txhdl_parts::boardlink::LinkStatus;
use txhdl_parts::bus::axi::Resp;
use txhdl_parts::bus::axi_lite::{LiteB, LitePort, LiteR};

/// The half is in reset.
pub const HELD: u32 = 0;
/// It runs.
pub const RUNNING: u32 = 1;
/// The link fell in the middle of its run.
pub const BROKEN: u32 = 2;

/// Written to `control`: hold the half.
pub const HOLD: u32 = 0;
/// Start it.
pub const GO: u32 = 1;
/// Hold it, and end the link's session. The link stays down until the half is
/// put to hold.
pub const END: u32 = 2;

// begin{map}
regmap! { gate_regs (gate_read, gate_we), 3: [
    (0, id, ro, "the design, and which half of it this is"),
    (1, control, wo, "0 holds the half, 1 starts it, 2 ends the session too"),
    (2, state, ro, "what the gate does", [
        (now, 0, 2, ro, 0, "0 held, 1 running, 2 broken"),
        (whole, 2, 1, ro, 0, "no word has been lost in this run"),
        (used, 3, 1, ro, 0, "a run needs a new session first"),
        (channel_up, 4, 1, ro, 0, "the link takes words"),
        (ending, 5, 1, ro, 0, "the session is being ended"),
    ]),
    (3, link, ro, "the link's status", [
        (session, 0, 16, ro, 0, "the session's number"),
        (up, 16, 1, ro, 0, "the link is in a session"),
        (open, 17, 1, ro, 0, "the host has opened it at this end"),
        (reason, 18, 2, ro, 0, "why the session before ended"),
    ]),
    (4, resends, ro, "times that words were sent again, modulo 2^16"),
    (5, open, wo, "the session's number, which opens the link"),
    (6, fall, ro, "the run that was started last", [
        (session, 0, 16, ro, 0, "its session"),
        (reason, 16, 2, ro, 0, "why that ended, if `known`"),
        (known, 18, 1, ro, 0, "the link has told why the run broke"),
    ]),
] }
// end{map}

// begin{state}
/// Stands between a half's two streams and the host's side of the link,
/// holds the half's reset, and has the registers above on AXI-Lite.
///
/// * **Held**, from power-on or by the host. The half is in reset, which is
///   the simulator's and not the design's.
/// * **Running**. Words pass both ways, and `whole` is high.
/// * **Broken**, from the clock after `channel_up` was low in a run. The
///   half stands still, and is not in reset, so its registers can be read.
///   Only the host's word to hold, or to end the session, leads out of it.
///
/// A broken half has no word taken, or it would go on. One that is held has
/// nothing to say, and what is left of its last run is taken and dropped.
/// From the link, out of a run, words are taken and dropped while
/// `channel_up` is low, as the link asks of its user, and none is taken
/// while it is high: that is a word for the next run, from a half that was
/// started first.
///
/// **What the half has to do.** A word that the gate has given is no longer
/// the gate's. If it still waits when the half is held, it must be gone
/// before the next run, or it would be that run's first word, with `whole`
/// high. So either the half takes and drops while it is in reset, or all
/// that lies between the gate and the half is reset by `half_reset` too.
/// FireSim's half takes nothing in reset, and empties its own queues. Joined
/// to the gate by wires it has nothing between, and any register that is put
/// there has to have that reset.
///
/// A start is refused, with an answer that says so, unless the half is held,
/// `channel_up` is high, and it has been low since the last run and since the
/// last word to end the session. So a run has a session of its own: a half that
/// was started again in the session of its last run could meet words of that
/// run, or the other half in the middle of it, and `whole` would be high at
/// both.
///
/// The number that opens a session is refused too unless the half is held. It
/// goes to the link's clock and `channel_up` comes back from there, so the half
/// is in reset for that long at the least before each run.
///
/// **How it is joined.** To the link inside of a unit in TxHDL, which puts a
/// buffer of two words on each channel between them, and not by wires: the
/// gate offers the link a word, or a number, when that is ready, and the link
/// is ready when it is offered one, so by wires neither would ever begin.
/// FireSim's half is ready or not whatever it is offered, and can have wires.
///
/// `WIDTH` is a word's bits, in `LIMBS` limbs, and `ID` is what `id` reads.
#[derive(Trace, Default)]
pub struct CutGate<const WIDTH: usize, const LIMBS: usize, const ID: usize> {
    /// [`HELD`], [`RUNNING`] or [`BROKEN`].
    pub state: Reg<U<2>>,
    /// `channel_up` has not been low since the last run, or since the host's
    /// last word to end the session.
    pub used: Reg<Bit>,
    /// The host wants the session to end.
    pub ending: Reg<Bit>,
    /// The session of the last run.
    pub ran_in: Reg<U<16>>,
    /// Why the link fell in it. If that fall is over before the status has
    /// come to show it, this is the reason of a later one.
    pub reason: Reg<U<2>>,
    /// `reason` has been read from the link.
    pub known: Reg<Bit>,
}
// end{state}

// begin{run}
#[lower]
impl<const WIDTH: usize, const LIMBS: usize, const ID: usize> Unit
    for CutGate<WIDTH, LIMBS, ID>
{
    async fn run(
        &mut self,
        (bus, from_half, from_link, status, channel_up): (
            LitePort<32, 32, 4>,
            Rx<U<WIDTH, LIMBS>>,
            Rx<U<WIDTH, LIMBS>>,
            In<LinkStatus<16>>,
            In<Bit>,
        ),
        (to_half, to_link, command, restart, half_reset): (
            Tx<U<WIDTH, LIMBS>>,
            Tx<U<WIDTH, LIMBS>>,
            Tx<U<16>>,
            Out<Bit>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let state = self.state.get();
            let used = self.used.get();
            let ending = self.ending.get();
            let known = self.known.get();
            let up = channel_up.get();
            let link = status.get();
            let held = state == HELD;
            let running = state == RUNNING;
            let broken = state == BROKEN;

            // The words. In the clock of a fall none passes any more.
            let pass = up & running;
            let give = pass & from_link.peek().is_some() & to_half.ready();
            let out = from_link.head();
            let _ = from_link.recv_if(!up | give);
            let send = pass & from_half.peek().is_some() & to_link.ready();
            let word = from_half.head();
            let _ = from_half.recv_if(send | held);
            if give.to_bool() {
                to_half.send(out);
            }
            if send.to_bool() {
                to_link.send(word);
            }

            // The registers. A read is answered in the clock it is taken,
            // and so is a write, once its word is there.
            let arh = bus.ar.head();
            let awh = bus.aw.head();
            let wh = bus.w.head();
            let rgo = bus.r.ready() & bus.ar.peek().is_some();
            let _ = bus.ar.recv_if(bus.r.ready());
            let wgo = bus.b.ready()
                & bus.aw.peek().is_some()
                & bus.w.peek().is_some();
            let _ = bus.aw.recv_if(wgo);
            let _ = bus.w.recv_if(wgo);
            let we = gate_we(wgo, awh.addr.slice::<2, 3>());
            let hold = we.bit(1) & (wh.data == HOLD);
            let go = we.bit(1) & (wh.data == GO) & held & up & !used;
            let end = we.bit(1) & (wh.data == END);
            // A session is opened with the half in reset. The link takes a
            // number when it has answered the one before, and never if its
            // board's clock is gone. So a write is refused and does not wait:
            // it would hold up the control port.
            let open = we.bit(5) & held & command.ready();
            if open.to_bool() {
                command.send(wh.data.slice::<0, 16>());
            }
            let done = hold | go | end | open;
            let read = gate_read(
                arh.addr.slice::<2, 3>(),
                U::<32>::from(ID as u32),
                U::<32>::from(0u32),
                gate_regs_state_pack(
                    state,
                    Bit::from(running),
                    used,
                    up,
                    ending,
                ),
                gate_regs_link_pack(
                    link.session,
                    link.up,
                    link.open,
                    link.reason,
                ),
                link.resends.zext::<32>(),
                U::<32>::from(0u32),
                gate_regs_fall_pack(
                    self.ran_in.get(),
                    self.reason.get(),
                    known,
                ),
            );
            if rgo.to_bool() {
                bus.r.send(LiteR {
                    data: read,
                    resp: Resp::Okay,
                });
            }
            if wgo.to_bool() {
                bus.b.send(LiteB {
                    resp: mux(done, Resp::Okay, Resp::SlvErr),
                });
            }

            // `channel_up` falls some clocks before `status` says so. The
            // reason is there once `status` has the link out of its session.
            let told = !known & !link.up & broken;
            with!(self <= {
                !up & !ending ? used: Bit::Zero,
                !up & running ? state: BROKEN,
                told ? { known: Bit::One, reason: link.reason },
                go ? { state: RUNNING, used: Bit::One, known: Bit::Zero,
                       ran_in: link.session },
                hold | end ? { state: HELD, ending: end },
                end ? used: Bit::One,
            });
            restart.set(ending);
            half_reset.set(Bit::from(held));
        }
    }
}
// end{run}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use txhdl::comp::{chan, link, rising, signal, Running, Tick};
    use txhdl::join;
    use txhdl_parts::boardlink::{BoardLink, LinkConfig, SILENT, TOLD};
    use txhdl_parts::bus::axi_lite::{LiteAr, LiteAw, LiteHostPort, LiteW};

    thread_local! {
        /// [`ClkA`] stands still from its next edge on.
        static HALTED: Cell<bool> = const { Cell::new(false) };
    }

    /// One board's own clock, on which the other receives. It can be stopped,
    /// and goes on at the next edge of [`Later`].
    struct ClkA;
    impl Clock for ClkA {
        const NAME: &'static str = "clk_a";
        const PERIOD: u64 = 4;
        fn rising() -> Tick {
            if HALTED.get() {
                rising::<Later>()
            } else {
                rising::<Self>()
            }
        }
    }
    /// None of the other clocks has an edge with it.
    struct Later;
    impl Clock for Later {
        const NAME: &'static str = "later";
        const PERIOD: u64 = 6_000;
        const PHASE: u64 = 3;
    }
    /// The other board's.
    struct ClkB;
    impl Clock for ClkB {
        const NAME: &'static str = "clk_b";
        const PERIOD: u64 = 5;
        const PHASE: u64 = 1;
    }

    /// Times for a short cable, so that a fall is short.
    struct Short;
    impl LinkConfig for Short {
        const RESEND: usize = 96;
        const ACK_EVERY: usize = 16;
        const DOWN_EVERY: usize = 8;
        const SILENCE: usize = 160;
        const QUIET: usize = 104;
        const WAY: usize = 14;
    }

    macro_rules! end {
        ($board:ty, $line:ty) => {
            BoardLink![
                Config = Short,
                CHANNELS = 1,
                WIDTH = 256,
                LIMBS = 2,
                BODY = 288,
                BODY_LIMBS = 3,
                CHARS = 4,
                LINE = 32,
                SESSION = 16,
                ADDR = 3,
                DEPTH = 8,
                PTRS = 4,
                HostClock = DefaultClock,
                BoardClock = $board,
                LineClock = $line,
            ]
        };
    }

    type Word = U<256, 2>;

    /// What a register does.
    enum Access {
        Read(u32),
        Write(u32, u32),
    }

    /// What a test sees of the two boards, and does to them.
    #[derive(Default)]
    struct World {
        /// The cable passes nothing, this way.
        cut: [Cell<bool>; 2],
        /// The end of a session does not reach the link's clock.
        unheard: Cell<bool>,
        /// The half takes no word.
        stalled: [Cell<bool>; 2],
        /// The run that a half begins when it leaves its reset.
        run: Cell<u64>,
        /// The words that a half has taken in its run.
        taken: [Cell<u64>; 2],
        /// The first wrong word.
        wrong: RefCell<Option<String>>,
        /// One access of the host at a time, and its answer: the word, and
        /// whether it was taken.
        asked: [RefCell<VecDeque<Access>>; 2],
        said: Cell<Option<(u32, bool)>>,
    }

    /// The word numbered `n` of the half `end`, in the run `run`.
    fn word(run: u64, end: usize, n: u64) -> Word {
        let tag = (run << 40 | (end as u64) << 32 | n) as u128;
        U::from_limbs([tag, !tag])
    }

    /// A half that sends numbered words and holds the other's to theirs.
    async fn half(
        world: Rc<World>,
        end: usize,
        reset: In<Bit>,
        (tx, rx): (Tx<Word>, Rx<Word>),
    ) {
        let (mut run, mut sent) = (0, 0);
        // The gate has its reset high from the start, a wire of the run only
        // from the first clock on.
        for _ in 0..3 {
            DefaultClock::rising().await;
        }
        loop {
            DefaultClock::rising().await;
            if reset.get().to_bool() {
                // What it had been given is gone with its reset, as the
                // gate's text asks.
                let _ = rx.recv();
                run = 0;
                continue;
            }
            if run == 0 {
                (run, sent) = (world.run.get(), 0);
                world.taken[end].set(0);
            }
            if tx.ready().to_bool() {
                tx.send(word(run, end, sent));
                sent += 1;
            }
            if world.stalled[end].get() {
                continue;
            }
            if let Some(got) = rx.recv() {
                let n = world.taken[end].get();
                if got != word(run, 1 - end, n) {
                    let got = got.raw() as u64;
                    let mut wrong = world.wrong.borrow_mut();
                    wrong.get_or_insert(format!(
                        "half {end}, run {run}: {got:x} for word {n}"
                    ));
                }
                world.taken[end].set(n + 1);
            }
        }
    }

    /// The host at one board's registers.
    async fn host(world: Rc<World>, end: usize, bus: LiteHostPort<32, 32, 4>) {
        loop {
            DefaultClock::rising().await;
            let next = world.asked[end].borrow_mut().pop_front();
            match next {
                Some(Access::Read(reg)) => {
                    bus.ar.send(LiteAr {
                        addr: U::from(0xc000_0000 + reg),
                        prot: U::from(0u32),
                    });
                    let got = loop {
                        DefaultClock::rising().await;
                        if let Some(r) = bus.r.recv() {
                            break r;
                        }
                    };
                    let ok = got.resp == Resp::Okay;
                    world.said.set(Some((got.data.raw() as u32, ok)));
                }
                Some(Access::Write(reg, data)) => {
                    bus.aw.send(LiteAw {
                        addr: U::from(0xc000_0000 + reg),
                        prot: U::from(0u32),
                    });
                    bus.w.send(LiteW {
                        data: U::from(data),
                        strb: U::from(0xfu32),
                    });
                    let got = loop {
                        DefaultClock::rising().await;
                        if let Some(b) = bus.b.recv() {
                            break b;
                        }
                    };
                    world.said.set(Some((0, got.resp == Resp::Okay)));
                }
                None => {}
            }
        }
    }

    /// One way of the cable. It passes what it is given, or nothing.
    async fn lane<C: Clock>(
        world: Rc<World>,
        end: usize,
        (data, k): (In<U<32>, C>, In<U<4>, C>),
        out: (Out<U<32>, C>, Out<U<4>, C>, Out<Bit, C>),
    ) {
        loop {
            C::rising().await;
            out.0.set(data.get());
            out.1.set(k.get());
            out.2.set(Bit::from(!world.cut[end].get()));
        }
    }

    /// The two registers in which the end of a session crosses to the
    /// link's clock.
    async fn cross<C: Clock>(world: Rc<World>, from: In<Bit>, to: Out<Bit, C>) {
        let (mut one, mut two) = (Bit::Zero, Bit::Zero);
        loop {
            C::rising().await;
            to.set(two);
            two = one;
            one = from.get() & !world.unheard.get();
        }
    }

    /// Two boards, each a half, its gate and its end of the link.
    struct Bench {
        world: Rc<World>,
        sim: Running<Pin<Box<dyn Future<Output = ()>>>>,
    }

    impl Bench {
        fn new() -> Bench {
            let world = Rc::new(World::default());
            let w = world.clone();
            let all = async move {
                let (sent_a, sent_a_in) = signal::<U<32>, ClkA>();
                let (sent_a_k, sent_a_k_in) = signal::<U<4>, ClkA>();
                let (sent_b, sent_b_in) = signal::<U<32>, ClkB>();
                let (sent_b_k, sent_b_k_in) = signal::<U<4>, ClkB>();
                let (at_b, at_b_in) = signal::<U<32>, ClkA>();
                let (at_b_k, at_b_k_in) = signal::<U<4>, ClkA>();
                let (at_b_on, at_b_on_in) = signal::<Bit, ClkA>();
                let (at_a, at_a_in) = signal::<U<32>, ClkB>();
                let (at_a_k, at_a_k_in) = signal::<U<4>, ClkB>();
                let (at_a_on, at_a_on_in) = signal::<Bit, ClkB>();
                macro_rules! board {
                    ($end:literal, $own:ty, $line:ty, $id:literal,
                     $line_in:expr, $sent:expr) => {{
                        let w = w.clone();
                        async move {
                            let mut gate = CutGate::<256, 2, $id>::default();
                            let mut end = <end!($own, $line)>::default();
                            let (bus, per) = link::<LitePort<32, 32, 4>>();
                            let (h_tx, h_tx_in) = chan::<Word, DefaultClock>();
                            let (h_rx, h_rx_in) = chan::<Word, DefaultClock>();
                            let (l_tx, l_tx_in) = chan::<Word, DefaultClock>();
                            let (l_rx, l_rx_in) = chan::<Word, DefaultClock>();
                            let (cmd, cmd_in) = chan::<U<16>, DefaultClock>();
                            let (st, st_in) =
                                signal::<LinkStatus<16>, DefaultClock>();
                            let (up, up_in) = signal::<Bit, DefaultClock>();
                            let (ends, ends_in) = signal::<Bit, DefaultClock>();
                            let (rst, rst_in) = signal::<Bit, DefaultClock>();
                            let (again, again_in) = signal::<Bit, $own>();
                            let (_bad, bad_in) = signal::<Bit, $line>();
                            let (data_in, k_in, on_in) = $line_in;
                            let (out, out_k) = $sent;
                            join!(
                                cross::<$own>(w.clone(), ends_in, again),
                                end.run(
                                    (
                                        cmd_in,
                                        [l_tx_in],
                                        again_in,
                                        data_in,
                                        k_in,
                                        bad_in,
                                        on_in,
                                    ),
                                    ([l_rx], st, up, out, out_k),
                                ),
                                gate.run(
                                    (per, h_tx_in, l_rx_in, st_in, up_in),
                                    (h_rx, l_tx, cmd, ends, rst),
                                ),
                                half(w.clone(), $end, rst_in, (h_tx, h_rx_in)),
                                host(w.clone(), $end, bus),
                            )
                            .await;
                        }
                    }};
                }
                join!(
                    lane(
                        w.clone(),
                        0,
                        (sent_a_in, sent_a_k_in),
                        (at_b, at_b_k, at_b_on)
                    ),
                    lane(
                        w.clone(),
                        1,
                        (sent_b_in, sent_b_k_in),
                        (at_a, at_a_k, at_a_on)
                    ),
                    board!(
                        0,
                        ClkA,
                        ClkB,
                        0xc0,
                        (at_a_in, at_a_k_in, at_a_on_in),
                        (sent_a, sent_a_k)
                    ),
                    board!(
                        1,
                        ClkB,
                        ClkA,
                        0xc1,
                        (at_b_in, at_b_k_in, at_b_on_in),
                        (sent_b, sent_b_k)
                    ),
                )
                .await;
            };
            let sim: Pin<Box<dyn Future<Output = ()>>> = Box::pin(all);
            Bench {
                world,
                sim: Running::new(sim),
            }
        }

        fn steps(&mut self, n: usize) {
            for _ in 0..n {
                self.sim.step();
            }
        }

        /// Steps until `done`, which has to come.
        fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
            for _ in 0..200 {
                if done(self) {
                    return;
                }
                self.steps(100);
            }
            panic!("never: {what}");
        }

        fn access(&mut self, end: usize, access: Access) -> (u32, bool) {
            self.world.asked[end].borrow_mut().push_back(access);
            for _ in 0..2000 {
                self.sim.step();
                if let Some(said) = self.world.said.take() {
                    return said;
                }
            }
            panic!("the registers of {end} do not answer");
        }
        fn read(&mut self, end: usize, reg: u32) -> u32 {
            self.access(end, Access::Read(reg)).0
        }
        /// Whether the write was taken.
        fn write(&mut self, end: usize, reg: u32, data: u32) -> bool {
            self.access(end, Access::Write(reg, data)).1
        }

        fn state(&mut self, end: usize) -> u32 {
            gate_regs::state_now.get(self.read(end, gate_regs::state))
        }
        fn whole(&mut self) -> [bool; 2] {
            [0, 1].map(|end| {
                let state = self.read(end, gate_regs::state);
                gate_regs::state_whole.get(state) == 1
            })
        }

        /// Waits until both links are up in one session, and gives its number.
        fn session(&mut self) -> u32 {
            let up = |s: u32| gate_regs::link_up.get(s) == 1;
            let of = |s: u32| gate_regs::link_session.get(s);
            self.until("both up in one session", |b| {
                let [x, y] = [0, 1].map(|end| b.read(end, gate_regs::link));
                up(x) && up(y) && of(x) == of(y)
            });
            of(self.read(0, gate_regs::link))
        }

        /// Both links up in one session, and both open.
        fn open(&mut self) {
            let session = self.session();
            for end in 0..2 {
                self.until("the number is taken", |b| {
                    b.write(end, gate_regs::open, session)
                });
            }
            self.until("both open", |b| {
                [0, 1].iter().all(|end| {
                    let s = b.read(*end, gate_regs::link);
                    gate_regs::link_open.get(s) == 1
                })
            });
        }

        /// Both gates would take a start, but for what they know of the past.
        fn channel_up(&mut self) {
            self.until("words can pass", |b| {
                (0..2).all(|end| {
                    let state = b.read(end, gate_regs::state);
                    gate_regs::state_channel_up.get(state) == 1
                })
            });
        }

        fn go(&mut self, end: usize) -> bool {
            self.write(end, gate_regs::control, GO)
        }
        fn hold(&mut self) {
            for end in 0..2 {
                assert!(self.write(end, gate_regs::control, HOLD));
            }
        }

        /// A new run, which half 0 begins a good while before half 1.
        fn start(&mut self) {
            self.world.run.set(self.world.run.get() + 1);
            assert!(self.go(0), "half 0 starts");
            self.steps(3000);
            assert!(self.go(1), "half 1 starts");
        }

        /// Each half takes many words more, and all of them are right.
        fn runs(&mut self) {
            let from = [0, 1].map(|end| self.world.taken[end].get());
            self.until("words at both", |b| {
                (0..2).all(|end| b.world.taken[end].get() > from[end] + 30)
            });
            self.right();
        }
        fn right(&self) {
            assert_eq!(*self.world.wrong.borrow(), None);
        }
        /// No half takes a word any more, once what was on the way is there.
        fn stands(&mut self) {
            self.steps(2000);
            let from = [0, 1].map(|end| self.world.taken[end].get());
            self.steps(5000);
            let now = [0, 1].map(|end| self.world.taken[end].get());
            assert_eq!(from, now, "a word passed");
            self.right();
        }
        /// These ways of the cable pass nothing until both ends know why.
        fn fall(&mut self, ways: &[usize]) {
            ways.iter().for_each(|w| self.world.cut[*w].set(true));
            self.until("both know of the fall", |b| {
                (0..2).all(|end| {
                    let fall = b.read(end, gate_regs::fall);
                    b.state(end) == BROKEN
                        && gate_regs::fall_known.get(fall) == 1
                })
            });
            ways.iter().for_each(|w| self.world.cut[*w].set(false));
        }
    }

    #[test]
    fn a_run_passes_every_word_in_order() {
        let mut b = Bench::new();
        assert_eq!([0, 1].map(|end| b.read(end, gate_regs::id)), [0xc0, 0xc1]);
        assert_eq!(b.whole(), [false; 2], "no run yet");
        b.open();
        b.start();
        b.runs();
        assert_eq!(b.whole(), [true; 2]);
    }

    #[test]
    fn a_half_starts_only_with_the_link_open() {
        let mut b = Bench::new();
        assert!(!b.go(0), "no session");
        b.until("up", |b| {
            gate_regs::link_up.get(b.read(0, gate_regs::link)) == 1
        });
        assert!(!b.go(0), "not open");
        assert_eq!(b.state(0), HELD);
        assert!(!b.write(0, gate_regs::control, 3), "no such word");
        assert!(!b.write(0, gate_regs::id, 0), "read only");
        assert!(b.write(0, gate_regs::control, HOLD));
        b.open();
        b.start();
        assert!(!b.go(0), "it runs already");
        b.runs();
    }

    /// The cable cut one way, the other, and both: the run ends at both
    /// boards, with words given and not taken, and each says why. Then a new
    /// run in a new session has no word of the old.
    #[test]
    fn a_fall_ends_the_run_at_both() {
        for (ways, why) in [
            (&[0][..], [TOLD, SILENT]),
            (&[1][..], [SILENT, TOLD]),
            (&[0, 1][..], [SILENT, SILENT]),
        ] {
            let mut b = Bench::new();
            b.open();
            b.start();
            b.runs();
            let session =
                gate_regs::link_session.get(b.read(0, gate_regs::link));
            b.world.stalled.iter().for_each(|s| s.set(true));
            b.steps(2000);
            b.fall(ways);
            assert_eq!(b.whole(), [false; 2]);
            for (end, why) in why.into_iter().enumerate() {
                let fall = b.read(end, gate_regs::fall);
                assert_eq!(gate_regs::fall_session.get(fall), session);
                assert_eq!(gate_regs::fall_reason.get(fall), why);
                assert!(!b.go(end), "not from broken");
            }
            b.hold();
            b.world.stalled.iter().for_each(|s| s.set(false));
            b.open();
            b.start();
            b.runs();
            assert_eq!(b.whole(), [true; 2]);
        }
    }

    /// The link comes up again before the halves are held. That brings no run
    /// back, and nobody can open it, or the next run could begin after a reset
    /// of a clock or two.
    #[test]
    fn a_link_that_comes_back_brings_no_run_back() {
        let mut b = Bench::new();
        b.open();
        b.start();
        b.runs();
        b.fall(&[0, 1]);
        let session = b.session();
        for end in 0..2 {
            b.steps(2000);
            assert!(!b.write(end, gate_regs::open, session), "in broken");
        }
        b.stands();
        // Looked at often and at no even pace, for one that goes to and fro.
        for n in 0..40 {
            b.steps(n);
            assert_eq!([0, 1].map(|end| b.state(end)), [BROKEN; 2]);
            assert_eq!(b.whole(), [false; 2]);
        }
        b.hold();
        b.open();
        b.start();
        b.runs();
        assert_eq!(b.whole(), [true; 2]);
    }

    /// A half that is held and started again in the same session would meet
    /// the other in the middle of its run.
    #[test]
    fn a_session_has_one_run() {
        let mut b = Bench::new();
        b.open();
        b.start();
        b.runs();
        assert!(b.write(0, gate_regs::control, HOLD));
        assert!(!b.go(0), "a second run");
        b.stands();
        // The other half stands still, and nothing is wrong with it yet.
        assert_eq!(b.whole(), [false, true]);
        // An end of the session that the link does not hear changes nothing.
        b.world.unheard.set(true);
        assert!(b.write(0, gate_regs::control, END));
        assert!(b.write(0, gate_regs::control, HOLD));
        b.steps(2000);
        b.channel_up();
        assert!(!b.go(0), "a second run after half an end");
        b.world.unheard.set(false);
        // One that it hears breaks the other half.
        assert!(b.write(0, gate_regs::control, END));
        b.until("the other knows", |b| b.state(1) == BROKEN);
        b.hold();
        b.open();
        b.start();
        b.runs();
    }

    /// A session that is to end is good for no run, also if it had none.
    #[test]
    fn a_session_that_ends_has_no_run() {
        let mut b = Bench::new();
        b.open();
        b.channel_up();
        b.world.unheard.set(true);
        assert!(b.write(0, gate_regs::control, END));
        assert!(!b.go(0));
        assert!(b.write(0, gate_regs::control, HOLD));
        assert!(!b.go(0));
    }

    /// A link whose board's clock has stopped takes no more numbers. Once the
    /// channel to it is full a write is refused, and the registers answer.
    #[test]
    fn a_stopped_link_does_not_hold_up_the_port() {
        let mut b = Bench::new();
        b.session();
        HALTED.set(true);
        b.steps(100);
        // No session has this number, so it opens none later on.
        let taken = [0; 8].map(|_| b.write(0, gate_regs::open, 0xffff));
        assert!(taken[0] && !taken[6] && !taken[7], "{taken:?}");
        assert_eq!(b.read(0, gate_regs::id), 0xc0);
        assert!(!b.go(0));
        HALTED.set(false);
        b.steps(20_000);
        b.open();
        b.start();
        b.runs();
    }

    /// The word to end the session comes at any moment while the link opens,
    /// also just before `channel_up` rises. No run begins while it stands.
    #[test]
    fn no_run_begins_while_the_session_is_to_end() {
        for wait in 0..40 {
            let mut b = Bench::new();
            let session = b.session();
            b.world.unheard.set(true);
            assert!(b.write(0, gate_regs::open, session));
            b.steps(5 * wait);
            assert!(b.write(0, gate_regs::control, END));
            b.until("words can pass", |b| {
                let state = b.read(0, gate_regs::state);
                gate_regs::state_channel_up.get(state) == 1
            });
            assert!(!b.go(0), "after {wait}");
        }
    }

    /// A word that a half had been given and had not taken when it was put to
    /// hold is not the first of its next run.
    #[test]
    fn a_word_that_waits_at_the_half_is_gone_with_its_reset() {
        let mut b = Bench::new();
        b.open();
        b.start();
        b.runs();
        b.world.stalled.iter().for_each(|s| s.set(true));
        b.steps(2000);
        for end in 0..2 {
            assert!(b.write(end, gate_regs::control, END));
        }
        b.until("the session is over", |b| {
            (0..2).all(|end| {
                gate_regs::link_up.get(b.read(end, gate_regs::link)) == 0
            })
        });
        for end in 0..2 {
            assert!(b.write(end, gate_regs::control, HOLD));
        }
        b.world.stalled.iter().for_each(|s| s.set(false));
        b.open();
        b.start();
        b.runs();
        assert_eq!(b.whole(), [true; 2]);
    }

    /// Both ends begin again at once.
    #[test]
    fn both_ends_restarted_end_the_run() {
        let mut b = Bench::new();
        b.open();
        b.start();
        b.runs();
        for end in 0..2 {
            assert!(b.write(end, gate_regs::control, END));
        }
        assert_eq!([0, 1].map(|end| b.state(end)), [HELD; 2]);
        b.steps(3000);
        for end in 0..2 {
            let link = b.read(end, gate_regs::link);
            assert_eq!(gate_regs::link_up.get(link), 0, "the end is a level");
        }
        b.hold();
        b.stands();
        assert_eq!(b.whole(), [false; 2]);
        b.open();
        b.start();
        b.runs();
    }

    /// The unit lowers. What its netlist does is not looked at here.
    #[test]
    fn it_lowers() {
        let v = CutGate::<256, 2, 0xc0>::verilog("cut_gate");
        assert!(v.contains("module cut_gate"), "{v}");
    }
}
