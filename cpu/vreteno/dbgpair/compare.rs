// SPDX-License-Identifier: Apache-2.0
//! Whether a debugger can tell the run from the netlist (issue 2262).
//!
//! In the run the debug module reads the core's `halted`, and the
//! register the core read for it, a cycle late; in the netlist it reads
//! both on time. The same accesses go to the Rust run and to the netlist
//! under Verilator, each in the same cycle on both sides, and the
//! answers are compared: the words read and what the core wrote back,
//! not the cycle an answer comes in.
//!
//! Away from a halt or a resume the answers are to be the same. Across
//! one, an access is moved a cycle at a time. Each side then gives one
//! answer up to a point and another from there on. The answers are those a
//! test names, and the run changes to the next with the netlist or a cycle
//! after it, since that is the cycle it is late by. Anything else would be
//! a difference that the run hides.
use dbgpair::{program, Dbgpair};
use dbgpair_verilog::Dbgpair as Netlist;
use std::future::Future;
use std::pin::Pin;
use txhdl::comp::{chan, set_reset, signal, DefaultClock, Out, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::bus::axi::Resp;
use txhdl_parts::bus::axi_lite::{LiteAr, LiteAw, LiteB, LiteR, LiteW};
use vreteno32::core::Writeback;
use vreteno32::debug::{
    access, at, ABSTRACTCS, ALLHALTED, ALLRESUMEACK, ALLRUNNING, AUTHENTICATED,
    COMMAND, DATA0, DMACTIVE, DMCONTROL, DMSTATUS, HALTREQ, REGNO_GPR,
    RESUMEREQ, VERSION,
};
use vreteno32::isa::{CSR_DCSR, CSR_DPC, CSR_MISA, CSR_MSCRATCH};

type Process<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// An access of the debugger's: a write of a register, or a read.
#[derive(Clone, Copy)]
enum Do {
    W(u32, u32),
    R(u32),
}
use Do::{R, W};

/// The accesses, each with the cycle it is offered in.
type Plan = Vec<(u32, Do)>;

/// What came of a plan: the words read, in order, and the registers and
/// values the core wrote back, in order.
struct Seen {
    read: Vec<u32>,
    wrote: Vec<(u32, u32)>,
}

/// The debugger's end of either side.
struct Host {
    write: Box<dyn Fn(u32, u32)>,
    read: Box<dyn Fn(u32)>,
    word: Box<dyn Fn() -> Option<u32>>,
    /// Whether the answer to a write came.
    written: Box<dyn Fn() -> bool>,
    retired: Box<dyn Fn() -> Option<(u32, u32)>>,
}

/// Run a side through a plan, for `last` cycles after its reset.
fn play(
    unit: Process<'_>,
    rst: &Out<Bit>,
    host: &Host,
    plan: &Plan,
    last: u32,
) -> Seen {
    let mut sim = Running::new(unit);
    set_reset(true);
    rst.set(Bit::One);
    sim.cycle();
    sim.cycle();
    set_reset(false);
    rst.set(Bit::Zero);
    let (mut read, mut wrote) = (Vec::new(), Vec::new());
    let mut written = 0;
    for now in 0..last {
        for (_, what) in plan.iter().filter(|(t, _)| *t == now) {
            match *what {
                W(reg, val) => (host.write)(at(reg), val),
                R(reg) => (host.read)(at(reg)),
            }
        }
        sim.cycle();
        read.extend((host.word)());
        written += usize::from((host.written)());
        wrote.extend((host.retired)());
    }
    let reads = plan.iter().filter(|(_, d)| matches!(d, R(_))).count();
    assert_eq!(read.len(), reads, "every read has its answer");
    assert_eq!(written, plan.len() - reads, "and every write has one");
    Seen { read, wrote }
}

/// The Rust run.
fn run(plan: &Plan, last: u32) -> Seen {
    let mut unit = Dbgpair::with(&program());
    let (rst_o, rst) = signal::<Bit, DefaultClock>();
    let (aw_tx, aw) = chan::<LiteAw<32>, DefaultClock>();
    let (ar_tx, ar) = chan::<LiteAr<32>, DefaultClock>();
    let (w_tx, w) = chan::<LiteW<32, 4>, DefaultClock>();
    let (b, b_rx) = chan::<LiteB, DefaultClock>();
    let (r, r_rx) = chan::<LiteR<32>, DefaultClock>();
    let (wb_o, wb) = signal::<Writeback, DefaultClock>();
    let addr = |a: u32| LiteAw::<32> {
        addr: U::from(a),
        prot: U::from(0u8),
    };
    let host = Host {
        write: Box::new(move |a, d| {
            assert!(aw_tx.ready().to_bool() && w_tx.ready().to_bool());
            aw_tx.send(addr(a));
            w_tx.send(LiteW::<32, 4> {
                data: U::from(d),
                strb: U::from(15u8),
            });
        }),
        read: Box::new(move |a| {
            assert!(ar_tx.ready().to_bool());
            ar_tx.send(addr(a));
        }),
        word: Box::new(move || {
            r_rx.recv().map(|r| {
                assert_eq!(r.resp, Resp::Okay);
                r.data.raw() as u32
            })
        }),
        written: Box::new(move || {
            b_rx.recv()
                .inspect(|b| assert_eq!(b.resp, Resp::Okay))
                .is_some()
        }),
        retired: Box::new(move || {
            let wb = wb.get();
            (wb.done.to_bool() && wb.rd.raw() != 0)
                .then(|| (wb.rd.raw() as u32, wb.val.raw() as u32))
        }),
    };
    let unit = unit.run(
        (rst, aw, ar, w, chan().1, chan().1, chan().1),
        (b, r, wb_o, chan().0, chan().0, chan().0),
    );
    play(Box::pin(unit), &rst_o, &host, plan, last)
}

/// The netlist, whose channels hold their beats as bits, the first field
/// highest. Its reset is the runtime's own.
fn netlist(plan: &Plan, last: u32) -> Seen {
    let mut unit = Netlist::default();
    let (aw_tx, aw) = chan::<U<35>, DefaultClock>();
    let (ar_tx, ar) = chan::<U<35>, DefaultClock>();
    let (w_tx, w) = chan::<U<36>, DefaultClock>();
    let (b, b_rx) = chan::<U<2>, DefaultClock>();
    let (r, r_rx) = chan::<U<34>, DefaultClock>();
    let (wb_o, wb) = signal::<U<38>, DefaultClock>();
    let host = Host {
        write: Box::new(move |a, d| {
            assert!(aw_tx.ready().to_bool() && w_tx.ready().to_bool());
            aw_tx.send(U::<35>::from(u64::from(a) << 3));
            w_tx.send(U::<36>::from(u64::from(d) << 4 | 15));
        }),
        read: Box::new(move |a| {
            assert!(ar_tx.ready().to_bool());
            ar_tx.send(U::<35>::from(u64::from(a) << 3));
        }),
        word: Box::new(move || {
            r_rx.recv().map(|r| {
                assert_eq!(r.raw() & 3, 0, "OKAY");
                (r.raw() >> 2) as u32
            })
        }),
        written: Box::new(move || {
            b_rx.recv()
                .inspect(|b| assert_eq!(b.raw(), 0, "OKAY"))
                .is_some()
        }),
        retired: Box::new(move || {
            let wb = wb.get().raw();
            let rd = (wb >> 32) as u32 & 31;
            (wb >> 37 == 1 && rd != 0).then_some((rd, wb as u32))
        }),
    };
    let unit = unit.run(
        (aw, ar, w, chan().1, chan().1, chan().1),
        (b, r, wb_o, chan().0, chan().0, chan().0),
    );
    let rst = signal::<Bit, DefaultClock>().0;
    play(Box::pin(unit), &rst, &host, plan, last)
}

/// Whether the core wrote back the same on both sides. The netlist's is
/// seen a cycle earlier or later, so one side may have one more, but only
/// where the core still runs at the end.
fn same_writes(a: &[(u32, u32)], b: &[(u32, u32)], runs: bool) -> bool {
    a.len().abs_diff(b.len()) <= usize::from(runs)
        && a.iter().zip(b).all(|(x, y)| x == y)
}

/// The answers in the order they come, each with the place it starts at.
fn steps(answers: &[Vec<u32>]) -> Vec<(usize, &[u32])> {
    let mut s: Vec<(usize, &[u32])> = Vec::new();
    for (i, a) in answers.iter().enumerate() {
        if s.last().is_none_or(|(_, b)| *b != a.as_slice()) {
            s.push((i, a));
        }
    }
    s
}

/// What is wrong with the answers of the two sides to one access, moved a
/// cycle at a time. Both give the same ones in the same order. They begin
/// with the words of `answers`, of which the first `skips` may be missing.
/// The run changes to the next one with the netlist or a cycle after it.
fn wrong(
    run: &[Vec<u32>],
    net: &[Vec<u32>],
    answers: &[&[u32]],
    skips: usize,
) -> Option<String> {
    let (r, n) = (steps(run), steps(net));
    let words = answers[0].len();
    let named = |skip: usize| {
        let said = r.iter().map(|s| &s.1[..words]);
        said.eq(answers[skip..].iter().copied())
    };
    let what = if !r.iter().map(|s| s.1).eq(n.iter().map(|s| s.1)) {
        "the sides give other answers"
    } else if !(0..=skips).any(named) {
        "not the answers that are meant"
    } else if r.iter().zip(&n).any(|(r, n)| r.0 < n.0 || r.0 > n.0 + 1) {
        "a change that is not with the netlist's or a cycle after"
    } else {
        return None;
    };
    Some(what.into())
}

/// How far an access is moved: from the cycle of the request it follows
/// to well past the core's answer to that.
const FAR: u32 = 12;
/// The request starts in each of these cycles of the program's loop.
const PHASES: u32 = 6;
const ON: (u32, Do) = (10, W(DMCONTROL, DMACTIVE));
const HALT: Do = W(DMCONTROL, HALTREQ | DMACTIVE);
const RESUME: Do = W(DMCONTROL, RESUMEREQ | DMACTIVE);

/// What `dmstatus` says of a halted core, and of a running one.
const HALTED: u32 = VERSION | AUTHENTICATED | ALLHALTED;
const RUNNING: u32 = VERSION | AUTHENTICATED | ALLRUNNING;
/// What `abstractcs` says after a command that was taken, and after one that
/// was refused because the core runs. Neither is busy.
const TAKEN: u32 = 0x001;
const REFUSED: u32 = 0x401;

/// What a crossing is held to.
struct Held<'a> {
    name: &'a str,
    /// The answers, in order, each by its first words, and how many of the
    /// first ones a phase may miss. One phase at least has them all.
    answers: &'a [&'a [u32]],
    skips: usize,
}

/// Move an access across a halt or a resume, and hold the two sides to each
/// other. `plan` gives the accesses for a phase and a distance, and `key`
/// what of them is the answer. `also` is held to what each side read.
fn cross(
    held: Held,
    fars: &[u32],
    plan: impl Fn(u32, u32) -> Plan,
    key: impl Fn(&Seen) -> Vec<u32>,
    also: impl Fn(&[Vec<u32>]) -> Option<String>,
) {
    let name = held.name;
    let mut bad = Vec::new();
    let mut whole = false;
    for phase in 0..PHASES {
        let (mut r, mut n) = (Vec::new(), Vec::new());
        let (mut r_read, mut n_read) = (Vec::new(), Vec::new());
        for far in fars {
            let mut p = plan(phase, *far);
            p.insert(0, ON);
            // Whether the core runs in the end.
            p.push((120, R(DMSTATUS)));
            let (a, b) = (run(&p, 130), netlist(&p, 130));
            let ends = |s: &Seen| s.read[s.read.len() - 1] & ALLRUNNING != 0;
            let (runs, same_end) = (ends(&a), ends(&a) == ends(&b));
            if same_end && !same_writes(&a.wrote, &b.wrote, runs) {
                bad.push(format!("phase {phase}, at {far}: other writes"));
            }
            if a.read != b.read {
                println!(
                    "{name}: phase {phase}, at {far}: run {:x?}, \
                     netlist {:x?}",
                    a.read, b.read
                );
            }
            r.push(key(&a));
            n.push(key(&b));
            r_read.push(a.read);
            n_read.push(b.read);
        }
        println!(
            "{name}: phase {phase}: run {:x?}, netlist {:x?}",
            steps(&r),
            steps(&n)
        );
        whole |= steps(&n).len() == held.answers.len();
        let faults = [
            wrong(&r, &n, held.answers, held.skips),
            also(&r_read).map(|w| format!("run: {w}")),
            also(&n_read).map(|w| format!("netlist: {w}")),
        ];
        for w in faults.into_iter().flatten() {
            bad.push(format!("phase {phase}: {w}"));
        }
    }
    if !whole {
        bad.push("no phase has all the answers".into());
    }
    println!("{name}: {} wrong", bad.len());
    assert!(bad.is_empty(), "{name}: {bad:?}");
}

/// The access follows the request by this much.
fn after(first: u32) -> Vec<u32> {
    (first..=FAR).collect()
}

/// The command comes in one of these cycles, and the request to resume in
/// the one with this number, since the bus takes one write in a cycle.
const RESUME_AT: u32 = 4;
fn around() -> Vec<u32> {
    (0..=FAR).filter(|far| *far != RESUME_AT).collect()
}

/// The read of a general register.
fn gpr(x: u32) -> Do {
    W(COMMAND, access(REGNO_GPR + x, false))
}

/// A command as the core halts: refused, and then the register.
#[test]
fn a_command_across_a_halt() {
    let held = Held {
        name: "command, halt",
        answers: &[&[REFUSED], &[TAKEN]],
        skips: 0,
    };
    let plan = |p, d| {
        vec![
            (40 + p, HALT),
            (40 + p + d, gpr(5)),
            (90, R(ABSTRACTCS)),
            (92, R(DATA0)),
        ]
    };
    cross(held, &after(1), plan, |s| s.read[..2].to_vec(), |_| None);
}

/// `dmstatus` as the core halts: running, and then halted.
#[test]
fn a_status_across_a_halt() {
    let held = Held {
        name: "status, halt",
        answers: &[&[RUNNING], &[HALTED]],
        skips: 0,
    };
    let plan = |p, d| vec![(40 + p, HALT), (40 + p + d, R(DMSTATUS))];
    cross(held, &after(0), plan, |s| s.read[..1].to_vec(), |_| None);
}

/// A command that reads a register as the core resumes: taken, and then
/// refused. The last one that is taken may read a wrong word, since the core
/// runs by the time the word is taken (issue 2327); every one before it
/// reads the right one, and a refused one leaves `data0` at zero.
#[test]
fn a_command_across_a_resume() {
    let held = Held {
        name: "command, resume",
        answers: &[&[TAKEN], &[REFUSED]],
        skips: 0,
    };
    let plan = |p, d| {
        vec![
            (40, HALT),
            (70 + p + RESUME_AT, RESUME),
            (70 + p + d, gpr(5)),
            (110, R(ABSTRACTCS)),
            (112, R(DATA0)),
        ]
    };
    let words = |reads: &[Vec<u32>]| {
        let taken = reads.iter().filter(|r| r[0] == TAKEN).count();
        let right = reads[0][1];
        let ok = taken > 1
            && right != 0
            && reads[..taken - 1].iter().all(|r| r[1] == right)
            && reads[taken..].iter().all(|r| r[1] == 0);
        (!ok).then(|| format!("the words {reads:x?}"))
    };
    cross(held, &around(), plan, |s| s.read[..1].to_vec(), words);
}

/// A command that writes `x7` as the core resumes: it is written, then it is
/// taken and lost (issue 2327), and then it is refused. The program's `x8`
/// says whether it was written.
#[test]
fn a_write_across_a_resume() {
    let held = Held {
        name: "write, resume",
        answers: &[&[TAKEN, 1], &[TAKEN, 0], &[REFUSED, 0]],
        skips: 0,
    };
    let plan = |p, d| {
        vec![
            (40, HALT),
            (60, W(DATA0, 0x1234)),
            (70 + p + RESUME_AT, RESUME),
            (70 + p + d, W(COMMAND, access(REGNO_GPR + 7, true))),
            (110, R(ABSTRACTCS)),
        ]
    };
    let key = |s: &Seen| {
        let of_x7 = |w: &(u32, u32)| w.0 == 8 && w.1 > 0x1234;
        vec![s.read[0], u32::from(s.wrote.iter().any(of_x7))]
    };
    cross(held, &around(), plan, key, |_| None);
}

/// `dmstatus` as the core resumes: halted, running, and then running with
/// the resume acknowledged.
#[test]
fn a_status_across_a_resume() {
    let held = Held {
        name: "status, resume",
        answers: &[&[HALTED], &[RUNNING], &[RUNNING | ALLRESUMEACK]],
        skips: 0,
    };
    let plan =
        |p, d| vec![(40, HALT), (70 + p, RESUME), (70 + p + d, R(DMSTATUS))];
    cross(held, &after(0), plan, |s| s.read[..1].to_vec(), |_| None);
}

/// A resume request as the core halts, with the halt request gone: the core
/// may miss the halt, then halts and is not asked to resume, and then
/// resumes. Only some phases of the program miss the halt.
#[test]
fn a_resume_across_a_halt() {
    let held = Held {
        name: "resume, halt",
        answers: &[&[RUNNING], &[HALTED], &[RUNNING | ALLRESUMEACK]],
        skips: 1,
    };
    let plan =
        |p, d| vec![(40 + p, HALT), (40 + p + d, RESUME), (100, R(DMSTATUS))];
    cross(held, &after(1), plan, |s| s.read[..1].to_vec(), |_| None);
}

/// A debugger's whole visit, no access near a halt or a resume: halt,
/// read and write registers, a refused command and a busy one, a single
/// step, a resume, a command to a running core, and a halt again.
#[test]
fn a_visit_is_the_same() {
    let csr = |n, write| W(COMMAND, access(n, write));
    let clear = W(ABSTRACTCS, 0x700);
    let plan = vec![
        ON,
        (40, HALT),
        (60, gpr(5)),
        (66, R(ABSTRACTCS)),
        (68, R(DATA0)),
        (72, W(DATA0, 0x1234)),
        (74, W(COMMAND, access(REGNO_GPR + 7, true))),
        (80, W(DATA0, 0)),
        (82, gpr(7)),
        (88, R(DATA0)),
        (90, csr(CSR_MISA, false)),
        (96, R(DATA0)),
        (100, csr(CSR_DPC, false)),
        (106, R(DATA0)),
        (110, csr(CSR_DCSR, false)),
        (116, R(DATA0)),
        // No CSR but the debug ones is written.
        (120, csr(CSR_MSCRATCH, true)),
        (124, R(ABSTRACTCS)),
        (126, clear),
        // One while one is in flight.
        (130, gpr(5)),
        (131, gpr(7)),
        (136, R(ABSTRACTCS)),
        (138, clear),
        // A single step.
        (140, W(DATA0, 4)),
        (142, csr(CSR_DCSR, true)),
        (150, RESUME),
        (170, R(DMSTATUS)),
        (172, csr(CSR_DPC, false)),
        (178, R(DATA0)),
        (180, W(DATA0, 0)),
        (182, csr(CSR_DCSR, true)),
        (190, RESUME),
        (210, gpr(5)),
        (216, R(ABSTRACTCS)),
        (218, clear),
        (230, HALT),
        (250, gpr(8)),
        (256, R(DATA0)),
        (258, R(DMSTATUS)),
    ];
    let (a, b) = (run(&plan, 270), netlist(&plan, 270));
    println!("visit: run {:x?}", a.read);
    println!("visit: netlist {:x?}", b.read);
    println!("visit: {} and {} writes", a.wrote.len(), b.wrote.len());
    assert_eq!(a.read, b.read, "the words read");
    // The core is halted in the end.
    let same = same_writes(&a.wrote, &b.wrote, false);
    assert!(same, "what the core wrote back");
    // And the visit went as it was meant to.
    let halted = HALTED | ALLRESUMEACK;
    for (i, want) in [
        (0, TAKEN),
        (2, 0x1234),
        (6, 0x201),
        (7, 0x101),
        (8, halted),
        (10, REFUSED),
        (12, halted),
    ] {
        assert_eq!(a.read[i], want, "read {i}");
    }
    assert_ne!(a.read[4], a.read[9], "the step moved `dpc`");
    let of_x7 = |w: &&(u32, u32)| w.0 == 8 && w.1 > 0x1234;
    assert!(a.wrote.iter().any(|w| of_x7(&w)), "`x7` was written");
}

/// What `wrong` lets pass and what it does not.
#[test]
fn a_cycle_late_is_all_that_passes() {
    let side = |s: &[u32]| s.iter().map(|a| vec![*a]).collect::<Vec<_>>();
    let two: &[&[u32]] = &[&[1], &[2]];
    let three: &[&[u32]] = &[&[1], &[2], &[3]];
    let ok = |r: &[u32], n: &[u32], answers, skips| {
        wrong(&side(r), &side(n), answers, skips).is_none()
    };
    assert!(ok(&[1, 1, 2, 2], &[1, 1, 2, 2], two, 0));
    assert!(ok(&[1, 1, 1, 2], &[1, 1, 2, 2], two, 0));
    assert!(
        !ok(&[1, 1, 2, 2], &[1, 1, 1, 2], two, 0),
        "the run is early"
    );
    assert!(!ok(&[1, 1, 1, 2], &[1, 2, 2, 2], two, 0), "two late");
    assert!(!ok(&[1, 1, 3, 2], &[1, 1, 2, 2], two, 0), "one of its own");
    assert!(!ok(&[1, 2, 1, 2], &[1, 2, 1, 2], two, 0), "back again");
    assert!(!ok(&[1, 1, 1, 1], &[1, 1, 1, 1], two, 0), "no crossing");
    assert!(!ok(&[2, 2, 1, 1], &[2, 2, 1, 1], two, 0), "the other way");
    assert!(ok(&[1, 1, 2, 3], &[1, 2, 3, 3], three, 0));
    assert!(ok(&[1, 2, 2, 3], &[1, 2, 3, 3], three, 0));
    assert!(!ok(&[1, 2, 2, 2, 3], &[1, 1, 2, 3, 3], three, 0), "longer");
    assert!(!ok(&[1, 1, 3, 3], &[1, 1, 3, 3], three, 0), "no middle one");
    assert!(
        ok(&[2, 2, 3, 3], &[2, 2, 3, 3], three, 1),
        "the first missed"
    );
    assert!(
        !ok(&[2, 2, 3, 3], &[2, 2, 3, 3], three, 0),
        "not allowed to"
    );
}
