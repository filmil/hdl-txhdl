// SPDX-License-Identifier: Apache-2.0
//! All that a board has beside the half of a design that FireAxe has cut
//! (issue 2387): the host's way to the simulator, to the gate and to the
//! board's own registers, and the link to the board with the other half.
//!
//! It is one unit, and its children are joined inside of it, where each
//! channel has a buffer of two words. By wires the gate and the link would each
//! wait for the other, and no word would be sent: the gate offers one when the
//! link is ready, and the link is ready when it is offered one.
//!
//! The host's addresses:
//!
//! | from | what |
//! |---|---|
//! | `0x0000_0000` | the simulator's control space, 32 MB |
//! | `0x0200_0000` | nothing: an error |
//! | `0x4000_0000` | the gate, `gate_regs` |
//! | `0x6000_0000` | the control port's own word |
//! | `0x8000_0000` | the board's own registers |
//!
//! An address in the simulator's 32 MB that none of its registers has gets no
//! answer, and then its side is dead until the half's next reset.
//!
//! Each access waits for the one before, so for one to the simulator that is
//! not answered up to the time of the control port, `WAIT`. The host's patience
//! has to be longer than that, whatever it asks for.
use board_regs::BoardRegs;
use cut_gate::CutGate;
use cut_port::CutPort;
use txhdl::comp::{
    chan, link, signal, Clock, DefaultClock, In, Out, Reg, Rx, Tx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Trace};
use txhdl_parts::boardlink::{self, BoardLink, LinkConfig, LinkStatus};
use txhdl_parts::bus::axi_lite::{LiteHostPort, LitePort};

/// A word over the cut: 224 bits of FireAxe's data behind a tag of 32.
pub type Word = U<256, 2>;

// begin{joint}
/// The two wires of the gate that go further than to a neighbour.
///
/// The end of a session crosses to the link's clock in two registers. It is a
/// level, high until the host holds the half. A host that holds it at once can
/// take the end back before the link has seen it, so it reads the link as down
/// first. If it does not, the gate still starts no second run in the session.
///
/// The half's reset comes from a register of the gate's. In the netlist it goes
/// out as a wire, and in Rust's run a clock later.
#[derive(Trace)]
pub struct CutJoint<BoardClock: Clock> {
    /// The end of the session, caught once.
    #[async_reg]
    pub end1: Reg<Bit, BoardClock>,
    /// The same, settled.
    #[async_reg]
    pub end2: Reg<Bit, BoardClock>,
}

// A derived `Default` would ask the clock to be one too.
impl<B: Clock> Default for CutJoint<B> {
    fn default() -> Self {
        CutJoint {
            end1: Reg::default(),
            end2: Reg::default(),
        }
    }
}

#[lower]
impl<B: Clock> Unit for CutJoint<B> {
    async fn run(
        &mut self,
        (ending, held): (In<Bit>, In<Bit>),
        (restart, half_reset): (Out<Bit, B>, Out<Bit>),
    ) {
        join!(
            async {
                loop {
                    B::rising().await;
                    with!(self <= {
                        end1: ending.get(),
                        end2: self.end1.get(),
                    });
                    restart.set(self.end2.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    half_reset.set(held.get());
                }
            },
        )
        .await;
    }
}
// end{joint}

// begin{state}
/// The board's side of a cut. `ID` is what the gate's `id` reads, the design
/// and the half; `WAIT` and `COUNT` are the control port's time and its bits.
///
/// Towards the half all is wires, its control port and its two streams, so
/// nothing lies between that could keep a word, or half an access, over the
/// half's reset.
///
/// The half's control port may not say that it has an answer because of what
/// is offered to it in the same clock: an answer there ends the time of the
/// access, and with it the offer, so the two would make a loop. FireSim's port
/// says it from registers alone.
#[derive(Trace)]
pub struct CutSide<
    Times: LinkConfig,
    const ID: usize,
    const WAIT: usize,
    const COUNT: usize,
    BoardClock: Clock,
    LineClock: Clock,
> {
    /// The board's own registers, in front of all else on the bus.
    pub board: BoardRegs,
    /// Hands an access to the simulator or to the gate.
    pub port: CutPort<WAIT, COUNT>,
    /// Starts and stops the half.
    pub gate: CutGate<256, 2, ID>,
    /// The gate's two wires that go further.
    pub joint: CutJoint<BoardClock>,
    /// The link to the other board.
    pub wire: BoardLink<
        boardlink::Config<Times>,
        1,
        256,
        2,
        288,
        3,
        4,
        32,
        16,
        3,
        8,
        4,
        boardlink::HostClock<DefaultClock>,
        boardlink::BoardClock<BoardClock>,
        boardlink::LineClock<LineClock>,
    >,
}
// end{state}

impl<
        T: LinkConfig,
        const ID: usize,
        const WAIT: usize,
        const COUNT: usize,
        B: Clock,
        R: Clock,
    > Default for CutSide<T, ID, WAIT, COUNT, B, R>
{
    fn default() -> Self {
        CutSide {
            board: BoardRegs::default(),
            port: CutPort::default(),
            gate: CutGate::default(),
            joint: CutJoint::default(),
            wire: BoardLink::default(),
        }
    }
}

// begin{run}
#[lower]
impl<
        T: LinkConfig,
        const ID: usize,
        const WAIT: usize,
        const COUNT: usize,
        B: Clock,
        R: Clock,
    > Unit for CutSide<T, ID, WAIT, COUNT, B, R>
{
    async fn run(
        &mut self,
        (
            bus,
            counts,
            locked,
            from_half,
            line_data,
            line_k,
            line_bad,
            line_valid,
        ): (
            LitePort<32, 32, 4>,
            In<U<48>>,
            In<Bit>,
            Rx<Word>,
            In<U<32>, R>,
            In<U<4>, R>,
            In<Bit, R>,
            In<Bit, R>,
        ),
        (sim, to_half, half_reset, sent_data, sent_k): (
            LiteHostPort<32, 32, 4>,
            Tx<Word>,
            Out<Bit>,
            Out<U<32>, B>,
            Out<U<4>, B>,
        ),
    ) {
        let (reg_host, reg_per) = link::<LitePort<32, 32, 4>>();
        let (gate_host, gate_per) = link::<LitePort<32, 32, 4>>();
        let (up_tx, up_rx) = chan::<Word, DefaultClock>();
        let (down_tx, down_rx) = chan::<Word, DefaultClock>();
        let (cmd_tx, cmd_rx) = chan::<U<16>, DefaultClock>();
        let (status, status_in) = signal::<LinkStatus<16>, DefaultClock>();
        let (channel_up, channel_up_in) = signal::<Bit, DefaultClock>();
        let (ending, ending_in) = signal::<Bit, DefaultClock>();
        let (held, held_in) = signal::<Bit, DefaultClock>();
        let held_too = held_in.clone();
        let (restart, restart_in) = signal::<Bit, B>();
        join!(
            self.board.run(
                (bus.aw, bus.ar, bus.w, bus.b, bus.r, counts, locked),
                reg_host,
            ),
            self.port.run(
                (reg_per, held_too),
                (
                    sim.aw,
                    sim.ar,
                    sim.w,
                    sim.b,
                    sim.r,
                    gate_host.aw,
                    gate_host.ar,
                    gate_host.w,
                    gate_host.b,
                    gate_host.r,
                ),
            ),
            self.gate.run(
                (gate_per, from_half, down_rx, status_in, channel_up_in),
                (to_half, up_tx, cmd_tx, ending, held),
            ),
            self.joint.run((ending_in, held_in), (restart, half_reset)),
            self.wire.run(
                (
                    cmd_rx,
                    [up_rx],
                    restart_in,
                    line_data,
                    line_k,
                    line_bad,
                    line_valid,
                ),
                ([down_tx], status, channel_up, sent_data, sent_k),
            ),
        )
        .await;
    }
}
// end{run}

#[cfg(test)]
mod tests {
    use super::*;
    use cut_gate::{gate_regs, BROKEN, END, GO, HELD, HOLD};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use txhdl::comp::Running;
    use txhdl_parts::bus::axi::Resp;
    use txhdl_parts::bus::axi_lite::{LiteAr, LiteAw, LiteB, LiteR, LiteW};

    /// One board's own clock, on which the other receives.
    struct ClkA;
    impl Clock for ClkA {
        const NAME: &'static str = "clk_a";
        const PERIOD: u64 = 4;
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

    const GATE: u32 = 0x4000_0000;
    const OWN: u32 = 0x6000_0000;
    const BOARD: u32 = 0x8000_0000;

    /// What a test sees of the two boards, and does to them.
    #[derive(Default)]
    struct World {
        /// The cable passes nothing.
        cut: Cell<bool>,
        /// The simulators do not answer.
        stuck: Cell<bool>,
        /// One that stands still takes the address of a write, not its word.
        split: Cell<bool>,
        /// The last write that a simulator took, its address and its word.
        wrote: Cell<Option<(u32, u32)>>,
        /// The run that a half begins when it leaves its reset.
        run: Cell<u64>,
        /// The words that a half has taken in its run.
        taken: [Cell<u64>; 2],
        wrong: RefCell<Option<String>>,
        /// One access of the host at a time, a write with its word, and its
        /// answer: the word, and whether it was taken.
        asked: [Cell<Option<(u32, Option<u32>)>>; 2],
        said: Cell<Option<(u32, bool)>>,
    }

    fn word(run: u64, end: usize, n: u64) -> Word {
        let tag = (run << 40 | (end as u64) << 32 | n) as u128;
        U::from_limbs([tag, !tag])
    }

    /// A half, and the control port of its simulator, which reads the address
    /// turned over. Its reset empties both.
    async fn half(
        world: Rc<World>,
        end: usize,
        reset: In<Bit>,
        (tx, rx): (Tx<Word>, Rx<Word>),
        bus: LitePort<32, 32, 4>,
    ) {
        let (mut run, mut sent) = (0, 0);
        // The reset is high from the start, a wire of the run only from the
        // first clocks on.
        for _ in 0..4 {
            DefaultClock::rising().await;
        }
        loop {
            DefaultClock::rising().await;
            if reset.get().to_bool() {
                let _ = rx.recv();
                let _ = (bus.aw.recv(), bus.ar.recv(), bus.w.recv());
                run = 0;
                continue;
            }
            if !world.stuck.get() {
                if let Some(ar) = bus.ar.recv() {
                    bus.r.send(LiteR {
                        data: U::from(!(ar.addr.raw() as u32)),
                        resp: Resp::Okay,
                    });
                }
                if bus.aw.peek().is_some() && bus.w.peek().is_some() {
                    let (aw, w) = (bus.aw.recv(), bus.w.recv());
                    let wrote = aw.zip(w).map(|(aw, w)| {
                        (aw.addr.raw() as u32, w.data.raw() as u32)
                    });
                    world.wrote.set(wrote);
                    bus.b.send(LiteB { resp: Resp::Okay });
                }
            } else if world.split.get() {
                let _ = bus.aw.recv();
            }
            if run == 0 {
                (run, sent) = (world.run.get(), 0);
                world.taken[end].set(0);
            }
            if tx.ready().to_bool() {
                tx.send(word(run, end, sent));
                sent += 1;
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

    /// The host at one board, one access at a time.
    async fn host(world: Rc<World>, end: usize, bus: LiteHostPort<32, 32, 4>) {
        loop {
            DefaultClock::rising().await;
            if let Some(r) = bus.r.recv() {
                let ok = r.resp == Resp::Okay;
                world.said.set(Some((r.data.raw() as u32, ok)));
            }
            if let Some(b) = bus.b.recv() {
                world.said.set(Some((0, b.resp == Resp::Okay)));
            }
            let Some((addr, data)) = world.asked[end].take() else {
                continue;
            };
            let (addr, prot) = (U::from(addr), U::from(0u32));
            match data {
                Some(data) => {
                    bus.aw.send(LiteAw { addr, prot });
                    bus.w.send(LiteW {
                        data: U::from(data),
                        strb: U::from(0xfu32),
                    });
                }
                None => bus.ar.send(LiteAr { addr, prot }),
            }
        }
    }

    /// One way of the cable. It passes what it is given, or nothing.
    async fn lane<C: Clock>(
        world: Rc<World>,
        (data, k): (In<U<32>, C>, In<U<4>, C>),
        out: (Out<U<32>, C>, Out<U<4>, C>, Out<Bit, C>),
    ) {
        loop {
            C::rising().await;
            out.0.set(data.get());
            out.1.set(k.get());
            out.2.set(Bit::from(!world.cut.get()));
        }
    }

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
                            let mut side = CutSide::<
                                Short,
                                $id,
                                400,
                                9,
                                $own,
                                $line,
                            >::default();
                            let (bus, per) = link::<LitePort<32, 32, 4>>();
                            let (sim, sim_per) = link::<LitePort<32, 32, 4>>();
                            let (h_tx, h_tx_in) = chan::<Word, DefaultClock>();
                            let (h_rx, h_rx_in) = chan::<Word, DefaultClock>();
                            let (rst, rst_in) = signal::<Bit, DefaultClock>();
                            let (_c, counts) = signal::<U<48>, DefaultClock>();
                            let (_l, locked) = signal::<Bit, DefaultClock>();
                            let (_bad, bad_in) = signal::<Bit, $line>();
                            let (data_in, k_in, on_in) = $line_in;
                            let (out, out_k) = $sent;
                            join!(
                                side.run(
                                    (
                                        per, counts, locked, h_tx_in, data_in,
                                        k_in, bad_in, on_in,
                                    ),
                                    (sim, h_rx, rst, out, out_k),
                                ),
                                half(
                                    w.clone(),
                                    $end,
                                    rst_in,
                                    (h_tx, h_rx_in),
                                    sim_per,
                                ),
                                host(w.clone(), $end, bus),
                            )
                            .await;
                        }
                    }};
                }
                join!(
                    lane(
                        w.clone(),
                        (sent_a_in, sent_a_k_in),
                        (at_b, at_b_k, at_b_on)
                    ),
                    lane(
                        w.clone(),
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
        fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
            for _ in 0..200 {
                if done(self) {
                    return;
                }
                self.steps(100);
            }
            panic!("never: {what}");
        }
        /// An access at a board: what was read, and whether it was answered
        /// well.
        fn access(
            &mut self,
            end: usize,
            addr: u32,
            data: Option<u32>,
        ) -> (u32, bool) {
            self.world.asked[end].set(Some((addr, data)));
            for _ in 0..40_000 {
                self.sim.step();
                if let Some(said) = self.world.said.take() {
                    return said;
                }
            }
            panic!("board {end} does not answer at {addr:x}");
        }
        fn read(&mut self, end: usize, addr: u32) -> u32 {
            let (data, ok) = self.access(end, addr, None);
            assert!(ok, "an error at {addr:x}");
            data
        }
        fn link(&mut self, end: usize) -> u32 {
            self.read(end, GATE + gate_regs::link)
        }
        fn state(&mut self, end: usize) -> u32 {
            let state = self.read(end, GATE + gate_regs::state);
            gate_regs::state_now.get(state)
        }
        fn whole(&mut self) -> [u32; 2] {
            [0, 1].map(|end| {
                let state = self.read(end, GATE + gate_regs::state);
                gate_regs::state_whole.get(state)
            })
        }
        fn control(&mut self, end: usize, word: u32) -> bool {
            self.access(end, GATE + gate_regs::control, Some(word)).1
        }

        /// The host's order, up to a run at both.
        fn start(&mut self) {
            for end in 0..2 {
                assert!(self.control(end, HOLD));
            }
            let of = |s: u32| gate_regs::link_session.get(s);
            self.until("both up in one session", |b| {
                let [x, y] = [0, 1].map(|end| b.link(end));
                gate_regs::link_up.get(x & y) == 1 && of(x) == of(y)
            });
            let session = of(self.link(0));
            for end in 0..2 {
                self.until("the number is taken", |b| {
                    b.access(end, GATE + gate_regs::open, Some(session)).1
                });
            }
            self.until("both open", |b| {
                (0..2).all(|end| gate_regs::link_open.get(b.link(end)) == 1)
            });
            self.world.run.set(self.world.run.get() + 1);
            for end in 0..2 {
                assert!(self.control(end, GO), "half {end} starts");
            }
        }
        /// Each half takes many words more, and all of them are right.
        fn runs(&mut self) {
            let from = [0, 1].map(|end| self.world.taken[end].get());
            self.until("words at both", |b| {
                (0..2).all(|end| b.world.taken[end].get() > from[end] + 30)
            });
            assert_eq!(*self.world.wrong.borrow(), None);
        }
    }

    #[test]
    fn the_host_reaches_every_place_and_the_halves_run() {
        let mut b = Bench::new();
        assert_eq!([0, 1].map(|e| b.read(e, GATE)), [0xc0, 0xc1]);
        assert_eq!([0, 1].map(|e| b.state(e)), [HELD; 2]);
        // A half in reset has a simulator in reset.
        assert!(!b.access(0, 0x40, None).1);
        b.start();
        for end in 0..2 {
            let past = b.access(end, 0x0200_0040, None);
            assert!(!past.1, "past the simulator's space");
            assert_eq!(b.read(end, 0x40), !0x40);
            assert!(b.access(end, 0x44, Some(7)).1);
            assert_eq!(b.read(end, BOARD), board_regs::MAGIC);
            assert_eq!(b.read(end, OWN), 0);
        }
        b.runs();
        assert_eq!(b.whole(), [1; 2]);
    }

    /// The link falls, the simulators stand still, and the host still learns
    /// why, after it has waited once at each board. Then a new run.
    #[test]
    fn a_fall_is_told_though_the_simulators_stand_still() {
        let mut b = Bench::new();
        b.start();
        b.runs();
        b.world.cut.set(true);
        b.world.stuck.set(true);
        b.until("both know", |b| (0..2).all(|e| b.state(e) == BROKEN));
        for end in 0..2 {
            assert!(!b.access(end, 0x40, None).1, "an answer from nobody");
            assert_eq!(b.read(end, OWN), 0x1_0001, "dead, once");
            assert_eq!(b.read(end, BOARD), board_regs::MAGIC);
        }
        assert_eq!(b.whole(), [0; 2]);
        b.world.cut.set(false);
        b.world.stuck.set(false);
        b.start();
        b.runs();
        assert_eq!(b.whole(), [1; 2]);
        assert_eq!(b.read(0, 0x40), !0x40);
        assert_eq!(b.read(0, OWN), 0x1_0000, "alive again");
    }

    /// A write is on its way to the simulator when the link falls: it is
    /// answered, or the simulator stands still, with nothing of it taken or
    /// with its address alone. None of it is there in the next run.
    #[test]
    fn a_write_on_its_way_at_the_fall_is_told_and_is_gone() {
        for (stuck, split) in [(false, false), (true, false), (true, true)] {
            let mut b = Bench::new();
            b.start();
            b.runs();
            b.world.stuck.set(stuck);
            b.world.split.set(split);
            b.world.asked[0].set(Some((0x44, Some(7))));
            b.steps(6);
            assert_eq!(b.world.said.get(), None, "it is still on its way");
            b.world.cut.set(true);
            b.until("an answer", |b| b.world.said.get().is_some());
            assert_eq!(b.world.said.take(), Some((0, !stuck)));
            b.until("both know", |b| (0..2).all(|e| b.state(e) == BROKEN));
            assert_eq!(b.whole(), [0; 2]);
            b.world.cut.set(false);
            b.world.stuck.set(false);
            b.start();
            b.runs();
            assert!(b.access(0, 0x48, Some(9)).1);
            assert_eq!(b.world.wrote.get(), Some((0x48, 9)));
            assert_eq!(b.read(0, 0x40), !0x40);
            assert_eq!(b.whole(), [1; 2]);
        }
    }

    /// The word to end the session crosses to the link's clock at one board,
    /// and breaks the run at the other.
    #[test]
    fn the_end_of_a_session_reaches_the_link() {
        let mut b = Bench::new();
        b.start();
        b.runs();
        assert!(b.control(0, END));
        b.until("the other knows", |b| b.state(1) == BROKEN);
        assert_eq!(gate_regs::link_up.get(b.link(0)), 0);
        b.start();
        b.runs();
    }

    /// The unit lowers, and has its three clocks.
    #[test]
    fn it_lowers() {
        let v = CutSide::<Short, 0xc0, 5_000_000, 23, ClkA, ClkB>::verilog(
            "cut_side",
        );
        assert!(v.contains("module cut_side"), "{v}");
        assert!(v.contains("clk_a") && v.contains("clk_b"));
    }

    /// What goes from the half back to it within one clock is its simulator's
    /// answer alone, which ends the time of an access and with it the offer of
    /// one. Nothing goes from a stream into another, or into the reset.
    ///
    /// The list has the paths to what is offered, `valid` and the data. It has
    /// none that goes to a `ready` or comes from one, so of those it says
    /// nothing.
    #[test]
    fn the_paths_within_a_clock_are_these() {
        let side = CutSide::<Short, 0xc0, 5_000_000, 23, ClkA, ClkB>::lowered(
            "cut_side",
        );
        let edge = ["sim_", "from_half", "to_half", "half_reset"];
        let at = |p: &str| edge.iter().any(|e| p.starts_with(e));
        let paths: Vec<String> = side
            .comb_paths()
            .iter()
            .filter(|(from, to)| at(from) && at(to))
            .map(|(from, to)| format!("{from} {to}"))
            .collect();
        let mut want = Vec::new();
        for from in ["sim_b", "sim_r"] {
            for to in ["sim_aw", "sim_ar", "sim_w"] {
                want.push(format!("{from} {to}"));
            }
        }
        assert_eq!(BTreeSet::from_iter(paths), BTreeSet::from_iter(want));
    }
}
