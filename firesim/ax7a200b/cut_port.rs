// SPDX-License-Identifier: Apache-2.0
//! The host's control port on a board with one half of a design that FireAxe
//! has cut (issue 2389). It goes to the simulator, to the gate at the cut,
//! and to a word of its own.
//!
//! The host makes one access at a time. A simulator that stands still may
//! never answer one, and a half stands still for good when the link to the
//! other board has fallen. So [`CutPort`] answers in its place after a while,
//! and the host reaches the gate, which says what has happened.
use txhdl::comp::{mux, Clock, DefaultClock, In, Reg, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, select, with, Trace};
use txhdl_parts::bus::axi::Resp;
use txhdl_parts::bus::axi_lite::{
    LiteAr, LiteAw, LiteB, LitePort, LiteR, LiteW,
};

/// Where an access goes, by the highest bits of its address: the simulator,
/// with the first 32 MB. `BoardRegs`, in front of this unit, answers those
/// from `0x8000_0000` up and does not hand them on.
pub const SIMULATOR: u32 = 0;
/// The gate, from `0x4000_0000` to `0x5fff_ffff`.
pub const GATE: u32 = 1;
/// This unit's own word, from `0x6000_0000` to `0x7fff_ffff`.
pub const OWN: u32 = 2;
/// Nowhere: from `0x0200_0000` to `0x3fff_ffff`, and all from `0x8000_0000` up
/// that still comes here. The simulator's port has 25 bits of an address, so
/// each of these would be one of its registers again, and a write would change
/// that. It gets an error here.
pub const NOWHERE: u32 = 3;

// begin{state}
/// Hands each access of the host on, and its answer back. The host has to
/// offer the address and the word of a write together, as `LiteMaster` does:
/// neither is taken without the other.
///
/// An access to the simulator that has no answer in the first `WAIT` + 1 clocks
/// after the one in which it was taken from the host is answered here with an
/// error, in the next one at the earliest, and the simulator's side is **dead**
/// from then on. Each further access there gets an error at
/// once and is not handed on, and whatever still comes from there is taken and
/// dropped. An answer on AXI-Lite has no number, so a late one could else be
/// taken for that of the next access, and the host would read a wrong value
/// with no message.
///
/// **An access that was answered with an error may still have been made.** So
/// the host must not make one again for that, `STEP` least of all.
///
/// Only `half_reset` leads out of dead, since it empties the simulator's own
/// port too. While it is high the simulator's side gets nothing, an access
/// there gets an error, and so does one that was waiting when it came. So
/// all that lies between this unit and the simulator has to be reset by it
/// too, or an answer or half an access could wait there for the next run.
///
/// A read of the unit's own word gives whether the side is dead, in bit 0,
/// and how often it has been, in bits 31 to 16. That count is not reset by
/// the half's reset. A write there is refused.
///
/// An answer waits here for a host that has no room for it. An access that the
/// reset has cut off gets its error then too, however short the reset was, and
/// nothing of it goes to the simulator after the reset.
///
/// The gate answers in a clock or two, whatever the link does, so nothing
/// waits for a time there.
///
/// `WAIT` is at least one and less than two to the power of `COUNT`, and
/// `COUNT` is less than 32, or `default()` does not compile. The time has to
/// be longer than any access of a sound run, and shorter than the host's
/// patience.
#[derive(Trace)]
pub struct CutPort<const WAIT: usize, const COUNT: usize> {
    /// An access is in progress.
    pub busy: Reg<Bit>,
    /// It is a write.
    pub writing: Reg<Bit>,
    /// [`SIMULATOR`], [`GATE`], [`OWN`] or [`NOWHERE`].
    pub to: Reg<U<2>>,
    /// Its address has still to go.
    pub addr_due: Reg<Bit>,
    /// A write's word has still to go.
    pub data_due: Reg<Bit>,
    /// Its address.
    pub addr: Reg<U<32>>,
    /// Its protection bits.
    pub prot: Reg<U<3>>,
    /// A write's word.
    pub data: Reg<U<32>>,
    /// A write's strobe.
    pub strb: Reg<U<4>>,
    /// The clocks that it has taken.
    pub waited: Reg<U<COUNT>>,
    /// The reset has cut the access off.
    pub aborted: Reg<Bit>,
    /// The simulator has left an access without an answer.
    pub dead: Reg<Bit>,
    /// How often that was so, up to 65,535.
    pub deaths: Reg<U<16>>,
}
// end{state}

impl<const WAIT: usize, const COUNT: usize> CutPort<WAIT, COUNT> {
    /// With a `COUNT` too small each access would be late too soon.
    const CHECKED: () = assert!(
        WAIT >= 1 && COUNT < 32 && WAIT < 1 << COUNT,
        "WAIT is at least one and less than two to the power of \
         COUNT, and COUNT is less than 32"
    );
}

impl<const WAIT: usize, const COUNT: usize> Default for CutPort<WAIT, COUNT> {
    fn default() -> Self {
        let () = Self::CHECKED;
        CutPort {
            busy: Reg::default(),
            writing: Reg::default(),
            to: Reg::default(),
            addr_due: Reg::default(),
            data_due: Reg::default(),
            addr: Reg::default(),
            prot: Reg::default(),
            data: Reg::default(),
            strb: Reg::default(),
            waited: Reg::default(),
            aborted: Reg::default(),
            dead: Reg::default(),
            deaths: Reg::default(),
        }
    }
}

// begin{run}
#[lower]
impl<const WAIT: usize, const COUNT: usize> Unit for CutPort<WAIT, COUNT> {
    async fn run(
        &mut self,
        (bus, half_reset): (LitePort<32, 32, 4>, In<Bit>),
        (
            sim_aw,
            sim_ar,
            sim_w,
            sim_b,
            sim_r,
            gate_aw,
            gate_ar,
            gate_w,
            gate_b,
            gate_r,
        ): (
            Tx<LiteAw<32>>,
            Tx<LiteAr<32>>,
            Tx<LiteW<32, 4>>,
            Rx<LiteB>,
            Rx<LiteR<32>>,
            Tx<LiteAw<32>>,
            Tx<LiteAr<32>>,
            Tx<LiteW<32, 4>>,
            Rx<LiteB>,
            Rx<LiteR<32>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let busy = self.busy.get();
            let writing = self.writing.get();
            let to = self.to.get();
            let addr_due = self.addr_due.get();
            let data_due = self.data_due.get();
            let dead = self.dead.get();
            let reset = half_reset.get();
            // The simulator's side is shut, for all or for this access.
            let shut = dead | reset | self.aborted.get();
            let sim = busy & (to == SIMULATOR);
            let gate = busy & (to == GATE);
            // Its answer comes from here.
            let here = busy & to.bit(1);

            // An access is taken when none is in progress, a write with its
            // word, and a read when no write is there.
            let awh = bus.aw.head();
            let arh = bus.ar.head();
            let wh = bus.w.head();
            let take_w =
                !busy & bus.aw.peek().is_some() & bus.w.peek().is_some();
            let take_r = !busy & !take_w & bus.ar.peek().is_some();
            let _ = bus.aw.recv_if(take_w);
            let _ = bus.w.recv_if(take_w);
            let _ = bus.ar.recv_if(take_r);
            let new = mux(take_w, awh.addr, arh.addr);
            let beyond = new.slice::<25, 7>() != 0;
            let place = select!(new.slice::<29, 3>().raw() => {
                2 => U::<2>::from(GATE),
                3 => U::<2>::from(OWN),
                _ => mux(
                    beyond,
                    U::<2>::from(NOWHERE),
                    U::<2>::from(SIMULATOR),
                ),
            });

            // The time runs while there is no answer. One that is there and
            // waits for the host is in time.
            let gone = busy & !addr_due & !data_due;
            let there = mux(
                writing,
                Bit::from(sim_b.peek().is_some()),
                Bit::from(sim_r.peek().is_some()),
            );
            let open = sim & !shut & !(gone & there);
            let up = self.waited.get() == U::<COUNT>::from(WAIT as u32);
            let late = open & up;

            // On to its place: the address and, for a write, the word, each
            // when its channel has room.
            let ask = busy & addr_due;
            let sim_ask = ask & sim & !shut & !late;
            let gate_ask = ask & gate;
            let to_sim_aw = sim_ask & writing & sim_aw.ready();
            let to_sim_ar = sim_ask & !writing & sim_ar.ready();
            let to_sim_w = sim & !shut & !late & data_due & sim_w.ready();
            let to_gate_aw = gate_ask & writing & gate_aw.ready();
            let to_gate_ar = gate_ask & !writing & gate_ar.ready();
            let to_gate_w = gate & data_due & gate_w.ready();
            let aw = LiteAw {
                addr: self.addr.get(),
                prot: self.prot.get(),
            };
            let ar = LiteAr {
                addr: self.addr.get(),
                prot: self.prot.get(),
            };
            let word = LiteW {
                data: self.data.get(),
                strb: self.strb.get(),
            };
            if to_sim_aw.to_bool() {
                sim_aw.send(aw);
            }
            if to_sim_ar.to_bool() {
                sim_ar.send(ar);
            }
            if to_sim_w.to_bool() {
                sim_w.send(word);
            }
            if to_gate_aw.to_bool() {
                gate_aw.send(aw);
            }
            if to_gate_ar.to_bool() {
                gate_ar.send(ar);
            }
            if to_gate_w.to_bool() {
                gate_w.send(word);
            }

            // Its answer, once all of it has gone.
            let room = mux(writing, bus.b.ready(), bus.r.ready());
            let sbh = sim_b.head();
            let srh = sim_r.head();
            let gbh = gate_b.head();
            let grh = gate_r.head();
            let sim_can = gone & sim & !shut & room;
            let sim_wrote = sim_can & writing & sim_b.peek().is_some();
            let sim_read = sim_can & !writing & sim_r.peek().is_some();
            let gate_can = gone & gate & room;
            let gate_wrote = gate_can & writing & gate_b.peek().is_some();
            let gate_read = gate_can & !writing & gate_r.peek().is_some();
            // With its side shut whatever the simulator says is dropped.
            let _ = sim_b.recv_if(sim_wrote | shut);
            let _ = sim_r.recv_if(sim_read | shut);
            let _ = gate_b.recv_if(gate_wrote);
            let _ = gate_r.recv_if(gate_read);
            let sim_said = sim_wrote | sim_read;
            let gate_said = gate_wrote | gate_read;

            // Or it is answered here: this unit's word, or the error of a side
            // that is shut, from the clock after the time was up.
            let own_said = here & room;
            let refused = sim & shut & room;
            let done = sim_said | gate_said | own_said | refused;
            let state = self.deaths.get().concat::<_, 32>(dead.zext::<16>());
            let good = own_said & !writing & (to == OWN);
            if (done & writing).to_bool() {
                bus.b.send(LiteB {
                    resp: mux(
                        sim_said,
                        sbh.resp,
                        mux(gate_said, gbh.resp, Resp::SlvErr),
                    ),
                });
            }
            if (done & !writing).to_bool() {
                bus.r.send(LiteR {
                    data: mux(
                        sim_said,
                        srh.data,
                        mux(
                            gate_said,
                            grh.data,
                            mux(good, state, U::<32>::from(0u32)),
                        ),
                    ),
                    resp: mux(
                        sim_said,
                        srh.resp,
                        mux(
                            gate_said,
                            grh.resp,
                            mux(good, Resp::Okay, Resp::SlvErr),
                        ),
                    ),
                });
            }
            with!(self <= {
                take_w | take_r ? { busy: Bit::One, writing: take_w,
                                    to: place, addr: new, waited: 0 },
                take_w ? { prot: awh.prot, data: wh.data, strb: wh.strb },
                take_r ? prot: arh.prot,
                (take_w | take_r) & !place.bit(1) ? addr_due: Bit::One,
                take_w & !place.bit(1) ? data_due: Bit::One,
                to_sim_aw | to_sim_ar | to_gate_aw | to_gate_ar ?
                    addr_due: Bit::Zero,
                to_sim_w | to_gate_w ? data_due: Bit::Zero,
                open & !late ? waited: self.waited.get() + 1,
                late ? dead: Bit::One,
                late & (self.deaths.get() != 0xffff) ?
                    deaths: self.deaths.get() + 1,
                reset ? dead: Bit::Zero,
                reset & (sim | (take_w | take_r) & (place == SIMULATOR)) ?
                    aborted: Bit::One,
                done ? { busy: Bit::Zero, addr_due: Bit::Zero,
                         data_due: Bit::Zero, aborted: Bit::Zero },
            });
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
    use txhdl::comp::{link, signal, Out, Running};
    use txhdl::join;
    use txhdl_parts::bus::axi_lite::LiteHostPort;

    /// The time of the units in these tests.
    const LONG: usize = 40;

    /// The half of a write that the simulator leaves lying. It answers for all
    /// that, and so the next such half finds no room.
    #[derive(Clone, Copy, Default, PartialEq)]
    enum Leaves {
        #[default]
        Nothing,
        Words,
        Addresses,
    }

    /// What the simulator does with an access.
    #[derive(Clone, Copy, Default)]
    struct Manner {
        /// It answers after so many clocks, and never with none.
        answer: Option<u32>,
        leaves: Leaves,
        /// Its answer is an error.
        bad: bool,
    }

    #[derive(Default)]
    struct World {
        manner: Cell<Manner>,
        reset: Cell<bool>,
        /// What has reached the simulator and the gate: whether it was a
        /// write, and its address; and the words, with their strobes.
        sim: RefCell<Vec<(bool, u32)>>,
        sim_words: RefCell<Vec<(u32, u8)>>,
        gate: RefCell<Vec<(bool, u32)>>,
        gate_words: RefCell<Vec<(u32, u8)>>,
        /// How much reached the simulator in its reset, once the port has had
        /// the time to see that.
        in_reset: Cell<u32>,
        /// The host's access. It takes no answer while it is `deaf`.
        ask: Cell<Option<(bool, u32)>>,
        deaf: Cell<bool>,
        said: RefCell<VecDeque<(u32, bool)>>,
    }

    /// The word and the strobe that the host writes at an address.
    fn word_for(addr: u32) -> (u32, u8) {
        (addr.rotate_left(9) ^ 0x0f1e_2d3c, 1 + (addr >> 2 & 7) as u8)
    }

    /// What a place reads at an address.
    fn at_sim(addr: u32) -> u32 {
        0x5100_0000 ^ addr
    }
    fn at_gate(addr: u32) -> u32 {
        !addr
    }

    /// The simulator, which its reset empties.
    async fn simulator(world: Rc<World>, bus: LitePort<32, 32, 4>) {
        let mut open: Option<(bool, u32, u32)> = None;
        let mut resets = 0;
        loop {
            DefaultClock::rising().await;
            if world.reset.get() {
                let any = bus.aw.recv().is_some() as u32
                    + bus.ar.recv().is_some() as u32
                    + bus.w.recv().is_some() as u32;
                resets += 1;
                if resets > 4 {
                    world.in_reset.set(world.in_reset.get() + any);
                }
                open = None;
                continue;
            }
            resets = 0;
            let manner = world.manner.get();
            if manner.leaves != Leaves::Addresses {
                if let Some(aw) = bus.aw.recv() {
                    let addr = aw.addr.raw() as u32;
                    world.sim.borrow_mut().push((true, addr));
                    open = Some((true, addr, 0));
                }
            }
            if let Some(ar) = bus.ar.recv() {
                let addr = ar.addr.raw() as u32;
                world.sim.borrow_mut().push((false, addr));
                open = Some((false, addr, 0));
            }
            if manner.leaves != Leaves::Words {
                if let Some(w) = bus.w.recv() {
                    let word = (w.data.raw() as u32, w.strb.raw() as u8);
                    world.sim_words.borrow_mut().push(word);
                    if manner.leaves == Leaves::Addresses {
                        open = Some((true, 0, 0));
                    }
                }
            }
            let Some((write, addr, waited)) = open else {
                continue;
            };
            open = Some((write, addr, waited + 1));
            if manner.answer.is_some_and(|n| waited >= n) {
                let resp = if manner.bad { Resp::SlvErr } else { Resp::Okay };
                if write {
                    bus.b.send(LiteB { resp });
                } else {
                    let data = U::from(at_sim(addr));
                    bus.r.send(LiteR { data, resp });
                }
                open = None;
            }
        }
    }

    /// The gate, which answers at once.
    async fn gate(world: Rc<World>, bus: LitePort<32, 32, 4>) {
        loop {
            DefaultClock::rising().await;
            if bus.aw.peek().is_some() && bus.w.peek().is_some() {
                let addr = bus.aw.recv().unwrap().addr.raw() as u32;
                let w = bus.w.recv().unwrap();
                let word = (w.data.raw() as u32, w.strb.raw() as u8);
                world.gate_words.borrow_mut().push(word);
                world.gate.borrow_mut().push((true, addr));
                bus.b.send(LiteB { resp: Resp::Okay });
            }
            if let Some(ar) = bus.ar.recv() {
                let addr = ar.addr.raw() as u32;
                world.gate.borrow_mut().push((false, addr));
                bus.r.send(LiteR {
                    data: U::from(at_gate(addr)),
                    resp: Resp::Okay,
                });
            }
        }
    }

    /// The host, which makes one access at a time.
    async fn host(
        world: Rc<World>,
        bus: LiteHostPort<32, 32, 4>,
        reset: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            reset.set(Bit::from(world.reset.get()));
            if !world.deaf.get() {
                let mut said = world.said.borrow_mut();
                if let Some(b) = bus.b.recv() {
                    said.push_back((0, b.resp == Resp::Okay));
                }
                if let Some(r) = bus.r.recv() {
                    let ok = r.resp == Resp::Okay;
                    said.push_back((r.data.raw() as u32, ok));
                }
            }
            let Some((write, addr)) = world.ask.take() else {
                continue;
            };
            let prot = U::from(0u32);
            let (data, strb) = word_for(addr);
            let addr = U::from(addr);
            if write {
                bus.aw.send(LiteAw { addr, prot });
                bus.w.send(LiteW {
                    data: U::from(data),
                    strb: U::from(strb),
                });
            } else {
                bus.ar.send(LiteAr { addr, prot });
            }
        }
    }

    struct Bench {
        world: Rc<World>,
        sim: Running<Pin<Box<dyn Future<Output = ()>>>>,
    }

    impl Bench {
        fn new(answer: Option<u32>) -> Bench {
            let world = Rc::new(World::default());
            let w = world.clone();
            let all = async move {
                let mut port = CutPort::<LONG, 6>::default();
                let (up, down) = link::<LitePort<32, 32, 4>>();
                let (s, s_per) = link::<LitePort<32, 32, 4>>();
                let (g, g_per) = link::<LitePort<32, 32, 4>>();
                let (reset, reset_in) = signal::<Bit, DefaultClock>();
                join!(
                    host(w.clone(), up, reset),
                    port.run(
                        (down, reset_in),
                        (s.aw, s.ar, s.w, s.b, s.r, g.aw, g.ar, g.w, g.b, g.r),
                    ),
                    simulator(w.clone(), s_per),
                    gate(w.clone(), g_per),
                )
                .await;
            };
            let sim: Pin<Box<dyn Future<Output = ()>>> = Box::pin(all);
            let mut bench = Bench {
                world,
                sim: Running::new(sim),
            };
            bench.does(answer);
            bench
        }

        fn does(&mut self, answer: Option<u32>) {
            self.world.manner.set(Manner {
                answer,
                ..Manner::default()
            });
        }
        fn leaves(&mut self, leaves: Leaves) {
            let manner = self.world.manner.get();
            self.world.manner.set(Manner { leaves, ..manner });
        }
        fn cycles(&mut self, n: usize) {
            for _ in 0..n {
                self.sim.cycle();
            }
        }

        /// An access: what was read, whether it was answered well, and the
        /// clocks that it took.
        fn access(&mut self, write: bool, addr: u32) -> (u32, bool, usize) {
            self.world.ask.set(Some((write, addr)));
            for n in 0..200 {
                self.sim.cycle();
                let said = self.world.said.borrow_mut().pop_front();
                if let Some((data, ok)) = said {
                    return (data, ok, n);
                }
            }
            panic!("no answer to {addr:x}");
        }
        fn right(&mut self, addr: u32) {
            let (data, ok, _) = self.access(false, addr);
            assert!(ok && data == at_sim(addr), "{data:x} at {addr:x}");
        }
        /// An access that gets an error: at once, or when the time is up.
        fn refused(&mut self, write: bool, addr: u32, at_once: bool) {
            let (_, ok, n) = self.access(write, addr);
            assert!(!ok, "{addr:x} was answered");
            assert_eq!(n < 8, at_once, "after {n} clocks");
        }
        /// The unit's own word: whether the side is dead, and how often.
        fn own(&mut self) -> (u32, u32) {
            let (word, ok, _) = self.access(false, 0x6000_0000);
            assert!(ok);
            (word & 0xffff, word >> 16)
        }
        fn gate_answers(&mut self) {
            let (data, ok, n) = self.access(false, 0x4000_0008);
            assert!(ok && data == at_gate(0x4000_0008) && n < 8);
        }
        fn reset(&mut self) {
            self.world.reset.set(true);
            self.cycles(10);
            self.world.reset.set(false);
            self.cycles(3);
        }
    }

    #[test]
    fn each_access_goes_to_its_place_and_its_answer_back() {
        let mut b = Bench::new(Some(3));
        b.right(0x40);
        assert!(b.access(true, 0x44).1);
        b.gate_answers();
        assert!(b.access(true, 0x4000_0004).1);
        assert_eq!(b.own(), (0, 0));
        assert!(!b.access(true, 0x6000_0000).1, "read only");
        let sim = [(false, 0x40), (true, 0x44)];
        assert_eq!(*b.world.sim.borrow(), sim);
        let gate = [(false, 0x4000_0008), (true, 0x4000_0004)];
        assert_eq!(*b.world.gate.borrow(), gate);
        assert_eq!(*b.world.sim_words.borrow(), [word_for(0x44)]);
        assert_eq!(*b.world.gate_words.borrow(), [word_for(0x4000_0004)]);
    }

    /// The simulator's port would take the lower bits of such an address for
    /// one of its registers.
    #[test]
    fn an_address_past_the_simulators_gets_an_error() {
        let mut b = Bench::new(Some(0));
        b.right(0x01ff_fffc);
        b.world.sim.borrow_mut().clear();
        let past = [0x0200_0000, 0x0400_0040, 0x2000_0040, 0x3fff_fffc];
        for addr in past.into_iter().chain([0x8000_0000, 0xffff_fffc]) {
            b.refused(false, addr, true);
            b.refused(true, addr, true);
        }
        assert!(b.world.sim.borrow().is_empty(), "handed on");
        assert!(b.world.gate.borrow().is_empty(), "handed on to the gate");
        assert_eq!(b.own(), (0, 0));
        b.right(0x40);
    }

    /// The gate is reached after it, and nothing more goes to the simulator
    /// until the reset, though that would answer again.
    #[test]
    fn a_simulator_that_never_answers_is_dead_until_its_reset() {
        for write in [false, true] {
            let mut b = Bench::new(None);
            b.refused(write, 0x40, false);
            b.gate_answers();
            assert_eq!(b.own(), (1, 1));
            b.does(Some(0));
            b.refused(false, 0x44, true);
            b.refused(true, 0x48, true);
            assert_eq!(b.world.sim.borrow().len(), 1, "handed on when dead");
            b.gate_answers();
            b.reset();
            assert_eq!(b.own(), (0, 1));
            b.right(0x4c);
            assert!(b.access(true, 0x50).1);
        }
    }

    /// An answer after the time is not the next access's, before the reset
    /// and after it.
    #[test]
    fn a_late_answer_reaches_no_other_access() {
        let late = LONG as u32 + 6;
        let mut b = Bench::new(Some(late));
        b.refused(false, 0x40, false);
        // It comes now, and the simulator is quick from here on.
        b.cycles(12);
        b.does(Some(0));
        for addr in [0x44, 0x48, 0x4c] {
            b.refused(false, addr, true);
            b.cycles(4);
        }
        b.reset();
        b.right(0x50);
        b.right(0x54);
    }

    /// The same for a write, whose answer has no word that would show it. So
    /// the next one is refused by the simulator itself.
    #[test]
    fn a_late_answer_to_a_write_reaches_no_other_write() {
        let mut b = Bench::new(Some(LONG as u32 + 6));
        b.refused(true, 0x40, false);
        b.cycles(12);
        b.reset();
        b.world.manner.set(Manner {
            answer: Some(2),
            bad: true,
            ..Manner::default()
        });
        assert!(!b.access(true, 0x44).1, "an old answer");
        assert_eq!(b.own(), (0, 1));
        b.does(Some(2));
        assert!(b.access(true, 0x48).1);
    }

    /// The host has no room for an answer for longer than the time: two that it
    /// has not taken fill the channel. The third was there in time, and waits.
    #[test]
    fn an_answer_that_waits_for_the_host_is_in_time() {
        for (write, want) in [
            (false, [(0, true), (0, true), (at_sim(0x40), true)]),
            (true, [(0, false), (0, false), (0, true)]),
        ] {
            let mut b = Bench::new(Some(2));
            b.world.deaf.set(true);
            for addr in [0x6000_0000, 0x6000_0000, 0x40] {
                b.world.ask.set(Some((write, addr)));
                b.cycles(3 * LONG);
            }
            b.world.deaf.set(false);
            b.cycles(8);
            let said: Vec<_> = b.world.said.borrow_mut().drain(..).collect();
            assert_eq!(said, want);
            assert_eq!(b.own(), (0, 0));
        }
    }

    /// The reset ends about when an access is taken. One that is taken in its
    /// last clock gets the error, and one clock later it is handed on.
    #[test]
    fn an_access_taken_in_the_last_clock_of_the_reset_is_refused() {
        for write in [false, true] {
            for ends in 0..6 {
                let mut b = Bench::new(Some(0));
                b.world.reset.set(true);
                b.cycles(10);
                b.world.ask.set(Some((write, 0x40)));
                b.cycles(ends);
                b.world.reset.set(false);
                b.cycles(20);
                let said = b.world.said.borrow_mut().pop_front();
                // It is taken one clock after the host has sent it.
                let ok = ends < 2;
                assert_eq!(said.map(|s| s.1), Some(ok), "after {ends}");
                assert_eq!(b.world.sim.borrow().len(), ok as usize);
                assert_eq!(b.own(), (0, 0));
            }
        }
    }

    /// The reset comes and goes while the host has no room for the error. The
    /// access is over all the same: nothing of it goes to the simulator after
    /// the reset, and it does not kill it. Once a whole write, and once half a
    /// write each way.
    #[test]
    fn an_access_that_the_reset_cut_off_stays_cut_off() {
        for leaves in [Leaves::Nothing, Leaves::Words, Leaves::Addresses] {
            let mut b = Bench::new(Some(0));
            if leaves != Leaves::Nothing {
                // The half that lies there leaves no room for the next.
                b.leaves(leaves);
                assert!(b.access(true, 0x3c).1);
            }
            b.world.manner.set(Manner {
                answer: None,
                leaves,
                bad: false,
            });
            b.world.deaf.set(true);
            // Two answers that wait fill the host's channel.
            for addr in [0x6000_0000, 0x6000_0000, 0x40] {
                b.world.ask.set(Some((true, addr)));
                b.cycles(6);
            }
            b.reset();
            let seen = (b.world.sim.borrow().len(), {
                let words = b.world.sim_words.borrow();
                words.len()
            });
            b.does(Some(0));
            b.cycles(3 * LONG);
            b.world.deaf.set(false);
            b.cycles(8);
            let said: Vec<_> = b.world.said.borrow_mut().drain(..).collect();
            assert_eq!(said, [(0, false); 3]);
            assert_eq!(b.own(), (0, 0));
            let words = b.world.sim_words.borrow().len();
            assert_eq!((b.world.sim.borrow().len(), words), seen);
            b.right(0x44);
            assert!(b.access(true, 0x48).1);
        }
    }

    /// Whenever the answer comes, it is that of its own access, or there is an
    /// error.
    #[test]
    fn an_answer_at_any_time_is_right_or_an_error() {
        let (mut good, mut bad) = (0, 0);
        for after in 0..2 * LONG as u32 {
            let mut b = Bench::new(Some(after));
            for k in 0..3 {
                let addr = 0x100 * after + 4 * k;
                let (data, ok, _) = b.access(false, addr);
                if ok {
                    assert_eq!(data, at_sim(addr), "after {after}");
                    good += 1;
                } else {
                    bad += 1;
                }
            }
            b.reset();
            b.does(Some(1));
            b.right(0x20);
        }
        assert!(good > 90 && bad > 90, "{good} good, {bad} bad");
    }

    /// The words of writes are left lying until there is no room for one, and
    /// that write stands with its address taken and its word not; and the
    /// other way round. The time runs for them too.
    #[test]
    fn half_a_write_is_gone_with_the_reset() {
        for leaves in [Leaves::Words, Leaves::Addresses] {
            let mut b = Bench::new(Some(0));
            b.leaves(leaves);
            let stuck = (0..8).find(|k| !b.access(true, 0x40 + 4 * k).1);
            assert!(stuck.is_some_and(|k| k > 0), "{stuck:?}");
            assert_eq!(b.own(), (1, 1));
            b.gate_answers();
            assert!(b.access(true, 0x4000_0004).1);
            assert_eq!(*b.world.gate_words.borrow(), [word_for(0x4000_0004)]);
            b.reset();
            b.does(Some(0));
            b.world.sim_words.borrow_mut().clear();
            assert!(b.access(true, 0x84).1);
            assert_eq!(*b.world.sim_words.borrow(), [word_for(0x84)]);
            b.right(0x88);
        }
    }

    /// The host puts the half to hold while an access waits, and makes one
    /// more there. It is not dead for that.
    #[test]
    fn an_access_in_the_reset_gets_an_error() {
        let mut b = Bench::new(None);
        b.world.ask.set(Some((false, 0x40)));
        b.cycles(10);
        assert_eq!(b.world.said.borrow().len(), 0);
        b.world.reset.set(true);
        b.cycles(8);
        assert_eq!(b.world.said.borrow_mut().pop_front(), Some((0, false)));
        b.refused(true, 0x44, true);
        b.refused(false, 0x44, true);
        assert_eq!(b.world.in_reset.get(), 0, "handed on in the reset");
        b.gate_answers();
        b.reset();
        b.does(Some(2));
        assert_eq!(b.own(), (0, 0));
        b.right(0x48);
    }

    /// The unit lowers. What its netlist does is not looked at here.
    #[test]
    fn it_lowers() {
        let v = CutPort::<5_000_000, 23>::verilog("cut_port");
        assert!(v.contains("module cut_port"), "{v}");
    }
}
