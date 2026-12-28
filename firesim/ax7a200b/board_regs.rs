// SPDX-License-Identifier: Apache-2.0
//! The board's own registers beside a FireSim simulator on the AX7A200B
//! (issue 2259): the frames its receiver dropped, by cause, and whether
//! the PHY's receive clock is there. The host reads them over the control
//! port, as it reads the simulator's registers.
//!
//! An ask carries an address of 32 bits, and the simulator's control
//! space is 32 MB. An address with bit 31 set is the board's.
//! `board_counts.h` has the same addresses, for the driver.
use txhdl::comp::{
    chan, join2, link, mux, Clock, DefaultClock, In, Reg, Rx, Tx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, select, with, Trace};
use txhdl_parts::bus::axi::Resp;
use txhdl_parts::bus::axi_lite::{
    LiteAr, LiteAw, LiteB, LiteHostPort, LitePort, LiteR, LiteW,
};
use txhdl_parts::eth::{ungray16, EthByte};
use txhdl_parts::remote::host::{HostAnswer, HostLink, LiteMaster};
use txhdl_parts::remote::Ask;

/// What word 0 reads: "TB", and the version of this table. A bitstream
/// from before these registers answers from the simulator's address 0,
/// which never holds it.
pub const MAGIC: u32 = 0x5442_0001;

// begin{state}
/// Stands between [`LiteMaster`] and the simulator's control port. It
/// takes one access at a time, as the master makes them, and either hands
/// it on or, with bit 31 of the address set, answers it itself:
///
/// | word | what it reads |
/// |---|---|
/// | 0 | [`MAGIC`] |
/// | 1 | frames dropped for want of room |
/// | 2 | frames dropped for a bad check |
/// | 3 | frames dropped for their size |
/// | 4 | bit 0: the PHY's clock is locked; bits 31 to 16: times it was lost |
///
/// Any other word reads zero. The registers are read only, and a write is
/// refused: it gets an answer that says so, since a write with no answer
/// would hold the control port for ever.
///
/// The three counts have 16 bits and wrap. They are the receiver's, which
/// only the loss of the board's clock resets, so they outlast a reset of
/// the simulator. The times that the clock was lost are this unit's, and
/// begin again with its own reset.
#[derive(Trace, Default)]
pub struct BoardRegs {
    /// An access is in progress.
    pub busy: Reg<Bit>,
    /// It is a write.
    pub writing: Reg<Bit>,
    /// It is answered here.
    pub own: Reg<Bit>,
    /// Its address has still to go to the simulator.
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
    /// The receiver's counts in Gray code, caught on this clock. A count
    /// steps at most once in a frame, so one bit of it changes at a time
    /// and has long settled before the next.
    #[async_reg]
    pub counts_a: Reg<U<48>>,
    /// The same, settled.
    #[async_reg]
    pub counts_b: Reg<U<48>>,
    /// The lock, caught on this clock.
    #[async_reg]
    pub lock_a: Reg<Bit>,
    /// The same, settled.
    #[async_reg]
    pub lock_b: Reg<Bit>,
    /// The lock a cycle before.
    pub lock_was: Reg<Bit>,
    /// How often the lock was lost.
    pub lost: Reg<U<16>>,
}
// end{state}

// begin{run}
#[lower]
impl Unit for BoardRegs {
    async fn run(
        &mut self,
        (aw, ar, w, b, r, counts, locked): (
            Rx<LiteAw<32>>,
            Rx<LiteAr<32>>,
            Rx<LiteW<32, 4>>,
            Tx<LiteB>,
            Tx<LiteR<32>>,
            In<U<48>>,
            In<Bit>,
        ),
        bus: LiteHostPort<32, 32, 4>,
    ) {
        loop {
            DefaultClock::rising().await;
            let busy = self.busy.get();
            let writing = self.writing.get();
            let own = self.own.get();
            let addr_due = self.addr_due.get();
            let data_due = self.data_due.get();
            // A write is taken with its word, and a read when no write is
            // there.
            let awh = aw.head();
            let arh = ar.head();
            let wh = w.head();
            let take_w = !busy & aw.peek().is_some() & w.peek().is_some();
            let take_r = !busy & !take_w & ar.peek().is_some();
            let _ = aw.recv_if(take_w);
            let _ = w.recv_if(take_w);
            let _ = ar.recv_if(take_r);
            let to = mux(take_w, awh.addr, arh.addr);
            let here = to.bit(31);
            // On to the simulator: the address and, for a write, the word,
            // each when its channel has room.
            let send_aw = busy & writing & addr_due & bus.aw.ready();
            let send_ar = busy & !writing & addr_due & bus.ar.ready();
            let send_w = busy & data_due & bus.w.ready();
            // And its answer back, once all of the access has gone.
            let gone = busy & !own & !addr_due & !data_due;
            let bh = bus.b.head();
            let rh = bus.r.head();
            let got_b = gone & writing & bus.b.peek().is_some() & b.ready();
            let got_r = gone & !writing & bus.r.peek().is_some() & r.ready();
            let _ = bus.b.recv_if(got_b);
            let _ = bus.r.recv_if(got_r);
            // Or the answer from here.
            let own_b = busy & own & writing & b.ready();
            let own_r = busy & own & !writing & r.ready();
            let seen = self.counts_b.get();
            let lock = self.lock_b.get();
            let word = select!(self.addr.get().slice::<2, 29>().raw() => {
                0 => U::<32>::from(MAGIC),
                1 => ungray16(seen.slice::<32, 16>()).zext::<32>(),
                2 => ungray16(seen.slice::<16, 16>()).zext::<32>(),
                3 => ungray16(seen.slice::<0, 16>()).zext::<32>(),
                4 => self.lost.get().concat::<_, 32>(lock.zext::<16>()),
                _ => U::<32>::from(0u32),
            });
            with!(self <= {
                take_w | take_r ? { busy: Bit::One, writing: take_w,
                                    own: here, addr: to },
                take_w ? { prot: awh.prot, data: wh.data, strb: wh.strb },
                take_r ? prot: arh.prot,
                (take_w | take_r) & !here ? addr_due: Bit::One,
                take_w & !here ? data_due: Bit::One,
                send_aw | send_ar ? addr_due: Bit::Zero,
                send_w ? data_due: Bit::Zero,
                got_b | got_r | own_b | own_r ? busy: Bit::Zero,
                counts_a: counts.get(),
                counts_b: self.counts_a.get(),
                lock_a: locked.get(),
                lock_b: self.lock_a.get(),
                lock_was: lock,
                self.lock_was.get() & !lock ? lost: self.lost.get() + 1,
            });
            if send_aw.to_bool() {
                bus.aw.send(LiteAw {
                    addr: self.addr.get(),
                    prot: self.prot.get(),
                });
            }
            if send_ar.to_bool() {
                bus.ar.send(LiteAr {
                    addr: self.addr.get(),
                    prot: self.prot.get(),
                });
            }
            if send_w.to_bool() {
                bus.w.send(LiteW {
                    data: self.data.get(),
                    strb: self.strb.get(),
                });
            }
            if (got_b | own_b).to_bool() {
                b.send(LiteB {
                    resp: mux(own, Resp::SlvErr, bh.resp),
                });
            }
            if (got_r | own_r).to_bool() {
                r.send(LiteR {
                    data: mux(own, word, rh.data),
                    resp: mux(own, Resp::Okay, rh.resp),
                });
            }
        }
    }
}
// end{run}

/// The host link of the designs whose simulator has the control port
/// alone, GCD and the counter: the frames, the master and the board's
/// registers. `txhdl_parts`' `HostBridge` is the same without them.
#[derive(Trace, Default)]
pub struct BoardBridge<const DEV: usize> {
    /// The frames.
    pub link: HostLink<DEV>,
    /// The accesses.
    pub master: LiteMaster,
    /// The board's registers, in front of the bus.
    pub board: BoardRegs,
}

#[lower]
impl<const DEV: usize> Unit for BoardBridge<DEV> {
    async fn run(
        &mut self,
        (rx, counts, locked): (Rx<EthByte>, In<U<48>>, In<Bit>),
        (tx, bus): (Tx<EthByte>, LiteHostPort<32, 32, 4>),
    ) {
        let (ask_tx, ask_rx) = chan::<Ask, DefaultClock>();
        let (ans_tx, ans_rx) = chan::<HostAnswer, DefaultClock>();
        let (inner_host, inner_per) = link::<LitePort<32, 32, 4>>();
        join2(
            self.link.run((rx, ans_rx), (ask_tx, tx)),
            join2(
                self.master.run(inner_host, (ask_rx, ans_tx)),
                self.board.run(
                    (
                        inner_per.aw,
                        inner_per.ar,
                        inner_per.w,
                        inner_per.b,
                        inner_per.r,
                        counts,
                        locked,
                    ),
                    bus,
                ),
            ),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use txhdl::comp::{signal, Out, Running};
    use txhdl_parts::eth::{wire_bytes, EthRx, EthRxLines};

    /// Bit 31, and a word of the table.
    fn board(word: u32) -> u32 {
        0x8000_0000 + 4 * word
    }

    /// An ask, as the driver sends one.
    fn ask(tag: u8, write: bool, addr: u32, data: u32) -> Vec<u8> {
        let mut f = vec![0xffu8; 6];
        f.extend_from_slice(&[0x02, 0, 0, 0, 0, 0x10, 0x88, 0xb5, 0x02]);
        f.extend_from_slice(&[5, tag, write as u8]);
        f.extend_from_slice(&addr.to_be_bytes());
        f.extend_from_slice(&data.to_be_bytes());
        f.push(if write { 0xf } else { 0 });
        f.resize(60, 0);
        f
    }

    /// How many cycles the memory leaves an address, a write's word and an
    /// answer waiting.
    #[derive(Clone, Copy, Default)]
    struct Pace {
        addr: u32,
        word: u32,
        answer: u32,
    }

    /// The bridge with a memory of words where the simulator is, and beside
    /// it a receiver whose counts and lock it reads. Both on one clock.
    struct Bench {
        sim: Running<Pin<Box<dyn Future<Output = ()>>>>,
        to: Tx<EthByte>,
        from: Rx<EthByte>,
        rxd: Out<U<8>>,
        dv: Out<Bit>,
        lock: Out<Bit>,
        /// The addresses that reached the simulator's port.
        reached: Rc<RefCell<Vec<u32>>>,
        tag: u8,
    }

    impl Bench {
        fn new() -> Bench {
            Bench::with(Pace::default())
        }

        fn with(pace: Pace) -> Bench {
            let (host, per) = link::<LitePort<32, 32, 4>>();
            let (to, in_rx) = chan::<EthByte, DefaultClock>();
            let (out_tx, from) = chan::<EthByte, DefaultClock>();
            // Nobody takes the receiver's bytes, so its two frames of room
            // stay full.
            let (kept_tx, kept_rx) = chan::<EthByte, DefaultClock>();
            let (rxd_out, rxd) = signal::<U<8>, DefaultClock>();
            let (dv_out, rx_dv) = signal::<Bit, DefaultClock>();
            let (_er_out, rx_er) = signal::<Bit, DefaultClock>();
            let (len_out, _len) = signal::<U<16>, DefaultClock>();
            let (counts_out, counts) = signal::<U<48>, DefaultClock>();
            let (lock_out, locked) = signal::<Bit, DefaultClock>();
            let reached = Rc::new(RefCell::new(Vec::new()));
            let seen = reached.clone();
            let memory = async move {
                let _kept = kept_rx;
                let mut words: HashMap<u32, u32> = HashMap::new();
                // The parts of the access that have been taken, and the
                // cycles that each has waited.
                let (mut to, mut from, mut word) = (None, None, None);
                let (mut addr_for, mut word_for, mut all_for) = (0, 0, 0);
                loop {
                    DefaultClock::rising().await;
                    if per.aw.peek().is_some() || per.ar.peek().is_some() {
                        if addr_for == pace.addr {
                            addr_for = 0;
                            to = per.aw.recv().map(|a| a.addr.raw() as u32);
                            from = per.ar.recv().map(|a| a.addr.raw() as u32);
                            seen.borrow_mut().extend(to.or(from));
                        } else {
                            addr_for += 1;
                        }
                    }
                    if per.w.peek().is_some() {
                        if word_for == pace.word {
                            word_for = 0;
                            word = per.w.recv().map(|w| w.data.raw() as u32);
                        } else {
                            word_for += 1;
                        }
                    }
                    if from.is_none() && (to.is_none() || word.is_none()) {
                        continue;
                    }
                    if all_for < pace.answer {
                        all_for += 1;
                        continue;
                    }
                    all_for = 0;
                    if let Some(a) = from.take() {
                        per.r.send(LiteR {
                            data: U::from(*words.get(&a).unwrap_or(&0)),
                            resp: Resp::Okay,
                        });
                    } else {
                        words.insert(to.take().unwrap(), word.take().unwrap());
                        per.b.send(LiteB { resp: Resp::Okay });
                    }
                }
            };
            let all = async move {
                let mut bridge = BoardBridge::<5>::default();
                let mut mac = EthRx::default();
                join2(
                    join2(
                        mac.run(
                            EthRxLines { rxd, rx_dv, rx_er },
                            (kept_tx, len_out, counts_out),
                        ),
                        bridge.run((in_rx, counts, locked), (out_tx, host)),
                    ),
                    memory,
                )
                .await;
            };
            let mut bench = Bench {
                sim: Running::new(Box::pin(all)),
                to,
                from,
                rxd: rxd_out,
                dv: dv_out,
                lock: lock_out,
                reached,
                tag: 0,
            };
            bench.set_lock(true);
            bench
        }

        /// The lock from here on, and time for it to cross.
        fn set_lock(&mut self, on: bool) {
            self.lock.set(Bit::from_bool(on));
            for _ in 0..8 {
                self.sim.cycle();
            }
        }

        /// One access by the host: the word and whether it was refused.
        fn access(&mut self, write: bool, addr: u32, data: u32) -> (u32, bool) {
            self.tag = self.tag.wrapping_add(1);
            let f = ask(self.tag, write, addr, data);
            let (mut i, mut got) = (0, Vec::new());
            for _ in 0..400 {
                if i < f.len() && self.to.ready().to_bool() {
                    self.to.send(EthByte {
                        data: U::from(f[i]),
                        last: Bit::from_bool(i == f.len() - 1),
                    });
                    i += 1;
                }
                if let Some(b) = self.from.recv() {
                    got.push(b.data.raw() as u8);
                    if b.last.to_bool() {
                        assert_eq!(got[16], self.tag, "the answer's tag");
                        let word = [got[22], got[23], got[24], got[25]];
                        return (u32::from_be_bytes(word), got[17] & 1 == 1);
                    }
                }
                self.sim.cycle();
            }
            panic!("no answer to an access at {addr:#x}");
        }

        fn read(&mut self, addr: u32) -> u32 {
            let (word, refused) = self.access(false, addr, 0);
            assert!(!refused, "a read at {addr:#x} was refused");
            word
        }

        /// The three counts and the lock's word.
        fn table(&mut self) -> [u32; 4] {
            [1, 2, 3, 4].map(|w| self.read(board(w)))
        }

        /// Bytes on the PHY's lines, and a gap after them.
        fn wire(&mut self, bytes: &[u8]) {
            for b in bytes {
                self.rxd.set(U::from(*b));
                self.dv.set(Bit::One);
                self.sim.cycle();
            }
            self.dv.set(Bit::Zero);
            for _ in 0..16 {
                self.sim.cycle();
            }
        }
    }

    #[test]
    fn the_simulators_accesses_pass_and_the_boards_do_not() {
        let mut t = Bench::new();
        assert_eq!(t.access(true, 0x40, 0xc0ffee), (0, false));
        assert_eq!(t.read(board(0)), MAGIC);
        assert_eq!(t.read(0x40), 0xc0ffee);
        assert_eq!(t.read(board(5)), 0, "a word that is not there");
        assert_eq!(t.read(board(8)), 0, "the table is there once");
        assert_eq!(t.read(board(1 << 28)), 0, "nor again further up");
        assert_eq!(*t.reached.borrow(), vec![0x40, 0x40]);
    }

    #[test]
    fn a_slow_simulator_gets_each_access_once() {
        // The word after the address, the address after the word, and an
        // answer that comes late.
        for (addr, word, answer) in [(0, 5, 0), (5, 0, 0), (2, 1, 9)] {
            let mut t = Bench::with(Pace { addr, word, answer });
            for (a, d) in [(0x40, 0xc0ffee), (0x44, 0xbeef)] {
                assert_eq!(t.access(true, a, d), (0, false));
                assert_eq!(t.read(board(0)), MAGIC);
                assert_eq!(t.read(a), d);
            }
            assert_eq!(*t.reached.borrow(), vec![0x40, 0x40, 0x44, 0x44]);
        }
    }

    #[test]
    fn a_write_to_the_board_is_refused_and_holds_nothing_up() {
        let mut t = Bench::new();
        let (fails, refused) = t.access(true, board(1), 7);
        assert!(refused, "the write was not refused");
        assert_eq!(fails, 1, "the failures so far");
        // The port still works, for the simulator and for the board.
        assert_eq!(t.access(true, 0x44, 0xbeef), (1, false));
        assert_eq!(t.read(0x44), 0xbeef);
        assert_eq!(t.read(board(1)), 0, "the write changed nothing");
        assert_eq!(*t.reached.borrow(), vec![0x44, 0x44]);
    }

    #[test]
    fn each_kind_of_lost_frame_is_counted_apart() {
        let mut t = Bench::new();
        assert_eq!(t.table(), [0, 0, 0, 1]);
        let good = wire_bytes(&[0x5a; 60]);
        // A bit of the frame turned over.
        let mut bad = good.clone();
        bad[20] ^= 0x10;
        t.wire(&bad);
        assert_eq!(t.table(), [0, 1, 0, 1], "a bad check");
        // Four bytes after the delimiter are no frame.
        t.wire(&good[..12]);
        t.wire(&good[..12]);
        assert_eq!(t.table(), [0, 1, 2, 1], "two short ones");
        // Two are held, and there is no room for three more.
        for _ in 0..5 {
            t.wire(&good);
        }
        assert_eq!(t.table(), [3, 1, 2, 1], "three for want of room");
    }

    #[test]
    fn each_loss_of_the_lock_is_counted() {
        let mut t = Bench::new();
        assert_eq!(t.read(board(4)), 1, "locked, and never lost");
        t.set_lock(false);
        assert_eq!(t.read(board(4)), 0x0001_0000, "lost once, and gone");
        t.set_lock(true);
        assert_eq!(t.read(board(4)), 0x0001_0001, "lost once, and back");
        t.set_lock(false);
        t.set_lock(true);
        assert_eq!(t.read(board(4)), 0x0002_0001, "lost twice");
    }
}
