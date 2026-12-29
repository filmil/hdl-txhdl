// SPDX-License-Identifier: Apache-2.0
//! The board's design, as one lowered unit, run on the programs
//! compiled for the core: the greeting, which uses the data memory and
//! the serial port; the DDR3 test, which uses the memory's region
//! through the bridge and the controller's model; and input by
//! interrupt, which takes the serial port's receive interrupt through
//! the interrupt controller; and the remote peripheral, which the core
//! reaches as frames on the Ethernet port with a program in this file
//! answering them. Its netlist is checked in `board_netlist.rs`.
use std::collections::{HashMap, VecDeque};
use txhdl::comp::{
    chan, join2, pad, set_reset, signal, Clock, DefaultClock, In, Out, Running,
    Rx, Tx, Unit,
};
use txhdl::map::AddrMap;
use txhdl::types::{Bit, U};
use txhdl_parts::bus::axi::{Addr, BurstKind, Resp, B, R, W};
use txhdl_parts::bus::axi_lite::{LiteAr, LiteAw, LiteB, LiteR, LiteW};
use txhdl_parts::bus::axi_pins::AxiHostPins;
use txhdl_parts::dtm::Tck;
use txhdl_parts::eth::EthByte;
use txhdl_parts::mdio::sim::MdioPhy;
use txhdl_parts::remote::eth::{FRAME_LEN, KIND_ANSWER, KIND_ASK};
use txhdl_parts::scanout::LinePair;
use txhdl_parts::sd::SdCard;
use txhdl_parts::spi::FlashDevice;
use vreteno32::board::{
    Board, BoardIn, BoardMap, BoardOut, Bscan, Ddr3Pins, JtagAnswers, SlotMap,
    SysIn, SysOut, REMOTE_DEV,
};
use vreteno32::dmem::Dmem;
use vreteno32::hart::Hart;
use vreteno32::rom::Rom;
use vreteno32::term::Terminal;

// The icosahedron's lists, which `cpu/vreteno/rust/ico_hdmi.rs` sends,
// for the timing of Razboj drawing them (issue 1255); the board
// program's constants this file has no use for go unused.
#[allow(dead_code)]
#[path = "../rust/ico_list.rs"]
mod ico_list;

/// The serial port's divider in these runs: four cycles a bit, as the
/// demonstration has it.
type TestBoard = Board<4>;

/// What a run came to: what the serial line said, and the cycle the
/// core halted on.
struct Ran {
    said: String,
    /// The cycle each byte of `said` was finished on (issue 1412).
    said_at: Vec<u64>,
    /// How many bytes of the stream the terminal managed to type, the
    /// cycle the last one went out on, and how long the run was.
    typed: usize,
    typed_at: u64,
    ran_for: u64,
    halted_at: Option<u64>,
    /// Every frame that left the Ethernet port, whether or not a
    /// program was there to answer it.
    sent: Vec<Vec<u8>>,
    /// What the debugger on the JTAG cable read, in order, and how
    /// many steps of its plan it got through.
    got: Vec<u32>,
    steps: usize,
    /// The commands the configuration flash took whole, and those let
    /// go of short.
    flash: Vec<u8>,
    flash_short: u32,
    /// The management frames the PHY took: its address, the
    /// register's, and the word for a write.
    phy_frames: Vec<(u8, u8, Option<u16>)>,
    /// The PHY's page select, register 31, when the run ended.
    phy_page: u16,
    /// The card in the SD slot as the run left it.
    card: SdCard,
    /// The scanout's lines, when the run had one.
    scan: ScanLog,
    /// What the board top's host met, when the run had one (issue 1634).
    host: HostLog,
    /// What each burst of the debugger's plan met, in order.
    bursts: Vec<BurstSeen>,
    /// The cycle a reset asked for began, when it did.
    reset_from: Option<u64>,
    /// The first instruction to retire once that reset was over, and where it
    /// stood in the program: at zero, unless something was left in the core
    /// (issue 2281).
    first_after_reset: Option<(u32, u32)>,
    /// What the DDR3 controller's pins owed when that reset began: the
    /// beats of the write being given, the responses and the read beats
    /// outstanding (issue 1532).
    owed_at_reset: Option<(u32, u32, u32)>,
    /// The exclusive writes the monitor failed, and the arbiter's
    /// exclusive holds that ran out (issue 1408).
    xfails: u32,
    htimeouts: u32,
    /// How many times an AMO read its word again, and whether any other
    /// read of the core's (a fetch, a fill, a walk) went out from a
    /// cycle in which the read again was to go or was out, which the
    /// core must never let happen (issue 1408).
    amo_rereads: u32,
    amo_shared: bool,
}

/// Run `text` with `data` in the data memory, on the board's design,
/// for at most `limit` cycles, with a terminal on the serial line that
/// types `reply` once the core has said a line.
fn run(text: &[u32], data: &[u8], reply: &[u8], limit: u64) -> Ran {
    run_paced(text, data, reply, &[], limit)
}

/// The same, with a program on the other side of the Ethernet port
/// answering the remote peripheral's frames.
fn run_served(text: &[u32], data: &[u8], limit: u64) -> Ran {
    let net = Net {
        serve: true,
        ..Default::default()
    };
    run_all(text, data, b"", &[], limit, net, &[])
}

/// The same, with a debugger on the JTAG cable following `plan`.
fn run_debugged(text: &[u32], data: &[u8], limit: u64, plan: &[Op]) -> Ran {
    run_all(text, data, b"", &[], limit, Net::default(), plan)
}

/// The program at the other end of the wire, for one cycle: it reads
/// the frames the peripheral sends, keeps what it is told to keep,
/// refuses a read of an address nothing has written, and answers with
/// the frame it was sent, four bytes of it changed. `//tools/remote`
/// does the same thing in Go on another machine; this is the same
/// protocol with the wire left out.
fn device(
    from: &Rx<EthByte>,
    to: &Tx<EthByte>,
    frame: &mut Vec<u8>,
    reply: &mut Vec<EthByte>,
    words: &mut HashMap<u32, u32>,
    sent: &mut Vec<Vec<u8>>,
    serve: bool,
) {
    if !reply.is_empty() && to.ready().to_bool() {
        to.send(reply.remove(0));
    }
    let Some(byte) = from.recv() else {
        return;
    };
    frame.push(byte.data.raw() as u8);
    if !byte.last.to_bool() {
        return;
    }
    sent.push(frame.clone());
    if serve && frame.len() >= FRAME_LEN as usize {
        let at = u32::from_be_bytes(frame[18..22].try_into().unwrap());
        let data = u32::from_be_bytes(frame[22..26].try_into().unwrap());
        let (answer, err) = if frame[17] & 1 == 1 {
            words.insert(at, data);
            (0, false)
        } else {
            match words.get(&at) {
                Some(v) => (*v, false),
                None => (0, true),
            }
        };
        let mut out = frame.clone();
        out.truncate(FRAME_LEN as usize);
        out[14] = KIND_ANSWER as u8;
        out[17] = err as u8;
        out[22..26].copy_from_slice(&answer.to_be_bytes());
        let n = out.len();
        for (i, b) in out.into_iter().enumerate() {
            reply.push(EthByte {
                data: U::from(b),
                last: Bit::from_bool(i + 1 == n),
            });
        }
    }
    frame.clear();
}

/// What a debugger on the JTAG cable does during a run, one step at a
/// time, as single-beat transactions on the master's pins: a write of a
/// word, a read of one, whose answer is kept, or a wait. The master
/// model in the run drives the pins as the JTAG-to-AXI core does, one
/// transaction at a time (issue 154).
///
/// A burst is a transaction of its own, for the bus's conformance
/// rather than a debugger's (issue 1196): its address, its beats and
/// the identifier it carries. A write burst's beats carry their own
/// index.
#[derive(Clone, Copy, Debug)]
enum Op {
    Write(u32, u32),
    Read(u32),
    Wait(u64),
    ReadBurst(u32, u32, u8),
    WriteBurst(u32, u32, u8),
    /// The board's `irq` input, the interrupt controller's source 2,
    /// set high or low, and on to the next step (issue 1408).
    Irq(bool),
}

/// What a burst on the master's pins met: the beats that came back,
/// which of them were marked last, every response, whether every
/// identifier was the burst's, the write responses and whether one came
/// before the last beat went, and the cycles from the address to the
/// end. A burst that is not `done` waited out the bound.
#[derive(Clone, Debug, Default)]
struct BurstSeen {
    beats: u32,
    lasts: Vec<u32>,
    resps: Vec<u8>,
    ids_ok: bool,
    bs: u32,
    b_early: bool,
    cycles: u64,
    done: bool,
}

/// The cycles a burst may take before it counts as a hang. The slowest
/// that answer, sixteen beats of the remote peripheral each a frame on
/// the wire and back, take about 1300.
const BURST_BOUND: u64 = 20_000;

/// The pins the model drives and reads, kept out of the board's port
/// struct so the run can move them.
struct Jtag {
    awaddr: Out<U<32>>,
    awvalid: Out<Bit>,
    wdata: Out<U<32>>,
    wvalid: Out<Bit>,
    bready: Out<Bit>,
    araddr: Out<U<32>>,
    arvalid: Out<Bit>,
    rready: Out<Bit>,
    awid: Out<U<1>>,
    awlen: Out<U<8>>,
    wlast: Out<Bit>,
    arid: Out<U<1>>,
    arlen: Out<U<8>>,
    awready: In<Bit>,
    wready: In<Bit>,
    bvalid: In<Bit>,
    bid: In<U<1>>,
    bresp: In<U<2>>,
    arready: In<Bit>,
    rdata: In<U<32>>,
    rvalid: In<Bit>,
    rid: In<U<1>>,
    rresp: In<U<2>>,
    rlast: In<Bit>,
}

/// The master model's state between cycles: which op, and which of its
/// handshakes are done.
#[derive(Default)]
struct Master {
    at: usize,
    aw_done: bool,
    w_done: bool,
    ar_done: bool,
    /// What was driven valid this cycle, since a ready seen without a
    /// valid is not a handshake.
    awv: bool,
    wv: bool,
    arv: bool,
    waited: u64,
    got: Vec<u32>,
    /// A write burst's beats sent so far, and the burst in hand's
    /// record; every burst's, in order.
    sent: u32,
    seen: BurstSeen,
    bursts: Vec<BurstSeen>,
}

impl Master {
    /// Before a cycle: drive the pins for the op in hand.
    fn drive(&mut self, plan: &[Op], j: &Jtag) {
        let (mut awv, mut wv, mut arv) = (false, false, false);
        // A single beat with identifier zero unless the op says more.
        j.awlen.set(U::from(0u8));
        j.arlen.set(U::from(0u8));
        j.wlast.set(Bit::One);
        j.awid.set(U::from(0u8));
        j.arid.set(U::from(0u8));
        if let Some(op) = plan.get(self.at) {
            match *op {
                Op::ReadBurst(addr, beats, id) => {
                    j.araddr.set(U::from(addr));
                    j.arlen.set(U::from((beats - 1) as u8));
                    j.arid.set(U::from(id));
                    arv = !self.ar_done;
                }
                Op::WriteBurst(addr, beats, id) => {
                    j.awaddr.set(U::from(addr));
                    j.awlen.set(U::from((beats - 1) as u8));
                    j.awid.set(U::from(id));
                    j.wdata.set(U::from(self.sent));
                    j.wlast.set(Bit::from_bool(self.sent + 1 == beats));
                    awv = !self.aw_done;
                    wv = self.aw_done && self.sent < beats;
                }
                Op::Write(addr, data) => {
                    j.awaddr.set(U::from(addr));
                    j.wdata.set(U::from(data));
                    // The data beat after the address has gone, as
                    // the JTAG-to-AXI master sends them.
                    awv = !self.aw_done;
                    wv = self.aw_done && !self.w_done;
                }
                Op::Read(addr) => {
                    j.araddr.set(U::from(addr));
                    arv = !self.ar_done;
                }
                Op::Wait(_) | Op::Irq(_) => {}
            }
        }
        j.awvalid.set(Bit::from_bool(awv));
        j.wvalid.set(Bit::from_bool(wv));
        j.arvalid.set(Bit::from_bool(arv));
        self.awv = awv;
        self.wv = wv;
        self.arv = arv;
        j.bready.set(Bit::One);
        j.rready.set(Bit::One);
    }

    /// After the cycle: what the pins say happened at its edge. A
    /// valid the model held meets a ready the pins computed in the
    /// same step, so the beat went; a response present in the step was
    /// taken, since ready is always high on the model's side.
    fn observe(&mut self, plan: &[Op], j: &Jtag) {
        let Some(op) = plan.get(self.at) else {
            return;
        };
        match *op {
            Op::Write(..) => {
                if self.awv && j.awready.get().to_bool() {
                    self.aw_done = true;
                }
                if self.wv && j.wready.get().to_bool() {
                    self.w_done = true;
                }
                if self.aw_done && self.w_done && j.bvalid.get().to_bool() {
                    self.next();
                }
            }
            Op::Read(_) => {
                if self.arv && j.arready.get().to_bool() {
                    self.ar_done = true;
                }
                if self.ar_done && j.rvalid.get().to_bool() {
                    self.got.push(j.rdata.get().raw() as u32);
                    self.next();
                }
            }
            Op::Wait(n) => {
                // A beat or a response after a burst has ended is the
                // last burst's, and counts against it.
                if let Some(b) = self.bursts.last_mut() {
                    if j.rvalid.get().to_bool() {
                        if j.rlast.get().to_bool() {
                            b.lasts.push(b.beats);
                        }
                        b.beats += 1;
                    }
                    if j.bvalid.get().to_bool() {
                        b.bs += 1;
                    }
                }
                self.waited += 1;
                if self.waited >= n {
                    self.next();
                }
            }
            Op::ReadBurst(_, _, id) => {
                self.start();
                if self.arv && j.arready.get().to_bool() {
                    self.ar_done = true;
                }
                if self.ar_done && j.rvalid.get().to_bool() {
                    let k = self.seen.beats;
                    self.seen.beats += 1;
                    self.seen.resps.push(j.rresp.get().raw() as u8);
                    if j.rid.get().raw() as u8 != id {
                        self.seen.ids_ok = false;
                    }
                    if j.rlast.get().to_bool() {
                        self.seen.lasts.push(k);
                        self.seen.done = true;
                    }
                }
                self.end_burst();
            }
            Op::WriteBurst(_, beats, id) => {
                self.start();
                if self.awv && j.awready.get().to_bool() {
                    self.aw_done = true;
                }
                if self.wv && j.wready.get().to_bool() {
                    self.sent += 1;
                }
                if j.bvalid.get().to_bool() {
                    self.seen.bs += 1;
                    self.seen.resps.push(j.bresp.get().raw() as u8);
                    if j.bid.get().raw() as u8 != id {
                        self.seen.ids_ok = false;
                    }
                    if self.sent < beats {
                        self.seen.b_early = true;
                    }
                    self.seen.done = true;
                }
                self.end_burst();
            }
            Op::Irq(_) => {}
        }
    }

    /// A burst's first cycle starts its record.
    fn start(&mut self) {
        if self.seen.cycles == 0 {
            self.seen.ids_ok = true;
        }
        self.seen.cycles += 1;
    }

    /// A burst ends when its last beat or its response is seen, or
    /// when it has waited out the bound.
    fn end_burst(&mut self) {
        if self.seen.done || self.seen.cycles >= BURST_BOUND {
            let mut s = std::mem::take(&mut self.seen);
            s.beats = s.beats.max(self.sent);
            self.bursts.push(s);
            self.next();
        }
    }

    fn next(&mut self) {
        self.at += 1;
        self.aw_done = false;
        self.w_done = false;
        self.ar_done = false;
        self.waited = 0;
        self.sent = 0;
    }
}

/// The same, with the terminal typing in blocks of `block` bytes and
/// waiting for a byte back between them, which is how a sender talks
/// to the loader.
fn run_paced(
    text: &[u32],
    data: &[u8],
    reply: &[u8],
    blocks: &[usize],
    limit: u64,
) -> Ran {
    run_all(text, data, reply, blocks, limit, Net::default(), &[])
}

/// The run itself. `serve` says whether a program answers the frames
/// the remote peripheral sends; without one its port is a wire with
/// nothing at the other end, which is what every other run here wants.
/// What is at the other end of the Ethernet port during a run.
#[derive(Default)]
struct Net<'a> {
    /// A program answering the remote peripheral's frames.
    serve: bool,
    /// Frames put on the wire from the start, unasked.
    inject: &'a [Vec<u8>],
    /// The PHY's management side, on the board's MDIO line:
    /// `board_phy()` when none is given.
    phy: Option<MdioPhy>,
    /// The card in the SD slot: `SdCard::default()` when none is given.
    card: Option<SdCard>,
    /// A scanout on `scan_req` and `scan_words` (issue 1178).
    scan: Option<Scan>,
    /// Whether the third slot answers, as the flagship's video
    /// peripheral and scanout would, rather than being tied off (issue
    /// 1196): a write is taken and kept, a read gives a kept word back,
    /// or zero, and the video peripheral's status word, at offset zero,
    /// reads its blanking bit high for 400 cycles in every 4000 (issue
    /// 996).
    video: bool,
    /// Whether the run ends once the debugger's plan is done, rather
    /// than when the core halts or the limit is reached.
    until_planned: bool,
    /// A reset in the middle of the run, from the first cycle for the
    /// second, as the serial line held low gives the flagship (issue
    /// 1317): the design's reset and its registers', while the DDR3
    /// model, whose state is the controller's and not a register, keeps
    /// what it was doing, as MIG does, which that reset does not reach.
    reset_at: Option<(u64, u64)>,
    /// A second stream and its blocks, typed by a fresh terminal once
    /// that reset ends, after the loader says its first line, as
    /// `load --reset` sends an image to the board (issue 1532).
    reload: Option<(&'a [u8], &'a [usize])>,
    /// The board top's host, driving a write and a read (issue 1634);
    /// with none, the port offers nothing, as a top that ties it off.
    host: Option<HostPlan>,
}

/// Bursts written through the board top's host port and, if `read`,
/// read back (issue 1634): from cycle `at`, `bursts` bursts of `words`
/// words each, burst `k` with identifier `k` at `addr` plus `k` times
/// its length, every address phase given as soon as the port takes it,
/// so that the bursts are in flight together; once every write is
/// answered, the reads the same way. Burst `k`'s word `i` is
/// [`host_word`]`(k, i)`.
struct HostPlan {
    at: u64,
    addr: u32,
    bursts: usize,
    words: usize,
    read: bool,
    /// Read everything written back on the board's wide port as well,
    /// once the writes are answered (issue 1696).
    wide: bool,
}

/// The word a [`HostPlan`] writes as burst `k`'s word `i`.
fn host_word(k: usize, i: usize) -> u32 {
    0x1634_0000 | (k as u32) << 8 | i as u32
}

/// What the board top's host met: each write's answer with the cycle,
/// identifier and response, every beat read back with its identifier,
/// word, response and whether it was its burst's last, how many reads
/// were asked before the first beat came, and the cycle the last
/// burst's last beat came.
#[derive(Default)]
struct HostLog {
    wrote: Vec<(u64, u8, Resp)>,
    read: Vec<(u8, u32, Resp, bool)>,
    asked_before_first: usize,
    read_at: Option<u64>,
    /// Each beat of the wide port with its cycle, its two limbs and
    /// whether it was last, and the cycle the last came (issue 1696).
    wide: Vec<(u64, [u128; 2], bool)>,
    wide_at: Option<u64>,
}

/// A scanout's pixel side on the board's `scan_req` and `scan_words`:
/// the flagship's `LinePair` on a pixel clock, [`Pix`], driven by a
/// raster the run keeps, with frames of six rows so that a run sees
/// several, and the flagship's crossing between the pair and the board.
/// A row is about as long in the board's cycles as the flagship's is,
/// [`SCAN_LINE`], so a line has as long to arrive as on the board
/// (issue 1209). From the reset it has no base, as on the board after
/// every reset; at `show_at` a program gives it `base`.
#[derive(Default)]
struct Scan {
    base: u32,
    show_at: u64,
    /// The pair asks for lines two rows ahead (issue 1523).
    two: bool,
    /// A stall of the memory: from the board's taking the request for
    /// the line counted first, for the cycles counted second, no word of
    /// the scanout's leaves the board, as if its reads waited that long.
    stall: Option<(usize, u64)>,
    /// A second frame: from the first frame shown, a program moves the
    /// base between `base` and this one in the middle of every frame,
    /// as the demos flip their two buffers, for the pair to take at the
    /// next vertical sync.
    flip: Option<u32>,
}

/// The run's line in the board's cycles: 800 columns of the pixel clock,
/// four cycles each. The flagship's is 3175, at 25.2 MHz.
const SCAN_LINE: u64 = 3200;

/// The pair: the flagship's line of 640 words, 4096 bytes apart, and
/// four visible rows of six. The frame's memory is the board's, the
/// gigabyte from `0x4000_0000`, unless a run gives another (issue
/// 1382).
type ScanPair<const LO: usize, const HI: usize> = LinePair![
    LEN = 640,
    COL = 10,
    ROWS = 4,
    TOTAL = 6,
    STRIDE = 4096,
    LO = LO,
    HI = HI,
    Domain = Pix
];

/// The pixel clock: one edge in four of the board's, 25 MHz to its 100,
/// as the flagship's 25.2 MHz is to its 100 (issue 1523). The pair runs
/// on it, so it takes a word a pixel, as on the board, and not a word a
/// cycle, which let a late line catch up here and not there.
struct Pix;
impl Clock for Pix {
    const NAME: &'static str = "clk_pix";
    const PERIOD: u64 = 4 * DefaultClock::PERIOD;
}

/// The columns of a row and the rows of a frame, blanking included, of
/// the raster the run drives the pair with: the flagship's 800 columns,
/// 640 visible, and frames of six rows, four visible, so that a run sees
/// several.
const SCAN_COLS: u32 = 800;
const SCAN_VIS_COLS: u32 = 640;
const SCAN_ROWS: u32 = 6;
const SCAN_VIS_ROWS: u32 = 4;
const _: () = assert!(4 * SCAN_COLS as u64 == SCAN_LINE);

/// What a scanout asked for and when its words came: the address, the
/// cycle the board took the request, and the cycle its last word
/// arrived.
#[derive(Default)]
struct ScanLog {
    lines: Vec<(u32, u64, Option<u64>)>,
    /// The cycle the pair said a line was stuck, and that line's
    /// address (issue 1197).
    stuck: Option<(u64, u32)>,
    /// The first cycle the pair said a column was shown before its word
    /// had arrived (issue 1209).
    starved: Option<u64>,
    /// Every visible row that showed `LATE`, as the board's recordings
    /// count them (issue 1523): the cycle the row began, its first
    /// column shown `LATE`, and how many were.
    late_rows: Vec<(u64, u32, u32)>,
    /// Razboj's tile, and its tiles, when the scanout was shown and when
    /// the run ended: whether it drew while the scanout was watched.
    razboj_tile: [(u32, u32); 2],
    /// The first and the last cycle Razboj's tile moved on: its draw,
    /// less the first tile (issue 1523).
    razboj_span: Option<(u64, u64)>,
    /// What the pair said at the end: the longest a line took to come
    /// whole, in pixels, and how many lines were late at their rows
    /// (issue 1523).
    worst: u32,
    lates: u32,
    /// What the pair counts and measures itself (issue 1524): the rows
    /// and frames that showed `LATE`, and the least margin, in pixels.
    pair_late_rows: u32,
    pair_late_frames: u32,
    margin: i16,
    /// The first pixel of every visible row shown, with the cycle, its
    /// row and the base the pair took at the last vertical sync: what
    /// says the pair shows each row's own line, from its own frame.
    firsts: Vec<(u64, u32, u32, u32)>,
}

/// The words the flagship's crossing holds: two lines and room to
/// spare, so a pair asking two rows ahead never fills it and holds up
/// the bus's one stream of read data (issue 1523).
const SCAN_CDC_WORDS: usize = 2048;

std::thread_local! {
    // Whether the runs of this thread have the exclusive monitor fail
    // every other exclusive write, its `alternate` (issue 1474).
    static ALTERNATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn run_all(
    text: &[u32],
    data: &[u8],
    reply: &[u8],
    blocks: &[usize],
    limit: u64,
    net: Net,
    plan: &[Op],
) -> Ran {
    run_all_in::<0x4000_0000, 0x8000_0000>(
        text, data, reply, blocks, limit, net, plan,
    )
}

/// [`run_all`] with the scanout's memory from `LO` up to `HI`.
fn run_all_in<const LO: usize, const HI: usize>(
    text: &[u32],
    data: &[u8],
    reply: &[u8],
    blocks: &[usize],
    limit: u64,
    net: Net,
    plan: &[Op],
) -> Ran {
    let Net {
        serve,
        inject,
        phy,
        card,
        scan,
        video,
        until_planned,
        reset_at,
        reload,
        host,
    } = net;
    // The scanout's two channels to the board, each tapped here so the
    // run sees what was asked for and what came back.
    let (scan_req_tx, scan_req) = chan::<U<32>, DefaultClock>();
    let (scan_words, scan_words_rx) = chan::<U<32>, DefaultClock>();
    // The board top's host port (issue 1634).
    let (host_aw_tx, host_aw) =
        chan::<Addr![ADDR = 32, ID = 2], DefaultClock>();
    let (host_ar_tx, host_ar) =
        chan::<Addr![ADDR = 32, ID = 2], DefaultClock>();
    let (host_w_tx, host_w) = chan::<W![DATA = 32, STRB = 4], DefaultClock>();
    let (host_b, host_b_rx) = chan::<B<2>, DefaultClock>();
    let (host_r, host_r_rx) = chan::<R![DATA = 32, ID = 2], DefaultClock>();
    // The board's wide read port (issue 1696).
    let (wide_ar_tx, wide_ar) =
        chan::<Addr![ADDR = 32, ID = 5], DefaultClock>();
    let (wide_r, wide_r_rx) =
        chan::<R![DATA = 256, ID = 5, LIMBS = 2], DefaultClock>();
    let mut wide_asked = false;
    let mut host_log = HostLog::default();
    // How far the plan is: the address phases and beats given, the
    // reads asked, and the bursts read whole.
    let (mut host_aws, mut host_burst, mut host_beat) =
        (0usize, 0usize, 0usize);
    let (mut host_ars, mut host_whole) = (0usize, 0usize);

    let (pair_req, pair_req_rx) = chan::<U<32>, Pix>();
    let (pair_inp_tx, pair_inp) = chan::<U<32>, Pix>();
    let (col_o, col) = signal::<U<10>, Pix>();
    let (vis_o, vis) = signal::<Bit, Pix>();
    let (line_o, line) = signal::<Bit, Pix>();
    let (row_o, row) = signal::<U<12>, Pix>();
    let (frame_o, frame) = signal::<Bit, Pix>();
    let (base_o, base) = signal::<U<32>, Pix>();
    let (clear_o, clear) = signal::<Bit, Pix>();
    let (show_o, show) = signal::<Bit, Pix>();
    let (pix_o, pix) = signal::<U<32>, Pix>();
    let (starved_o, starved) = signal::<Bit, Pix>();
    let (stuck_o, stuck) = signal::<Bit, Pix>();
    let (stuck_at_o, stuck_at) = signal::<U<32>, Pix>();
    let (worst_o, worst) = signal::<U<16>, Pix>();
    let (lates_o, lates) = signal::<U<16>, Pix>();
    let (late_rows_o, late_rows) = signal::<U<16>, Pix>();
    let (late_frames_o, late_frames) = signal::<U<16>, Pix>();
    let (margin_o, margin) = signal::<U<16>, Pix>();
    let (two_o, two) = signal::<Bit, Pix>();
    // The raster, as `txhdl_parts::hdmi::Raster` counts, a column a
    // pixel: the column and row the pair is shown next.
    let (mut hc, mut vc) = (0u32, 0u32);
    // The base given to the pair, and the one it took at the last
    // vertical sync.
    let (mut given, mut taken) = (0u32, 0u32);
    let mut pair = ScanPair::<LO, HI>::default();
    base_o.set(U::<32>::from(0u32));
    clear_o.set(Bit::Zero);
    show_o.set(Bit::Zero);
    two_o.set(Bit::from_bool(scan.as_ref().is_some_and(|s| s.two)));
    let mut scan_log = ScanLog::default();
    let mut scan_got = 0usize;
    let mut scan_words_in = 0u64;
    // The third slot's channels, answered below when `video` says so,
    // and the words written to it.
    let (vaw_tx, vaw_rx) = chan::<LiteAw<32>, DefaultClock>();
    let (var_tx, var_rx) = chan::<LiteAr<32>, DefaultClock>();
    let (vw_tx, vw_rx) = chan::<LiteW![DATA = 32, STRB = 4], DefaultClock>();
    let (vb_tx, vb_rx) = chan::<LiteB, DefaultClock>();
    let (vr_tx, vr_rx) = chan::<LiteR<32>, DefaultClock>();
    let mut vwords: HashMap<u32, u32> = HashMap::new();
    let mut board = TestBoard {
        cpu: Hart::with(text),
        cpu1: Hart::with(&vreteno32::park::text()),
        rom: Rom::with(text),
        dmem: Dmem::with(data),
        ..Default::default()
    };
    // A test may have the exclusive monitor fail every other exclusive
    // write (issue 1474).
    if ALTERNATE.with(|a| a.get()) {
        board.exmon.alternate = txhdl::comp::Reg::new(Bit::One);
    }
    let (xfails, htimeouts) = (board.exmon.fails, board.arb.htimeouts);
    let ddr3 = &board.ddr3.pins;
    let (p_cur, p_beats, p_sent) = (ddr3.cur, ddr3.beats, ddr3.sent);
    let (p_bowe, p_rowe) = (ddr3.bowe, ddr3.rowe);
    let mut owed_at_reset = None;
    let mut first_after_reset = None;
    let (r_tile, r_tiles) = (board.raster.tile, board.raster.tiles);
    let core = &board.cpu.core;
    // What is in the writeback stage, and what holds it there.
    let (wb_valid, wb_pc, wb_ir) = (core.wb_valid, core.wb_pc, core.wb_ir);
    let (dev_wait, scx_wait) = (core.dev_wait, core.scx_wait);
    let (amo_ph, f_wait, p_wait, ic_st) =
        (core.amo_ph, core.f_wait, core.p_wait, core.ic_st);
    let (mut amo_rereads, mut amo_shared) = (0u32, false);
    // The board's plain lines, one signal per group as the board takes
    // them, and each line's end under the name the run below uses
    // (issue 1594).
    let (sys_o, sys) = signal::<SysIn, DefaultClock>();
    let (sys_out_o, sys_out) = signal::<SysOut, DefaultClock>();
    let (ans_o, ans) = signal::<JtagAnswers, DefaultClock>();
    let sin = sys_o.split();
    let sout = sys_out.split();
    let jans = ans.split();
    let rst_o = sin.rst;
    let irq_o = sin.irq;
    let rx_o = sin.rx;
    let halt = sout.halt;
    let tx = sout.tx;
    // The Ethernet port, as the board sees it: the frames the remote
    // peripheral sends and the frames that answer them. There is no
    // MAC in these runs, so a byte goes out a cycle and the program
    // below reads them as they arrive.
    let (net_out_tx, net_out_rx) = chan::<EthByte, DefaultClock>();
    let (net_in_tx, net_in_rx) = chan::<EthByte, DefaultClock>();
    // The third slot of the page at `0x3000` is tied off: nothing in
    // these runs writes to `0x3200`, and a run that did would wait on
    // an answer that never comes, which is what the board top's own
    // tie-off does as well.
    // The JTAG master's pins, with no master on them: every valid low
    // and nothing else read.
    let lo = || signal::<Bit, DefaultClock>().1;
    let (awaddr_o, awaddr) = signal::<U<32>, DefaultClock>();
    let (awvalid_o, awvalid) = signal::<Bit, DefaultClock>();
    let (wdata_o, wdata) = signal::<U<32>, DefaultClock>();
    let (wvalid_o, wvalid) = signal::<Bit, DefaultClock>();
    let (bready_o, bready) = signal::<Bit, DefaultClock>();
    let (araddr_o, araddr) = signal::<U<32>, DefaultClock>();
    let (arvalid_o, arvalid) = signal::<Bit, DefaultClock>();
    let (rready_o, rready) = signal::<Bit, DefaultClock>();
    let awready = jans.jtag_awready;
    let wready = jans.jtag_wready;
    let bvalid = jans.jtag_bvalid;
    let arready = jans.jtag_arready;
    let rdata = jans.jtag_rdata;
    let rvalid = jans.jtag_rvalid;
    // A word wide and incrementing, as the master sends: a single beat
    // with identifier zero, unless a burst of the plan says otherwise.
    let (awid_o, awid) = signal::<U<1>, DefaultClock>();
    let (awlen_o, awlen) = signal::<U<8>, DefaultClock>();
    let (awsize_o, awsize) = signal::<U<3>, DefaultClock>();
    let (awburst_o, awburst) = signal::<U<2>, DefaultClock>();
    let (wstrb_o, wstrb) = signal::<U<4>, DefaultClock>();
    let (wlast_o, wlast) = signal::<Bit, DefaultClock>();
    let (arid_o, arid) = signal::<U<1>, DefaultClock>();
    let (arlen_o, arlen) = signal::<U<8>, DefaultClock>();
    let (arsize_o, arsize) = signal::<U<3>, DefaultClock>();
    let (arburst_o, arburst) = signal::<U<2>, DefaultClock>();
    let bid = jans.jtag_bid;
    let bresp = jans.jtag_bresp;
    let rid = jans.jtag_rid;
    let rresp = jans.jtag_rresp;
    let rlast = jans.jtag_rlast;
    awsize_o.set(U::from(2u8));
    awburst_o.set(U::from(1u8));
    wstrb_o.set(U::from(0xfu8));
    arsize_o.set(U::from(2u8));
    arburst_o.set(U::from(1u8));
    let jtag = Jtag {
        awaddr: awaddr_o,
        awvalid: awvalid_o,
        wdata: wdata_o,
        wvalid: wvalid_o,
        bready: bready_o,
        araddr: araddr_o,
        arvalid: arvalid_o,
        rready: rready_o,
        awid: awid_o,
        awlen: awlen_o,
        wlast: wlast_o,
        arid: arid_o,
        arlen: arlen_o,
        awready,
        wready,
        bvalid,
        bid,
        bresp,
        arready,
        rdata,
        rvalid,
        rid,
        rresp,
        rlast,
    };
    jtag.awlen.set(U::from(0u8));
    jtag.arlen.set(U::from(0u8));
    jtag.wlast.set(Bit::One);
    jtag.awid.set(U::from(0u8));
    jtag.arid.set(U::from(0u8));
    // The configuration flash, as the board has it: the chip's identity,
    // and the start of a bitstream, whose sync word is 32 bytes in.
    let fl_miso_o = sin.fl_miso;
    let fl_cs_n = sout.fl_cs_n;
    let fl_mosi = sout.fl_mosi;
    let fl_cclk = sout.fl_cclk;
    let mut head = vec![0xffu8; 16];
    head.extend([0x00, 0x00, 0x00, 0xbb, 0x11, 0x22, 0x00, 0x44]);
    head.extend([0xff; 8]);
    head.extend([0xaa, 0x99, 0x55, 0x66]);
    head.resize(256, 0xff);
    let mut chip = FlashDevice::new(head, [0x20, 0xba, 0x18], false, false);
    // The Ethernet PHY's management interface, with the model PHY the
    // caller gives in `net`: `board_phy()` unless a test wants another.
    let phy_mdio_in_o = sin.phy_mdio_in;
    let phy_mdc = sout.phy_mdc;
    let phy_out = sout.phy_mdio_out;
    let phy_oe = sout.phy_mdio_oe;
    let mut phy = phy.unwrap_or_else(board_phy);
    phy_mdio_in_o.set(Bit::One);
    // The card in the SD slot, on the host's lines; a line nobody
    // drives reads high through its pull-up.
    let sd_cmd_in_o = sin.sd_cmd_in;
    let sd_dat_in_o = sin.sd_dat_in;
    let sd_clk = sout.sd_clk;
    let sd_cmd_out = sout.sd_cmd_out;
    let sd_cmd_oe = sout.sd_cmd_oe;
    let sd_dat_out = sout.sd_dat_out;
    let sd_dat_oe = sout.sd_dat_oe;
    let mut card = card.unwrap_or_default();
    sd_cmd_in_o.set(Bit::One);
    sd_dat_in_o.set(U::<4>::from(0xfu8));
    let board = board.run(
        BoardIn {
            // The board's clock and the controller's reset stay low, and
            // there is no MAC here: the frames come straight into the port.
            sys,
            bscan: signal::<Bscan, Tck>().1,
            vb: vb_rx,
            vr: vr_rx,
            net_rx: net_in_rx,
            scan_req,
            host_aw,
            host_ar,
            host_w,
            wide_ar,
            jtag: AxiHostPins {
                awid,
                awaddr,
                awlen,
                awsize,
                awburst,
                awlock: lo(),
                awcache: signal::<U<4>, DefaultClock>().1,
                awprot: signal::<U<3>, DefaultClock>().1,
                awvalid,
                wdata,
                wstrb,
                wlast,
                wvalid,
                bready,
                arid,
                araddr,
                arlen,
                arsize,
                arburst,
                arlock: lo(),
                arcache: signal::<U<4>, DefaultClock>().1,
                arprot: signal::<U<3>, DefaultClock>().1,
                arvalid,
                rready,
            },
        },
        BoardOut {
            sys_out: sys_out_o,
            mem_pins: signal::<Ddr3Pins, DefaultClock>().0,
            jtag_ans: ans_o,
            dq: pad::<U<32>, DefaultClock>(),
            dqs: pad::<U<4>, DefaultClock>(),
            dqs_n: pad::<U<4>, DefaultClock>(),
            vaw: vaw_tx,
            var: var_tx,
            vw: vw_tx,
            net_tx: net_out_tx,
            bscan_tdo: signal::<Bit, Tck>().0,
            // A scanout runs only when the run asks for one.
            scan_words,
            host_b,
            host_r,
            wide_r,
        },
    );
    let mut sim = Running::new(join2(
        board,
        pair.run(
            (pair_inp, col, vis, line, row, frame, base, clear, show, two),
            (
                pix_o,
                pair_req,
                starved_o,
                stuck_o,
                stuck_at_o,
                worst_o,
                lates_o,
                late_rows_o,
                late_frames_o,
                margin_o,
            ),
        ),
    ));
    rst_o.set(Bit::One);
    sim.cycle();
    rst_o.set(Bit::Zero);
    irq_o.set(Bit::Zero);
    rx_o.set(Bit::One);
    let mut said_at: Vec<u64> = Vec::new();
    // What the core said before a reload's terminal took over.
    let mut said_before = String::new();
    let mut term = if blocks.is_empty() {
        Terminal::new(reply)
    } else {
        Terminal::paced(reply, blocks)
    };
    let mut halted_at = None;
    let mut typed_was = 0;
    let mut typed_at = 0;
    let mut ran_for = 0;
    // The program at the other end of the Ethernet port, and what it
    // has been told to remember.
    let mut frame: Vec<u8> = Vec::new();
    let mut reply: Vec<EthByte> = Vec::new();
    // Frames put on the wire from the start, before anything is asked
    // of the program at the other end. They leave a byte a cycle, as
    // the answers do.
    for f in inject {
        for (i, b) in f.iter().enumerate() {
            reply.push(EthByte {
                data: U::from(*b),
                last: Bit::from_bool(i + 1 == f.len()),
            });
        }
    }
    let mut words: HashMap<u32, u32> = HashMap::new();
    let mut sent: Vec<Vec<u8>> = Vec::new();
    // The crossing's FIFOs.
    let mut req_cdc: VecDeque<U<32>> = VecDeque::new();
    let mut words_cdc: VecDeque<U<32>> = VecDeque::new();
    let mut master = Master::default();
    // When the reset began: the first cycle from the one asked for at
    // which a scanout's words are in the crossing, so that it lands
    // with a line on its way, as it can on the board.
    let mut reset_from: Option<u64> = None;
    for cycle in 0..limit {
        if let Some((from, cycles)) = reset_at {
            let words = scan.is_none() || words_cdc.len() >= 64;
            if reset_from.is_none() && cycle >= from && words {
                reset_from = Some(cycle);
                owed_at_reset = Some((
                    if p_cur.get().to_bool() {
                        (p_beats.get().raw() - p_sent.get().raw()) as u32
                    } else {
                        0
                    },
                    p_bowe.get().raw() as u32,
                    p_rowe.get().raw() as u32,
                ));
                set_reset(true);
                rst_o.set(Bit::One);
            }
            let retires = wb_valid.get().to_bool()
                && !dev_wait.get().to_bool()
                && !scx_wait.get().to_bool()
                && amo_ph.get().raw() == 0;
            if reset_from.is_some_and(|f| cycle >= f + cycles)
                && first_after_reset.is_none()
                && retires
            {
                first_after_reset =
                    Some((wb_pc.get().raw() as u32, wb_ir.get().raw() as u32));
            }
            if reset_from.map(|f| f + cycles) == Some(cycle) {
                set_reset(false);
                rst_o.set(Bit::Zero);
                if let Some((r, b)) = reload {
                    said_before.push_str(&term.said);
                    term = Terminal::paced(r, b);
                }
            }
        }
        if let Some(Op::Irq(high)) = plan.get(master.at) {
            irq_o.set(Bit::from_bool(*high));
            master.next();
        }
        master.drive(plan, &jtag);
        device(
            &net_out_rx,
            &net_in_tx,
            &mut frame,
            &mut reply,
            &mut words,
            &mut sent,
            serve,
        );
        // The read again and every other read of the core's: a fetch
        // sets f_wait, a fill puts ic_st at 2, a walk sets p_wait.
        let was = (
            amo_ph.get().raw(),
            f_wait.get().to_bool(),
            p_wait.get().to_bool(),
            ic_st.get().raw(),
        );
        sim.cycle();
        if (was.0 == 4 || was.0 == 5)
            && ((!was.1 && f_wait.get().to_bool())
                || (!was.2 && p_wait.get().to_bool())
                || (was.3 != 2 && ic_st.get().raw() == 2))
        {
            amo_shared = true;
        }
        if was.0 != 4 && amo_ph.get().raw() == 4 {
            amo_rereads += 1;
        }
        master.observe(plan, &jtag);
        chip.step(
            fl_cs_n.get().to_bool(),
            fl_cclk.get().to_bool(),
            fl_mosi.get().to_bool(),
        );
        fl_miso_o.set(Bit::from_bool(chip.miso()));
        // The management line reads what the board drives, else what
        // the PHY drives, else one through the pull-up.
        let (oe, out) = (phy_oe.get().to_bool(), phy_out.get().to_bool());
        let line =
            |p: &MdioPhy| if oe { out } else { p.drives().unwrap_or(true) };
        let seen = line(&phy);
        phy.step(phy_mdc.get().to_bool(), seen);
        phy_mdio_in_o.set(Bit::from_bool(line(&phy)));
        // The SD lines: whoever drives each, else high.
        let (host_cmd, host_dat) =
            (sd_cmd_oe.get().to_bool(), sd_dat_oe.get().to_bool());
        let (cmd, dat) =
            (sd_cmd_out.get().to_bool(), sd_dat_out.get().raw() as u8);
        card.step(sd_clk.get().to_bool(), host_cmd, cmd, host_dat, dat);
        sd_cmd_in_o.set(Bit::from_bool(if host_cmd {
            cmd
        } else {
            card.cmd_out()
        }));
        sd_dat_in_o.set(U::<4>::from(if host_dat {
            dat
        } else {
            card.dat_out()
        }));
        term.see(tx.get().to_bool());
        while said_at.len() < said_before.len() + term.said.len() {
            said_at.push(cycle);
        }
        rx_o.set(Bit::from_bool(term.level()));
        ran_for = cycle;
        if term.typed() != typed_was {
            typed_was = term.typed();
            typed_at = cycle;
        }
        if video {
            // The video slot as the flagship has it, as far as a
            // program needs: a write kept, a read of it given back, and
            // the video peripheral's status, at offset zero, blanking
            // 400 cycles in every 4000.
            if vaw_rx.peek().is_some()
                && vw_rx.peek().is_some()
                && vb_tx.ready().to_bool()
            {
                let aw = vaw_rx.recv_if(true).unwrap();
                let w = vw_rx.recv_if(true).unwrap();
                vwords.insert(aw.addr.raw() as u32 & 0xff, w.data.raw() as u32);
                vb_tx.send(LiteB { resp: Resp::Okay });
            }
            if var_rx.peek().is_some() && vr_tx.ready().to_bool() {
                let ar = var_rx.recv_if(true).unwrap();
                let at = ar.addr.raw() as u32 & 0xff;
                let data = if at == 0 {
                    (cycle % 4000 < 400) as u32
                } else {
                    vwords.get(&at).copied().unwrap_or(0)
                };
                vr_tx.send(LiteR {
                    data: U::from(data),
                    resp: Resp::Okay,
                });
            }
        }
        if let Some(s) = &scan {
            if starved.get().to_bool() && scan_log.starved.is_none() {
                scan_log.starved = Some(cycle);
            }
            scan_log.worst = worst.get().raw() as u32;
            scan_log.lates = lates.get().raw() as u32;
            scan_log.pair_late_rows = late_rows.get().raw() as u32;
            scan_log.pair_late_frames = late_frames.get().raw() as u32;
            scan_log.margin = margin.get().raw() as u16 as i16;
            if stuck.get().to_bool() && scan_log.stuck.is_none() {
                scan_log.stuck = Some((cycle, stuck_at.get().raw() as u32));
            }
            // The base and the bit that shows it are the video
            // peripheral's registers, which a reset clears and a program
            // writes again, a frame after the reset here (issue 1317).
            let shown_again = reset_from
                .zip(reset_at)
                .map(|(f, (_, n))| f + n + 6 * SCAN_LINE);
            if cycle == s.show_at {
                scan_log.razboj_tile[0] =
                    (r_tile.get().raw() as u32, r_tiles.get().raw() as u32);
            }
            let now = (r_tile.get().raw() as u32, r_tiles.get().raw() as u32);
            if now.0 != scan_log.razboj_tile[1].0 {
                let first = scan_log.razboj_span.map_or(cycle, |s| s.0);
                scan_log.razboj_span = Some((first, cycle));
            }
            scan_log.razboj_tile[1] = now;
            if cycle == s.show_at || Some(cycle) == shown_again {
                base_o.set(U::<32>::from(s.base));
                given = s.base;
                show_o.set(Bit::One);
            }
            if reset_from == Some(cycle) {
                base_o.set(U::<32>::from(0u32));
                show_o.set(Bit::Zero);
            }
            // The pair's requests to the board, and the board's words
            // to the pair, through the flagship's crossing: `chan_cdc`'s
            // FIFOs, of 4 requests and `SCAN_CDC_WORDS` words, which
            // nothing resets (issue 1317). A line has come, for the log,
            // when its last word is in the crossing, as the board sent
            // it. In a stall no word leaves the board.
            if req_cdc.len() < 4 {
                if let Some(at) = pair_req_rx.recv_if(true) {
                    req_cdc.push_back(at);
                }
            }
            let stalled = s.stall.is_some_and(|(line, n)| {
                scan_log
                    .lines
                    .get(line)
                    .is_some_and(|l| cycle >= l.1 && cycle < l.1 + n)
            });
            if words_cdc.len() < SCAN_CDC_WORDS && !stalled {
                if let Some(w) = scan_words_rx.recv_if(true) {
                    words_cdc.push_back(w);
                    scan_words_in += 1;
                    if scan_words_in.is_multiple_of(640) {
                        if let Some(l) = scan_log.lines.get_mut(scan_got) {
                            l.2 = Some(cycle);
                        }
                        scan_got += 1;
                    }
                }
            }
            if scan_req_tx.ready().to_bool() {
                if let Some(at) = req_cdc.pop_front() {
                    scan_req_tx.send(at);
                    scan_log.lines.push((at.raw() as u32, cycle, None));
                }
            }
            // A pixel in four cycles: the pair takes a word, the raster
            // moves on a column, and the pixel it showed is counted.
            // Whatever the phase, one edge of the pixel clock falls in
            // each four cycles, so the pair sees each column once.
            if cycle % 4 == 0 {
                if pair_inp_tx.ready().to_bool() {
                    if let Some(w) = words_cdc.pop_front() {
                        pair_inp_tx.send(w);
                    }
                }
                // The pixel on show is the pair's for the column two
                // before this one: a pixel to name the column, and one
                // for the pair's register.
                let shown = (hc + SCAN_COLS - 2) % SCAN_COLS;
                let shown_vc = if hc < 2 {
                    (vc + SCAN_ROWS - 1) % SCAN_ROWS
                } else {
                    vc
                };
                if shown == 0 && shown_vc < SCAN_VIS_ROWS && cycle > s.show_at {
                    scan_log.firsts.push((
                        cycle,
                        shown_vc,
                        pix.get().raw() as u32,
                        taken,
                    ));
                }
                if shown < SCAN_VIS_COLS
                    && shown_vc < SCAN_VIS_ROWS
                    && pix.get().raw() as u32 == txhdl_parts::scanout::LATE
                {
                    let row_at = cycle - 4 * u64::from(shown);
                    match scan_log.late_rows.last_mut() {
                        Some(r) if r.0 == row_at => r.2 += 1,
                        _ => scan_log.late_rows.push((row_at, shown, 1)),
                    }
                }
                let h_last = hc == SCAN_COLS - 1;
                col_o.set(U::<10>::from(hc & 0x3ff));
                vis_o.set(Bit::from_bool(
                    hc < SCAN_VIS_COLS && vc < SCAN_VIS_ROWS,
                ));
                line_o.set(Bit::from_bool(hc == 0));
                row_o.set(U::<12>::from(vc));
                frame_o.set(Bit::from_bool(hc == 0 && vc == SCAN_VIS_ROWS));
                if hc == 0 && vc == SCAN_VIS_ROWS {
                    taken = given;
                }
                // A flip in the middle of the frame, taken at the next
                // vertical sync.
                if let Some(other) = s.flip {
                    if hc == 0 && vc == 1 && cycle > s.show_at {
                        given = if given == s.base { other } else { s.base };
                        base_o.set(U::<32>::from(given));
                    }
                }
                if h_last {
                    vc = (vc + 1) % SCAN_ROWS;
                }
                hc = if h_last { 0 } else { hc + 1 };
            }
        }
        let mut host_idle = true;
        if let Some(p) = &host {
            let addr = |k: usize| Addr::<32, 2> {
                id: U::<2>::from(k as u8),
                addr: U::<32>::from(p.addr + (4 * p.words * k) as u32),
                len: U::<8>::from((p.words - 1) as u8),
                size: U::<3>::from(2u8),
                burst: BurstKind::Incr,
                ..Default::default()
            };
            if cycle >= p.at
                && host_aws < p.bursts
                && host_aw_tx.ready().to_bool()
            {
                host_aw_tx.send(addr(host_aws));
                host_aws += 1;
            }
            // A burst's beats follow its address phase, in its order.
            if host_burst < host_aws && host_w_tx.ready().to_bool() {
                host_w_tx.send(W {
                    data: U::<32>::from(host_word(host_burst, host_beat)),
                    strb: U::<4>::from(0xfu8),
                    last: Bit::from_bool(host_beat + 1 == p.words),
                });
                host_beat += 1;
                if host_beat == p.words {
                    (host_burst, host_beat) = (host_burst + 1, 0);
                }
            }
            // An answer counts only once its burst's address was given.
            if host_log.wrote.len() < host_aws {
                if let Some(b) = host_b_rx.recv_if(true) {
                    host_log.wrote.push((cycle, b.id.raw() as u8, b.resp));
                }
            }
            let written = host_log.wrote.len() == p.bursts;
            if p.read
                && written
                && host_ars < p.bursts
                && host_ar_tx.ready().to_bool()
            {
                host_ar_tx.send(addr(host_ars));
                host_ars += 1;
            }
            if host_whole < host_ars {
                if let Some(r) = host_r_rx.recv_if(true) {
                    if host_log.read.is_empty() {
                        host_log.asked_before_first = host_ars;
                    }
                    let last = r.last.to_bool();
                    host_log.read.push((
                        r.id.raw() as u8,
                        r.data.raw() as u32,
                        r.resp,
                        last,
                    ));
                    if last {
                        host_whole += 1;
                        if host_whole == p.bursts {
                            host_log.read_at = Some(cycle);
                        }
                    }
                }
            }
            // One wide read of everything written, once it is all
            // answered: a beat of 32 bytes per eight words (issue 1696).
            if p.wide && written && !wide_asked && wide_ar_tx.ready().to_bool()
            {
                let beats = 4 * p.words * p.bursts / 32;
                wide_ar_tx.send(Addr::<32, 5> {
                    id: U::<5>::from(3u8),
                    addr: U::<32>::from(p.addr),
                    len: U::<8>::from((beats - 1) as u8),
                    size: U::<3>::from(5u8),
                    burst: BurstKind::Incr,
                    ..Default::default()
                });
                wide_asked = true;
            }
            if let Some(r) = wide_r_rx.recv_if(true) {
                let last = r.last.to_bool();
                host_log.wide.push((cycle, r.data.limbs(), last));
                if last {
                    host_log.wide_at = Some(cycle);
                }
            }
            host_idle = written
                && (!p.read || host_whole == p.bursts)
                && (!p.wide || host_log.wide_at.is_some());
        }
        // The cycle the core halted is kept even while the host's plan
        // runs on, so that it is the halt's and not the plan's end.
        if scan.is_none() && halt.get().to_bool() && halted_at.is_none() {
            halted_at = Some(cycle);
        }
        if until_planned {
            if master.at >= plan.len() {
                break;
            }
        } else if scan.is_none() && halted_at.is_some() && host_idle {
            break;
        }
    }
    set_reset(false);
    rst_o.set(Bit::Zero);
    // The port is still sending what its queue holds when the core
    // halts (issue 1011): up to eight bytes and the one going out, each
    // a frame of ten bits of four cycles, and a cycle between frames;
    // ten frames and a margin cover it.
    for _ in 0..(10 * 10 * 4 + 64) {
        sim.cycle();
        term.see(tx.get().to_bool());
    }
    Ran {
        said: format!("{said_before}{}", term.said),
        said_at,
        typed: term.typed(),
        typed_at,
        ran_for,
        halted_at,
        sent,
        got: master.got,
        steps: master.at,
        bursts: master.bursts,
        reset_from,
        first_after_reset,
        owed_at_reset,
        xfails: xfails.get().raw() as u32,
        htimeouts: htimeouts.get().raw() as u32,
        amo_rereads,
        amo_shared,
        flash: chip.commands.clone(),
        flash_short: chip.partial,
        phy_frames: phy.frames.clone(),
        phy_page: phy.regs[31],
        card,
        scan: scan_log,
        host: host_log,
    }
}

/// The scanout after a reset (issue 1178). The flagship's scanout
/// comes out of every reset with no base, and a program gives it one
/// some time later, as `scanprobe` and `scanat` do. Once it has one, its
/// lines must come back from that base, whatever it did before.
#[test]
fn the_scanout_shows_a_base_given_after_the_reset() {
    let frame = 6 * SCAN_LINE;
    let net = Net {
        scan: Some(Scan {
            base: 0x4100_1000,
            show_at: 3 * frame,
            ..Scan::default()
        }),
        ..Net::default()
    };
    let ran = run_all(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        6 * frame,
        net,
        &[],
    );
    let lines = &ran.scan.lines;
    // Nothing is asked for before the base: not the boot memory at
    // zero, whose one-beat answer to a line's burst hung the fetch.
    assert!(
        lines.iter().all(|(at, _, _)| *at >= 0x4100_1000),
        "asked for {:x?}",
        lines.iter().take(8).collect::<Vec<_>>()
    );
    let shown = lines
        .iter()
        .filter(|(at, _, got)| *at >= 0x4100_1000 && got.is_some())
        .count();
    assert!(
        shown >= 3,
        "{shown} lines of the base came back; asked for {:x?}",
        lines.iter().take(8).collect::<Vec<_>>()
    );
    // Lines that come, if late, are never stuck (issue 1197).
    assert_eq!(ran.scan.stuck, None, "a scanout that keeps going");
}

/// The base and the show given together after a reset, at every point
/// of a frame (issue 1317): the first line asked for is the base's, and
/// nothing below it is asked for. On the board, a show written after a
/// frame's vertical sync but before its last row began asked the first
/// line from the base the pair had taken at the sync, which a reset
/// leaves at zero, and the fetch stuck at row 3 of zero, `0x3000`.
#[test]
fn the_first_line_is_the_bases_wherever_in_the_frame_it_is_shown() {
    let frame = 6 * SCAN_LINE;
    // Every other half line of a frame: the board's failure was at
    // eight, between the sync and the last row.
    for k in (0..12).step_by(2) {
        let show_at = 3 * frame + k * SCAN_LINE / 2;
        let net = Net {
            scan: Some(Scan {
                base: 0x4100_1000,
                show_at,
                ..Scan::default()
            }),
            ..Net::default()
        };
        let ran = run_all(
            hello_program::TEXT,
            hello_program::DATA,
            b"",
            &[],
            show_at + 2 * frame,
            net,
            &[],
        );
        let lines = &ran.scan.lines;
        assert!(
            lines.iter().all(|(at, _, _)| *at >= 0x4100_1000),
            "shown at {show_at} ({k} half lines into a frame): asked for {:x?}",
            lines.iter().take(8).collect::<Vec<_>>()
        );
        assert_eq!(ran.scan.stuck, None, "shown at {show_at}");
    }
}

/// A base outside the frame's memory (issue 1382): on the board a base
/// gone wrong sent a line's burst of 64 beats into the serial port's
/// page, `0x3000`, and the core's prints through the same path stopped
/// mid-line. The pair asks for no line outside the memory, says `stuck`
/// at the base, and the core's greeting comes out whole.
#[test]
fn a_base_outside_the_memory_is_never_fetched() {
    let frame = 6 * SCAN_LINE;
    let net = Net {
        scan: Some(Scan {
            base: 0x3000,
            show_at: frame,
            ..Scan::default()
        }),
        ..Net::default()
    };
    let ran = run_all(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        6 * frame,
        net,
        &[],
    );
    assert!(
        ran.scan.lines.is_empty(),
        "asked for {:x?}",
        ran.scan.lines.iter().take(8).collect::<Vec<_>>()
    );
    let (_, at) = ran.scan.stuck.expect("stuck, at the base");
    assert_eq!(at, 0x3000);
    assert_eq!(ran.said, "hello from rust\n", "the core still prints");
}

/// The configuration flash on the board (issue 312): the core reads the
/// chip's identity over the master, sends write enable, which the pins
/// refuse, so the chip's latch reads clear, and finds the bitstream's
/// sync word through the window. The chip is the model; the same
/// program on the board reads the real one.
#[test]
fn the_configuration_flash_answers_on_the_board() {
    let ran = run(flashid_program::TEXT, flashid_program::DATA, b"", 40000);
    assert_eq!(
        ran.said,
        "flash id 0020ba18\nflash wel 0\nflash sync at 32\n"
    );
    // The chip took the identity, the status read and nine window
    // reads, up to the word the sync is in; write enable was let go of
    // on its seventh bit, and never reached it.
    let mut want = vec![0x9f, 0x05];
    want.extend([0x0b; 9]);
    assert_eq!(ran.flash, want);
    assert_eq!(ran.flash_short, 1, "write enable, cut short");
    assert!(ran.halted_at.is_some(), "and halted");
}

/// A load from a hole in the board's map, refused by the router, as
/// the HAL's fault report says it (#1214): a load access fault, cause
/// 5, at an instruction in the boot memory, with the address in
/// `mtval` and in `a0`, where the program put it.
#[test]
fn a_refused_load_says_where_it_was_and_what_it_read() {
    let ran = run(faultsay_program::TEXT, faultsay_program::DATA, b"", 20000);
    let line = ran
        .said
        .strip_prefix("fault say\n")
        .unwrap_or_else(|| panic!("the greeting first: {:?}", ran.said));
    let words: Vec<&str> = line.trim_end().split(' ').collect();
    assert_eq!(words.len(), 10, "one line of five fields: {line:?}");
    let field = |name: &str| {
        let at = words.iter().position(|w| *w == name).unwrap();
        u32::from_str_radix(words[at + 1], 16).unwrap()
    };
    assert_eq!(field("trap"), 5, "a load access fault");
    assert!(field("at") < 0x1000, "at an instruction in the boot memory");
    assert_eq!(field("mtval"), 0x3000_0000, "the address refused");
    assert_eq!(field("a0"), 0x3000_0000, "a0 as the load had it");
    assert!(ran.halted_at.is_some(), "and halted, not resumed");
    assert!(!ran.said.contains("not refused"));
}

/// The registers of the model PHY on the board's management line: the
/// JL2121's, page 0, as `phyregs` read them from the board on October
/// 3, 2026, the second of two runs (#864). The first differed only in
/// two bits that clause 22 clears on a read: link status in register 1
/// and page received in register 6.
fn phy_regs() -> [u16; 32] {
    [
        0x1140, 0x796d, 0x937c, 0x4032, 0x01e1, 0xcde1, 0x000d, 0x2001, 0x0000,
        0x0200, 0x3800, 0x0000, 0x0000, 0x0000, 0x0000, 0x2000, 0x0040, 0x0000,
        0x0000, 0x0000, 0x4080, 0x7c12, 0x489b, 0x2800, 0x8000, 0x0000, 0x0000,
        0x002f, 0x0000, 0x1208, 0x8000, 0x0000,
    ]
}

/// The model PHY on the board's management line: page 0 is what the
/// JL2121 answered with on the board (`phy_regs`), and it pages its
/// vendor registers by register 31 as JLSemi's do. Register 17 of page
/// 3336, where JLSemi's driver keeps the RGMII delay bits, holds
/// `0200`: the receive delay set and the transmit delay clear. That word
/// is the model's own, chosen so the two bits read differently; the
/// JL2121's is what the board run of `phydelay` will say (#869).
fn board_phy() -> MdioPhy {
    let mut phy = MdioPhy::new(0, phy_regs());
    phy.pages.insert((3336, 17), 0x0200);
    phy
}

/// A run with `phy` on the management line in place of `board_phy()`.
fn run_phy(text: &[u32], data: &[u8], limit: u64, phy: MdioPhy) -> Ran {
    let net = Net {
        phy: Some(phy),
        ..Net::default()
    };
    run_all(text, data, b"", &[], limit, net, &[])
}

/// The Ethernet PHY's management registers on the board (issue 864):
/// the core finds the PHY at the first address whose register 2 is
/// not all ones and prints its 32 registers, four to a line, and then
/// register 1 again, whose link bit latches low (#1897). The PHY
/// is the model, holding what the JL2121 answered on the board, so the
/// run prints what the board printed. The program only reads: every
/// frame the PHY took is a read.
#[test]
fn the_phy_registers_read_on_the_board() {
    let ran = run(phyregs_program::TEXT, phyregs_program::DATA, b"", 200_000);
    let regs = phy_regs();
    let mut want = String::from("phy at 0\n");
    for row in 0..8 {
        want += &format!("r{:02}", row * 4);
        for w in &regs[row * 4..row * 4 + 4] {
            want += &format!(" {w:04x}");
        }
        want.push('\n');
    }
    // Register 1 again, for its link bit as it is now (#1897).
    want += &format!("r01 again {:04x}\n", regs[1]);
    assert_eq!(ran.said, want);
    // Address 0's identifier, which answers, then the 32 registers in
    // order and register 1 again; no write.
    let mut frames = vec![(0, 2, None)];
    frames.extend((0..32).map(|r| (0, r, None)));
    frames.push((0, 1, None));
    assert_eq!(ran.phy_frames, frames);
    assert!(ran.halted_at.is_some(), "and halted");
}

/// The RGMII delay bits on the board (issue 869): the core finds the
/// PHY, reads the page select, selects page 3336, reads register 17,
/// writes the page it found back, and reads the page select again. The
/// frames are exactly those, read, write, read, write, read, after the
/// scan, and the page select is left as it was found.
#[test]
fn the_phy_delay_bits_read_through_the_page() {
    let ran = run_phy(
        phydelay_program::TEXT,
        phydelay_program::DATA,
        60_000,
        board_phy(),
    );
    assert_eq!(
        ran.said,
        "phy at 0\npage was 0000\np3336 r17 0200\ntx delay 0\nrx delay 1\n\
         page now 0000\n"
    );
    assert_eq!(
        ran.phy_frames,
        vec![
            (0, 2, None),
            (0, 31, None),
            (0, 31, Some(3336)),
            (0, 17, None),
            (0, 31, Some(0)),
            (0, 31, None),
        ]
    );
    assert_eq!(ran.phy_page, 0, "the page select restored");
    assert!(ran.halted_at.is_some(), "and halted");
}

/// A page select that reads all ones, which is a line nobody drove: the
/// program says so and writes nothing.
#[test]
fn a_failed_page_read_writes_nothing() {
    let mut phy = board_phy();
    phy.regs[31] = 0xffff;
    let ran =
        run_phy(phydelay_program::TEXT, phydelay_program::DATA, 60_000, phy);
    assert_eq!(ran.said, "phy at 0\npage read failed, nothing written\n");
    assert_eq!(ran.phy_frames, vec![(0, 2, None), (0, 31, None)]);
    assert!(ran.phy_frames.iter().all(|f| f.2.is_none()), "no write");
    assert!(ran.halted_at.is_some(), "and halted");
}

/// The card in the SD slot on the board (issue 153): the core brings
/// it up at 400 kHz, asking with HCS set, prints its identity and
/// address, and reads block 0 on one line and again on four. The card
/// is the model, high capacity, its block 0 ending in the boot
/// signature, and after the run it holds what it held before: the
/// program writes nothing.
#[test]
fn the_sd_card_is_read_on_the_board() {
    let mut card = SdCard::default();
    card.blocks[510] = 0x55;
    card.blocks[511] = 0xaa;
    let before = card.blocks.clone();
    let word = |c: &[u8]| u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
    let cid: Vec<String> = card
        .cid
        .chunks(4)
        .map(|c| format!("{:08x}", word(c)))
        .collect();
    let mut want = format!(
        "cmd8 000001aa\nocr c0ff8000 sdhc\ncid {}\nrca {:08x}\nblk0\n",
        cid.join(" "),
        card.rca
    );
    for line in before[..512].chunks(16) {
        for b in line {
            want += &format!("{b:02x}");
        }
        want.push('\n');
    }
    want += "wide same\nboot 55aa\ndma same\n";
    let net = Net {
        card: Some(card),
        ..Net::default()
    };
    let ran = run_all(
        sdprobe_program::TEXT,
        sdprobe_program::DATA,
        b"",
        &[],
        1_000_000,
        net,
        &[],
    );
    assert_eq!(ran.said, want);
    assert_eq!(ran.card.blocks, before, "the card holds what it held");
    assert_eq!(ran.card.bad_commands, 0, "every command's CRC was right");
    assert!(ran.halted_at.is_some(), "and halted");
}

#[test]
fn the_greeting_runs_on_the_board() {
    let ran = run(hello_program::TEXT, hello_program::DATA, b"", 8000);
    assert_eq!(ran.said, "hello from rust\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
}

#[test]
fn the_memory_test_runs_on_the_board() {
    let ran = run(ddr3_program::TEXT, ddr3_program::DATA, b"", 40000);
    assert_eq!(ran.said, "ddr3 ok\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
}

/// A frame arrives on the wire, and the Ethernet port's engines store
/// it in DDR3 without the core touching a byte of it. The core then
/// reads it back out of memory as the Zephyr driver will, and says what
/// it read (issue 151).
///
/// The bytes the core says are the only evidence this test takes, and
/// they come out of the real memory through the real bus, so a pass
/// covers the whole receive path: the split by EtherType, the length
/// found again after the crossing, the packing into words, the store
/// engine's bursts through the arbiter, the router and the bridge, and
/// the register block's arrival. That is what the engines' own
/// examples could not show, since each ran against a memory it defined
/// itself.
#[test]
fn a_frame_received_lands_in_memory_and_the_core_reads_it_back() {
    // Not the remote peripheral's type, so the sharing unit sends it to
    // the Ethernet port rather than to the remote peripheral. Twenty one
    // bytes, so the last word holds one real byte and the store engine
    // strobes away the other three, which is a write the memory must
    // honour lane by lane.
    let mut frame: Vec<u8> = (0..21u8).map(|i| 0x40 + i).collect();
    frame[12] = 0x08;
    frame[13] = 0x00;
    let bytes: String = frame.iter().map(|b| format!("{b:02x}")).collect();
    let want = format!("rx {:04x} {bytes}\n", frame.len());
    let frames = [frame];
    let net = Net {
        inject: &frames,
        ..Default::default()
    };
    let ran = run_all(
        ethrx_program::TEXT,
        ethrx_program::DATA,
        b"",
        &[],
        40000,
        net,
        &[],
    );
    assert_eq!(ran.said, want, "what the core read back out of DDR3");
    assert!(ran.halted_at.is_some(), "the core acknowledged and halted");
}

/// A driver too slow for the frames, as Zephyr's is on the board: it
/// copies each frame out of DDR3 inside its interrupt handler, a
/// thousand cycles and more, while full frames arrive every 1514 bytes'
/// time (issue 1313). Eight such frames back to back, each with its
/// number at byte 14 and again at byte 1500, against a driver that
/// polls, reads the slot and the number, spends five thousand loop
/// turns on it, reads the second copy, and acknowledges.
///
/// Every frame must be either announced to the driver, once and intact,
/// or dropped and counted in `rx_errors`; none may land on a slot the
/// driver has not released, and none may vanish unannounced. Before the
/// fix the driver was told of two frames, 0 and 5, and `rx_errors` read
/// zero: the other six were overwritten or never announced.
#[test]
fn frames_beyond_the_slots_are_dropped_and_counted_not_lost() {
    let frames: Vec<Vec<u8>> = (0..8u8)
        .map(|seq| {
            let mut f: Vec<u8> = (0..1514u32).map(|i| i as u8).collect();
            f[12] = 0x08;
            f[13] = 0x00;
            f[14] = seq;
            f[1500] = seq;
            f
        })
        .collect();
    let net = Net {
        inject: &frames,
        ..Default::default()
    };
    let ran = run_all(&slow_driver(5000), &[], b"", &[], 3_000_000, net, &[]);
    assert!(ran.halted_at.is_some(), "the driver gave up and halted");
    let word = |name: &str| -> u32 {
        let at = ran.said.find(name).expect(name) + name.len() + 1;
        u32::from_str_radix(&ran.said[at..at + 8], 16).expect("hex")
    };
    let (told, errors, torn, seen) =
        (word("told"), word("errors"), word("torn"), word("seen"));
    assert_eq!(
        torn, 0,
        "no frame was overwritten under the driver: {}",
        ran.said
    );
    assert_eq!(
        seen.count_ones(),
        told,
        "no frame was told twice: {}",
        ran.said
    );
    assert_eq!(
        told + errors,
        8,
        "every frame told or counted: {}",
        ran.said
    );
    assert!(told >= 2, "both slots were used: {}", ran.said);
}

/// The driver of the test above: `delay` loop turns a frame between
/// reading its number and acknowledging it. Says how many frames it was
/// told of, `rx_errors`, how many frames' two numbers disagreed, and the
/// mask of the numbers it saw.
fn slow_driver(delay: u32) -> Vec<u32> {
    use vreteno32::isa::{
        add, addi, andi, beq, bne, halt, jal, lbu, lui, lw, or, sll, slli, sw,
        UART_BASE,
    };
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
    li(&mut a, 10, 0x3400); // the port's registers
    li(&mut a, 9, 0x4100_0000); // the receive slots
    a.emit(addi(11, 0, 0)); // frames told of
    a.emit(addi(15, 0, 0)); // the numbers seen, a bit each
    a.emit(addi(8, 0, 0)); // frames torn
    a.emit(addi(12, 0, 0)); // polls since the last frame
    let top = a.label();
    let idle = a.label();
    a.place(top);
    a.emit(lw(14, 10, 0x10)); // rx_ev_pending
    a.emit(andi(14, 14, 1));
    a.to(idle, |off| beq(14, 0, off));
    a.emit(addi(12, 0, 0));
    a.emit(addi(11, 11, 1));
    a.emit(lw(7, 10, 0)); // rx_slot
    a.emit(slli(7, 7, 11));
    a.emit(add(7, 7, 9)); // x7 = the slot's address
    a.emit(lbu(6, 7, 14)); // x6 = the frame's number
    a.emit(addi(13, 0, 1));
    a.emit(sll(13, 13, 6));
    a.emit(or(15, 15, 13));
    li(&mut a, 13, delay);
    let spin = a.label();
    a.place(spin);
    a.emit(addi(13, 13, -1));
    a.to(spin, |off| bne(13, 0, off));
    a.emit(lbu(5, 7, 1500)); // its second copy, after the copy's time
    let whole = a.label();
    a.to(whole, |off| beq(5, 6, off));
    a.emit(addi(8, 8, 1));
    a.place(whole);
    a.emit(addi(14, 0, 1));
    a.emit(sw(14, 10, 0x10)); // acknowledge
    a.to(top, |off| jal(0, off));
    a.place(idle);
    a.emit(addi(12, 12, 1));
    li(&mut a, 14, 30000);
    a.to(top, |off| bne(12, 14, off));
    a.emit(lw(5, 10, 0x08)); // rx_errors
    say(&mut a, b"told ");
    say_hex(&mut a, 11);
    say(&mut a, b" errors ");
    say_hex(&mut a, 5);
    say(&mut a, b" torn ");
    say_hex(&mut a, 8);
    say(&mut a, b" seen ");
    say_hex(&mut a, 15);
    say(&mut a, b"\n");
    a.emit(halt());
    a.words()
}

/// The core writes two frames into the two transmit slots in DDR3 and
/// sends them back to back, in the Zephyr driver's shape: wait until the
/// port is ready, give it the slot, the length and the start, return.
/// The port's engines fetch each out of memory and put it on the wire
/// without the core (issue 151).
///
/// What left the port is the only evidence taken, compared byte for
/// byte and in order with what the core wrote, so a pass covers the
/// whole sending path: the fetch engine's bursts through the arbiter,
/// the router and the bridge, the word count `FrameOut` works out, its
/// bytes with each frame's last one marked, and the merge onto the wire.
///
/// TWO frames, for two reasons. A byte side that read past a frame's
/// count leaves the extra bytes in front of the next frame, which one
/// frame cannot show. And the second send's wait for ready comes as
/// soon after the first start as it can, with nothing between, which is
/// where a stale ready from a posted start would bite: the driver's own
/// shape copies the next frame between sends and so has more slack than
/// this, so this passing is the tighter case passing.
#[test]
fn two_frames_written_to_memory_leave_the_port_as_written_in_order() {
    let frame = |f: u32, len: u32| -> Vec<u8> {
        (0..len)
            .map(|i| match i {
                12 => 0x08,
                13 => {
                    if f == 0 {
                        0x00
                    } else {
                        0x06
                    }
                }
                _ => (if f == 0 { 0x60 } else { 0x90 } + i) as u8,
            })
            .collect()
    };
    let a = frame(0, 23);
    let b = frame(1, 18);
    let ran = run(ethtx_program::TEXT, ethtx_program::DATA, b"", 40000);
    assert!(
        ran.halted_at.is_some(),
        "both frames went and the core halted"
    );
    assert_eq!(ran.sent.len(), 2, "exactly two frames left the port");
    assert_eq!(ran.sent[0], a, "the first, as the core wrote it");
    assert_eq!(ran.sent[1], b, "then the second, as the core wrote it");
}

/// The entropy source on its slot: the program turns it on, takes four
/// words, and says they came and differed. The rings are the model in
/// this run, so this is the slot, the bridge and the peripheral proven
/// and nothing about randomness (issue 458).
///
/// Then the run of raw samples the program joins from overlapping
/// windows (issue 805): the model's samples are known, so the run must
/// be found in them whole, which says the joining neither repeats a
/// sample nor skips one.
#[test]
fn the_entropy_source_answers_on_the_board() {
    const CYCLES: u64 = 120000;
    let ran = run(trng_program::TEXT, trng_program::DATA, b"", CYCLES);
    assert!(ran.halted_at.is_some(), "and halted: {}", ran.said);
    let mut lines = ran.said.lines();
    assert_eq!(lines.next(), Some("trng ok"), "{}", ran.said);
    // In simulation the loop is steady, so every pair fits at its
    // cycle count, which is exact since issue 807.
    assert_eq!(
        lines.next(),
        Some("rawrun pairs 63 fit 63 moved 0 gap 0 bad 0"),
        "{}",
        ran.said
    );
    assert_eq!(lines.next(), Some("rawrun"), "{}", ran.said);
    let words: Vec<u32> = lines
        .map(|l| u32::from_str_radix(l, 16).expect(l))
        .collect();
    // 64 windows, the first whole and each after it adding samples.
    assert!(words.len() > 2, "{}", ran.said);
    let run: Vec<u8> = words
        .iter()
        .flat_map(|w| (0..32).rev().map(move |i| (w >> i & 1) as u8))
        .collect();
    let stream = model_samples(CYCLES as usize);
    assert!(
        stream.windows(run.len()).any(|w| w == run.as_slice()),
        "the run of {} samples is not a stretch of the model's samples",
        run.len()
    );
}

/// The samples the model rings give, folded as the peripheral folds
/// them, from the seeds on: each ring a shift register stepped once a
/// cycle, its top bit the sample, and the eight XORed. Every ring
/// starts at its seed and steps, as the model now does; it used to be
/// ring 7 alone, when the model kept its rings in a memory that takes
/// one write a step (issues 808 and 809).
fn model_samples(n: usize) -> Vec<u8> {
    use txhdl_parts::trng::SEEDS;
    let mut lfsr = SEEDS;
    (0..n)
        .map(|_| {
            let mut bit = 0u8;
            for s in lfsr.iter_mut() {
                bit ^= (*s >> 31) as u8;
                let fb = (*s >> 31) ^ (*s >> 21) ^ (*s >> 1) ^ *s;
                *s = (*s << 1) | (fb & 1);
            }
            bit
        })
        .collect()
}

/// The terminal types four bytes, and the program takes each through
/// the interrupt controller, one interrupt a byte, never polling the
/// serial port for input.
#[test]
fn input_comes_by_interrupt_one_byte_each() {
    let ran = run(irq_program::TEXT, irq_program::DATA, b"ping", 20000);
    assert_eq!(ran.said, "ready\ngot ping in 4 interrupts\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
}

/// A line pasted at the shell (issue 1153): the terminal types
/// forty-eight bytes back to back, the line's full speed, while the
/// program is busy elsewhere, and only then does it read them. Every
/// byte must still be there. With a receive queue of eight, SiFive's
/// depth, all but eight were dropped, which is what typing at Linux's
/// shell on the board did.
#[test]
fn a_line_typed_back_to_back_waits_whole_in_the_receive_queue() {
    use vreteno32::isa::{addi, blt, bne, halt, lui, lw, sw, UART_BASE};
    let line: &[u8] = b"uname -a; cat /proc/cpuinfo; free; ls / # 48 by\n";
    assert_eq!(line.len(), 48);
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12));
    say(&mut a, b"go\n");
    // Busy for longer than the line takes to arrive: forty cycles a
    // byte at this divider, about two thousand for the line.
    a.emit(lui(5, 2)); // x5 = 8192 rounds
    let spin = a.label();
    a.place(spin);
    a.emit(addi(5, 5, -1));
    a.to(spin, |off| bne(5, 0, off));
    // Then every byte waiting, echoed, until `rxdata` says empty.
    let next = a.label();
    let done = a.label();
    a.place(next);
    a.emit(lw(4, 1, 4)); // x4 = rxdata, bit 31 empty
    a.to(done, |off| blt(4, 0, off));
    let wait = a.label();
    a.place(wait);
    a.emit(lw(2, 1, 0));
    a.to(wait, |off| blt(2, 0, off));
    a.emit(sw(4, 1, 0));
    a.to(next, |off| bne(0, 1, off));
    a.place(done);
    a.emit(halt());
    let ran = run(&a.words(), &[], line, 120_000);
    assert!(ran.halted_at.is_some(), "the program halted: {}", ran.said);
    assert_eq!(ran.typed, line.len(), "the terminal typed the line");
    assert_eq!(
        ran.said,
        format!("go\n{}", String::from_utf8_lossy(line)),
        "every byte of the line came back"
    );
}

/// A byte at a time onto the serial port, waiting while it is busy.
/// `x1` holds the page the port is on.
fn say(a: &mut vreteno32::program::Asm, text: &[u8]) {
    use vreteno32::isa::{addi, blt, lw, sw};
    for byte in text {
        // Wait while the port's queue is full, which a load of
        // `txdata` says in its sign bit (issue 1011).
        let wait = a.label();
        a.place(wait);
        a.emit(lw(2, 1, 0)); // x2 = txdata, bit 31 full
        a.to(wait, |off| blt(2, 0, off));
        a.emit(addi(3, 0, *byte as i32));
        a.emit(sw(3, 1, 0)); // the byte goes out
    }
}

/// A program that uses the remote peripheral: it writes a word to
/// `0x3300`, reads it back, and says on the serial port whether what
/// came back is what went out. Everything between the store and the
/// load is a frame leaving the Ethernet port, a program reading it,
/// and a frame coming back.
fn remote_program() -> Vec<u32> {
    use vreteno32::isa::{addi, beq, halt, jal, lui, lw, sw, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    // The serial port and the peripheral are on one page, so one
    // register addresses both.
    a.emit(lui(1, UART_BASE >> 12));
    a.emit(lui(4, 0xdead0));
    a.emit(addi(4, 4, 0x123)); // x4 = 0xdead0123
    a.emit(sw(4, 1, 0x300)); // the peripheral, at 0x3300
    a.emit(lw(5, 1, 0x300)); // and back from it
    let same = a.label();
    let done = a.label();
    a.to(same, |off| beq(5, 4, off));
    say(&mut a, b"remote bad\n");
    a.to(done, |off| jal(0, off));
    a.place(same);
    say(&mut a, b"remote ok\n");
    a.place(done);
    a.emit(halt());
    a.words()
}

/// A program that reads its own first word out of the boot memory over
/// the bus, tries to overwrite it, reads it again, and says whether the
/// memory kept it. The memory refuses the store, and the core raises
/// the store access fault for it (issue 417), so the program has a
/// handler that says so and returns to where the fault was taken.
fn rom_program() -> Vec<u32> {
    use vreteno32::isa::{
        addi, beq, csrrw, halt, jal, lui, lw, mret, sw, CSR_MTVEC, UART_BASE,
    };
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
    let handler = a.label();
    a.abs(handler, |h| addi(7, 0, h as i32)); // x7 = the handler
    a.emit(csrrw(0, CSR_MTVEC, 7));
    a.emit(lui(6, 0)); // x6 = 0, the boot memory
    a.emit(lw(9, 6, 0)); // x9 = the program's first word, in a
                         // register the handler's say leaves alone
    a.emit(lui(4, 0xdead0));
    a.emit(addi(4, 4, 0x123)); // x4 = 0xdead0123
    a.emit(sw(4, 6, 0)); // refused, and answered so
    a.emit(lw(5, 6, 0)); // x5 = the word again
    let kept = a.label();
    let done = a.label();
    a.to(kept, |off| beq(5, 9, off));
    say(&mut a, b"rom changed\n");
    a.to(done, |off| jal(0, off));
    a.place(kept);
    say(&mut a, b"rom kept\n");
    a.place(done);
    a.emit(halt());
    // The store's fault: taken before whichever instruction was next
    // when the answer came back, so the handler returns to it as is.
    a.place(handler);
    say(&mut a, b"refused\n");
    a.emit(mret());
    a.words()
}

/// The boot memory is on the bus at zero: a load reads the program
/// that is there, and a store does not change it. The memory answers
/// the store with a refusal, which the core raises as a store access
/// fault (issue 417), so the program says `refused` from its handler
/// and then that the word is what it was; that the first load returned
/// the program and not zero is checked too, since a hole answers zero
/// as readily.
#[test]
fn the_boot_memory_is_readable_and_not_writable() {
    let text = rom_program();
    let ran = run(&text, b"", b"", 4000);
    assert_eq!(ran.said, "refused\nrom kept\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
    assert_ne!(text[0], 0, "the word the program reads is not zero");
}

/// The core writes a word to a device that is a program on the other
/// side of the Ethernet port, reads it back, and gets what it wrote.
/// Nothing on the bus knows the device is software: the transaction
/// leaves the board as a frame and the answer arrives as one.
#[test]
fn the_core_reaches_a_program_across_the_ethernet_port() {
    let ran = run_served(&remote_program(), b"", 8000);
    assert_eq!(ran.said, "remote ok\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
    // Two transactions, two frames: the store and the load.
    assert_eq!(ran.sent.len(), 2, "a frame each");
}

/// What leaves the board is the protocol's frame, read here off the
/// port rather than out of the peripheral: the store the program above
/// makes, addressed to the peripheral's own address, carrying the word
/// and all four lanes, from this board's device number.
#[test]
fn a_transaction_leaves_the_board_as_a_frame() {
    let ran = run(&remote_program(), b"", b"", 2000);
    let frame = &ran.sent[0];
    assert_eq!(frame.len(), FRAME_LEN as usize, "one frame, whole");
    assert_eq!(frame[12..14], [0x88, 0xb5], "the type");
    assert_eq!(frame[14], KIND_ASK as u8, "an ask");
    assert_eq!(frame[15], REMOTE_DEV as u8, "this board");
    assert_eq!(frame[17] & 1, 1, "a write");
    assert_eq!(&frame[18..22], &0x3300u32.to_be_bytes(), "the address");
    assert_eq!(&frame[22..26], &0xdead_0123u32.to_be_bytes(), "the word");
    assert_eq!(frame[26], 0xf, "every lane");
    // With nothing answering, the core waits on the peripheral, which
    // waits `REMOTE_WAIT` cycles before it answers the bus itself.
    // That is a second on the board, longer than this run.
    assert_eq!(ran.said, "", "the core is still waiting");
    assert!(ran.halted_at.is_none(), "and has not halted");
}

/// A program for the loader to load: it says `hi` on the serial port
/// and halts. It is assembled here rather than compiled, because a
/// compiled image is linked for the boot memory and this one runs
/// wherever the stream says, which is what a loader is for.
fn payload() -> Vec<u32> {
    use vreteno32::isa::{addi, blt, halt, lui, lw, sw, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port
    for byte in b"hi\n" {
        // Wait while the port's queue is full, then write the byte.
        let wait = a.label();
        a.place(wait);
        a.emit(lw(2, 1, 0)); // x2 = txdata, bit 31 full
        a.to(wait, |off| blt(2, 0, off));
        a.emit(addi(3, 0, *byte as i32));
        a.emit(sw(3, 1, 0)); // the byte goes out
    }
    a.emit(halt());
    a.words()
}

/// Where the sender pauses for the loader's acknowledgement: the
/// header, then every word, then the checksum on its own. One is
/// `BLOCK_WORDS` in the loader, and the two have to agree.
fn blocks(words: usize) -> Vec<usize> {
    let mut out = vec![12];
    let mut left = words;
    while left > 0 {
        let take = if left > 1 { 1 } else { left };
        out.push(take * 4);
        left -= take;
    }
    out.push(4);
    out
}

/// The stream the loader takes: the magic word, the address, the
/// length, the words and their sum, every number least significant
/// byte first.
fn stream(addr: u32, words: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut word = |w: u32| out.extend_from_slice(&w.to_le_bytes());
    word(0x444c_5854);
    word(addr);
    word(words.len() as u32 * 4);
    let mut sum: u32 = 0;
    for w in words {
        word(*w);
        sum = sum.wrapping_add(*w);
    }
    word(sum);
    out
}

/// The loader takes a program off the serial port, writes it into the
/// memory's region and jumps to it, and the program runs.
#[test]
fn the_loader_loads_a_program_and_runs_it() {
    let addr = 0x4000_0000;
    let ran = run_paced(
        boot_program::TEXT,
        boot_program::DATA,
        &stream(addr, &payload()),
        &blocks(payload().len()),
        400_000,
    );
    // The loader says `boot`, then `load` when the header arrives, then
    // one `K` for the header and one for each word, then `mem` with the
    // sum it reads back from the memory (issue 1555) and `ok` with the
    // address it jumps to; the program it loaded says `hi`.
    let acks = "K".repeat(payload().len() + 1);
    let sum = payload().iter().fold(0u32, |s, w| s.wrapping_add(*w));
    assert_eq!(
        ran.said,
        format!("boot\nload\n{acks}mem {sum:08x}\nok 40000000\nhi\n"),
        "typed {} of {} bytes, the last at cycle {} of {}",
        ran.typed,
        stream(addr, &payload()).len(),
        ran.typed_at,
        ran.ran_for
    );
    assert!(ran.halted_at.is_some(), "the loaded program halted");
}

/// A loaded program that traps comes back to the loader, which says
/// so on the serial line and keeps the trap at `0x1000`, where a
/// debugger reads it by system bus access once the line has been lost
/// (issue 1411): the magic, a count of one, and the cause and the
/// address of the `ebreak` that trapped.
#[test]
fn the_loader_keeps_the_last_trap_for_a_debugger() {
    let addr = 0x4000_0000;
    let image = [vreteno32::isa::ebreak()];
    let plan = [
        Op::Wait(300_000),
        Op::Read(0x1000),
        Op::Read(0x1004),
        Op::Read(0x1008),
        Op::Read(0x100c),
    ];
    let ran = run_all(
        boot_program::TEXT,
        boot_program::DATA,
        &stream(addr, &image),
        &blocks(image.len()),
        400_000,
        Net::default(),
        &plan,
    );
    assert!(
        ran.said.contains("trap 00000003 at 40000000\n"),
        "the loader said the trap: {}",
        ran.said
    );
    assert_eq!(
        ran.got,
        vec![0x5041_5254, 1, 3, 0x4000_0000],
        "the kept trap, after: {}",
        ran.said
    );
}

/// A stream whose checksum does not match is refused, and the loader
/// waits for another rather than jumping into whatever arrived.
#[test]
fn the_loader_refuses_a_stream_whose_sum_is_wrong() {
    let addr = 0x4000_0000;
    let mut bytes = stream(addr, &payload());
    let last = bytes.len() - 4;
    bytes[last] ^= 0xff;
    let ran = run_paced(
        boot_program::TEXT,
        boot_program::DATA,
        &bytes,
        &blocks(payload().len()),
        400_000,
    );
    assert!(ran.said.contains("bad sum "), "{}", ran.said);
    // The second pass of the loop says so, which is what tells a
    // return from a loaded program apart from a reset (issue 413).
    assert!(
        ran.said.ends_with("boot again\n"),
        "it waits for another: {}",
        ran.said
    );
    assert!(ran.halted_at.is_none(), "nothing was jumped into");
}

/// A stream that arrived whole but whose words the memory does not
/// hold is refused too (issue 1555): the loader reads what it wrote
/// back from the DDR3 and says `bad mem` rather than jumping. Another
/// host, the debugger's bus, changes the first word after the loader
/// has written it and before the read-back, which is what a store lost
/// or changed in the memory looks like to the loader. A clean run says
/// when those two moments are.
#[test]
fn the_loader_refuses_an_image_the_memory_does_not_hold() {
    let addr = 0x4000_0000;
    let words = payload();
    let clean = run_paced(
        boot_program::TEXT,
        boot_program::DATA,
        &stream(addr, &words),
        &blocks(words.len()),
        400_000,
    );
    // The second `K` follows the first word; `mem` follows the read-back.
    let k2 = clean.said.match_indices('K').nth(1).expect("two K").0;
    let m = clean.said.find("mem ").expect("a clean load says mem");
    let (written, read) = (clean.said_at[k2], clean.said_at[m]);
    assert!(written < read, "the word is written before it is read back");
    let plan = [Op::Wait((written + read) / 2), Op::Write(addr, !words[0])];
    let ran = run_all(
        boot_program::TEXT,
        boot_program::DATA,
        &stream(addr, &words),
        &blocks(words.len()),
        400_000,
        Net::default(),
        &plan,
    );
    assert!(ran.said.contains("bad mem "), "{}", ran.said);
    assert!(!ran.said.contains("ok 40000000"), "{}", ran.said);
    assert!(ran.halted_at.is_none(), "nothing was jumped into");
}

/// An address outside the memory's region is refused, so a stream
/// cannot write over the peripherals.
#[test]
fn the_loader_refuses_an_address_outside_the_memory() {
    let ran = run_paced(
        boot_program::TEXT,
        boot_program::DATA,
        &stream(0x3000, &payload()),
        &blocks(payload().len()),
        200_000,
    );
    assert!(ran.said.starts_with("boot\nload\nbad len "), "{}", ran.said);
    assert!(ran.halted_at.is_none(), "nothing was jumped into");
}

/// A program that counts in `x5` to three thousand, says `done` and
/// halts: long enough to be caught in the middle by a debugger.
fn count_program() -> Vec<u32> {
    use vreteno32::isa::{addi, blt, halt, lui, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
    a.emit(addi(5, 0, 0));
    a.emit(addi(6, 0, 1500));
    a.emit(addi(6, 6, 1500)); // x6 = 3000
    let again = a.label();
    a.place(again);
    a.emit(addi(5, 5, 1));
    a.to(again, |off| blt(5, 6, off));
    say(&mut a, b"done\n");
    a.emit(halt());
    a.words()
}

/// The debug module from the cable (issue 154): a debugger on the
/// JTAG pins halts the counting program, sees it halted, reads the
/// count and `dpc` by the abstract command, writes the count to its
/// end, resumes, and sees the core running with the resume
/// acknowledged. The program then finishes at once, which is the write
/// having landed in the register file: three thousand iterations take
/// nine thousand cycles, and the run ends well before that.
#[test]
fn the_debug_module_halts_reads_writes_and_resumes_the_core() {
    use vreteno32::debug::{
        access, at, ABSTRACTCS, ALLHALTED, ALLRESUMEACK, ALLRUNNING, COMMAND,
        DATA0, DMACTIVE, DMCONTROL, DMSTATUS, HALTREQ, HALTSUM0, REGNO_GPR,
        RESUMEREQ,
    };
    let plan = [
        Op::Wait(300),
        Op::Write(at(DMCONTROL), DMACTIVE),
        Op::Write(at(DMCONTROL), HALTREQ | DMACTIVE),
        Op::Wait(20),
        Op::Read(at(DMSTATUS)), // 0
        Op::Read(at(HALTSUM0)), // 1
        Op::Write(at(COMMAND), access(REGNO_GPR + 5, false)),
        Op::Wait(6),
        Op::Read(at(DATA0)), // 2: the count
        Op::Write(at(COMMAND), access(0x7b1, false)),
        Op::Wait(6),
        Op::Read(at(DATA0)),      // 3: dpc
        Op::Read(at(ABSTRACTCS)), // 4
        Op::Write(at(DATA0), 2999),
        Op::Write(at(COMMAND), access(REGNO_GPR + 5, true)),
        Op::Wait(6),
        Op::Read(at(ABSTRACTCS)), // 5
        Op::Write(at(DMCONTROL), DMACTIVE),
        Op::Write(at(DMCONTROL), RESUMEREQ | DMACTIVE),
        Op::Wait(20),
        Op::Read(at(DMSTATUS)), // 6
    ];
    let ran = run_debugged(&count_program(), &[], 12000, &plan);
    assert_eq!(
        ran.steps,
        plan.len(),
        "the plan ran through: {:x?}",
        ran.got
    );
    let got = &ran.got;
    assert_eq!(got[0] & ALLHALTED, ALLHALTED, "halted: {:#x}", got[0]);
    assert_eq!(got[0] & ALLRUNNING, 0);
    assert_eq!(got[1], 1, "haltsum0");
    assert!(got[2] > 0 && got[2] < 3000, "the count so far: {}", got[2]);
    assert!((16..24).contains(&got[3]), "dpc in the loop: {:#x}", got[3]);
    assert_eq!(got[4] >> 8 & 7, 0, "no command error");
    assert_eq!(got[5] >> 8 & 7, 0, "no command error on the write");
    assert_eq!(got[6] & ALLRUNNING, ALLRUNNING, "running: {:#x}", got[6]);
    assert_eq!(got[6] & ALLRESUMEACK, ALLRESUMEACK, "acknowledged");
    assert_eq!(ran.said, "done\n");
    let halted_at = ran.halted_at.expect("the program halted itself");
    assert!(
        halted_at < 3000,
        "the write to x5 ended the loop: {halted_at}"
    );
}

/// The cycle counter read twice back to back, from the data memory, and
/// the difference said eight times (issue 848). The routine runs from
/// the data memory through the instruction cache (issue 1021), whose
/// lines it fills on the first pass, so every difference is the same:
/// the cycles from one read to the next, which a read that lost a
/// count, as every read did before issue 807's fix, would make one
/// fewer.
#[test]
fn mcycle_steps_steadily_between_two_reads() {
    let ran = run(steps_program::TEXT, steps_program::DATA, b"", 40000);
    assert!(ran.halted_at.is_some(), "and halted: {}", ran.said);
    let steps: Vec<u32> = ran
        .said
        .lines()
        .map(|l| {
            l.strip_prefix("mcycle step ")
                .unwrap_or_else(|| panic!("not a step: {l:?}"))
                .parse()
                .expect("a number")
        })
        .collect();
    assert_eq!(steps.len(), 8, "eight differences: {}", ran.said);
    assert!(
        steps.iter().all(|&s| s == steps[0]),
        "every difference the same: {steps:?}"
    );
    // Two cycles from one read to the next, the second read's word
    // in the buffer with the first's (issue 1279); three with the cache
    // alone. Fetched over the bus a word at a time, before the cache,
    // it was thirteen; with the core of before issue 807's fix a steady
    // twelve, each read costing the counter the one count it wrote back
    // over.
    assert_eq!(steps[0], 2, "cycles between the two reads");
}

/// The path into DDR3 timed by the core (issue 1023): sixteen loads,
/// then sixteen stores and a fence, from the data memory, against the
/// DDR3 and against the data memory, four times each.
///
/// The DDR3's loads go through the core's data cache (issue 1275). The
/// first run misses on the four lines the sixteen words are in, and
/// fills each with a burst, so it pays at least the controller's
/// latency four times; the runs after it hit, take the same cycles
/// each, and are faster than the data memory's, which pays the bus's
/// way there and back on every load. Before the cache every run paid
/// the controller's latency on every load, sixteen of them, which is
/// what `ddr3bw_ram_bin` measured on the board.
///
/// The stores into the DDR3 take nine cycles more than into the data
/// memory, over sixteen; seven before the cache's snoop, which holds
/// each write's answer on the DDR3's port a registered cycle longer.
/// The second hart (issue 1408) waits in `wfi` here, so the snoop has
/// nobody to tell of the first hart's writes and holds no answer for
/// them; with both running it does, and they take twenty-nine.
/// Before the instruction cache (issue 1021) the two were equal: the core issued stores no faster than it fetched the
/// routine over the bus, so they showed that the core could not fill
/// the path. From the cache it issues them faster than the DDR3's path
/// takes them, and the difference is the path's. It was eight with the
/// cache alone; the fetch window (issue 1187) moves where the stores
/// fall against the path's cycles, and it is seven.
#[test]
fn the_ddr3_path_is_timed_by_the_core() {
    let ran = run(ddr3bw_program::TEXT, ddr3bw_program::DATA, b"", 80000);
    assert!(ran.halted_at.is_some(), "and halted: {}", ran.said);
    let of = |what: &str| -> Vec<u32> {
        ran.said
            .lines()
            .filter_map(|l| l.strip_prefix(&format!("bw {what} ")))
            .map(|n| n.parse().expect("a number"))
            .collect()
    };
    let (ld, lm) = (of("load ddr3"), of("load dmem"));
    let (sd, sm) = (of("store ddr3"), of("store dmem"));
    for (what, v) in [
        ("load ddr3", &ld),
        ("load dmem", &lm),
        ("store ddr3", &sd),
        ("store dmem", &sm),
    ] {
        assert_eq!(v.len(), 4, "four runs of {what}: {}", ran.said);
        // The first run of each fills the instruction cache with the
        // routine's lines (issue 1021), and the data cache with the
        // DDR3's (issue 1275), so the runs after it are the steady ones.
        assert!(v[1..].iter().all(|&c| c == v[1]), "{what} steady: {v:?}");
    }
    let ld_cold = ld[0] as i64;
    let (ld, lm, sd, sm) =
        (ld[1] as i64, lm[1] as i64, sd[1] as i64, sm[1] as i64);
    let latency = ddr3::MODEL_READ_LATENCY as i64;
    assert!(
        ld < lm,
        "the cache's hits, {ld}, are faster than the data memory, {lm}"
    );
    assert!(
        ld_cold >= ld + 4 * latency,
        "the first run, {ld_cold}, fills four lines from the DDR3"
    );
    assert_eq!(sd - sm, 9, "the stores into the DDR3 wait on its path");
}

/// The DDR3's writes, reads and strobes, by the program the loader
/// sends to the flagship (issue 1174), run here from the boot memory
/// through the controller's model: a block of words, words up to the
/// top of the gigabyte, bytes and halfwords written under their
/// strobes, and bytes and halfwords read back at every offset.
#[test]
fn the_loaded_memory_test_passes_through_the_model() {
    let ran = run(ddr3ram_program::TEXT, ddr3ram_program::DATA, b"", 200000);
    assert_eq!(
        ran.said,
        "ddr3ram words ok\nddr3ram high ok\nddr3ram strobes ok\n\
         ddr3ram lanes ok\nddr3ram ok\n"
    );
    assert!(ran.halted_at.is_some(), "the core halted itself");
}

/// `rd` = `v`, in two instructions, the upper part rounded for the
/// sign of the lower.
fn li(a: &mut vreteno32::program::Asm, rd: u32, v: u32) {
    use vreteno32::isa::{addi, lui};
    let lo = ((v & 0xfff) as i32) << 20 >> 20;
    a.emit(lui(rd, (v.wrapping_sub(lo as u32)) >> 12));
    a.emit(addi(rd, rd, lo));
}

/// A program that draws with Razboj (issue 985): it writes a display
/// list of one rectangle into the DDR3, a word that the rectangle will
/// not cover beside it, and the count into the doorbell; waits for the
/// doorbell to read zero and for the rasteriser to say it is idle; and
/// says whether the rectangle's corners took its colour and the word
/// beside it is as it was.
fn razboj_program() -> Vec<u32> {
    use razboj::dl::encode;
    use razboj::op::{Insn, Kind};
    use vreteno32::board::{RAZBOJ_DL, RAZBOJ_DOORBELL, RAZBOJ_FB};
    use vreteno32::isa::{beq, bne, halt, jal, lui, lw, sw, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
                                     // x15 = the doorbell, which is past an immediate's reach from x1.
    li(&mut a, 15, RAZBOJ_DOORBELL as u32);
    let pixel = |x: u32, y: u32| RAZBOJ_FB as u32 + (y * 1024 + x) * 4;
    // Columns 3 to 6 and rows 2 to 4, both ends included.
    let words = encode(&Insn {
        kind: Kind::Rect,
        colour: U::from(0x12_3456u32),
        alpha: U::from(0xffu8),
        x0: U::from(3u32),
        y0: U::from(2u32),
        x1: U::from(6u32),
        y1: U::from(4u32),
        ..Insn::default()
    });
    li(&mut a, 10, RAZBOJ_DL as u32);
    for (i, w) in words.iter().enumerate() {
        li(&mut a, 4, *w);
        a.emit(sw(4, 10, 4 * i as i32));
    }
    li(&mut a, 11, pixel(7, 4)); // past the rectangle's last column
    li(&mut a, 12, 0x0bad_f00d);
    a.emit(sw(12, 11, 0));
    // Ring: one entry. Then wait for the count to come back to zero,
    // and for the status to say idle.
    li(&mut a, 4, 1);
    a.emit(sw(4, 15, 0)); // count
    let drawn = a.label();
    a.place(drawn);
    a.emit(lw(5, 15, 0)); // count
    a.to(drawn, |off| bne(5, 0, off));
    let idle = a.label();
    a.place(idle);
    a.emit(lw(5, 15, 4)); // status
    a.to(idle, |off| beq(5, 0, off));
    li(&mut a, 13, 0xff12_3456); // the word a pixel takes
    let bad = a.label();
    let done = a.label();
    for (x, y) in [(3, 2), (6, 2), (3, 4), (6, 4)] {
        li(&mut a, 14, pixel(x, y));
        a.emit(lw(5, 14, 0));
        a.to(bad, |off| bne(5, 13, off));
    }
    a.emit(lw(5, 11, 0));
    a.to(bad, |off| bne(5, 12, off));
    say(&mut a, b"razboj ok\n");
    a.to(done, |off| jal(0, off));
    a.place(bad);
    say(&mut a, b"razboj bad\n");
    a.place(done);
    a.emit(halt());
    a.words()
}

/// A program that has Razboj fill the screen the scanout shows, 640 by
/// 480, with one rectangle, waits for the doorbell to read zero and the
/// rasteriser to say it is idle, checks two opposite corners, and halts:
/// the cycle it halts at is the draw's time, give or take the few
/// hundred the program takes around it (issue 987).
fn razboj_fill_program() -> Vec<u32> {
    use razboj::dl::encode;
    use razboj::op::{Insn, Kind};
    use vreteno32::board::{RAZBOJ_DL, RAZBOJ_DOORBELL, RAZBOJ_FB};
    use vreteno32::isa::{beq, bne, halt, jal, lui, lw, sw, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
    li(&mut a, 15, RAZBOJ_DOORBELL as u32);
    let words = encode(&Insn {
        kind: Kind::Rect,
        colour: U::from(0x12_3456u32),
        alpha: U::from(0xffu8),
        x0: U::from(0u32),
        y0: U::from(0u32),
        x1: U::from(639u32),
        y1: U::from(479u32),
        ..Insn::default()
    });
    li(&mut a, 10, RAZBOJ_DL as u32);
    for (i, w) in words.iter().enumerate() {
        li(&mut a, 4, *w);
        a.emit(sw(4, 10, 4 * i as i32));
    }
    li(&mut a, 4, 1);
    a.emit(sw(4, 15, 0)); // ring for the one entry
    let drawn = a.label();
    a.place(drawn);
    a.emit(lw(5, 15, 0));
    a.to(drawn, |off| bne(5, 0, off));
    let idle = a.label();
    a.place(idle);
    a.emit(lw(5, 15, 4));
    a.to(idle, |off| beq(5, 0, off));
    li(&mut a, 13, 0xff12_3456);
    let bad = a.label();
    let done = a.label();
    for at in [0, (479 * 1024 + 639) * 4] {
        li(&mut a, 14, RAZBOJ_FB as u32 + at);
        a.emit(lw(5, 14, 0));
        a.to(bad, |off| bne(5, 13, off));
    }
    say(&mut a, b"razboj full\n");
    a.to(done, |off| jal(0, off));
    a.place(bad);
    say(&mut a, b"razboj bad\n");
    a.place(done);
    a.emit(halt());
    a.words()
}

/// Razboj fills the screen on the board's model, through the arbiter
/// and the DDR3's controller, with nothing else on the bus (issue 987).
/// A row's pixels go out as bursts of sixteen, so the core halts at
/// cycle 327426, about one a pixel of the 307200; written a pixel a
/// burst, as before, it halted at 1229346, four a pixel.
#[test]
fn razboj_fills_the_screen_in_bursts() {
    let ran = run(&razboj_fill_program(), &[], b"", 4_000_000);
    assert_eq!(ran.said, "razboj full\n");
    let at = ran.halted_at.expect("the core halted itself");
    eprintln!("razboj fill: halted at cycle {at}");
    assert!(at < 360_000, "the fill took until cycle {at}");
}

/// The word in `rs` as eight hexadecimal digits on the serial port, `x1`
/// holding the port's page; `x2`, `x3` and `x4` are used.
fn say_hex(a: &mut vreteno32::program::Asm, rs: u32) {
    use vreteno32::isa::{addi, andi, blt, lw, srli, sw};
    for k in (0..8).rev() {
        a.emit(srli(4, rs, 4 * k));
        a.emit(andi(4, 4, 15));
        a.emit(addi(3, 4, b'0' as i32));
        a.emit(addi(2, 0, 10));
        let digit = a.label();
        a.to(digit, |off| blt(4, 2, off));
        a.emit(addi(3, 4, b'a' as i32 - 10));
        a.place(digit);
        let wait = a.label();
        a.place(wait);
        a.emit(lw(2, 1, 0));
        a.to(wait, |off| blt(2, 0, off));
        a.emit(sw(3, 1, 0));
    }
}

/// A program that waits while Razboj draws a list the debugger's plan
/// wrote and rang (issue 1255): the count read until it is not zero,
/// then until it is zero again with the status idle, the cycle counter
/// read at each end. It says `razboj cycles` and the cycles between,
/// then reads each of `checks`, a byte address and the word it must
/// hold, and says `razboj ok` or `razboj bad`, and halts.
fn razboj_wait_program(checks: &[(u32, u32)]) -> Vec<u32> {
    use vreteno32::board::RAZBOJ_DOORBELL;
    use vreteno32::isa::{
        beq, bne, csrrs, halt, jal, lui, lw, sub, CSR_MCYCLE, UART_BASE,
    };
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12));
    li(&mut a, 15, RAZBOJ_DOORBELL as u32);
    let rung = a.label();
    a.place(rung);
    a.emit(lw(5, 15, 0));
    a.to(rung, |off| beq(5, 0, off));
    a.emit(csrrs(20, CSR_MCYCLE, 0));
    let drawn = a.label();
    a.place(drawn);
    a.emit(lw(5, 15, 0));
    a.to(drawn, |off| bne(5, 0, off));
    let idle = a.label();
    a.place(idle);
    a.emit(lw(5, 15, 4));
    a.to(idle, |off| beq(5, 0, off));
    a.emit(csrrs(21, CSR_MCYCLE, 0));
    a.emit(sub(22, 21, 20));
    say(&mut a, b"razboj cycles ");
    say_hex(&mut a, 22);
    say(&mut a, b"\n");
    let bad = a.label();
    let done = a.label();
    for &(at, want) in checks {
        li(&mut a, 14, at);
        a.emit(lw(5, 14, 0));
        li(&mut a, 13, want);
        a.to(bad, |off| bne(5, 13, off));
    }
    say(&mut a, b"razboj ok\n");
    a.to(done, |off| jal(0, off));
    a.place(bad);
    say(&mut a, b"razboj bad\n");
    a.place(done);
    a.emit(halt());
    a.words()
}

/// The debugger's plan for a list on the board: `words` written at the
/// list's address, only those that are not zero since the DDR3 starts
/// at zero, then `marks`, each a byte address and a word, and last the
/// count rung on the doorbell.
fn razboj_plan(words: &[u32], marks: &[(u32, u32)], count: u32) -> Vec<Op> {
    use vreteno32::board::{RAZBOJ_DL, RAZBOJ_DOORBELL};
    let mut plan: Vec<Op> = words
        .iter()
        .enumerate()
        .filter(|(_, &w)| w != 0)
        .map(|(i, &w)| Op::Write(RAZBOJ_DL as u32 + 4 * i as u32, w))
        .collect();
    plan.extend(marks.iter().map(|&(at, w)| Op::Write(at, w)));
    plan.push(Op::Write(RAZBOJ_DOORBELL as u32, count));
    plan
}

/// The cycles a `razboj_wait_program` run said Razboj took.
fn razboj_cycles(said: &str) -> u64 {
    let hex = said
        .lines()
        .find_map(|l| l.strip_prefix("razboj cycles "))
        .unwrap_or_else(|| panic!("no cycles in {said:?}"));
    u64::from_str_radix(hex, 16).unwrap()
}

/// Razboj draws a list in tiles on the board (issue 1255): a rectangle
/// and a shaded triangle across the edges of tiles, binned into a tile
/// table, drawn through the tile buffer and written out through the
/// arbiter into the DDR3. Every pixel checked is the model's, and a word
/// inside a tile the list touches but at a pixel no entry covers keeps
/// what the debugger wrote there, since the write-out's strobes are off
/// where nothing was drawn.
#[test]
fn razboj_draws_a_list_in_tiles() {
    use razboj::model::render;
    use razboj::op::{assemble, Op as Draw};
    use vreteno32::board::RAZBOJ_FB;
    let (sw, sh) = (1024usize, 480usize);
    let list = assemble(
        &[
            Draw::Rect {
                colour: 0xff12_3456,
                x: 40,
                y: 50,
                w: 40,
                h: 30,
            },
            Draw::Gouraud {
                a: (100 * 16, 20 * 16 + 8),
                b: (150 * 16 + 4, 90 * 16),
                c: (60 * 16, 130 * 16 + 12),
                colours: [0xffff_0000, 0x00_ff00, 0x00_00ff],
            },
        ],
        sw,
        sh,
    );
    let (words, count) = razboj::tiles::image(&list, sw, sh);
    assert!(count & 0xffff >= 4, "tiles: {}", count & 0xffff);
    let want = render(&list, sw, sh);
    let at = |x: usize, y: usize| RAZBOJ_FB as u32 + 4 * (y * sw + x) as u32;
    // A pixel of tile (0, 0), which the rectangle touches, that nothing
    // covers.
    let mark = (at(10, 10), 0x0bad_f00du32);
    assert_eq!(want[10 * sw + 10], 0, "the marked pixel is not drawn");
    let mut checks = vec![mark];
    for &(x, y) in
        &[(40, 50), (79, 79), (63, 60), (64, 60), (100, 40), (90, 100)]
    {
        checks.push((at(x, y), want[y * sw + x]));
    }
    assert!(
        checks.iter().skip(1).all(|c| c.1 != 0),
        "every check is drawn"
    );
    let plan = razboj_plan(&words, &[mark], count);
    let ran = run_all(
        &razboj_wait_program(&checks),
        &[],
        b"",
        &[],
        600_000,
        Net::default(),
        &plan,
    );
    assert!(ran.said.ends_with("razboj ok\n"), "{}", ran.said);
    eprintln!("razboj tiles: {} cycles", razboj_cycles(&ran.said));
}

/// Razboj tests depth on the board (issue 992): two triangles that cross
/// in depth, each nearer than the other over part of it, under
/// `GL_LESS` with depth written over a clear of depth, in a tile table
/// the debugger writes into the DDR3 and rings. The pixels checked, on
/// both sides of where the two cross, are the model's, so the nearer
/// triangle is the one seen at each.
#[test]
fn razboj_tests_depth_in_tiles() {
    use razboj::model::render;
    use razboj::op::{assemble, DepthMode, Op as Draw, ALWAYS, LESS};
    use vreteno32::board::RAZBOJ_FB;
    let (sw, sh) = (1024usize, 480usize);
    let list = assemble(
        &[
            Draw::Depth(Some(DepthMode {
                func: ALWAYS,
                write: true,
            })),
            Draw::RectZ {
                colour: 0xff20_2020,
                x: 0,
                y: 0,
                w: 128,
                h: 96,
                z: 0xffff,
            },
            Draw::Depth(Some(DepthMode {
                func: LESS,
                write: true,
            })),
            Draw::TriZ {
                colour: 0xffc0_4000,
                a: (8 * 16, 10 * 16),
                b: (120 * 16, 14 * 16),
                c: (30 * 16, 90 * 16),
                z: [0x1000, 0xf000, 0x8000],
            },
            Draw::GouraudZ {
                a: (110 * 16, 10 * 16),
                b: (100 * 16, 92 * 16),
                c: (10 * 16, 40 * 16),
                colours: [0xffff_ff00, 0xff00_ffff, 0xffff_00ff],
                z: [0x2000, 0x3000, 0xe000],
            },
        ],
        sw,
        sh,
    );
    let (words, count) = razboj::tiles::image(&list, sw, sh);
    let want = render(&list, sw, sh);
    let at = |x: usize, y: usize| RAZBOJ_FB as u32 + 4 * (y * sw + x) as u32;
    // Where the flat triangle is nearer, where the shaded one is, and the
    // clear where neither reaches.
    let flat = 0xffc0_4000u32;
    let near_flat = (0..96)
        .flat_map(|y| (0..128).map(move |x| (x, y)))
        .find(|&(x, y)| want[y * sw + x] == flat)
        .expect("the flat triangle is nearer somewhere");
    let near_shaded = (0..96)
        .flat_map(|y| (0..128).map(move |x| (x, y)))
        .find(|&(x, y)| {
            let p = want[y * sw + x];
            p != flat && p != 0xff20_2020 && p != 0
        })
        .expect("the shaded triangle is nearer somewhere");
    let checks: Vec<(u32, u32)> = [near_flat, near_shaded, (126, 94), (64, 50)]
        .iter()
        .map(|&(x, y)| (at(x, y), want[y * sw + x]))
        .collect();
    let plan = razboj_plan(&words, &[], count);
    let ran = run_all(
        &razboj_wait_program(&checks),
        &[],
        b"",
        &[],
        1_000_000,
        Net::default(),
        &plan,
    );
    assert!(ran.said.ends_with("razboj ok\n"), "{}", ran.said);
    eprintln!("razboj depth: {} cycles", razboj_cycles(&ran.said));
}

/// Razboj's draw time on the board's model, flat and in tiles (issue
/// 1255): the screen filled, 640 by 480, and the icosahedron's first
/// frame, which clears the screen and draws the faces. Each list is
/// written and rung by the debugger, and the core says the cycles
/// between the ring and the drawing done. Ignored by default, since the
/// runs take many minutes; run it with `--test_arg=--ignored`. In tiles
/// a plain fill is slower, by design, until the second bank lets a tile
/// be drawn while the last is written out, and depth gives the tile
/// buffer work that memory could not do cheaply.
#[test]
#[ignore = "minutes of simulation: run with --test_arg=--ignored"]
fn razboj_draws_flat_and_in_tiles_timed() {
    use razboj::dl::decode;
    use razboj::model::render;
    use razboj::op::{assemble, Insn, Op as Draw};
    use vreteno32::board::RAZBOJ_FB;
    let (sw, sh) = (1024usize, 480usize);
    let fill = assemble(
        &[Draw::Rect {
            colour: 0xff12_3456,
            x: 0,
            y: 0,
            w: 640,
            h: 480,
        }],
        sw,
        sh,
    );
    let solid = ico_list::Solid::new();
    let mut out = [[0u32; ico_list::WORDS]; ico_list::MOST];
    let (n, _) =
        ico_list::frame(&solid, 0, 0, 0, ico_list::Box::SCREEN, &mut out);
    let ico: Vec<Insn> = out[..n].iter().map(|w| decode(w)).collect();
    for (name, list) in [("fill", fill), ("icosahedron", ico)] {
        let want = render(&list, sw, sh);
        let at = |x: usize, y: usize| {
            (RAZBOJ_FB as u32 + 4 * (y * sw + x) as u32, want[y * sw + x])
        };
        let checks = [at(5, 5), at(320, 240), at(639, 479)];
        let flat = razboj::dl::image(&list);
        let (tiled, count) = razboj::tiles::image(&list, sw, sh);
        for (how, words, count) in
            [("flat", flat, list.len() as u32), ("tiled", tiled, count)]
        {
            let plan = razboj_plan(&words, &[], count);
            let ran = run_all(
                &razboj_wait_program(&checks),
                &[],
                b"",
                &[],
                8_000_000,
                Net::default(),
                &plan,
            );
            assert!(
                ran.said.ends_with("razboj ok\n"),
                "{name} {how}: {}",
                ran.said
            );
            eprintln!(
                "razboj {name} {how}: {} entries, {} tiles, {} cycles",
                list.len(),
                if how == "flat" { 0 } else { count & 0xffff },
                razboj_cycles(&ran.said)
            );
        }
    }
}

/// Razboj on the board (issue 985): a program writes a display list
/// into the DDR3 and rings the doorbell, the rasteriser draws it into
/// the frame the scanout shows, through the arbiter's seventh port,
/// and the program reads the pixels back. The only evidence is what
/// the core reads through the real bus, so a pass covers the doorbell
/// on the tenth slot, the rasteriser's poll of it, its fetch of the
/// list and its bursts into the frame at the scanout's stride.
#[test]
fn razboj_draws_a_list_rung_on_the_doorbell() {
    let text = razboj_program();
    let ran = run(&text, &[], b"", 60000);
    assert_eq!(ran.said, "razboj ok\n");
    assert!(ran.halted_at.is_some(), "the core halted itself");
}

/// Every slave on the board's map answers every legal burst (issue
/// 1196): for each range of `BoardMap`, each slot of the peripheral
/// page's `SlotMap` and a hole, a read and a write of 1, 2, 4, 8 and 16
/// beats, incrementing and a word wide, from the debugger's port.
///
/// A read gets exactly as many beats as it asked for, the last of them
/// and only the last marked last; a write gets one response, and not
/// before its last beat has gone; every beat and response carries the
/// burst's identifier; nothing waits out `BURST_BOUND`; and the hole
/// answers `DecErr`. The core spins in place meanwhile, the remote
/// peripheral has a program on the wire, and the third slot answers as
/// the flagship's video peripheral would, so that every slave is there
/// to answer.
///
/// The core makes single beats only, so no test sent a burst to most
/// of these before, and the boot memory answered sixteen beats with
/// one, which hung the scanout (#1178).
#[test]
fn every_slave_answers_every_burst() {
    let mut slaves: Vec<(u32, &str)> = BoardMap::RANGES
        .iter()
        .zip(BoardMap::NAMES)
        .filter(|((base, _), _)| *base != 0x3000)
        .map(|((base, _), name)| (*base as u32, name))
        .collect();
    slaves.extend(
        SlotMap::RANGES
            .iter()
            .zip(SlotMap::NAMES)
            .map(|((base, _), name)| (*base as u32, name)),
    );
    let hole = 0x2000u32;
    slaves.push((hole, "no slave: the hole above the data memory"));
    // Each slave on a board of its own, so that one that wedges the bus
    // does not take the next one's bursts with it.
    let mut seen = Vec::new();
    let mut asked = Vec::new();
    for &(base, name) in &slaves {
        let mut plan = Vec::new();
        let mut mine = Vec::new();
        for beats in [1u32, 2, 4, 8, 16] {
            for write in [false, true] {
                let id = (mine.len() & 1) as u8;
                plan.push(if write {
                    Op::WriteBurst(base, beats, id)
                } else {
                    Op::ReadBurst(base, beats, id)
                });
                plan.push(Op::Wait(16));
                mine.push((name, base, beats, write));
            }
        }
        let net = Net {
            serve: true,
            video: true,
            until_planned: true,
            ..Net::default()
        };
        let spin = [vreteno32::isa::jal(0, 0)];
        let ran = run_all(&spin, &[], b"", &[], 2_000_000, net, &plan);
        assert_eq!(ran.bursts.len(), mine.len(), "every burst to {name}");
        seen.extend(ran.bursts);
        asked.extend(mine);
    }
    let mut wrong = Vec::new();
    let mut slowest = 0;
    for (seen, &(name, base, beats, write)) in seen.iter().zip(&asked) {
        let what = format!(
            "{name} at {base:#x}, a {} of {beats}",
            if write { "write" } else { "read" }
        );
        slowest = slowest.max(seen.cycles);
        if !seen.done {
            wrong.push(format!("{what}: no answer in {BURST_BOUND} cycles"));
            continue;
        }
        if write {
            if seen.bs != 1 {
                wrong.push(format!("{what}: {} write responses", seen.bs));
            }
            if seen.b_early {
                wrong.push(format!("{what}: answered before its last beat"));
            }
        } else {
            if seen.beats != beats {
                wrong.push(format!("{what}: {} beats came back", seen.beats));
            }
            if seen.lasts != [beats - 1] {
                wrong.push(format!("{what}: last on beats {:?}", seen.lasts));
            }
        }
        if !seen.ids_ok {
            wrong.push(format!("{what}: another burst's identifier"));
        }
        if base == hole && seen.resps.iter().any(|&r| r != 3) {
            wrong.push(format!("{what}: {:?}, not DecErr", seen.resps));
        }
    }
    eprintln!("{} bursts, the slowest {slowest} cycles", asked.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A scanout whose line never comes says so (issue 1197). Its base is
/// the third slot of the peripheral page, which these runs tie off, so
/// the fetch of the first line waits for good, as the boot memory's one
/// beat made it wait on the board (#1178). Two line times after that
/// line was asked for, the pair sets `stuck` with the line's address,
/// rather than leaving a black screen and a clear underflow bit. The
/// pair is given the whole address space as its memory here, since it
/// refuses the peripheral page otherwise (issue 1382).
#[test]
fn a_line_that_never_comes_is_stuck() {
    let frame = 6 * SCAN_LINE;
    let net = Net {
        scan: Some(Scan {
            base: 0x3200,
            show_at: frame,
            ..Scan::default()
        }),
        ..Net::default()
    };
    let ran = run_all_in::<0, 0x1_0000_0000>(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        4 * frame,
        net,
        &[],
    );
    let first = ran.scan.lines.first().expect("a line was asked for");
    assert_eq!(first.0, 0x3200, "the base was asked for first");
    assert!(first.2.is_none(), "and it never came");
    let (when, at) = ran.scan.stuck.expect("the pair said it was stuck");
    assert_eq!(at, 0x3200, "the line that did not come");
    assert!(
        when <= first.1 + 3 * SCAN_LINE,
        "stuck at {when}, the line asked for at {}",
        first.1
    );
}

/// The load `scanprobe` puts on the board while it watches the scanout
/// (issue 1209): the core copies 256 KiB back and forth in the DDR3, a
/// word at a time with no pause, and every sixteen words starts the
/// Ethernet port sending a full frame from the DDR3 if it is ready.
/// With `razboj`, every sixteen words it also rings Razboj for a
/// full-screen rectangle when the last one is drawn, which writes the
/// frame a pixel a beat: a seventh host on the same memory.
fn load_program(razboj: bool) -> Vec<u32> {
    use txhdl_parts::ethslots::regs;
    use vreteno32::board::{RAZBOJ_DL, RAZBOJ_DOORBELL};
    use vreteno32::isa::{addi, andi, beq, bne, jal, lw, sw};
    let mut a = vreteno32::program::Asm::default();
    li(&mut a, 10, 0x3400); // x10: the Ethernet port's registers
    li(&mut a, 4, 1514);
    a.emit(sw(4, 10, regs::tx_length as i32));
    a.emit(sw(0, 10, regs::tx_slot as i32));
    li(&mut a, 14, RAZBOJ_DOORBELL as u32); // x14: the doorbell
    if razboj {
        // The list: one rectangle over the visible 640 by 480.
        li(&mut a, 15, RAZBOJ_DL as u32);
        let rect = [1 | (0x12_3456 << 2), 0, 639 | (479 << 16)];
        for (i, w) in rect.iter().enumerate() {
            li(&mut a, 4, *w);
            a.emit(sw(4, 15, 4 * i as i32));
        }
    }
    li(&mut a, 11, 0x4300_0000); // one half
    li(&mut a, 12, 0x4304_0000); // the other
    let outer = a.label();
    a.place(outer);
    a.emit(addi(5, 11, 0)); // from
    a.emit(addi(6, 12, 0)); // to
    li(&mut a, 7, 0x4004_0000);
    a.emit(vreteno32::isa::add(7, 7, 11)); // from's end: from + 256 KiB
    li(&mut a, 13, 0x4000_0000);
    a.emit(vreteno32::isa::sub(7, 7, 13));
    let word = a.label();
    let skip = a.label();
    a.place(word);
    a.emit(lw(8, 5, 0));
    a.emit(sw(8, 6, 0));
    a.emit(addi(5, 5, 4));
    a.emit(addi(6, 6, 4));
    a.emit(andi(9, 5, 63));
    a.to(skip, |off| bne(9, 0, off));
    if razboj {
        let busy = a.label();
        a.emit(lw(9, 14, 0)); // the count
        a.to(busy, |off| bne(9, 0, off));
        a.emit(addi(9, 0, 1));
        a.emit(sw(9, 14, 0)); // ring for the one rectangle
        a.place(busy);
    }
    a.emit(lw(9, 10, regs::tx_ready as i32));
    a.to(skip, |off| beq(9, 0, off));
    a.emit(addi(9, 0, 1));
    a.emit(sw(9, 10, regs::tx_start as i32));
    a.place(skip);
    a.to(word, |off| bne(5, 7, off));
    // The halves change places, and the copy goes back.
    a.emit(addi(13, 11, 0));
    a.emit(addi(11, 12, 0));
    a.emit(addi(12, 13, 0));
    a.to(outer, |off| jal(0, off));
    a.words()
}

/// How a run's lines came: the longest any took from being asked for
/// to its last word, the mean, and how many took longer than a line.
fn line_times(log: &ScanLog) -> (u64, u64, usize, usize) {
    let took: Vec<u64> = log
        .lines
        .iter()
        .filter_map(|(_, asked, got)| got.map(|g| g - asked))
        .collect();
    let late = took.iter().filter(|&&t| t > SCAN_LINE).count();
    let max = took.iter().copied().max().unwrap_or(0);
    let mean = took.iter().sum::<u64>() / took.len().max(1) as u64;
    (max, mean, late, took.len())
}

/// The scanout against the board's own load, a line as long as the
/// board's (issue 1209): idle, with the core copying in the DDR3 and the
/// Ethernet port sending, and with Razboj drawing as well. Every line
/// must come within half of the line it has, and no column may be shown
/// before its word.
///
/// With the scanout's bursts of sixteen beats, as before #1209, the
/// longest line took 1964 cycles idle, 4682 under the load and 4754
/// with Razboj too, against a line of 3175: every line late under load,
/// as the board showed. With the flagship's bursts of 64 the same runs
/// took 974, 1206 and 1200, and take 974, 1231 and 1222 with the pair
/// on its pixel clock (issue 1523); with bursts of 128 they took 809,
/// 942 and 904, at a cost to the core that
/// `a_core_load_waits_behind_the_scanout` measures.
///
/// Each run is some 25 lines. Over 77 the longest line came first at
/// line 0 idle, at line 8 under the load, and at line 44 with Razboj,
/// where it was 1187 against 1172 by line 18; all of them are some 400
/// cycles inside the half line the test allows, so 25 lines say what 77
/// said in a third of the time (issue 1250).
#[test]
fn the_scanout_keeps_up_with_the_boards_load() {
    let rows = 6 * 7;
    for (what, text) in [
        ("idle", hello_program::TEXT.to_vec()),
        ("load", load_program(false)),
        ("load and Razboj", load_program(true)),
    ] {
        let net = Net {
            scan: Some(Scan {
                base: 0x4200_0000,
                show_at: 6 * SCAN_LINE,
                ..Scan::default()
            }),
            ..Net::default()
        };
        let ran = run_all(
            &text,
            hello_program::DATA,
            b"",
            &[],
            (rows + 6) * SCAN_LINE,
            net,
            &[],
        );
        let (max, mean, late, n) = line_times(&ran.scan);
        eprintln!(
            "scan {what}: {n} lines, longest {max} cycles, mean {mean}, \
             {late} longer than a line of {SCAN_LINE}, starved {:?}, \
             frames sent {}",
            ran.scan.starved,
            ran.sent.len()
        );
        assert!(n >= 20, "{what}: only {n} lines came");
        assert_eq!(late, 0, "{what}: lines later than a line");
        assert_eq!(ran.scan.starved, None, "{what}: a column starved");
        assert!(
            2 * max < SCAN_LINE,
            "{what}: the longest line took {max} of {SCAN_LINE} cycles"
        );
    }
}

/// Where the trilinear floor's texture is: its descriptor, then its
/// levels, clear of the halves `load_program` copies between.
const FLOOR_DESC: u32 = 0x4380_0000;

/// The plan that has Razboj draw a floor receding over the frame the
/// scanout shows (issue 1523), as the mipmapped demo does on the board:
/// its 32 by 32 checker of six levels, filtered with
/// `LINEAR_MIPMAP_LINEAR`, repeated across, in tiles. The debugger
/// writes the texture and the list, and rings.
fn floor_plan() -> Vec<Op> {
    use razboj::op::{assemble, Op as Draw, TexMode};
    use razboj_tile::tex::{
        encode, level_base, side, texel_offset, Desc, LINEAR,
        LINEAR_MIPMAP_LINEAR, MODULATE,
    };
    let (sw, sh) = (1024usize, 480usize);
    let d = Desc {
        base: FLOOR_DESC + 0x40,
        log_w: 5,
        log_h: 5,
        levels: 6,
        min: LINEAR_MIPMAP_LINEAR,
        mag: LINEAR,
        ..Desc::default()
    };
    let mut plan: Vec<Op> = encode(&d)
        .iter()
        .enumerate()
        .map(|(k, w)| Op::Write(FLOOR_DESC + 4 * k as u32, *w))
        .collect();
    for l in 0..d.levels {
        for j in 0..side(d.log_h, l) {
            for i in 0..side(d.log_w, l) {
                let c = if ((i ^ j) >> 3) & 1 == 1 { 0xe0 } else { 0x30 };
                let texel = 0xff00_0000 | (c << 16) | (c << 8) | c;
                let at = level_base(&d, l) + texel_offset(&d, l, i, j);
                plan.push(Op::Write(at, texel));
            }
        }
    }
    // A floor from the bottom of the frame to a horizon a quarter of
    // the way down, its far edge four times as far as its near one,
    // and the checker repeated sixteen times across.
    let corners = [
        ((0, 479 * 16), 1.0, (0.0, 0.0)),
        ((639 * 16, 479 * 16), 1.0, (512.0, 0.0)),
        ((639 * 16, 120 * 16), 4.0, (512.0, 512.0)),
        ((0, 120 * 16), 4.0, (0.0, 512.0)),
    ];
    let uvq = |k: usize| {
        let (_, w, (u, v)) = corners[k];
        let q = 1.0 / w;
        (
            (u * q * (1u64 << 32) as f64) as i64,
            (v * q * (1u64 << 32) as f64) as i64,
            (q * (1u64 << 48) as f64) as u64,
        )
    };
    let tri = |a: usize, b: usize, c: usize| Draw::TexTri {
        a: corners[a].0,
        b: corners[b].0,
        c: corners[c].0,
        colours: [0xffff_ffff; 3],
        shaded: false,
        z: [0; 3],
        uvq: [uvq(a), uvq(b), uvq(c)],
        uvq1: None,
    };
    let list = assemble(
        &[
            Draw::Clear {
                colour: 0xff10_1820,
            },
            Draw::Texture(Some(TexMode {
                desc: FLOOR_DESC,
                env: MODULATE,
                env_colour: 0,
                combine: 0,
            })),
            tri(0, 1, 2),
            tri(0, 2, 3),
        ],
        sw,
        sh,
    );
    let (words, count) = razboj::tiles::image(&list, sw, sh);
    plan.extend(razboj_plan(&words, &[], count));
    plan
}

/// The scanout while Razboj draws the mipmapped floor and the core and
/// the Ethernet port load the DDR3 as in
/// `the_scanout_keeps_up_with_the_boards_load` (issue 1523): the
/// board's recordings of the mipmapped demo showed rows `LATE` from a
/// burst's boundary to the line's end. Here every line comes in about
/// 1300 cycles of its 3200 and none starves, with Razboj drawing
/// throughout, so what the board meets is a stall this memory model
/// does not have: it answers every read in 24 cycles.
#[test]
fn the_scanout_against_a_trilinear_floor() {
    let plan = floor_plan();
    // The debugger's writes take some 30 cycles each; the scanout is
    // shown once they are done, and watched for forty rows.
    let planned = 40 * plan.len() as u64;
    let rows = 40;
    let net = Net {
        scan: Some(Scan {
            base: 0x4200_0000,
            show_at: planned,
            ..Scan::default()
        }),
        ..Net::default()
    };
    let ran = run_all(
        &load_program(false),
        hello_program::DATA,
        b"",
        &[],
        planned + (rows + 6) * SCAN_LINE,
        net,
        &plan,
    );
    let (max, mean, late, n) = line_times(&ran.scan);
    eprintln!(
        "scan trilinear: {} writes, {n} lines, longest {max} cycles, mean \
         {mean}, {late} longer than a line of {SCAN_LINE}, starved {:?}, \
         Razboj's tile and tiles {:?}",
        plan.len(),
        ran.scan.starved,
        ran.scan.razboj_tile,
    );
    for (at, col, n) in &ran.scan.late_rows {
        eprintln!("row from {at}: LATE from column {col}, {n} columns");
    }
    let [(t0, _), (t1, tiles)] = ran.scan.razboj_tile;
    assert!(
        t1 > t0 && t1 < tiles,
        "Razboj drew while watched: {t0} {t1}"
    );
    assert!(n >= 20, "only {n} lines came");
    assert_eq!(ran.scan.starved, None, "a column starved");
    assert!(ran.scan.late_rows.is_empty(), "rows shown LATE");
    assert_eq!(ran.scan.pair_late_rows, 0, "rows the pair counted LATE");
    assert!(
        2 * max < SCAN_LINE,
        "the longest line took {max} of {SCAN_LINE} cycles"
    );
}

/// A read of the scanout's that stalls for 4000 cycles, longer than a
/// row, from the moment its line is asked for (issue 1523). Asked one
/// row ahead, the line has a row, 3200 cycles, to come: it comes after
/// its row has begun, and since the pair takes a word a pixel, as the
/// beam reads them, it never catches up, and the whole row shows
/// `LATE`, as the board's recordings showed rows from a burst on. Its
/// words then take the pair a row to drain, so the next row's line,
/// behind them in the crossing, is late too: two rows `LATE`, and four
/// lines not whole when their rows began, two of which kept ahead of
/// the beam. Asked two rows ahead, the line has two rows, the stall is
/// over before it is due, and no column starves: the line is whole some
/// 40 pixels into its row, ahead of the beam all the way, which the
/// pair still counts as late. The pair says how long the slow one took.
/// Each row's first word names its row, so the rows are seen to show
/// their own lines either way.
#[test]
fn a_stalled_read_is_late_one_row_ahead_and_not_two() {
    // Each row's first word says its row, so the rows shown can be
    // checked against the lines they came from.
    let mark = |row: u32| 0x00a0_0000 | row;
    let plan: Vec<Op> = (0..SCAN_VIS_ROWS)
        .map(|row| Op::Write(0x4200_0000 + 4096 * row, mark(row)))
        .collect();
    for two in [false, true] {
        let net = Net {
            scan: Some(Scan {
                base: 0x4200_0000,
                show_at: 6 * SCAN_LINE,
                two,
                stall: Some((8, 4000)),
                ..Scan::default()
            }),
            ..Net::default()
        };
        let ran = run_all(
            hello_program::TEXT,
            hello_program::DATA,
            b"",
            &[],
            30 * SCAN_LINE,
            net,
            &plan,
        );
        let (max, _, _, n) = line_times(&ran.scan);
        // The rows from the first the pair asked a line for.
        let first = ran.scan.lines.first().map_or(u64::MAX, |l| l.1);
        let shown: Vec<_> = ran
            .scan
            .firsts
            .iter()
            .filter(|&&(at, _, p, _)| {
                at > first && p != txhdl_parts::scanout::LATE
            })
            .collect();
        assert!(shown.len() >= 10, "rows shown: {:x?}", ran.scan.firsts);
        for &&(_, row, p, _) in &shown {
            assert_eq!(p, mark(row), "row {row} showed another's line");
        }
        eprintln!(
            "stall, {} ahead: {n} lines, longest {max} cycles, the pair's \
             longest {} pixels, {} late, rows LATE {:?}, the pair \
             counts {} rows and {} frames LATE, margin {}",
            if two { "two" } else { "one" },
            ran.scan.worst,
            ran.scan.lates,
            ran.scan.late_rows,
            ran.scan.pair_late_rows,
            ran.scan.pair_late_frames,
            ran.scan.margin,
        );
        assert!(n >= 12, "only {n} lines came");
        assert!(max > 4000, "the stalled line took {max} cycles");
        assert!(4 * ran.scan.worst > 4000, "the pair's longest line");
        if two {
            assert_eq!(ran.scan.lates, 1, "two ahead, the late lines");
            assert!(ran.scan.late_rows.is_empty(), "two ahead, rows LATE");
            assert_eq!(ran.scan.pair_late_rows, 0, "two ahead, rows counted");
            assert!(ran.scan.margin >= 0, "two ahead, the margin");
            assert_eq!(ran.scan.starved, None, "two ahead, a column starved");
        } else {
            assert_eq!(ran.scan.lates, 4, "one ahead, the late lines");
            assert_eq!(ran.scan.late_rows.len(), 2, "one ahead, rows LATE");
            assert_eq!(ran.scan.pair_late_rows, 2, "one ahead, rows counted");
            assert!(ran.scan.margin < 0, "one ahead, the margin");
            for &(_, from, cols) in &ran.scan.late_rows {
                assert!(from == 0 && cols == 640, "a row from {from}");
            }
        }
    }
}

/// The demos' two buffers, flipped in the middle of every frame and
/// taken at the next vertical sync (issue 1523): one row ahead and two,
/// every row shows its own line from the frame the pair took last. On
/// the board, two rows ahead showed one frame for ever.
#[test]
fn a_flipped_frame_is_shown_one_row_ahead_and_two() {
    let (a, b) = (0x4200_0000u32, 0x4220_0000u32);
    let mark = |base: u32, row: u32| (base >> 12) | row;
    let plan: Vec<Op> = [a, b]
        .iter()
        .flat_map(|&base| {
            (0..SCAN_VIS_ROWS)
                .map(move |row| Op::Write(base + 4096 * row, mark(base, row)))
        })
        .collect();
    for two in [false, true] {
        let net = Net {
            scan: Some(Scan {
                base: a,
                show_at: 6 * SCAN_LINE,
                two,
                flip: Some(b),
                ..Scan::default()
            }),
            ..Net::default()
        };
        let ran = run_all(
            hello_program::TEXT,
            hello_program::DATA,
            b"",
            &[],
            40 * SCAN_LINE,
            net,
            &plan,
        );
        let first = ran.scan.lines.first().map_or(u64::MAX, |l| l.1);
        // From the second frame the pair asked for, whose base is one a
        // sync took.
        let shown: Vec<_> = ran
            .scan
            .firsts
            .iter()
            .filter(|&&(at, _, _, _)| at > first + 6 * SCAN_LINE)
            .collect();
        eprintln!(
            "flip, {} ahead: {:x?}",
            if two { "two" } else { "one" },
            shown
        );
        assert!(shown.len() >= 12, "rows shown: {}", shown.len());
        let bases: std::collections::HashSet<u32> =
            shown.iter().map(|r| r.3).collect();
        assert_eq!(bases.len(), 2, "both buffers were taken");
        for &&(_, row, p, base) in &shown {
            assert_eq!(p, mark(base, row), "row {row} of {base:#x}");
        }
    }
}

/// The scanout while Razboj draws the GL demo's icosahedron in tiles
/// into the frame it shows, and the core and the Ethernet port load the
/// DDR3 (issue 1523): on the board, rows went LATE only while Razboj
/// drew. Prints, one row ahead and two, the lines' times, the pair's
/// figures and Razboj's draw, for the arbiter with and without the
/// scanout's priority (`SCAN_PRIO`). Every line must come well inside
/// its row and no column starve, which this memory, at 24 cycles a
/// read, allows either way.
#[test]
fn the_scanout_while_razboj_draws_the_icosahedron() {
    use razboj::dl::decode;
    use razboj::op::Insn;
    let (sw, sh) = (1024usize, 480usize);
    let solid = ico_list::Solid::new();
    let mut out = [[0u32; ico_list::WORDS]; ico_list::MOST];
    let (n, _) =
        ico_list::frame(&solid, 0, 0, 0, ico_list::Box::SCREEN, &mut out);
    let ico: Vec<Insn> = out[..n].iter().map(|w| decode(w)).collect();
    let (words, count) = razboj::tiles::image(&ico, sw, sh);
    let plan = razboj_plan(&words, &[], count);
    let planned = 40 * plan.len() as u64;
    for two in [false, true] {
        let net = Net {
            scan: Some(Scan {
                base: 0x4200_0000,
                show_at: planned.min(6 * SCAN_LINE),
                two,
                ..Scan::default()
            }),
            ..Net::default()
        };
        let ran = run_all(
            &load_program(false),
            hello_program::DATA,
            b"",
            &[],
            planned + 1_000_000,
            net,
            &plan,
        );
        let (max, mean, late, n) = line_times(&ran.scan);
        let span = ran.scan.razboj_span.map(|(a, b)| b - a);
        eprintln!(
            "razboj ico, priority port {}, {} ahead: {n} lines, longest \
             {max} cycles, mean {mean}, {late} past a line, pair's longest \
             {} px, {} late, rows LATE {}, Razboj tiles {:?} over {:?} \
             cycles",
            vreteno32::board::SCAN_PRIO,
            if two { "two" } else { "one" },
            ran.scan.worst,
            ran.scan.lates,
            ran.scan.late_rows.len(),
            ran.scan.razboj_tile,
            span,
        );
        let [_, (t1, tiles)] = ran.scan.razboj_tile;
        assert!(tiles > 0 && t1 + 1 >= tiles, "Razboj drew: {t1} of {tiles}");
        assert_eq!(ran.scan.starved, None, "a column starved");
        assert!(2 * max < SCAN_LINE, "the longest line took {max}");
    }
}

/// The serial line's reset, in the flagship's cycles: a pulse of
/// 100 000, from the count of 2 000 000 to 2 100 000 in
/// `flagship/board/flagship.v`.
const BRK_PULSE: u64 = 100_000;

/// The serial line's reset in the middle of the board's load, as
/// `load --reset` gives the flagship (issue 1317): the core copying in
/// the DDR3, the Ethernet port sending, Razboj drawing, and the scanout
/// reading its lines, when the design and the scanout are reset and the
/// DDR3 controller, which that reset does not reach, is not. Once the
/// reset ends, the scanout must have its lines again: on the board, one
/// such reset in some twenty left no line arriving at all.
///
/// The reset lands at a different cycle in each run, so that across
/// them it meets the bus in different states.
#[test]
fn the_bus_answers_after_a_reset_in_the_middle_of_its_load() {
    let starts: Vec<u64> = std::env::var("BRK_STARTS")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect())
        .unwrap_or_else(|| vec![9 * SCAN_LINE]);
    for from in starts {
        let net = Net {
            scan: Some(Scan {
                base: 0x4200_0000,
                show_at: 6 * SCAN_LINE,
                ..Scan::default()
            }),
            reset_at: Some((from, BRK_PULSE)),
            ..Net::default()
        };
        let ran = run_all(
            &load_program(true),
            hello_program::DATA,
            b"",
            &[],
            from + BRK_PULSE + 6 * 6 * SCAN_LINE,
            net,
            &[],
        );
        let back = ran.reset_from.expect("the reset began") + BRK_PULSE;
        // The lines asked for once the reset has been over for a frame.
        let after: Vec<_> = ran
            .scan
            .lines
            .iter()
            .filter(|(_, asked, _)| {
                *asked > back + 12 * SCAN_LINE
                    && *asked + 3 * SCAN_LINE < ran.ran_for
            })
            .collect();
        let came = after.iter().filter(|(_, _, got)| got.is_some()).count();
        eprintln!(
            "reset at {from}: {} lines asked after it, {came} came, \
             stuck {:?}, frames sent {}",
            after.len(),
            ran.scan.stuck,
            ran.sent.len()
        );
        assert!(
            after.len() >= 10,
            "reset at {from}: only {} asked",
            after.len()
        );
        assert!(
            came + 1 >= after.len(),
            "reset at {from}: {came} of {} lines came",
            after.len()
        );
    }
}

/// `load --reset` after `load --reset`, as the board takes them (issue
/// 1532): the loader takes a program that copies in the DDR3, sends on
/// the Ethernet port and has Razboj draw, with the scanout reading its
/// lines, and the serial line's reset lands while it runs. The DDR3
/// controller, which that reset does not reach, keeps what it was
/// doing. The loader must then take the next image whole: acknowledge
/// every block, read back the sum it was sent, and run it.
///
/// The reset lands at a different distance into the first program in
/// each run, `RELOAD_AFTER` cycles, so that across them it meets the
/// bus in different states. Before the fix the second load failed after
/// 40 009 and 90 001; at 22 008 a write owes ten beats. A wider sweep,
/// 24 distances from 2 003 to 94 026 by 4 001, all recovered, 22 of
/// them with a write's beats owed.
#[test]
fn the_loader_takes_an_image_after_a_reset_in_the_middle_of_a_program() {
    let addr = 0x4000_0000;
    let busy = load_program(true);
    let first = stream(addr, &busy);
    let first_blocks = blocks(busy.len());
    let words = payload();
    let second = stream(addr, &words);
    let second_blocks = blocks(words.len());
    let sum = words.iter().fold(0u32, |s, w| s.wrapping_add(*w));
    let scan = || {
        Some(Scan {
            base: 0x4200_0000,
            show_at: 6 * SCAN_LINE,
            ..Scan::default()
        })
    };
    // When the first program starts, and how long a stream takes.
    let clean = run_all(
        boot_program::TEXT,
        boot_program::DATA,
        &first,
        &first_blocks,
        2_000_000,
        Net {
            scan: scan(),
            until_planned: true,
            ..Net::default()
        },
        &[Op::Wait(1_500_000)],
    );
    let ok = clean.said.find("ok 40000000").expect("the first loads");
    let started = clean.said_at[ok + "ok 40000000".len()];
    let typing = started;
    let afters: Vec<u64> = std::env::var("RELOAD_AFTER")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect())
        .unwrap_or_else(|| vec![22_008, 40_009, 90_001]);
    let mut bad = Vec::new();
    // Whether a reset landed with a write's beats still owed, the state
    // that left the controller one write behind.
    let mut half = false;
    for after in afters {
        let from = started + after;
        let ran = run_all(
            boot_program::TEXT,
            boot_program::DATA,
            &first,
            &first_blocks,
            from + BRK_PULSE + 2 * typing + 400_000,
            Net {
                scan: scan(),
                reset_at: Some((from, BRK_PULSE)),
                reload: Some((&second, &second_blocks)),
                ..Net::default()
            },
            &[],
        );
        let back = ran.reset_from.expect("the reset began") + BRK_PULSE;
        let tail: String = ran
            .said
            .chars()
            .zip(&ran.said_at)
            .filter(|(_, at)| **at >= back)
            .map(|(c, _)| c)
            .collect();
        let acks = tail.matches('K').count();
        let good = tail.contains(&format!("mem {sum:08x}\nok 40000000\nhi\n"));
        eprintln!(
            "reset {after} into the program, owing {:?}: {acks} of {} acks, \
             typed {}, {}: {:?}",
            ran.owed_at_reset,
            words.len() + 1,
            ran.typed,
            if good { "ran" } else { "FAILED" },
            tail.replace('K', "")
        );
        half |= ran.owed_at_reset.is_some_and(|(w, _, _)| w > 0);
        if !good {
            bad.push(after);
        }
    }
    assert!(bad.is_empty(), "the second load failed after {bad:?}");
    assert!(half, "no reset landed with a write's beats owed");
}

/// A program that times the core's loads from the DDR3 (issue 1209):
/// two thousand single-word loads, 64 bytes apart, each between two
/// reads of `mcycle` and used at once, and the longest said in hex.
fn load_wait_program() -> Vec<u32> {
    use vreteno32::isa::{
        add, addi, andi, bgeu, blt, bne, csrrs, halt, lui, lw, srli, sub, sw,
        CSR_MCYCLE, UART_BASE,
    };
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1: the serial port, for say
    li(&mut a, 5, 0x4300_0000);
    a.emit(addi(20, 0, 0)); // x20: the longest
    li(&mut a, 21, 2000);
    let each = a.label();
    let shorter = a.label();
    a.place(each);
    a.emit(csrrs(6, CSR_MCYCLE, 0));
    a.emit(lw(8, 5, 0));
    a.emit(add(9, 8, 0)); // the word, used
    a.emit(csrrs(7, CSR_MCYCLE, 0));
    a.emit(sub(7, 7, 6));
    a.to(shorter, |off| bgeu(20, 7, off));
    a.emit(addi(20, 7, 0));
    a.place(shorter);
    a.emit(addi(5, 5, 64));
    a.emit(addi(21, 21, -1));
    a.to(each, |off| bne(21, 0, off));
    // The longest, in eight hex digits and a newline.
    for k in (0..8).rev() {
        a.emit(srli(22, 20, 4 * k));
        a.emit(andi(22, 22, 15));
        a.emit(addi(23, 0, 10));
        let digit = a.label();
        a.emit(addi(3, 22, b'0' as i32));
        a.to(digit, |off| blt(22, 23, off));
        a.emit(addi(3, 22, b'a' as i32 - 10));
        a.place(digit);
        let wait = a.label();
        a.place(wait);
        a.emit(lw(2, 1, 0));
        a.to(wait, |off| blt(2, 0, off));
        a.emit(sw(3, 1, 0));
    }
    say(&mut a, b"\n");
    a.emit(halt());
    a.words()
}

/// What the scanout's bursts cost the core (issue 1209): the longest a
/// single load from the DDR3 waits, with no scanout and with the
/// scanout fetching lines of the board's length. A burst holds the DDR3
/// path for its beats, so a load behind one waits for it: 88 cycles
/// with no scanout, and beside it 88 with bursts of 16, 94 with the
/// flagship's 64 and 153 with 128.
#[test]
fn a_core_load_waits_behind_the_scanout() {
    let text = load_wait_program();
    let longest = |scan: Option<Scan>| -> u32 {
        let net = Net {
            scan,
            ..Net::default()
        };
        let ran = run_all(&text, &[], b"", &[], 40 * SCAN_LINE, net, &[]);
        let line = ran.said.lines().next().unwrap_or("");
        u32::from_str_radix(line, 16)
            .unwrap_or_else(|_| panic!("said {:?}", ran.said))
    };
    let alone = longest(None);
    let beside = longest(Some(Scan {
        base: 0x4200_0000,
        show_at: SCAN_LINE,
        ..Scan::default()
    }));
    eprintln!(
        "a core load waits at most {alone} cycles alone, {beside} beside \
         the scanout"
    );
    assert!(beside < alone + 32, "a load waited {beside} cycles");
}

/// A program that times the core's loads from the data memory (#1755):
/// 512 single-word loads walking up from `DATA_BASE`, each between two
/// reads of `mcycle` and used at once, and the shortest said in hex.
fn dmem_load_program() -> Vec<u32> {
    use vreteno32::isa::{
        add, addi, andi, bgeu, blt, bne, csrrs, halt, lui, lw, srli, sub, sw,
        CSR_MCYCLE, UART_BASE,
    };
    use vreteno32::model::DATA_BASE;
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1: the serial port, for say
    li(&mut a, 5, DATA_BASE);
    a.emit(addi(20, 0, -1)); // x20: the shortest, from the largest
    li(&mut a, 21, 512);
    let each = a.label();
    let longer = a.label();
    a.place(each);
    a.emit(csrrs(6, CSR_MCYCLE, 0));
    a.emit(lw(8, 5, 0));
    a.emit(add(9, 8, 0)); // the word, used
    a.emit(csrrs(7, CSR_MCYCLE, 0));
    a.emit(sub(7, 7, 6));
    a.to(longer, |off| bgeu(7, 20, off));
    a.emit(addi(20, 7, 0));
    a.place(longer);
    a.emit(addi(5, 5, 4));
    a.emit(addi(21, 21, -1));
    a.to(each, |off| bne(21, 0, off));
    // The shortest, in eight hex digits and a newline.
    for k in (0..8).rev() {
        a.emit(srli(22, 20, 4 * k));
        a.emit(andi(22, 22, 15));
        a.emit(addi(23, 0, 10));
        let digit = a.label();
        a.emit(addi(3, 22, b'0' as i32));
        a.to(digit, |off| blt(22, 23, off));
        a.emit(addi(3, 22, b'a' as i32 - 10));
        a.place(digit);
        let wait = a.label();
        a.place(wait);
        a.emit(lw(2, 1, 0));
        a.to(wait, |off| blt(2, 0, off));
        a.emit(sw(3, 1, 0));
    }
    say(&mut a, b"\n");
    a.emit(halt());
    a.words()
}

/// The data memory answers a read from its block RAM's own output
/// register (#1755): the beat crosses to the router in the cycle it
/// leaves the memory, where it went through a registered channel
/// first, a cycle more. The figure is the shortest window between the
/// two reads of `mcycle` around one load, the reads and the use of the
/// word included, so it is the load's latency plus a fixed overhead:
/// 15 cycles, where it was 16 before.
#[test]
fn a_data_memory_load_answers_from_the_block_ram() {
    let text = dmem_load_program();
    let ran =
        run_all(&text, &[], b"", &[], 40 * SCAN_LINE, Net::default(), &[]);
    let line = ran.said.lines().next().unwrap_or("");
    let shortest = u32::from_str_radix(line, 16)
        .unwrap_or_else(|_| panic!("said {:?}", ran.said));
    eprintln!("a data memory load's window is at least {shortest} cycles");
    assert_eq!(shortest, 15, "a data memory load's window: {shortest}");
}

/// EGL's machine on the board (issue 996): `eglboard.rs` writes a
/// rectangle into Razboj's display list through the board's machine at
/// the second buffer's rows, has Razboj draw it, points the scanout
/// there and waits for the blanking, as a swap does; and the pixels,
/// the scanout's base and its show bit read back as a swap leaves them.
#[test]
fn the_board_machine_draws_shows_and_waits_for_the_blanking() {
    let net = Net {
        video: true,
        ..Net::default()
    };
    let ran = run_all(
        eglboard_program::TEXT,
        eglboard_program::DATA,
        b"",
        &[],
        200_000,
        net,
        &[],
    );
    assert!(ran.halted_at.is_some(), "and halted: {}", ran.said);
    assert_eq!(ran.said, "inside ff005aa5\nbase 42200000\negl board ok\n");
}

/// The instruction cache timed by the core (issue 1320): the board
/// program that gives the board's figures, run here on the simulated
/// board, so that it is known to say four lines, and what they are in
/// simulation.
///
/// Each run retires the same 3004 instructions: the loop's 3000, its
/// count, the `fence.i` or the nop in its place, and a counter read. A
/// cold run takes the 1024 cycles the tags take to clear, and its
/// misses, more than the warm run after it: 8077 against 7036 from the
/// data memory, 8149 against 7084 from the DDR3. Warm, the loop runs at
/// 2.34 cycles an instruction from either memory, below `icache_test`'s
/// figure, since the routine starts its loop at the start of a line and
/// `icache_test`'s loop starts a word in.
#[test]
fn the_cache_loop_is_timed_by_the_core() {
    let ran = run(cpi_program::TEXT, cpi_program::DATA, b"", 200_000);
    assert!(ran.halted_at.is_some(), "and halted: {}", ran.said);
    let of = |what: &str| -> (u32, u32) {
        let line = ran
            .said
            .lines()
            .find_map(|l| l.strip_prefix(&format!("cpi {what} ")))
            .unwrap_or_else(|| panic!("no line for {what}: {}", ran.said));
        let mut n = line.split(' ').map(|n| n.parse().expect("a number"));
        (n.next().expect("cycles"), n.next().expect("instret"))
    };
    let (dc, dw, rc, rw) = (
        of("dmem cold"),
        of("dmem warm"),
        of("ddr3 cold"),
        of("ddr3 warm"),
    );
    for (what, (_, i)) in [
        ("dmem cold", dc),
        ("dmem warm", dw),
        ("ddr3 cold", rc),
        ("ddr3 warm", rw),
    ] {
        assert_eq!(i, 3004, "{what}: the instructions retired");
    }
    for (what, cold, warm) in [("dmem", dc, dw), ("ddr3", rc, rw)] {
        assert!(
            cold.0 >= warm.0 + 1024,
            "{what}: cold {} takes the tags' clear over warm {}",
            cold.0,
            warm.0
        );
        assert!(
            warm.0 < 3 * warm.1,
            "{what}: warm, {} cycles for {} instructions",
            warm.0,
            warm.1
        );
    }
}

/// The data cache stays true when another host writes the DDR3 (issue
/// 1275). The JTAG host writes a word of the DDR3, then a flag in the
/// data memory, which no cache holds; the second write starts after the
/// first is answered, and the snoop holds that answer until the core's
/// copy of the line is gone.
///
/// In the first program the core reads the word until it is the new
/// value, and halts; the word is cached after the first read, so the
/// write lands on a line the cache holds. In the second the core reads
/// a word of another page in the same line, then the word, then the
/// flag, round and round, so that every read of the word fills the line
/// again; once it sees the flag it reads the word once more, from the
/// line it last filled, and halts only if that is the new value. With
/// the write swept over three hundred cycles, it meets the fills in
/// both orders: answered before a fill asks, and while one is out.
///
/// The model's memory takes a read's words when it takes the read's
/// address, as the controller may (issue 1424), so a fill that is out
/// when the write lands brings the old word, and the core must not keep
/// it. Without that drop the second program reads the old word at the
/// write at 100; with the drop taken only on a beat, and not while the
/// fill waits for its first, it did too (issue 1429).
#[test]
fn the_data_cache_sees_another_hosts_write() {
    use vreteno32::isa::{addi, beq, bne, halt, lui, lw};
    const WORD: u32 = 0x4000_0000;
    const FLAG: u32 = 0x1100;
    const NEW: u32 = 0x123;
    let held = [
        lui(5, WORD >> 12),
        addi(7, 0, NEW as i32),
        lw(6, 5, 0),
        bne(6, 7, -4),
        halt(),
    ];
    let filled = [
        lui(5, WORD >> 12),
        lui(9, (WORD + 0x1000) >> 12), // the same line, another page
        addi(7, 0, NEW as i32),
        lui(11, FLAG >> 12),
        lw(8, 9, 0),
        lw(6, 5, 0),
        lw(10, 11, (FLAG & 0xfff) as i32),
        beq(10, 0, -12),
        lw(6, 5, 0),
        bne(6, 7, 0), // the old word: round here until the limit
        halt(),
    ];
    let mut runs: Vec<(&[u32], u64)> = vec![(&held, 300), (&held, 2000)];
    for wait in (100..400).step_by(3) {
        runs.push((&filled, wait));
    }
    for (text, wait) in runs {
        let plan = [Op::Wait(wait), Op::Write(WORD, NEW), Op::Write(FLAG, 1)];
        let ran = run_debugged(text, &[], wait + 6000, &plan);
        assert!(
            ran.halted_at.is_some(),
            "the core read the old word, the write at {wait} \
             (program of {} words)",
            text.len()
        );
    }
}

/// A burst over the remote peripheral is refused, so an unserved remote
/// does not hold the serial port (issues 1412, 1436). On the board, a
/// stale base sent the scanout's lines into the peripheral page, and the
/// core's printing stopped for 62 s (#1317): a line there is ten bursts
/// of 64 beats over `0x3000` to `0x39ff`, the whole page; `LiteBridge`
/// takes one burst at a time; and the remote peripheral, at `0x3300`,
/// waits `REMOTE_WAIT`, a second, for a program on the network before
/// it answers a beat itself, so a burst over it held the page for 64 of
/// them. The board's map now says the remote takes single beats only,
/// and the bridge answers a burst to it `SlvErr` at once. Here the line
/// is given at `0x3000` with the pair's window opened to the whole
/// address space, which puts the same bursts on the bus as the stale
/// base did, and the third slot answers as the flagship's does. With no
/// program serving the remote, the printing goes on through the line,
/// and no request goes out for the burst; with one, the same.
#[test]
fn a_burst_over_the_unserved_remote_does_not_hold_the_serial_port() {
    let frame = 6 * SCAN_LINE;
    let run = |serve: bool| {
        let net = Net {
            scan: Some(Scan {
                base: 0x3000,
                show_at: frame,
                ..Scan::default()
            }),
            video: true,
            serve,
            ..Net::default()
        };
        run_all_in::<0, 0x1_0000_0000>(
            chatter_program::TEXT,
            chatter_program::DATA,
            b"",
            &[],
            5 * frame,
            net,
            &[],
        )
    };
    for serve in [false, true] {
        let ran = run(serve);
        let asked_at = ran.scan.lines[0].1;
        assert_eq!(ran.scan.lines[0].0, 0x3000, "the line asked");
        let last = *ran.said_at.last().expect("it printed");
        assert!(
            last > asked_at + 2 * frame && last + SCAN_LINE > ran.ran_for,
            "served {serve}: the printing goes on past the line, asked \
             at {asked_at}: the last byte at {last} of {}",
            ran.ran_for
        );
        // The longest silence while the line is fetched is a few lines'
        // time, not a remote's wait.
        let worst = ran
            .said_at
            .windows(2)
            .filter(|w| w[1] > asked_at)
            .map(|w| w[1] - w[0])
            .max()
            .unwrap_or(0);
        assert!(worst < 2 * SCAN_LINE, "served {serve}: a gap of {worst}");
        assert_eq!(ran.sent.len(), 0, "served {serve}: no request for a burst");
    }
}

/// The data cache keeps the core's own order (issue 1431). Execute
/// reads a line's word, tag and valid bit a cycle before writeback uses
/// them, in the cycle writeback may be writing them, so writeback takes
/// that cycle's writes over what was read. Each case runs right behind
/// the write it must see, on a line a load has just filled: a load
/// behind a store to its word; byte and halfword stores behind one to
/// the same word, whose merge takes the word; and a store behind the
/// load whose fill keeps its line, which must find the line there and
/// write into it.
#[test]
fn the_data_cache_keeps_the_cores_own_order() {
    use vreteno32::isa::{addi, bne, halt, jal, lui, lw, sb, sh, sw};
    let cases: [(&str, Vec<u32>, u32, u32); 4] = [
        (
            "a load behind a store",
            vec![addi(8, 0, 0x222), sw(8, 5, 0), lw(9, 5, 0)],
            9,
            8,
        ),
        (
            "sb, sb at +1, lw",
            vec![
                addi(10, 0, 0x33),
                addi(11, 0, 0x44),
                sb(10, 5, 0),
                sb(11, 5, 1),
                lw(12, 5, 0),
                lui(13, 0x4000 >> 12),
                addi(13, 13, 0x433),
            ],
            12,
            13,
        ),
        (
            "sh, sb at +3, lw",
            vec![
                addi(10, 0, 0x55),
                addi(11, 0, 0x66),
                sh(10, 5, 0),
                sb(11, 5, 3),
                lw(12, 5, 0),
                lui(13, 0x6600_0000 >> 12),
                addi(13, 13, 0x55),
            ],
            12,
            13,
        ),
        (
            "a store behind its line's fill",
            vec![
                addi(8, 0, 0x222),
                lw(14, 5, 16),
                sw(8, 5, 16),
                lw(15, 5, 16),
            ],
            15,
            8,
        ),
    ];
    for (what, body, got, want) in cases {
        // The word at 0x4000_0000 is 0x111, and its line in the cache.
        let mut p = vec![lui(5, 0x4000_0000 >> 12), addi(6, 0, 0x111)];
        p.extend([sw(6, 5, 0), lw(7, 5, 0)]);
        p.extend(body);
        // A wrong word: round the last instruction until the limit.
        p.extend([bne(got, want, 8), halt(), jal(0, 0)]);
        let ran = run_debugged(&p, &[], 6000, &[]);
        assert!(ran.halted_at.is_some(), "{what}: a word from before");
    }
}

/// A load or store whose base register is outside the DDR3 and whose
/// address is inside it keeps the core's order there too (issue 1463).
/// The cache used to be chosen from the base register's top bits, so
/// such a load went straight to the bus while a store to its word was
/// still posted, and could read the word from before it; and such a
/// store did not write a line the cache held, so a load through a DDR3
/// base read the old word from the cache.
#[test]
fn a_base_outside_the_ddr3_keeps_the_order_inside_it() {
    use vreteno32::isa::{addi, bne, halt, jal, lui, lw, sw};
    let cases: [(&str, Vec<u32>, u32, u32); 3] = [
        (
            "a store, then a load of its word through a base below",
            vec![addi(8, 0, 0x222), sw(8, 5, 0x100), lw(9, 16, 0x200)],
            9,
            8,
        ),
        (
            "a store, then a load of its word through a base above",
            vec![addi(8, 0, 0x333), sw(8, 5, 0x100), lw(9, 17, -0x700)],
            9,
            8,
        ),
        (
            "a store through a base below into a line the cache holds",
            vec![
                lw(14, 5, 0x100),
                addi(8, 0, 0x444),
                sw(8, 16, 0x200),
                lw(9, 5, 0x100),
            ],
            9,
            8,
        ),
    ];
    for (what, body, got, want) in cases {
        // x5 = 0x4000_0000; x16 = 0x3fff_ff00, x16 + 0x200 = 0x4000_0100;
        // x17 = 0x4000_0800, x17 - 0x700 = 0x4000_0100. The word there is
        // 0x111 to start.
        let mut p = vec![
            lui(5, 0x4000_0000 >> 12),
            lui(16, 0x4000_0000 >> 12),
            addi(16, 16, -0x100),
            lui(17, 0x4000_0000 >> 12),
            addi(17, 17, 0x7ff),
            addi(17, 17, 1),
            addi(6, 0, 0x111),
            sw(6, 5, 0x100),
            lw(7, 5, 0x100),
        ];
        p.extend(body);
        // A wrong word: round the last instruction until the limit.
        p.extend([bne(got, want, 8), halt(), jal(0, 0)]);
        let ran = run_debugged(&p, &[], 6000, &[]);
        assert!(ran.halted_at.is_some(), "{what}: a word from before");
    }
}

/// A device's load waits for the stores the core has posted (#1815):
/// nothing on the bus keeps a read behind a write, so a load that went
/// on could reach a device ahead of the store before it. A hundred
/// rounds of a store to the timer's compare register and a load of its
/// count take 2609 cycles; without the wait (issue 1463) they took
/// 1709, and before the data cache took every load 1609.
#[test]
fn a_device_load_waits_for_posted_stores() {
    use vreteno32::isa::{addi, bne, halt, lui, lw, sw};
    let mut p = vec![
        lui(6, 0x0200_c000 >> 12),
        addi(6, 6, -8),
        lui(8, 0x0200_4000 >> 12),
        addi(10, 0, 100),
    ];
    p.extend([sw(0, 8, 0), lw(7, 6, 0), addi(10, 10, -1), bne(10, 0, -12)]);
    p.push(halt());
    let ran = run_debugged(&p, &[], 200_000, &[]);
    let took = ran.halted_at.expect("the loop halts");
    // At least 2500: a load that went on without waiting would take
    // about 1709 again.
    assert!(
        (2500..=2700).contains(&took),
        "a hundred device rounds took {took} cycles"
    );
}

/// A random mix of loads and stores of every width over two lines of
/// the DDR3 and the same two lines a page on, which share their places
/// in the data cache, so lines are filled, hit, written into and put
/// out by each other (issue 1431). Rust keeps the memory as the program
/// should see it, and the program checks every load against it,
/// rounding a last instruction until the limit on a wrong word. Half
/// the stores have a load of their word right behind them, and half the
/// narrow ones another narrow store to the same word right behind them.
#[test]
fn random_loads_and_stores_through_the_data_cache() {
    use std::collections::HashMap;
    use vreteno32::isa::{
        addi, bne, halt, jal, lb, lbu, lh, lhu, lui, lw, sb, sh, sw,
    };
    let li = |rd: u32, v: u32| {
        let hi = v.wrapping_add(0x800) >> 12;
        let lo = v.wrapping_sub(hi << 12) as i32;
        [lui(rd, hi), addi(rd, rd, lo)]
    };
    for seed in 0..8u64 {
        let mut s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut rnd = move |n: u32| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n as u64) as u32
        };
        let mut mem: HashMap<u32, u8> = HashMap::new();
        let mut p = vec![];
        p.extend(li(5, 0x4000_0000));
        p.extend(li(9, 0x4000_1000));
        let mut checks = vec![];
        // A width of 1, 2 or 4 bytes, and an address aligned to it.
        let place = |rnd: &mut dyn FnMut(u32) -> u32| {
            let w = [1u32, 2, 4][rnd(3) as usize];
            let base = [5u32, 9][rnd(2) as usize];
            (w, base, rnd(32 / w) * w)
        };
        let st = |w: u32, rs: u32, base: u32, off: u32| match w {
            1 => sb(rs, base, off as i32),
            2 => sh(rs, base, off as i32),
            _ => sw(rs, base, off as i32),
        };
        let put = |mem: &mut HashMap<u32, u8>, a: u32, w: u32, v: u32| {
            for i in 0..w {
                mem.insert(a + i, (v >> (8 * i)) as u8);
            }
        };
        let at = |base: u32, off: u32| {
            if base == 5 {
                0x4000_0000 + off
            } else {
                0x4000_1000 + off
            }
        };
        while p.len() < 900 {
            let (w, base, off) = place(&mut rnd);
            let v = rnd(u32::MAX);
            if rnd(2) == 0 {
                // A store, perhaps a narrow one behind it in its word,
                // perhaps a load of its word behind them.
                p.extend(li(6, v));
                let pair = w < 4 && rnd(2) == 0;
                let (w2, off2, v2) =
                    ([1u32, 2][rnd(2) as usize], off & !3, rnd(u32::MAX));
                let off2 = off2 + rnd(4 / w2) * w2;
                if pair {
                    p.extend(li(8, v2));
                }
                p.push(st(w, 6, base, off));
                put(&mut mem, at(base, off), w, v);
                if pair {
                    p.push(st(w2, 8, base, off2));
                    put(&mut mem, at(base, off2), w2, v2);
                }
                if rnd(2) == 0 {
                    p.push(lw(7, base, (off & !3) as i32));
                    let a = at(base, off & !3);
                    let want = (0..4).fold(0u32, |x, i| {
                        x | (*mem.get(&(a + i)).unwrap_or(&0) as u32) << (8 * i)
                    });
                    p.extend(li(20, want));
                    checks.push(p.len());
                    p.push(bne(7, 20, 0));
                }
            } else {
                // A load of any width, signed or not.
                let signed = rnd(2) == 0;
                let a = at(base, off);
                let raw = (0..w).fold(0u32, |x, i| {
                    x | (*mem.get(&(a + i)).unwrap_or(&0) as u32) << (8 * i)
                });
                let (ld, want) = match (w, signed) {
                    (1, true) => {
                        (lb(7, base, off as i32), raw as u8 as i8 as u32)
                    }
                    (1, false) => (lbu(7, base, off as i32), raw),
                    (2, true) => {
                        (lh(7, base, off as i32), raw as u16 as i16 as u32)
                    }
                    (2, false) => (lhu(7, base, off as i32), raw),
                    _ => (lw(7, base, off as i32), raw),
                };
                p.push(ld);
                p.extend(li(20, want));
                checks.push(p.len());
                p.push(bne(7, 20, 0));
            }
        }
        p.push(halt());
        let fail = p.len();
        p.push(jal(0, 0));
        for at in &checks {
            let (rs1, rs2) = (7, 20);
            p[*at] = bne(rs1, rs2, ((fail - at) * 4) as i32);
        }
        let ran = run_debugged(&p, &[], 200_000, &[]);
        assert!(
            ran.halted_at.is_some(),
            "seed {seed}: a load read a wrong word ({} checks)",
            checks.len()
        );
    }
}

/// A program that checks itself (issue 1408): `eq` loads a value and
/// branches to a last instruction that rounds until the limit when a
/// register is not it, so a run that halts passed every check.
struct Checked {
    p: Vec<u32>,
    /// Where each check's branch goes, and the register it checks.
    checks: Vec<(usize, u32)>,
}

impl Checked {
    fn new() -> Self {
        Checked {
            p: vec![],
            checks: vec![],
        }
    }

    fn op(&mut self, w: u32) -> &mut Self {
        self.p.push(w);
        self
    }

    /// `rd` gets `v`.
    fn li(&mut self, rd: u32, v: u32) -> &mut Self {
        use vreteno32::isa::{addi, lui};
        let hi = v.wrapping_add(0x800) >> 12;
        let lo = v.wrapping_sub(hi << 12) as i32;
        self.op(lui(rd, hi)).op(addi(rd, rd, lo))
    }

    /// Fail unless `r` holds `v`; x31 is the check's.
    fn eq(&mut self, r: u32, v: u32) -> &mut Self {
        self.li(31, v);
        self.checks.push((self.p.len(), r));
        self.op(0)
    }

    fn done(&mut self) -> Vec<u32> {
        use vreteno32::isa::{bne, halt, jal};
        self.op(halt());
        let fail = self.p.len();
        self.op(jal(0, 0));
        let mut p = self.p.clone();
        for &(at, r) in &self.checks {
            p[at] = bne(r, 31, ((fail - at) * 4) as i32);
        }
        p
    }
}

/// The A instructions on the DDR3 are exclusive pairs the monitor
/// answers (issue 1408): `lr.w` then `sc.w` stores and gives zero; a
/// second `sc.w`, with the reservation used up, gives one and stores
/// nothing; `amoadd.w` and `amoswap.w` give the old word and store the
/// new. No hold runs out and nothing fails at the monitor: the second
/// `sc.w` fails in the core, whose own reservation the first used up,
/// and never reaches the bus.
#[test]
fn the_a_instructions_on_the_ddr3_are_exclusive_pairs() {
    use vreteno32::isa::{addi, amoadd_w, amoswap_w, lr_w, lw, sc_w, sw};
    let p = Checked::new()
        .li(5, 0x4000_0000)
        .li(6, 5)
        .op(sw(6, 5, 0))
        .op(lr_w(7, 5))
        .eq(7, 5)
        .li(8, 9)
        .op(sc_w(9, 5, 8))
        // The result used at once, as `bnez` on it would.
        .op(addi(12, 9, 0))
        .eq(12, 0)
        .eq(9, 0)
        .op(lw(10, 5, 0))
        .eq(10, 9)
        .op(sc_w(11, 5, 6))
        .eq(11, 1)
        .op(lw(10, 5, 0))
        .eq(10, 9)
        .li(12, 3)
        .op(amoadd_w(13, 5, 12))
        .eq(13, 9)
        .op(lw(14, 5, 0))
        .eq(14, 12)
        .op(amoswap_w(15, 5, 6))
        .eq(15, 12)
        .op(lw(14, 5, 0))
        .eq(14, 5)
        .done();
    let ran = run_debugged(&p, &[], 20_000, &[]);
    assert!(ran.halted_at.is_some(), "a check failed");
    assert_eq!(ran.xfails, 0, "the second sc.w failed in the core");
    assert_eq!(ran.htimeouts, 0, "every hold ended at its write");
}

/// A reset of one cycle leaves nothing of the program before it, whatever
/// waits for the bus as it comes (issue 2281): a load, from the DDR3, the data
/// memory or the timer; an AMO and an exclusive `sc.w` on the DDR3; and a
/// write to the timer (issue 2289). The reset lands at each cycle of the
/// program in turn. The first instruction to retire after it has to be the one
/// at zero, so nothing is left in any stage of the core, and the program has to
/// run again to its end: it halts only if its checks pass, and not before as
/// many cycles as it has instructions.
#[test]
fn a_reset_of_one_cycle_leaves_nothing_to_retire() {
    use vreteno32::isa::{addi, amoadd_w, disasm, lr_w, lw, sc_w, sw};
    let p = Checked::new()
        .li(5, 0x4000_0000)
        .li(6, 5)
        .op(sw(6, 5, 0))
        .op(lw(10, 5, 0))
        .eq(10, 5)
        .op(lr_w(7, 5))
        .li(8, 9)
        .op(sc_w(9, 5, 8))
        .eq(9, 0)
        .li(12, 3)
        .op(amoadd_w(13, 5, 12))
        .eq(13, 9)
        // The data memory.
        .li(15, 0x1000)
        .op(sw(6, 15, 0))
        .op(lw(16, 15, 0))
        .eq(16, 5)
        // The timer: the compare's low word, whose high word is all ones, so
        // no interrupt is near; then the count.
        .li(20, 0x0200_4000)
        .op(sw(6, 20, 0))
        .op(lw(21, 20, 0))
        .eq(21, 5)
        .li(22, 0x0200_c000)
        .op(lw(23, 22, -8))
        .op(addi(23, 23, 0))
        .done();
    let whole = run_debugged(&p, &[], 20_000, &[]);
    let end = whole.halted_at.expect("a check failed without a reset");
    // All but the last, where a check that fails goes round.
    let instructions = p.len() as u64 - 1;
    let mut wrong = Vec::new();
    for from in 1..end {
        let net = Net {
            reset_at: Some((from, 1)),
            ..Net::default()
        };
        let ran = run_all(&p, &[], b"", &[], from + 4 * end, net, &[]);
        assert_eq!(ran.reset_from, Some(from), "the reset began");
        match ran.first_after_reset {
            Some((0, _)) => {}
            Some((pc, ir)) => {
                wrong.push(format!("{from}: {} at {pc:#x} is left", disasm(ir)))
            }
            None => wrong.push(format!("{from}: nothing retires after it")),
        }
        if ran.halted_at.is_none_or(|at| at < from + instructions) {
            wrong.push(format!("{from}: halts at {:?}", ran.halted_at));
        }
    }
    assert!(
        wrong.is_empty(),
        "of {end} cycles, at\n{}",
        wrong.join("\n")
    );
}

/// Another host's write breaks a reservation (issue 1408). The program
/// takes `lr.w`, waits longer than the arbiter's hold, and only then
/// tries `sc.w`; the JTAG host's write to the word, held until the
/// hold runs out, lands between, and `sc.w` gives one and leaves the
/// JTAG host's word.
#[test]
fn another_hosts_write_breaks_a_reservation() {
    use vreteno32::isa::{addi, bne, lr_w, lw, sc_w};
    let p = Checked::new()
        .li(5, 0x4000_0000)
        .op(lr_w(7, 5))
        .li(10, 200)
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -4))
        .li(8, 9)
        .op(sc_w(9, 5, 8))
        // The result used at once: a failure must not read as success.
        .op(addi(12, 9, 0))
        .eq(12, 1)
        .eq(9, 1)
        .op(lw(11, 5, 0))
        .eq(11, 0x77)
        .done();
    let plan = [Op::Wait(60), Op::Write(0x4000_0000, 0x77)];
    let ran = run_debugged(&p, &[], 20_000, &plan);
    assert!(ran.halted_at.is_some(), "a check failed");
    assert_eq!(ran.htimeouts, 1, "the hold ran out, so the write went");
    assert_eq!(ran.xfails, 1, "and the sc.w failed at the monitor");
}

/// The other host's writes to the line an AMO works on make it try
/// again, and it loses no count (issue 1408). The program adds one to a
/// word fifty times with `amoadd.w`; the JTAG host writes the next word
/// of its line three times, at offsets swept over the run, which a pair
/// meets when the two are granted in one cycle. Every run ends with the
/// count exact and no hold run out, and across the sweep some pair
/// failed and was tried again.
#[test]
fn amos_lose_no_count_to_the_other_hosts_writes() {
    use vreteno32::isa::{addi, amoadd_w, bne, lw};
    let p = Checked::new()
        .li(5, 0x4000_0000)
        .li(6, 1)
        .li(10, 50)
        .op(amoadd_w(0, 5, 6))
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -8))
        .op(lw(11, 5, 0))
        .eq(11, 50)
        .done();
    let mut retried = 0;
    for start in (40..200).step_by(3) {
        let mut plan = vec![];
        for k in 0..3u32 {
            plan.push(Op::Wait(if k == 0 { start } else { 37 }));
            plan.push(Op::Write(0x4000_0004, k));
        }
        let ran = run_debugged(&p, &[], 40_000, &plan);
        assert!(ran.halted_at.is_some(), "the count, from {start}");
        assert_eq!(ran.htimeouts, 0, "no hold ran out, from {start}");
        assert!(!ran.amo_shared, "a read went with the read again, {start}");
        retried += ran.xfails;
    }
    assert!(retried > 0, "some pair was tried again across the sweep");
}

/// The same from the data memory, with the instruction cache emptied
/// by `fence.i` every round, so that the loop's lines are fetched over
/// the bus again each time (issue 1408): no add is lost and no hold
/// runs out. No pair fails here, though, at any offset tried: from the
/// data memory the other host's write is never granted in the cycle of
/// an AMO's exclusive read, which is what fails one. So an AMO reading
/// again while a fill could go is not reached here; the core keeps every
/// other read back from the cycle the read again may go until its
/// answer, by construction. The directed tests below make every AMO read
/// again, and reach no such read either (#1474).
#[test]
fn amos_from_the_bus_lose_no_count() {
    use vreteno32::isa::{addi, amoadd_w, bne, fence_i, jalr, lui, lw};
    let body: Vec<u8> = Checked::new()
        .li(5, 0x4000_0000)
        .li(6, 1)
        .li(10, 20)
        .op(fence_i())
        .op(amoadd_w(0, 5, 6))
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -12))
        .op(lw(11, 5, 0))
        .eq(11, 20)
        .done()
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let boot = [lui(1, 0x1000 >> 12), jalr(0, 1, 0)];
    for start in (40..1500).step_by(23) {
        let mut plan = vec![];
        for k in 0..20u32 {
            plan.push(Op::Wait(if k == 0 { start } else { 61 }));
            plan.push(Op::Write(0x4000_0004, k));
        }
        let ran = run_debugged(&boot, &body, 60_000, &plan);
        assert!(ran.halted_at.is_some(), "the count, from {start}");
        assert_eq!(ran.htimeouts, 0, "no hold ran out, from {start}");
        assert!(!ran.amo_shared, "a read went with the read again, {start}");
    }
}

/// The same loop run from the DDR3, where its fetches are fills over
/// the bus with the controller's latency (issue 1408): the boot memory
/// writes the loop there and jumps to it. Every run ends with the count
/// exact, no hold run out, and no other read of the core's sent while
/// an AMO's read again was to go or out, which the harness checks every
/// cycle. An AMO reads again only when the other host's write was
/// granted in its exclusive read's cycle, which this sweep reaches about
/// once; the directed tests below make every AMO read again (#1474).
#[test]
fn amos_from_the_ddr3_lose_no_count() {
    use vreteno32::isa::{addi, amoadd_w, bne, fence, fence_i, jalr, lw, sw};
    let body = Checked::new()
        .li(5, 0x4000_0000)
        .li(6, 1)
        .li(10, 20)
        .op(amoadd_w(0, 5, 6))
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -8))
        .op(lw(11, 5, 0))
        .eq(11, 20)
        .done();
    let mut boot = Checked::new();
    boot.li(8, 0x4001_0000);
    for (i, &w) in body.iter().enumerate() {
        boot.li(7, w).op(sw(7, 8, (i * 4) as i32));
    }
    boot.op(fence()).op(fence_i()).op(jalr(0, 8, 0));
    let boot = boot.p.clone();
    let mut rereads = 0;
    for start in (200..1600).step_by(13) {
        let mut plan = vec![];
        for k in 0..20u32 {
            plan.push(Op::Wait(if k == 0 { start } else { 47 }));
            plan.push(Op::Write(0x4000_0004, k));
        }
        let ran = run_debugged(&boot, &[], 80_000, &plan);
        assert!(ran.halted_at.is_some(), "the count, from {start}");
        assert_eq!(ran.htimeouts, 0, "no hold ran out, from {start}");
        assert!(!ran.amo_shared, "a read went with the read again, {start}");
        rereads += ran.amo_rereads;
    }
    println!("reads again across the sweep: {rereads}");
}

/// Every AMO reads again, in code whose next line is still to be filled
/// (issue 1474). The monitor fails every other exclusive write, so each
/// AMO's first write fails and it reads its word again. The AMOs are
/// straight-line code in the DDR3, each the last of a line of sixteen
/// bytes, run cold. Every AMO reads again, the count is exact, no hold
/// runs out, and no other read of the core's goes while a read again is
/// to go or out, which the harness checks every cycle. The next line's
/// fill has gone by then: the fetch runs ahead of the stalled pipeline.
#[test]
fn every_amo_reads_again_ending_a_line() {
    use vreteno32::isa::{addi, amoadd_w, fence, fence_i, jalr, lw, sw};
    const N: u32 = 16;
    let mut body = Checked::new();
    body.li(5, 0x4000_0000).li(6, 1);
    // Up to the next line's start, so each AMO ends a line.
    while !(body.p.len() * 4).is_multiple_of(16) {
        body.op(addi(0, 0, 0));
    }
    for _ in 0..N {
        body.op(addi(0, 0, 0))
            .op(addi(0, 0, 0))
            .op(addi(0, 0, 0))
            .op(amoadd_w(0, 5, 6));
    }
    body.op(lw(11, 5, 0)).eq(11, N);
    let body = body.done();
    let mut boot = Checked::new();
    boot.li(8, 0x4001_0000);
    for (i, &w) in body.iter().enumerate() {
        boot.li(7, w).op(sw(7, 8, (i * 4) as i32));
    }
    boot.op(fence()).op(fence_i()).op(jalr(0, 8, 0));
    let boot = boot.p.clone();
    ALTERNATE.with(|a| a.set(true));
    let ran = run_debugged(&boot, &[], 80_000, &[]);
    ALTERNATE.with(|a| a.set(false));
    assert!(ran.halted_at.is_some(), "the count was wrong");
    assert_eq!(ran.htimeouts, 0, "no hold ran out");
    assert!(
        ran.xfails >= N,
        "every AMO's first write failed: {}",
        ran.xfails
    );
    assert!(
        ran.amo_rereads >= N,
        "every AMO read again: {}",
        ran.amo_rereads
    );
    assert!(!ran.amo_shared, "a read went with an AMO's read again");
}

/// An AMO reads again while a page walk is due (issue 1474). Two 4 MiB
/// pages map the DDR3 as it is, and supervisor mode runs a store, then
/// `gap` no-ops, then an AMO in the last word of the first page, with
/// the next instruction the second page's first, which the TLB does not
/// hold. The fetch's walk waits for every store to be answered, the
/// AMO's own write among them, which the monitor fails; across the gaps
/// the walk comes free near the cycle the AMO is to read again. No read
/// of the core's other than the read again goes then. The handler, in
/// machine mode, checks the count.
#[test]
fn an_amo_reads_again_while_a_walk_is_due() {
    use vreteno32::isa::{
        addi, amoadd_w, csrrs, csrrw, ecall, fence, fence_i, lw, mret,
        sfence_vma, sw, CSR_MEPC, CSR_MSTATUS, CSR_MTVEC, CSR_SATP,
    };
    // The page table at the data memory, two megapages: valid, read,
    // write, execute, accessed and dirty, for supervisor mode.
    const ROOT: u32 = 0x1000;
    let pte = |pa: u32| (pa >> 12) << 10 | 0xcf;
    let mut rereads = 0;
    for gap in 0..10u32 {
        let mut code = vec![sw(6, 5, 0x100)];
        code.extend(std::iter::repeat_n(addi(0, 0, 0), gap as usize));
        code.push(amoadd_w(0, 5, 6));
        code.push(ecall());
        let at = 0x4040_0000 - 4 * (gap + 2);
        let build = |handler: u32| {
            let mut c = Checked::new();
            c.li(8, ROOT + 4 * (0x4000_0000 >> 22))
                .li(9, pte(0x4000_0000))
                .op(sw(9, 8, 0))
                .li(9, pte(0x4040_0000))
                .op(sw(9, 8, 4));
            c.li(8, at);
            place(&mut c, 8, &code);
            c.op(fence()).op(fence_i());
            c.li(9, handler).op(csrrw(0, CSR_MTVEC, 9));
            c.li(9, at).op(csrrw(0, CSR_MEPC, 9));
            // mstatus.MPP: supervisor.
            c.li(9, 0x800).op(csrrs(0, CSR_MSTATUS, 9));
            c.li(9, 0x8000_0000 | (ROOT >> 12))
                .op(csrrw(0, CSR_SATP, 9));
            c.op(sfence_vma(0, 0));
            c.li(5, 0x4000_0000).li(6, 1);
            c.op(mret());
            c
        };
        let handler = build(0).p.len() as u32 * 4;
        let mut c = build(handler);
        assert_eq!(c.p.len() as u32 * 4, handler);
        // The handler: the AMO's count, then the halt.
        c.op(lw(11, 5, 0)).eq(11, 1);
        ALTERNATE.with(|a| a.set(true));
        let ran = run_debugged(&c.done(), &[], 80_000, &[]);
        ALTERNATE.with(|a| a.set(false));
        println!(
            "gap {gap}: rereads {} shared {} halted {:?}",
            ran.amo_rereads, ran.amo_shared, ran.halted_at
        );
        assert!(ran.halted_at.is_some(), "the count was wrong, gap {gap}");
        assert_eq!(ran.htimeouts, 0, "no hold ran out, gap {gap}");
        assert!(!ran.amo_shared, "the walk went with the read again, {gap}");
        rereads += ran.amo_rereads;
    }
    assert!(rereads >= 10, "every AMO read again: {rereads}");
}

/// Words for hart 0 to write `code` into memory at the address in `at`,
/// a word at a time through x7 (issue 1408).
fn place(c: &mut Checked, at: u32, code: &[u32]) {
    use vreteno32::isa::sw;
    for (i, &w) in code.iter().enumerate() {
        c.li(7, w).op(sw(7, at, (i * 4) as i32));
    }
}

/// Words for hart 0 to start hart 1 at the address in `entry` with the
/// argument in `arg` (issue 1408): `fence`, so the code it wrote is in
/// memory and gone from hart 1's data cache, then the mailbox, then
/// hart 1's `msip`. x9 and x13 hold the mailbox and the timer.
fn start_hart1(c: &mut Checked, entry: u32, arg: u32) {
    use vreteno32::isa::{fence, sw};
    c.op(fence())
        .li(9, vreteno32::park::MAILBOX)
        .op(sw(entry, 9, 0))
        .op(sw(arg, 9, 4))
        .li(13, vreteno32::isa::CLINT_BASE)
        .li(14, 1)
        .op(sw(14, 13, 4));
}

/// Hart 1, started through the mailbox, runs code hart 0 wrote into the
/// DDR3 and writes a flag hart 0 waits on; then hart 0 writes other code
/// at the same address and starts it again, and the flag says the new
/// code ran: hart 1's `fence.i` on the way out of its wait emptied the
/// instruction cache that held the old (issue 1408).
#[test]
fn hart_one_starts_twice_from_the_mailbox() {
    use vreteno32::isa::{beq, jalr, lw, sw};
    const CODE: u32 = 0x4002_0000;
    const FLAG: u32 = 0x4003_0000;
    // Hart 1: the value to the flag, whose address is its argument,
    // and back to its wait.
    let job = |v: u32| {
        let mut j = Checked::new();
        j.li(29, v).op(sw(29, 11, 0)).op(jalr(0, 0, 0));
        j.p.clone()
    };
    let mut c = Checked::new();
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    for v in [0x111, 0x222] {
        place(&mut c, 8, &job(v));
        c.op(sw(0, 12, 0));
        start_hart1(&mut c, 8, 12);
        c.op(lw(15, 12, 0)).op(beq(15, 0, -4)).eq(15, v);
    }
    let ran = run_debugged(&c.done(), &[], 100_000, &[]);
    assert!(ran.halted_at.is_some(), "hart 1 ran each code once");
}

/// The two harts' atomics on one memory (issue 1408): each adds one to a
/// counter a hundred times with `amoadd.w` and to another a hundred
/// times with `lr.w` and `sc.w`, and neither count loses an add. Each
/// hart then hands the other a word the other has cached, with a `fence`
/// and a flag: hart 0 writes one hart 1 read at its start and raises a
/// flag hart 1 polls, and hart 1 says what it then read; hart 1 writes
/// one hart 0 read at its start and raises the flag hart 0 polls. The
/// snoop takes each word out of the other hart's cache. No hold runs
/// out.
#[test]
fn two_harts_lose_no_count() {
    use vreteno32::isa::{
        addi, amoadd_w, beq, bne, fence, jalr, lr_w, lw, sc_w, sw,
    };
    const CODE: u32 = 0x4002_0000;
    const COUNT: u32 = 0x4000_0000;
    const PAIRS: u32 = 0x4000_0100;
    const DATA: u32 = 0x4000_0200;
    const FLAG: u32 = 0x4000_0300;
    const DATA1: u32 = 0x4000_0400;
    const FLAG1: u32 = 0x4000_0500;
    const SAW: u32 = 0x4000_0600;
    // Each hart's loop: x5 the AMO's counter, x16 the pairs', x10 the
    // rounds; an `lr.w` and `sc.w` until the store holds.
    let rounds = |c: &mut Checked| {
        c.li(5, COUNT).li(6, 1).li(16, PAIRS).li(10, 100);
        c.op(amoadd_w(0, 5, 6))
            .op(lr_w(20, 16))
            .op(addi(20, 20, 1))
            .op(sc_w(21, 16, 20))
            .op(bne(21, 0, -12))
            .op(addi(10, 10, -1))
            .op(bne(10, 0, -24));
    };
    let mut j = Checked::new();
    // Hart 1 reads the word hart 0 will write, so its line is cached.
    j.li(17, DATA1).op(lw(30, 17, 0));
    rounds(&mut j);
    // It waits for hart 0's flag, then says what the word is.
    j.li(18, FLAG1)
        .op(lw(19, 18, 0))
        .op(beq(19, 0, -4))
        .op(lw(30, 17, 0))
        .li(19, SAW)
        .op(sw(30, 19, 0));
    j.li(22, DATA)
        .li(23, 0xabc)
        .op(sw(23, 22, 0))
        .op(fence())
        .li(24, 1)
        .op(sw(24, 11, 0))
        .op(jalr(0, 0, 0));
    let job = j.p.clone();
    let mut c = Checked::new();
    // The word hart 1 will write, read first so its line is cached.
    c.li(22, DATA).op(lw(25, 22, 0)).eq(25, 0);
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    place(&mut c, 8, &job);
    start_hart1(&mut c, 8, 12);
    rounds(&mut c);
    // The word hart 1 read at its start, then hart 1's flag.
    c.li(17, DATA1)
        .li(28, 0x55)
        .op(sw(28, 17, 0))
        .op(fence())
        .li(18, FLAG1)
        .li(28, 1)
        .op(sw(28, 18, 0));
    c.op(lw(15, 12, 0)).op(beq(15, 0, -4));
    c.li(19, SAW).op(lw(29, 19, 0)).eq(29, 0x55);
    c.li(5, COUNT).op(lw(26, 5, 0)).eq(26, 200);
    c.li(16, PAIRS).op(lw(27, 16, 0)).eq(27, 200);
    c.op(lw(25, 22, 0)).eq(25, 0xabc);
    let ran = run_debugged(&c.done(), &[], 400_000, &[]);
    assert!(ran.halted_at.is_some(), "a count or the word was wrong");
    assert_eq!(ran.htimeouts, 0, "no hold ran out");
}

/// The serial port counts what it drops (issue 1779): with the
/// transmitter off, nine bytes written straight to `txdata` meet a queue
/// of eight, so the ninth is dropped and `txdrop` reads one; with the
/// transmitter on again the eight go out, and a reset of the core would
/// clear the count.
#[test]
fn the_serial_port_counts_a_byte_it_drops() {
    use vreteno32::isa::{addi, andi, beq, bne, fence, lw, sw, UART_BASE};
    let mut c = Checked::new();
    c.li(5, UART_BASE).li(6, b'q' as u32).li(10, 9);
    c.op(lw(7, 5, 0x1c)).eq(7, 0); // none dropped yet
    c.op(sw(0, 5, 8)); // the transmitter off
    c.op(sw(6, 5, 0)).op(addi(10, 10, -1)).op(bne(10, 0, -8));
    c.op(fence()).op(lw(7, 5, 0x1c)).eq(7, 1);
    // The transmitter on with txcnt 1, until the queue is empty.
    c.li(24, 1 | 1 << 16).op(sw(24, 5, 8));
    c.op(lw(7, 5, 0x14)).op(andi(7, 7, 1)).op(beq(7, 0, -8));
    c.op(lw(7, 5, 0x1c)).eq(7, 1); // a count is kept, not cleared
    let ran = run_debugged(&c.done(), &[], 20_000, &[]);
    assert!(ran.halted_at.is_some(), "a count was wrong");
    assert_eq!(ran.said, "qqqqqqqq", "the eight the queue held");
}

/// What hart 1 does while hart 0 prints (#1778).
#[derive(Clone, Copy, Debug)]
enum Beside {
    Idle,
    Ddr3Stores,
    PeriphReads,
    PeriphWrites,
    RazbojFills,
}

/// Bytes the serial port drops under another hart's traffic (#1778).
/// The transmitter is held off, so the queue stays full as a board's
/// slow line keeps it; each of fifty rounds tries nine bytes, reading
/// `txdata` for room before each write and giving up after 200 reads,
/// and the eighth fills the queue, so a ninth is written only if a read
/// missed the store before it. The loop has no `fence` after its write,
/// as the HAL's `Uart::put` has none since #1834, so it is the loop that
/// lost bytes on the board. Only beside Razboj's write bursts did the
/// simulation lose any, 25 of 425, until a device load waited for the
/// core's posted stores (#1815).
/// Hart 1 meanwhile idles, stores into the DDR3, or reads or writes the
/// pulse width modulator at 0x3100, behind the same AXI-Lite bridge as
/// the serial port; or, with hart 1 idle, Razboj fills the screen
/// twice, its rows written as bursts of sixteen into the DDR3 (#1815).
/// Hart 0 stores the bytes it believed it wrote and the port's own drop
/// count, `txdrop`.
fn serial_beside(beside: Beside) -> (u32, u32, usize) {
    use vreteno32::isa::{addi, andi, beq, bge, bne, jal, lw, sw, UART_BASE};
    const CODE: u32 = 0x4002_0000;
    const A: u32 = 0x4004_0000;
    const PWM: u32 = 0x3100;
    const FLAG: u32 = 0x4000_0800;
    const WROTE: u32 = 0x4000_0700;
    const DROPPED: u32 = 0x4000_0704;
    const RELEASE: u32 = 0x4000_0900;
    // Hart 1, round and round until the run ends.
    let mut j = Checked::new();
    match beside {
        Beside::Idle | Beside::RazbojFills => {
            j.op(jal(0, 0));
        }
        Beside::Ddr3Stores => {
            j.li(5, A).op(sw(5, 5, 0)).op(jal(0, -4));
        }
        Beside::PeriphReads => {
            j.li(5, PWM).op(lw(6, 5, 0)).op(jal(0, -4));
        }
        Beside::PeriphWrites => {
            j.li(5, PWM).op(sw(0, 5, 0)).op(jal(0, -4));
        }
    }
    let job = j.p.clone();
    let mut c = Checked::new();
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    place(&mut c, 8, &job);
    start_hart1(&mut c, 8, 12);
    if let Beside::RazbojFills = beside {
        // Two entries, each the whole screen, so that Razboj's write
        // bursts go on through every round.
        use razboj::dl::encode;
        use razboj::op::{Insn, Kind};
        use vreteno32::board::{RAZBOJ_DL, RAZBOJ_DOORBELL};
        let words = encode(&Insn {
            kind: Kind::Rect,
            colour: U::from(0x12_3456u32),
            alpha: U::from(0xffu8),
            x0: U::from(0u32),
            y0: U::from(0u32),
            x1: U::from(639u32),
            y1: U::from(479u32),
            ..Insn::default()
        });
        c.li(10, RAZBOJ_DL as u32);
        for (i, w) in words.iter().chain(words.iter()).enumerate() {
            c.li(4, *w).op(sw(4, 10, 4 * i as i32));
        }
        c.li(15, RAZBOJ_DOORBELL as u32).li(4, 2).op(sw(4, 15, 0));
    }
    // x5 the port, x6 the byte, x22 the bytes written, x20 the rounds,
    // x24 txctrl with the transmitter on and txcnt 1.
    c.li(5, UART_BASE).li(6, b'x' as u32).li(22, 0).li(20, 50);
    c.li(24, 1 | 1 << 16);
    c.op(sw(0, 5, 8)) // round: the transmitter off
        .op(addi(10, 0, 9));
    c.op(addi(21, 0, 200)) // attempt: at most 200 reads
        .op(lw(7, 5, 0))
        .op(bge(7, 0, 16)) // room: write
        .op(addi(21, 21, -1))
        .op(bne(21, 0, -12))
        .op(jal(0, 12)) // no room: the next attempt
        .op(sw(6, 5, 0))
        .op(addi(22, 22, 1))
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -36));
    c.op(sw(24, 5, 8)) // the transmitter on, until the queue is empty
        .op(lw(7, 5, 0x14))
        .op(andi(7, 7, 1))
        .op(beq(7, 0, -8))
        .op(addi(20, 20, -1))
        .op(bne(20, 0, -68));
    c.li(27, WROTE).op(sw(22, 27, 0));
    c.op(lw(7, 5, 0x1c)).li(27, DROPPED).op(sw(7, 27, 0));
    c.li(27, RELEASE).op(lw(29, 27, 0)).op(beq(29, 0, -4));
    let plan = [
        Op::Wait(800_000),
        Op::Read(WROTE),
        Op::Read(DROPPED),
        Op::Write(RELEASE, 1),
    ];
    let ran = run_debugged(&c.done(), &[], 2_000_000, &plan);
    assert!(ran.halted_at.is_some(), "the run did not finish");
    (ran.got[0], ran.got[1], ran.said.len())
}

#[test]
fn serial_output_loses_no_byte_beside_another_hart() {
    let mut lost = vec![];
    for beside in [
        Beside::Idle,
        Beside::Ddr3Stores,
        Beside::PeriphReads,
        Beside::PeriphWrites,
        Beside::RazbojFills,
    ] {
        let (wrote, dropped, said) = serial_beside(beside);
        println!(
            "hart 1 {beside:?}: wrote {wrote}, txdrop {dropped}, \
             {said} arrived"
        );
        if wrote != 400 || dropped != 0 || said != 400 {
            lost.push(beside);
        }
    }
    assert!(lost.is_empty(), "bytes dropped beside {lost:?}");
}

/// Both harts store into the DDR3 at once (issue 1408): two hundred
/// words each, each hart timing its own loop with `mcycle`, against
/// hart 0's loop alone. Every word lands. The three times go to memory,
/// where the JTAG host reads them at the end and then lets hart 0 halt;
/// the test prints them, and holds each hart to less than four times
/// the loop alone: the two share the path and the snoop, which holds
/// every write's answer while it names the line to the other hart.
#[test]
fn both_harts_storing_share_the_path() {
    use vreteno32::isa::{
        addi, beq, bne, csrrs, fence, jalr, lw, sw, CSR_MCYCLE,
    };
    const CODE: u32 = 0x4002_0000;
    const A: u32 = 0x4004_0000;
    const B: u32 = 0x4005_0000;
    const T0: u32 = 0x4000_0700;
    const TT: u32 = 0x4000_0704;
    const T1: u32 = 0x4000_0708;
    const FLAG: u32 = 0x4000_0800;
    const RELEASE: u32 = 0x4000_0900;
    // 200 stores from `base` up, timed into x26.
    let stores = |c: &mut Checked, base: u32| {
        c.li(5, base).li(10, 200).op(csrrs(25, CSR_MCYCLE, 0));
        c.op(sw(10, 5, 0))
            .op(addi(5, 5, 4))
            .op(addi(10, 10, -1))
            .op(bne(10, 0, -12))
            .op(fence())
            .op(csrrs(26, CSR_MCYCLE, 0));
        c.op(vreteno32::isa::sub(26, 26, 25));
    };
    let mut j = Checked::new();
    stores(&mut j, B);
    j.li(27, T1)
        .op(sw(26, 27, 0))
        .op(fence())
        .li(24, 1)
        .op(sw(24, 11, 0))
        .op(jalr(0, 0, 0));
    let job = j.p.clone();
    let mut c = Checked::new();
    // Alone first, into A.
    stores(&mut c, A);
    c.op(addi(28, 26, 0));
    // Then together, hart 1 into B, hart 0 into A again.
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    place(&mut c, 8, &job);
    start_hart1(&mut c, 8, 12);
    stores(&mut c, A);
    c.op(lw(15, 12, 0)).op(beq(15, 0, -4));
    // Every word of both: the last of each run, and the first.
    c.li(5, A).op(lw(29, 5, 0)).eq(29, 200);
    c.li(5, A + 199 * 4).op(lw(29, 5, 0)).eq(29, 1);
    c.li(5, B).op(lw(29, 5, 0)).eq(29, 200);
    c.li(5, B + 199 * 4).op(lw(29, 5, 0)).eq(29, 1);
    // The times to memory, then wait for the JTAG host to say it has
    // read them.
    c.li(27, T0).op(sw(28, 27, 0)).op(sw(26, 27, 4)).op(fence());
    c.li(27, RELEASE).op(lw(29, 27, 0)).op(beq(29, 0, -4));
    let plan = [
        Op::Wait(150_000),
        Op::Read(T0),
        Op::Read(TT),
        Op::Read(T1),
        Op::Write(RELEASE, 1),
    ];
    let ran = run_debugged(&c.done(), &[], 400_000, &plan);
    assert!(ran.halted_at.is_some(), "a word was missing");
    assert_eq!(ran.htimeouts, 0, "no hold ran out");
    let (alone, together, one) = (ran.got[0], ran.got[1], ran.got[2]);
    println!(
        "200 stores: hart 0 alone {alone}, together {together}; \
         hart 1 together {one}"
    );
    assert!(together < 4 * alone, "hart 0: {together} against {alone}");
    assert!(one < 4 * alone, "hart 1: {one} against {alone}");
}

/// What a load, a store, an AMO and an `lr.w` and `sc.w` pair cost on a
/// DDR3 word the data cache holds (issue 1554), for the machine's timing
/// mode: thirty-two of each in a loop timed with `mcycle`, less the empty
/// loop, first with hart 1 waiting and then with hart 1 storing into the
/// DDR3 all the while. The test prints the cycles of one of each, and
/// holds an exclusive one to costing more than a plain store, which is
/// what the timing mode charged it.
#[test]
fn exclusive_costs_on_the_ddr3() {
    use vreteno32::isa::{
        addi, amoadd_w, beq, bne, csrrs, fence, jalr, lr_w, lw, sc_w, sub, sw,
        CSR_MCYCLE,
    };
    const CODE: u32 = 0x4002_0000;
    const W: u32 = 0x4004_0000;
    const B: u32 = 0x4005_0000;
    const T: u32 = 0x4000_0700;
    const FLAG: u32 = 0x4000_0800;
    const RELEASE: u32 = 0x4000_0900;
    const N: u32 = 32;
    // Each kind's body, `x5` the word's address and `x10` the count.
    let bodies: [&[u32]; 7] = [
        &[],
        &[lw(6, 5, 0)],
        &[sw(10, 5, 0)],
        &[amoadd_w(6, 5, 10)],
        &[lr_w(6, 5), sc_w(7, 5, 6)],
        // A load that misses: a new line each time, and the step.
        &[lw(6, 5, 0), addi(5, 5, 256)],
        // An `lr.w` alone, its reservation left to the next.
        &[lr_w(6, 5)],
    ];
    // Every kind timed in turn, each time to T + 4 * slot.
    let timed = |c: &mut Checked, slot0: u32| {
        for (k, body) in bodies.iter().enumerate() {
            c.li(5, W).op(lw(6, 5, 0)).li(10, N);
            c.op(csrrs(25, CSR_MCYCLE, 0));
            for w in body.iter() {
                c.op(*w);
            }
            let back = -4 * (body.len() as i32 + 1);
            c.op(addi(10, 10, -1)).op(bne(10, 0, back)).op(fence());
            c.op(csrrs(26, CSR_MCYCLE, 0)).op(sub(26, 26, 25));
            c.li(27, T + 4 * (slot0 + k as u32)).op(sw(26, 27, 0));
        }
    };
    // Hart 1: two thousand stores into B, then the flag.
    let mut j = Checked::new();
    j.li(5, B).li(10, 2000);
    j.op(sw(10, 5, 0))
        .op(addi(5, 5, 4))
        .op(addi(10, 10, -1))
        .op(bne(10, 0, -12))
        .op(fence())
        .li(24, 1)
        .op(sw(24, 11, 0))
        .op(jalr(0, 0, 0));
    let job = j.p.clone();
    let mut c = Checked::new();
    timed(&mut c, 0);
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    place(&mut c, 8, &job);
    start_hart1(&mut c, 8, 12);
    timed(&mut c, 7);
    c.op(lw(15, 12, 0)).op(beq(15, 0, -4)).op(fence());
    c.li(27, RELEASE).op(lw(29, 27, 0)).op(beq(29, 0, -4));
    let mut plan = vec![Op::Wait(250_000)];
    for s in 0..14 {
        plan.push(Op::Read(T + 4 * s));
    }
    plan.push(Op::Write(RELEASE, 1));
    let ran = run_debugged(&c.done(), &[], 600_000, &plan);
    assert!(ran.halted_at.is_some(), "the run did not finish");
    let each = |s: usize| {
        (ran.got[s] as f64 - ran.got[if s < 7 { 0 } else { 7 }] as f64)
            / N as f64
    };
    let names = [
        "load",
        "store",
        "amoadd.w",
        "lr.w and sc.w",
        "load missing, and a step",
        "lr.w",
    ];
    for (k, name) in names.iter().enumerate() {
        println!(
            "{name}: {:.1} cycles alone, {:.1} with hart 1 storing",
            each(k + 1),
            each(k + 8)
        );
    }
    // An exclusive costs more than a posted store, alone and together.
    for s in [3, 4, 10, 11] {
        assert!(each(s) > each(2) + 10.0, "slot {s}: {}", each(s));
    }
}

/// What else an instruction costs the core, for the machine's timing
/// mode (issue 1561): a multiply, a division, and a load whose word the
/// next instruction uses, thirty-two of each in a loop less the loop
/// with the instruction alone; and an instruction-cache line that is not
/// held, from a block of 256 instructions in the DDR3, 64 lines, run cold
/// and then warm. The test prints each.
#[test]
fn core_costs_for_the_machine() {
    use vreteno32::isa::{
        add, addi, beq, bne, csrrs, divu, fence, fence_i, jalr, lw, mul, sub,
        sw, CSR_MCYCLE,
    };
    const W: u32 = 0x4004_0000;
    const BLOCK: u32 = 0x4006_0000;
    const T: u32 = 0x4000_0700;
    const RELEASE: u32 = 0x4000_0900;
    const N: u32 = 32;
    let bodies: [&[u32]; 8] = [
        &[],
        &[mul(6, 7, 8)],
        &[divu(6, 7, 8)],
        // A load whose word the next instruction uses, and one whose
        // word it does not.
        &[lw(6, 5, 0), add(9, 6, 6)],
        &[lw(6, 5, 0), add(9, 7, 7)],
        &[add(9, 7, 7)],
        // A fence alone, and one after a store into the DDR3, which
        // waits for the store to land.
        &[fence()],
        &[sw(7, 5, 0), fence()],
    ];
    let mut c = Checked::new();
    c.li(7, 0x1234_5678).li(8, 7);
    for (k, body) in bodies.iter().enumerate() {
        c.li(5, W).op(lw(6, 5, 0)).li(10, N);
        c.op(csrrs(25, CSR_MCYCLE, 0));
        for w in body.iter() {
            c.op(*w);
        }
        let back = -4 * (body.len() as i32 + 1);
        c.op(addi(10, 10, -1)).op(bne(10, 0, back)).op(fence());
        c.op(csrrs(26, CSR_MCYCLE, 0)).op(sub(26, 26, 25));
        c.li(27, T + 4 * k as u32).op(sw(26, 27, 0));
    }
    // The block: 256 instructions that do nothing, then a return.
    let mut block = vec![addi(0, 0, 0); 256];
    block.push(jalr(0, 1, 0));
    c.li(8, BLOCK);
    place(&mut c, 8, &block);
    c.op(fence()).op(fence_i());
    for k in 0..2u32 {
        c.op(csrrs(25, CSR_MCYCLE, 0))
            .op(jalr(1, 8, 0))
            .op(csrrs(26, CSR_MCYCLE, 0))
            .op(sub(26, 26, 25));
        c.li(27, T + 4 * (8 + k)).op(sw(26, 27, 0));
    }
    c.op(fence());
    c.li(27, RELEASE).op(lw(29, 27, 0)).op(beq(29, 0, -4));
    let mut plan = vec![Op::Wait(120_000)];
    for s in 0..10 {
        plan.push(Op::Read(T + 4 * s));
    }
    plan.push(Op::Write(RELEASE, 1));
    let ran = run_debugged(&c.done(), &[], 400_000, &plan);
    assert!(ran.halted_at.is_some(), "the run did not finish");
    let each = |s: usize| (ran.got[s] as f64 - ran.got[0] as f64) / N as f64;
    println!("mul: {:.1} cycles", each(1));
    println!("divu: {:.1} cycles", each(2));
    println!(
        "a load used at once: {:.1} cycles more than one not",
        each(3) - each(4)
    );
    println!("add: {:.1} cycles", each(5));
    println!(
        "fence: {:.1} cycles alone, {:.1} after a store",
        each(6),
        each(7)
    );
    let (cold, warm) = (ran.got[8] as f64, ran.got[9] as f64);
    println!(
        "256 instructions: {cold} cold, {warm} warm, {:.1} a line missed",
        (cold - warm) / 64.0
    );
    assert!(cold > warm, "the cold run missed");
}

/// The cache's fill counters against the model's count (#1760): a cold
/// run of each of two blocks in the DDR3, read around by `mhpmcounter5`
/// to `7`, keeps as many fills as the timing mode's model makes for the
/// same block, starts none it does not keep, and drops none. The first
/// block is 256 instructions in a line; the second jumps from the last
/// word of every other line over the line after, which is filled only
/// as the word after the jump, the model's other fill. Each run is a
/// `jalr` from the boot memory, which is not cached, so the block's
/// lines are the only ones filled.
#[test]
fn the_fills_kept_are_the_models() {
    use vreteno32::isa::{
        addi, beq, bne, csrrs, fence, fence_i, halt, jal, jalr, lw, sub, sw,
        CSR_IC_DROPPED, CSR_IC_FILLS, CSR_IC_KEPT,
    };
    use vreteno32::model::{Model, Timing};
    const BLOCKS: [u32; 2] = [0x4006_0000, 0x4006_4000];
    const T: u32 = 0x4000_0700;
    const RELEASE: u32 = 0x4000_0900;
    const CSRS: [u32; 3] = [CSR_IC_FILLS, CSR_IC_KEPT, CSR_IC_DROPPED];
    let nop = addi(0, 0, 0);
    let straight = vec![nop; 256];
    // Lines 0, 2, 4 and on: three steps and a `jal` to the start of
    // the line after next, 20 bytes on from the line's last word.
    let mut jumps = vec![];
    for _ in 0..32 {
        jumps.extend([nop, nop, nop, jal(0, 20), nop, nop, nop, nop]);
    }
    let mut blocks = [straight, jumps];
    for b in blocks.iter_mut() {
        b.push(jalr(0, 1, 0));
    }
    // Each block is 32 rounds of eight words, written by a loop: the
    // boot memory's 4 KiB would not hold both written a word at a time.
    let mut c = Checked::new();
    c.li(12, nop).li(13, jal(0, 20)).li(14, jalr(0, 1, 0));
    for (n, at) in BLOCKS.iter().enumerate() {
        let third = if n == 0 { 12 } else { 13 };
        c.li(8, *at).li(10, 32);
        for w in 0..8 {
            c.op(sw(if w == 3 { third } else { 12 }, 8, 4 * w));
        }
        c.op(addi(8, 8, 32))
            .op(addi(10, 10, -1))
            .op(bne(10, 0, -40));
        c.op(sw(14, 8, 0));
    }
    c.op(fence()).op(fence_i());
    for (n, at) in BLOCKS.iter().enumerate() {
        let n = n as u32;
        c.li(8, *at);
        for (k, csr) in CSRS.iter().enumerate() {
            c.op(csrrs(20 + k as u32, *csr, 0));
        }
        c.op(jalr(1, 8, 0));
        for (k, csr) in CSRS.iter().enumerate() {
            c.op(csrrs(23 + k as u32, *csr, 0));
        }
        for k in 0..3u32 {
            c.op(sub(23 + k, 23 + k, 20 + k));
            c.li(27, T + 12 * n + 4 * k).op(sw(23 + k, 27, 0));
        }
    }
    c.op(fence());
    c.li(27, RELEASE).op(lw(29, 27, 0)).op(beq(29, 0, -4));
    let mut plan = vec![Op::Wait(120_000)];
    for k in 0..6 {
        plan.push(Op::Read(T + 4 * k));
    }
    plan.push(Op::Write(RELEASE, 1));
    let ran = run_debugged(&c.done(), &[], 400_000, &plan);
    assert!(ran.halted_at.is_some(), "the run did not finish");

    for (n, b) in blocks.iter().enumerate() {
        let got = &ran.got[3 * n..3 * n + 3];
        let (started, kept, dropped) = (got[0], got[1], got[2]);
        // The same block on the model in the timing mode with the
        // caches, cold, a halt for the return. It runs from 0 rather
        // than the block's address, which is in the same slots: both
        // are a multiple of the cache's 16 KiB.
        let mut imem = b.clone();
        *imem.last_mut().unwrap() = halt();
        let mut m = Model {
            timing: Some(Timing::board_cached()),
            ..Model::default()
        };
        while m.halted.is_none() {
            m.step(&imem, None);
        }
        println!(
            "block {n}: {started} fills started, {kept} kept, {dropped} \
             dropped; the model {}",
            m.ic_fills
        );
        assert_eq!(kept as u64, m.ic_fills, "block {n}: kept, the model's");
        assert_eq!(started, kept, "block {n}: a fill started, not kept");
        assert_eq!(dropped, 0, "block {n}: a fill dropped");
    }
}

/// A waiting hart is told nothing and forgets its cache as it wakes
/// (issue 1408). Hart 1's first job reads a word, so its line is
/// cached, and goes back to wait; hart 0 then writes the word and wakes
/// hart 1, in one order or the other, with up to thirty instructions
/// between, so that hart 1 wakes on either side of the cycle the write's
/// answer comes and the snoop decides whether to tell it. Hart 1's
/// second job reads the word until it is the new one, and must get
/// there: a line kept stale from before it slept never would.
#[test]
fn a_hart_woken_as_a_write_lands_sees_it() {
    use vreteno32::isa::{addi, beq, bne, jalr, lw, sw};
    const CODE: u32 = 0x4002_0000;
    const CODE2: u32 = 0x4002_1000;
    const WORD: u32 = 0x4000_0a00;
    const FLAG: u32 = 0x4000_0b00;
    let mut a = Checked::new();
    a.li(29, WORD)
        .op(lw(30, 29, 0))
        .li(28, 1)
        .op(sw(28, 11, 0))
        .op(jalr(0, 0, 0));
    let first = a.p.clone();
    let mut b = Checked::new();
    b.li(29, WORD)
        .li(27, 0x77)
        .op(lw(30, 29, 0))
        .op(bne(30, 27, -4))
        .li(28, 2)
        .op(sw(28, 11, 0))
        .op(jalr(0, 0, 0));
    let second = b.p.clone();
    for write_first in [true, false] {
        for gap in 0..30 {
            let mut c = Checked::new();
            c.li(12, FLAG).op(sw(0, 12, 0));
            c.li(8, CODE);
            place(&mut c, 8, &first);
            start_hart1(&mut c, 8, 12);
            c.op(lw(15, 12, 0)).op(beq(15, 0, -4));
            // The second job, the mailbox for it, then the race.
            c.li(8, CODE2);
            place(&mut c, 8, &second);
            c.op(vreteno32::isa::fence())
                .li(9, vreteno32::park::MAILBOX)
                .op(sw(8, 9, 0))
                .op(sw(12, 9, 4))
                .op(vreteno32::isa::fence())
                .li(13, vreteno32::isa::CLINT_BASE)
                .li(14, 1)
                .li(16, WORD)
                .li(17, 0x77);
            let wake = sw(14, 13, 4);
            let write = sw(17, 16, 0);
            c.op(if write_first { write } else { wake });
            for _ in 0..gap {
                c.op(addi(0, 0, 0));
            }
            c.op(if write_first { wake } else { write });
            c.li(18, 2).op(lw(15, 12, 0)).op(bne(15, 18, -4));
            let ran = run_debugged(&c.done(), &[], 200_000, &[]);
            assert!(
                ran.halted_at.is_some(),
                "hart 1 never saw the word, write first {write_first}, \
                 gap {gap}"
            );
        }
    }
}

/// The same with one read (issue 1408, hil's review of the wake): hart
/// 1's first job caches the word's line and goes back to wait; hart 0
/// writes the word, fences, and only then wakes hart 1, whose second job
/// reads the word once and reports what it read. That one read must be
/// the new word: a hart that polled could read a stale word first and
/// still pass.
#[test]
fn a_woken_harts_first_read_is_the_new_word() {
    use vreteno32::isa::{beq, jalr, lw, sw};
    const CODE: u32 = 0x4002_0000;
    const CODE2: u32 = 0x4002_1000;
    const WORD: u32 = 0x4000_0a00;
    const FLAG: u32 = 0x4000_0b00;
    let mut a = Checked::new();
    a.li(29, WORD)
        .op(lw(30, 29, 0))
        .li(28, 1)
        .op(sw(28, 11, 0))
        .op(jalr(0, 0, 0));
    let first = a.p.clone();
    let mut b = Checked::new();
    b.li(29, WORD)
        .op(lw(30, 29, 0))
        .op(sw(30, 11, 4))
        .li(28, 2)
        .op(sw(28, 11, 0))
        .op(jalr(0, 0, 0));
    let second = b.p.clone();
    let mut c = Checked::new();
    c.li(12, FLAG).op(sw(0, 12, 0));
    c.li(8, CODE);
    place(&mut c, 8, &first);
    start_hart1(&mut c, 8, 12);
    c.op(lw(15, 12, 0)).op(beq(15, 0, -4));
    c.li(8, CODE2);
    place(&mut c, 8, &second);
    c.li(16, WORD)
        .li(17, 0x77)
        .op(sw(17, 16, 0))
        .op(vreteno32::isa::fence());
    start_hart1(&mut c, 8, 12);
    c.li(18, 2)
        .op(lw(15, 12, 0))
        .op(vreteno32::isa::bne(15, 18, -4))
        .op(lw(19, 12, 4))
        .eq(19, 0x77);
    let ran = run_debugged(&c.done(), &[], 200_000, &[]);
    assert!(ran.halted_at.is_some(), "hart 1's first read was stale");
}

/// Hart 1 takes an external interrupt through its own target of the
/// interrupt controller (issue 1408). Hart 0 gives the board's `irq`
/// input, source 2, a priority and enables it for hart 1's machine
/// target alone, and starts hart 1 on a job that sets its trap vector,
/// turns on its external interrupt and waits; the JTAG plan then raises
/// `irq`. Hart 1's handler claims at its own claim word, which answers
/// 2, completes it, and says so; hart 0 is not interrupted.
#[test]
fn hart_one_takes_an_external_interrupt() {
    use txhdl_parts::plic::{CLAIM1, ENABLE1};
    use vreteno32::isa::{
        beq, csrrs, csrrsi, csrrw, fence, jal, lw, sw, wfi, CSR_MIE,
        CSR_MSTATUS, CSR_MTVEC,
    };
    const CODE: u32 = 0x4002_0000;
    const SAW: u32 = 0x4000_0c00;
    const FLAG: u32 = 0x4000_0d00;
    const PLIC: u32 = 0x0c00_0000;
    // The job: the vector, MEIE and MIE, then wait. Nine words, so the
    // handler is at CODE + 36.
    let mut j = Checked::new();
    j.li(6, CODE + 36)
        .op(csrrw(0, CSR_MTVEC, 6))
        .li(7, 1 << 11)
        .op(csrrs(0, CSR_MIE, 7))
        .op(csrrsi(0, CSR_MSTATUS, 8))
        .op(wfi())
        .op(jal(0, -4));
    assert_eq!(j.p.len(), 9, "the handler's address");
    // The handler: claim, say what, complete, raise the flag, stay.
    j.li(5, PLIC + CLAIM1)
        .op(lw(8, 5, 0))
        .li(9, SAW)
        .op(sw(8, 9, 0))
        .op(sw(8, 5, 0))
        .op(fence())
        .li(10, 1)
        .op(sw(10, 11, 0))
        .op(jal(0, 0));
    let job = j.p.clone();
    let mut c = Checked::new();
    c.li(20, PLIC)
        .li(21, 1)
        .op(sw(21, 20, 8))
        .li(22, PLIC + ENABLE1)
        .li(21, 1 << 2)
        .op(sw(21, 22, 0));
    c.li(8, CODE).li(12, FLAG).op(sw(0, 12, 0));
    place(&mut c, 8, &job);
    start_hart1(&mut c, 8, 12);
    c.op(lw(15, 12, 0)).op(beq(15, 0, -4));
    c.li(9, SAW).op(lw(16, 9, 0)).eq(16, 2);
    let plan = [Op::Wait(4000), Op::Irq(true)];
    let ran = run_debugged(&c.done(), &[], 100_000, &plan);
    assert!(ran.halted_at.is_some(), "hart 1's handler never claimed 2");
}

/// The board top's host (issue 1634): four bursts of eight words, one
/// under each of the port's four identifiers, written into the DDR3
/// through the port with their address phases given back to back, so
/// that they are in flight together. Each is answered once, under its
/// own identifier. The four reads, asked back to back as well, give
/// every word back, in order within its burst, under its burst's
/// identifier, its last beat marked last. The core runs its program
/// meanwhile and says what it always says.
#[test]
fn the_board_tops_host_writes_and_reads_the_ddr3() {
    let (bursts, words) = (4, 8);
    let net = Net {
        host: Some(HostPlan {
            at: 200,
            addr: 0x4010_0000,
            bursts,
            words,
            read: true,
            wide: false,
        }),
        ..Net::default()
    };
    let ran = run_all(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        200_000,
        net,
        &[],
    );
    let log = &ran.host;
    assert_eq!(log.wrote.len(), bursts, "the writes answered");
    let mut ids: Vec<u8> = log.wrote.iter().map(|w| w.1).collect();
    ids.sort();
    assert_eq!(ids, [0, 1, 2, 3], "each write answered under its own");
    assert!(log.wrote.iter().all(|w| w.2 == Resp::Okay), "{:?}", ids);
    let read_at = log.read_at.expect("every read came whole");
    assert_eq!(log.read.len(), bursts * words, "the beats read");
    for k in 0..bursts {
        let beats: Vec<_> =
            log.read.iter().filter(|b| b.0 as usize == k).collect();
        assert_eq!(beats.len(), words, "burst {k}'s beats");
        for (i, &&(_, data, resp, last)) in beats.iter().enumerate() {
            assert_eq!(resp, Resp::Okay, "burst {k} beat {i}'s answer");
            assert_eq!(data, host_word(k, i), "burst {k} beat {i}");
            assert_eq!(last, i + 1 == words, "burst {k} beat {i}'s last");
        }
    }
    assert!(
        log.asked_before_first > 1,
        "only {} read in flight",
        log.asked_before_first
    );
    eprintln!(
        "host port: writes answered by {}, {} reads in flight, all whole \
         at {read_at}",
        log.wrote.last().map_or(0, |w| w.0),
        log.asked_before_first
    );
    assert!(ran.halted_at.is_some(), "the core halted: {}", ran.said);
}

/// The board's wide read port (issue 1696): four bursts of eight words
/// written through the host port, then read back on the wide port as
/// one burst of four beats of 256 bits, each burst's eight words in a
/// beat, the lowest address in bits 31:0, one beat a cycle once the
/// first has come.
#[test]
fn the_wide_port_reads_what_the_host_wrote() {
    let (bursts, words) = (4, 8);
    let net = Net {
        host: Some(HostPlan {
            at: 200,
            addr: 0x4010_0000,
            bursts,
            words,
            read: false,
            wide: true,
        }),
        ..Net::default()
    };
    let ran = run_all(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        200_000,
        net,
        &[],
    );
    let log = &ran.host;
    assert_eq!(log.wrote.len(), bursts, "the writes answered");
    let wide_at = log.wide_at.expect("the wide read came whole");
    assert_eq!(log.wide.len(), bursts, "a beat per burst");
    for (k, &(_, limbs, last)) in log.wide.iter().enumerate() {
        let mut want = [0u128; 2];
        for i in 0..words {
            want[i / 4] |= (host_word(k, i) as u128) << (32 * (i % 4));
        }
        assert_eq!(limbs, want, "beat {k}");
        assert_eq!(last, k + 1 == bursts, "beat {k}'s last");
    }
    for k in 1..bursts {
        assert_eq!(log.wide[k].0, log.wide[k - 1].0 + 1, "beat {k} streams");
    }
    eprintln!("wide port: {bursts} beats whole at {wide_at}");
}

/// The wide port and the host's narrow reads at once (issue 1696): once
/// the four bursts are written, the host reads them back through its
/// port while the wide port reads them too, and each side gets its own
/// words, the controller's read addresses shared between the two.
#[test]
fn the_wide_port_and_narrow_reads_share_the_controller() {
    let (bursts, words) = (4, 8);
    let net = Net {
        host: Some(HostPlan {
            at: 200,
            addr: 0x4010_0000,
            bursts,
            words,
            read: true,
            wide: true,
        }),
        ..Net::default()
    };
    let ran = run_all(
        hello_program::TEXT,
        hello_program::DATA,
        b"",
        &[],
        200_000,
        net,
        &[],
    );
    let log = &ran.host;
    assert!(log.read_at.is_some(), "every narrow read came whole");
    assert!(log.wide_at.is_some(), "the wide read came whole");
    for k in 0..bursts {
        let beats: Vec<_> =
            log.read.iter().filter(|b| b.0 as usize == k).collect();
        assert_eq!(beats.len(), words, "burst {k}'s narrow beats");
        for (i, b) in beats.iter().enumerate() {
            assert_eq!(b.1, host_word(k, i), "burst {k} narrow beat {i}");
        }
        let mut want = [0u128; 2];
        for i in 0..words {
            want[i / 4] |= (host_word(k, i) as u128) << (32 * (i % 4));
        }
        assert_eq!(log.wide[k].1, want, "wide beat {k}");
    }
}

/// A program that reads the DDR3 word at `0x4010_0000`, which puts its
/// line in the data cache, says `r`, reads the word again until it is
/// no longer what it first read, says `c` and halts. With the line kept
/// and never dropped, it would read the first word for ever.
fn watch_program() -> Vec<u32> {
    use vreteno32::isa::{beq, halt, lui, lw, UART_BASE};
    let mut a = vreteno32::program::Asm::default();
    a.emit(lui(1, UART_BASE >> 12)); // x1 = the serial port, for say
    a.emit(lui(10, 0x4010_0000 >> 12)); // x10 = the word
    a.emit(lw(11, 10, 0)); // x11 = the word, its line now cached
    say(&mut a, b"r\n");
    let again = a.label();
    a.place(again);
    a.emit(lw(12, 10, 0));
    a.to(again, |off| beq(12, 11, off));
    say(&mut a, b"c\n");
    a.emit(halt());
    a.words()
}

/// The board top's host's writes reach the data cache's snoop (issue
/// 1634): the core holds the line of a DDR3 word, the host writes that
/// word through the port, and the core's next read of it gives the new
/// word rather than the line it held.
#[test]
fn the_board_tops_host_writes_are_snooped() {
    let net = Net {
        host: Some(HostPlan {
            at: 4000,
            addr: 0x4010_0000,
            bursts: 1,
            words: 8,
            read: false,
            wide: false,
        }),
        ..Net::default()
    };
    let ran = run_all(&watch_program(), &[], b"", &[], 100_000, net, &[]);
    assert_eq!(ran.said, "r\nc\n", "what the core said");
    let &(wrote_at, _, resp) =
        ran.host.wrote.first().expect("the write answered");
    assert_eq!(resp, Resp::Okay, "the write's answer");
    // `r` went out before the write; the core queues `c` and halts once
    // it reads the new word, so its halt is when it saw it.
    let r_at = ran.said_at[1];
    let c_at = ran.halted_at.expect("the core halted");
    assert!(
        r_at < wrote_at,
        "the line was cached ({r_at}) before the write ({wrote_at})"
    );
    assert!(c_at > wrote_at, "the new word was seen after the write");
    eprintln!("snoop: cached by {r_at}, written at {wrote_at}, seen by {c_at}");
}
