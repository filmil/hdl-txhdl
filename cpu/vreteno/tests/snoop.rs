// SPDX-License-Identifier: Apache-2.0
//! The snoop's promise (issue 1275), with the core and its data cache:
//! once another host has the answer to its write into the DDR3, no load
//! finds the old word in the cache.
//!
//! A hart loads words of one line or of two in a loop. Another host writes
//! both lines in one burst, again and again, and waits a cycle longer after
//! each answer, so that the snoop names a line now after a hit and now in
//! its fill. The test is the rest of the machine: the DDR3 behind
//! the snoop, and the bus that answers the harts' reads.
//!
//! The snoop's line to a hart is a wire, and in the run it is read a cycle
//! late where the hart is polled first (issue 2262). With one hart the
//! snoop reads nothing of the hart's that it uses, so the join with the
//! snoop first is the netlist's order; the other order is tried too. With
//! two harts `asleep1` goes from the second hart to the snoop, so neither
//! order is the netlist's, and the test says only that the promise holds in
//! both.
//!
//! Two faults each test has to find, planted by hand: a snoop whose `b_go`
//! waits for nothing, and a core whose `dc_keep` does not ask
//! `dc_kill_now`. A test runs all its cases before it fails, and says for
//! each what it went through and what it found; only a fault of the test's
//! own machine stops it at once.
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use txhdl::comp::{
    chan, join2, signal, DefaultClock, In, Out, Running, Rx, Tx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl_parts::bus::axi::{Addr, BurstKind, Grant, Issue, Resp, B, R, W};
use vreteno32::core::Writeback;
use vreteno32::dcsnoop::DcSnoop;
use vreteno32::hart::{Hart, HartIn, HartOut};
use vreteno32::isa::{addi, csrrw, jal, lui, lw, wfi, CSR_MIE};
use vreteno32::program::Asm;

const IW: usize = 2;
type Core<const HID: usize> = Hart<IW, 16384, 1, HID, 0>;
type Process<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// The two lines are 0x7f and 0x80 of the cache, one in each half of its
/// valid bits.
const BASE: u32 = 0x4000_07f0;
const WORDS: usize = 8;
/// The host that writes is on port 3, which no hart is.
const HOST: u8 = 3;
/// How many writes, each a cycle further from the answer before it.
const WRITES: u32 = 64;
/// The first of the registers that the loads write.
const RD: u32 = 10;

/// How the DDR3 answers a hart: how many cycles until the first beat, and
/// whether the words are those of the cycle in which the read came, so that
/// a write may pass it on its way back.
#[derive(Clone, Copy, Debug)]
struct Ddr3 {
    latency: u32,
    early: bool,
}

/// What word `i` holds after write `n`, so that a load says how old it is.
fn word(n: u32, i: usize) -> u32 {
    n << 8 | i as u32
}

/// A loop that loads the words `at` of the two lines, and with `sleeps`
/// waits for an interrupt at its end, which it does not take.
fn program(at: &[usize], sleeps: bool) -> Vec<u32> {
    let mut a = Asm::default();
    a.emit(lui(1, BASE >> 12));
    a.emit(addi(1, 1, (BASE & 0xfff) as i32));
    a.emit(addi(2, 0, 128)); // the timer's bit
    a.emit(csrrw(0, CSR_MIE, 2));
    let top = a.label();
    a.place(top);
    for (k, i) in at.iter().enumerate() {
        a.emit(lw(RD + k as u32, 1, 4 * *i as i32));
    }
    if sleeps {
        a.emit(wfi());
    }
    a.to(top, |o| jal(0, o));
    a.words()
}

/// A read on its way back: the word, the cycle it may come from, whether
/// it is the last, and what it held when the read came.
struct Beat {
    at: usize,
    from: u32,
    last: bool,
    held: u32,
}

/// The outside of one hart: its bus, and what its loads are held to.
struct Side {
    issue: Rx<Issue<32>>,
    rdata: Tx<R<32, IW>>,
    release: Rx<Grant<IW>>,
    wb: In<Writeback>,
    asleep: In<Bit>,
    snoop: In<U<9>>,
    beats: VecDeque<Beat>,
    /// The write whose answer was out as the last instruction retired.
    /// The next one looks a word up after that, so it finds no older. A
    /// write answered between the two is not asked for.
    floor: u32,
    /// The cycles in which the snoop named the line that was on its way in.
    named_in_fill: u32,
    /// Whether a read went out since the last load, and the loads without
    /// one while the host still wrote.
    filled: bool,
    hits: u32,
    /// The loads that found an old word, and the first of them.
    old: u32,
    first: Option<String>,
}

/// What a case went through and what was wrong in it.
struct Case {
    what: String,
    named_in_fill: u32,
    old: u32,
    wrong: Vec<String>,
}

impl Side {
    /// One cycle: what the hart retired, held to the promise, and its bus.
    fn cycle(
        &mut self,
        now: u32,
        answered: u32,
        mem: &[u32; WORDS],
        ddr3: Ddr3,
        at: &[usize],
    ) {
        let wb = self.wb.get();
        if wb.done.to_bool() {
            let k = (wb.rd.raw() as usize).wrapping_sub(RD as usize);
            if let Some(i) = at.get(k) {
                let val = wb.val.raw() as u32;
                let (n, w) = (val >> 8, (val & 0xff) as usize);
                assert_eq!(w, *i, "the wrong word at cycle {now}");
                if n < self.floor {
                    self.old += 1;
                    let floor = self.floor;
                    self.first.get_or_insert_with(|| {
                        format!(
                            "at cycle {now} a load of word {i} found write \
                             {n}, and write {floor} was answered before it"
                        )
                    });
                }
                let writing = (1..WRITES).contains(&answered);
                self.hits += u32::from(writing && !self.filled);
                self.filled = false;
            }
            self.floor = answered;
        }
        let named = self.snoop.get();
        if let (true, Some(b)) = (named.bit(8).to_bool(), self.beats.front()) {
            let line = (BASE >> 4) + b.at as u32 / 4;
            let same = named.slice::<0, 8>().raw() as u32 == line & 0xff;
            self.named_in_fill += u32::from(same);
        }
        let _ = self.release.recv();
        if let Some(q) = self.issue.recv() {
            let from = (q.addr.raw() as u32).wrapping_sub(BASE) as usize / 4;
            let n = q.len.raw() as usize + 1;
            assert!(q.read.to_bool(), "the program stores nothing");
            assert!(from + n <= WORDS, "a read past the two lines");
            self.filled = true;
            self.beats.extend((0..n).map(|k| Beat {
                at: from + k,
                from: now + ddr3.latency,
                last: k + 1 == n,
                held: mem[from + k],
            }));
        }
        let due = self.beats.front().is_some_and(|b| b.from <= now);
        if due && self.rdata.ready().to_bool() {
            let b = self.beats.pop_front().unwrap();
            self.rdata.send(R::<32, IW> {
                id: U::from(0u8),
                data: U::from(if ddr3.early { b.held } else { mem[b.at] }),
                resp: Resp::Okay,
                last: Bit::from_bool(b.last),
            });
        }
    }
}

/// A hart with nothing around it but the snoop's line, the timer's and its
/// bus: its process, and its outside.
fn hart<const HID: usize>(
    h: &mut Core<HID>,
    rst: In<Bit>,
    tirq: In<Bit>,
    snoop: In<U<9>>,
    asleep: (Out<Bit>, In<Bit>),
) -> (Process<'_>, Side) {
    let low = || signal::<Bit, DefaultClock>().1;
    let (issue, issue_rx) = chan::<Issue<32>, DefaultClock>();
    let (wbeat, _) = chan::<W<32, 4>, DefaultClock>();
    let (release, release_rx) = chan::<Grant<IW>, DefaultClock>();
    let (_, grant) = chan::<Grant<IW>, DefaultClock>();
    let (_, done) = chan();
    let (rdata_tx, rdata) = chan::<R<32, IW>, DefaultClock>();
    let (wb, wb_in) = signal::<Writeback, DefaultClock>();
    let side = Side {
        issue: issue_rx,
        rdata: rdata_tx,
        release: release_rx,
        wb: wb_in,
        asleep: asleep.1,
        snoop: snoop.clone(),
        beats: VecDeque::new(),
        floor: 0,
        named_in_fill: 0,
        filled: false,
        hits: 0,
        old: 0,
        first: None,
    };
    let process = h.run(
        HartIn {
            rst,
            irq: low(),
            tirq,
            sirq: low(),
            rdata,
            done,
            grant,
            haltreq: low(),
            resumereq: low(),
            dbg_regno: signal().1,
            dbg_wdata: signal().1,
            dbg_we: low(),
            time: signal().1,
            seirq: low(),
            dc_snoop: snoop,
        },
        HartOut {
            halt: signal().0,
            instr: signal().0,
            wb,
            issue,
            wbeat,
            release,
            dbg: signal().0,
            dbg_rdata: signal().0,
            asleep: asleep.0,
        },
    );
    (Box::pin(process), side)
}

/// The harts and the snoop, joined with the snoop first or last, through
/// all the writes. `P1` is the second hart's port, and with zero there is
/// one hart.
fn promise<const P1: usize>(
    at: &[usize],
    ddr3: Ddr3,
    snoop_first: bool,
) -> Case {
    let mut what = format!("words {at:?}, {ddr3:?}, snoop first {snoop_first}");
    let mut wrong = Vec::new();
    let mut one = Core::<0>::with(&program(at, false));
    let mut two = Core::<1>::with(&program(at, true));
    let mut snoop = DcSnoop::<P1>::default();
    let (rst_out, rst) = signal::<Bit, DefaultClock>();
    let (tirq_out, tirq) = signal::<Bit, DefaultClock>();
    let (inv, inv_in) = signal::<U<9>, DefaultClock>();
    let (inv1, inv1_in) = signal::<U<9>, DefaultClock>();
    let (asleep1, asleep1_in) = signal::<Bit, DefaultClock>();
    let (aw, aw_in) = chan::<Addr<32, 5>, DefaultClock>();
    let (w, w_in) = chan::<W<32, 4>, DefaultClock>();
    let (ddr3_b, b_in) = chan::<B<5>, DefaultClock>();
    let (aw_out, ddr3_aw) = chan::<Addr<32, 5>, DefaultClock>();
    let (w_out, ddr3_w) = chan::<W<32, 4>, DefaultClock>();
    let (b_out, b) = chan::<B<5>, DefaultClock>();
    let low = signal::<Bit, DefaultClock>().1;
    let (mut harts, side) =
        hart(&mut one, rst.clone(), low, inv_in, signal::<Bit, _>());
    let mut sides = vec![side];
    if P1 != 0 {
        let sleep = (asleep1, asleep1_in.clone());
        let (second, side) = hart(&mut two, rst, tirq, inv1_in, sleep);
        harts = Box::pin(join2(harts, second));
        sides.push(side);
    }
    let snoop = snoop.run(
        (aw_in, w_in, b_in, asleep1_in),
        (aw_out, w_out, b_out, inv, inv1),
    );
    let all: Process<'_> = if snoop_first {
        Box::pin(join2(snoop, harts))
    } else {
        Box::pin(join2(harts, snoop))
    };
    let mut sim = Running::new(all);
    rst_out.set(Bit::One);
    sim.cycle();
    rst_out.set(Bit::Zero);
    // The DDR3 holds write zero, and the host has its answer.
    let mut mem: [u32; WORDS] = std::array::from_fn(|i| word(0, i));
    let (mut answered, mut landed) = (0, 0);
    // The write under way: its number, the beats sent, when it starts.
    let (mut n, mut sent, mut start) = (1, 0, 20);
    let (mut asked, mut answer) = (false, false);
    let mut end = u32::MAX;
    // The cycles in which hart 0 was told a line that hart 1 slept through.
    let mut missed = 0;
    for now in 0.. {
        if now == WRITES * (WRITES + 200) {
            wrong.push(format!("write {n} hangs"));
            break;
        }
        tirq_out.set(Bit::from_bool(now % 37 < 2));
        sim.cycle();
        if b.recv().is_some() {
            answered = n;
            (n, sent, asked, start) = (n + 1, 0, false, now + n);
            if answered == WRITES {
                end = now + 200;
            }
        }
        for s in &mut sides {
            s.cycle(now, answered, &mem, ddr3, at);
        }
        if let [one, two] = &sides[..] {
            let told = one.snoop.get().bit(8) & two.asleep.get();
            missed += u32::from(told.to_bool());
        }
        if now == end {
            break;
        }
        // The DDR3: a burst lands as its last beat comes, and is answered.
        let _ = ddr3_aw.recv();
        if ddr3_w.recv().is_some_and(|w| w.last.to_bool()) {
            landed += 1;
            mem = std::array::from_fn(|i| word(landed, i));
            answer = true;
        }
        if answer && ddr3_b.ready().to_bool() {
            ddr3_b.send(B::<5> {
                id: U::from(HOST << 2),
                resp: Resp::Okay,
            });
            answer = false;
        }
        // The host: the address with the first beat, then a beat a cycle.
        if n > WRITES || now < start {
            continue;
        }
        if !asked && aw.ready().to_bool() {
            aw.send(Addr::<32, 5> {
                id: U::from(HOST << 2),
                addr: U::from(BASE),
                len: U::from(WORDS as u32 - 1),
                size: U::from(2u8),
                burst: BurstKind::Incr,
                ..Addr::default()
            });
            asked = true;
        }
        if asked && sent < WORDS && w.ready().to_bool() {
            w.send(W::<32, 4> {
                data: U::from(word(n, sent)),
                strb: U::from(15u8),
                last: Bit::from_bool(sent + 1 == WORDS),
            });
            sent += 1;
        }
    }
    for (k, s) in sides.iter().enumerate() {
        if let Some(first) = &s.first {
            wrong.push(format!("hart {k}, {} loads: {first}", s.old));
        }
        if s.floor != WRITES {
            wrong.push(format!("hart {k} stands still"));
        }
        if s.hits == 0 {
            wrong.push(format!("hart {k} never hit between two writes"));
        }
    }
    let hits: Vec<u32> = sides.iter().map(|s| s.hits).collect();
    what += &format!(", hits {hits:?}, slept through {missed}");
    if ddr3.latency >= SLOW && sides[0].named_in_fill == 0 {
        wrong.push("no line named in hart 0's fill of it".into());
    }
    if P1 != 0 && missed == 0 {
        wrong.push("hart 1 slept through no line".into());
    }
    Case {
        what,
        named_in_fill: sides.iter().map(|s| s.named_in_fill).sum(),
        old: sides.iter().map(|s| s.old).sum(),
        wrong,
    }
}

/// All the cases of a test, said one by one, and then held to the promise.
fn hold(test: &str, cases: Vec<Case>) {
    for c in &cases {
        let (what, n) = (&c.what, c.named_in_fill);
        println!("{test}: {what}: named in its fill {n}, {:?}", c.wrong);
    }
    let all = cases.len();
    let old = cases.iter().filter(|c| c.old > 0).count();
    let named = cases.iter().filter(|c| c.named_in_fill > 0).count();
    let wrong = cases.iter().filter(|c| !c.wrong.is_empty()).count();
    println!("{test}: {old} of {all} cases found an old word");
    println!("{test}: {named} of {all} cases named a line in its fill");
    assert_eq!(wrong, 0, "{test}: {wrong} of {all} cases went wrong");
}

/// The words of the line named first and of the one named last: the last of
/// the one, the first of the other, and both ends of both.
const PLACES: [&[usize]; 3] = [&[3], &[4], &[0, 3, 4, 7]];
/// From this latency on a fill lasts long enough for the next write to name
/// its line. With a faster DDR3 a loop on one line has it back before that.
const SLOW: u32 = 9;
const DDR3S: [Ddr3; 4] = [
    Ddr3 {
        latency: 1,
        early: false,
    },
    Ddr3 {
        latency: 2,
        early: true,
    },
    Ddr3 {
        latency: SLOW,
        early: true,
    },
    // Slower than a write, so that the next one names a line whose fill the
    // one before it began.
    Ddr3 {
        latency: 25,
        early: true,
    },
];

/// One hart, with every word and every DDR3.
fn one_hart(snoop_first: bool) -> Vec<Case> {
    PLACES
        .iter()
        .flat_map(|at| DDR3S.map(|d| promise::<0>(at, d, snoop_first)))
        .collect()
}

/// One hart, in the netlist's order.
#[test]
fn an_answered_write_is_what_a_load_finds() {
    hold("netlist order", one_hart(true));
}

/// One hart, in the order in which the run names a line a cycle late.
#[test]
fn it_is_when_the_line_is_named_a_cycle_late() {
    hold("a cycle late", one_hart(false));
}

/// Two harts, the second waiting in `wfi` now and then, when it is told
/// nothing and forgets its cache as it wakes (issue 1408).
#[test]
fn it_is_for_two_harts_in_both_orders() {
    let cases = DDR3S.iter().flat_map(|d| {
        [true, false].map(|first| promise::<7>(&[0, 3, 4, 7], *d, first))
    });
    hold("two harts", cases.collect());
}
