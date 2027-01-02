// SPDX-License-Identifier: Apache-2.0
//! Two boards, each with its half of a design that FireAxe has cut and all that
//! stands beside it there (issue 2387), as Verilog, and the cable between them:
//!
//! ```text
//! cut_boards <base driver> <half driver> <short script> <long script>
//! ```
//!
//! A board is cut_half.v: FireSim's own half and `cut_side`, joined by wires.
//! It has three clocks: its host's at 50 MHz, its own at 125, and the other
//! board's, by which the line comes. The two boards' crystals are not quite the
//! same, as on a desk. The transceivers and the cable are a delay.
//!
//! What a host does with them is not here but in `cut_run`, and is the same for
//! two real boards (issue 2406). Here it is run many times over on the same two
//! boards, and each time something else goes wrong in the middle of it:
//!
//! - the cable is pulled, as the base makes a step, at eight moments of a run,
//!   before its first access, and after the last value before the gates are
//!   looked at once more;
//! - the session is another one between the look at it and the word that opens
//!   it, at either board, and the link falls between the starts of the two
//!   halves, where both gates hear of it before the second start. Nothing is
//!   lost then, and the run has to be right;
//! - a program ends by itself, also with 0, or somebody else kills it;
//! - this program is told to stop, before the link is open and amid a run;
//! - the link never comes up, and a run takes too long;
//! - a board answers nothing, from the beginning or amid a run, or has another
//!   design, and the two halves are on each other's boards.
//!
//! Each has to end as `cut_run` says, and with each half held, but on a board
//! that is silent or has another design. The next run has to be right. Before
//! each run the host ends the session, most often with the cable in, and the
//! gates alone have to clear what is under way. The last run is long.
//!
//! The pull at a step is the first, since it loses a word for certain: the one
//! that the base sends for that step. Its half has gone on, and the other one
//! has not. If the two were not put back before the next run, by the reset of
//! their simulators, the other half would wait for that word and never go on.
//! A program that waits goes on asking, so only a run that has to come to its
//! end shows that, and there is one behind each fault.
//!
//! Holding a half resets its simulator, and not the design in it: the design's
//! registers keep what the run before has left there. So the script begins with
//! a reset of the design, as any program has to that is not the first since the
//! board was loaded.
//!
//! FireSim's two programs are processes of their own. A program thinks in no
//! time: a board's host clock stands still until it has asked for something, so
//! a run is the same each time.
//!
//! A pulled cable is silence here. A real one gives wrong characters first, and
//! the link's own tests, lib/parts/src/boardlink/tests.rs, have those.
use board_base::BoardBase;
use board_half::BoardHalf;
use cut_run::program::{Ended, Program};
use cut_run::steps::{
    now_of, up, whole, Boards, End, Limits, Steps, BROKEN, CONTROL, GO, HELD,
    LINK, OPEN, STATE, STOP,
};
use cut_run::{sys, Answer, Ask};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn fail(why: &str) -> ! {
    eprintln!("WRONG: {why}");
    // The two programs end when their sockets close.
    std::process::exit(1)
}

/// What a transceiver gives the fabric, or takes from it, in a clock.
#[derive(Clone, Copy, Default)]
struct Beat {
    data: u32,
    k: u32,
    valid: bool,
}

/// Which of the host's offers there are, or are taken: an address and a word to
/// write, and an address to read.
#[derive(Clone, Copy, Default)]
struct Offers {
    aw: bool,
    w: bool,
    ar: bool,
}

impl Offers {
    fn any(self) -> bool {
        self.aw || self.w || self.ar
    }
}

/// A board, whichever half is on it.
trait Board {
    fn eval(&mut self);
    fn reset(&mut self, on: bool);
    fn clk(&mut self, on: bool);
    fn clk_board(&mut self, on: bool);
    fn clk_line(&mut self, on: bool);
    fn sent(&self) -> Beat;
    fn line(&mut self, beat: Beat);
    fn offer(&mut self, ask: Ask, offers: Offers);
    /// Which of these offers are taken at the next edge.
    fn taken(&self, offers: Offers) -> Offers;
    fn answer(&self, write: bool) -> Option<Answer>;
}

macro_rules! board {
    ($top:ty) => {
        impl Board for $top {
            fn eval(&mut self) {
                <$top>::eval(self)
            }
            fn reset(&mut self, on: bool) {
                self.set_counts(0);
                self.set_locked(true);
                self.set_line_bad(false);
                self.set_bus_b_ready(true);
                self.set_bus_r_ready(true);
                self.set_rst(on);
            }
            fn clk(&mut self, on: bool) {
                self.set_clk(on);
            }
            fn clk_board(&mut self, on: bool) {
                self.set_clk_board(on);
            }
            fn clk_line(&mut self, on: bool) {
                self.set_clk_line(on);
            }
            fn sent(&self) -> Beat {
                Beat {
                    data: self.get_sent_data(),
                    k: self.get_sent_k(),
                    valid: true,
                }
            }
            fn line(&mut self, beat: Beat) {
                self.set_line_data(beat.data);
                self.set_line_k(beat.k);
                self.set_line_valid(beat.valid);
            }
            fn offer(&mut self, ask: Ask, offers: Offers) {
                let addr = (ask.addr as u64) << 3;
                self.set_bus_aw_data(addr);
                self.set_bus_ar_data(addr);
                self.set_bus_w_data((ask.data as u64) << 4 | 0xf);
                self.set_bus_aw_valid(offers.aw);
                self.set_bus_w_valid(offers.w);
                self.set_bus_ar_valid(offers.ar);
            }
            fn taken(&self, offers: Offers) -> Offers {
                Offers {
                    aw: offers.aw && self.get_bus_aw_ready(),
                    w: offers.w && self.get_bus_w_ready(),
                    ar: offers.ar && self.get_bus_ar_ready(),
                }
            }
            fn answer(&self, write: bool) -> Option<Answer> {
                if write {
                    return self.get_bus_b_valid().then(|| Answer {
                        data: 0,
                        resp: self.get_bus_b_data(),
                    });
                }
                let r = self.get_bus_r_data();
                self.get_bus_r_valid().then_some(Answer {
                    data: (r >> 2) as u32,
                    resp: (r & 3) as u32,
                })
            }
        }
    };
}
board!(BoardBase);
board!(BoardHalf);

/// A clock, its times in tenths of a picosecond.
struct Edges {
    half: u64,
    next: u64,
    high: bool,
}

impl Edges {
    fn new(half: u64, next: u64) -> Self {
        Edges {
            half,
            next,
            high: false,
        }
    }
}

/// A board's host.
struct Host {
    /// The access under way, our own or a program's, when it began, and what of
    /// it still has to go.
    ask: Ask,
    busy: bool,
    ours: bool,
    offers: Offers,
    since: u64,
    /// The next access of our own, and the answer to the last.
    want: Option<Ask>,
    said: Option<Answer>,
    /// The program, and the clocks that it waits before its next access.
    program: Option<Program>,
    idle: u32,
    lfsr: u32,
    /// The accesses of the program to the simulator, and the longest.
    count: u64,
    longest: u64,
    slowest: Ask,
}

impl Host {
    fn new() -> Self {
        Host {
            ask: Ask::default(),
            busy: false,
            ours: false,
            offers: Offers::default(),
            since: 0,
            want: None,
            said: None,
            program: None,
            idle: 0,
            lfsr: 0xace1,
            count: 0,
            longest: 0,
            slowest: Ask::default(),
        }
    }

    fn runs(&self) -> bool {
        self.program.as_ref().is_some_and(Program::runs)
    }

    fn answer(&mut self, answer: Answer, now: u64) {
        self.busy = false;
        if self.ours {
            self.said = Some(answer);
            return;
        }
        let took = now - self.since;
        self.count += 1;
        if took > self.longest {
            self.longest = took;
            self.slowest = self.ask;
        }
        if let Some(program) = &mut self.program {
            program.answer(answer);
        }
        // A few clocks without an access, and once in some 64 a few hundred, as
        // in simif_verilated.cc.
        self.lfsr =
            (self.lfsr >> 1) ^ ((self.lfsr & 1).wrapping_neg() & 0xb400);
        self.idle = match self.lfsr & 0x3f {
            0 => 200 + (self.lfsr >> 8),
            _ => self.lfsr & 7,
        };
    }

    fn next(&mut self, now: u64, silent: bool) {
        self.ours = self.want.is_some();
        self.ask = if let Some(want) = self.want.take() {
            want
        } else if silent || !self.runs() {
            return;
        } else if self.idle != 0 {
            self.idle -= 1;
            return;
        } else if let Some(ask) =
            self.program.as_mut().and_then(Program::next_ask)
        {
            ask
        } else {
            return;
        };
        self.busy = true;
        self.since = now;
        self.offers = Offers {
            aw: self.ask.write,
            w: self.ask.write,
            ar: !self.ask.write,
        };
    }
}

/// What a test does before each access of `cut_run`'s, and at each clock of the
/// first host: it pulls the cable, and the rest. It gives whether it goes on.
type Before = Box<dyn FnMut(&mut World, usize, Ask) -> bool>;
type EachClock = Box<dyn FnMut(&mut World) -> bool>;

/// The beats that the longest way takes, `LinkConfig::WAY`, less what of it is
/// in the link's own registers.
const WAY: usize = 40;
/// The clocks that something may take to happen, and an access: that is more
/// than the control port's own time, 5,000,000, so its error comes first.
const MOST: u64 = 2_000_000;
const PATIENCE: u64 = 6_000_000;

struct World {
    board: [Box<dyn Board>; 2],
    host: [Host; 2],
    /// The clocks of the first host, and of each.
    clocks: u64,
    ticks: [u64; 2],
    /// The two hosts' clocks, then the two boards' own, which are 100 parts in
    /// a million apart.
    edges: [Edges; 4],
    /// What is on its way from each board.
    way: [VecDeque<Beat>; 2],
    /// The cable is pulled.
    cut: bool,
    /// The board that answers nothing any more, and the one that has a design
    /// which is no half.
    silent: Option<usize>,
    alien: Option<usize>,
    before: Option<Before>,
    each_clock: Option<EachClock>,
}

impl World {
    /// With `swapped` each half is on the other one's board.
    fn new(swapped: bool) -> Self {
        let mut board: [Box<dyn Board>; 2] =
            [Box::new(BoardBase::new()), Box::new(BoardHalf::new())];
        if swapped {
            board.swap(0, 1);
        }
        for b in &mut board {
            b.offer(Ask::default(), Offers::default());
            b.line(Beat::default());
            b.reset(true);
        }
        let way = || VecDeque::from(vec![Beat::default(); WAY]);
        let mut w = World {
            board,
            host: [Host::new(), Host::new()],
            clocks: 0,
            ticks: [0; 2],
            edges: [
                Edges::new(100_000, 0),
                Edges::new(100_010, 33_000),
                Edges::new(40_000, 11_000),
                Edges::new(40_004, 27_000),
            ],
            way: [way(), way()],
            cut: false,
            silent: None,
            alien: None,
            before: None,
            each_clock: None,
        };
        w.run(200);
        for b in &mut w.board {
            b.reset(false);
        }
        w.run(20);
        w
    }

    /// So many clocks of the first host.
    fn run(&mut self, n: u64) {
        let end = self.clocks + n;
        while self.clocks < end {
            self.step();
        }
    }

    fn own(&mut self, b: usize, ask: Ask) -> Answer {
        self.host[b].want = Some(ask);
        self.host[b].said = None;
        let from = self.clocks;
        loop {
            if let Some(said) = self.host[b].said {
                return said;
            }
            if self.clocks - from > PATIENCE {
                fail(&format!("board {b} does not answer"));
            }
            self.step();
        }
    }

    fn look(&mut self, b: usize, addr: u32) -> u32 {
        self.own(b, read(addr)).data
    }

    /// Waits, by the boards' time, until both links are up or both are down.
    fn links(&mut self, are_up: bool) {
        let from = self.clocks;
        // Not by `access`, which may be where this is called from.
        while (0..2).any(|b| up(self.look(b, LINK)) != are_up) {
            if self.clocks - from > MOST {
                fail("the links do not change");
            }
        }
    }

    /// The link falls, and the cable is back.
    fn another_session(&mut self) {
        self.cut = true;
        self.links(false);
        self.cut = false;
        self.links(true);
    }

    /// The next edge of any clock. A board's own clock is the other one's line
    /// clock.
    fn step(&mut self) {
        let which = (0..4).min_by_key(|&e| self.edges[e].next).unwrap();
        let e = &mut self.edges[which];
        e.next += e.half;
        e.high = !e.high;
        let high = e.high;
        if which >= 2 {
            self.line_edge(which & 1, high);
        } else {
            self.host_edge(which, high);
        }
    }

    fn line_edge(&mut self, b: usize, high: bool) {
        // What the transceiver takes at this edge is from before it.
        let sent = self.board[b].sent();
        self.board[b].clk_board(high);
        self.board[1 - b].clk_line(high);
        self.board[b].eval();
        self.board[1 - b].eval();
        if !high {
            return;
        }
        let on_it = |beat| if self.cut { Beat::default() } else { beat };
        self.way[b].push_back(on_it(sent));
        let comes = on_it(self.way[b].pop_front().unwrap_or_default());
        self.board[1 - b].line(comes);
        self.board[1 - b].eval();
    }

    fn host_edge(&mut self, b: usize, high: bool) {
        if !high {
            self.board[b].clk(false);
            self.board[b].eval();
            return;
        }
        if b == 0 {
            self.clocks += 1;
            if let Some(mut hook) = self.each_clock.take() {
                if hook(self) {
                    self.each_clock = Some(hook);
                }
            }
        }
        let silent = self.silent == Some(b);
        let (board, h) = (&mut self.board[b], &mut self.host[b]);
        let taken = board.taken(h.offers);
        let (busy, write) = (h.busy, h.ask.write);
        let answer = board.answer(write);
        if board.answer(!write).is_some() || (!busy && answer.is_some()) {
            fail(&format!(
                "an answer that nobody has asked for, at board {b}"
            ));
        }
        board.clk(true);
        board.eval();
        self.ticks[b] += 1;
        h.offers.aw &= !taken.aw;
        h.offers.w &= !taken.w;
        h.offers.ar &= !taken.ar;
        if let Some(answer) = answer {
            if h.offers.any() {
                fail(&format!(
                    "an answer before the whole of its access has gone, at \
                     board {b}"
                ));
            }
            h.answer(answer, self.ticks[b]);
        }
        if !h.busy {
            h.next(self.ticks[b], silent);
        }
        board.offer(h.ask, h.offers);
        board.eval();
    }

    /// Whether both halves' programs have made so many accesses.
    fn made(&self, n: u64) -> bool {
        self.host.iter().all(Host::runs)
            && self.host[0].count >= n
            && self.host[1].count >= n.min(1)
    }
}

fn read(addr: u32) -> Ask {
    Ask {
        write: false,
        addr,
        data: 0,
    }
}

impl Boards for World {
    fn access(&mut self, b: usize, ask: Ask) -> Result<Answer, String> {
        if let Some(mut hook) = self.before.take() {
            if hook(self, b, ask) {
                self.before = Some(hook);
            }
        }
        if self.silent == Some(b) {
            return Err(format!("board {b} does not answer"));
        }
        if self.alien == Some(b) {
            if ask.write {
                fail("a board with another design is written");
            }
            return Ok(Answer {
                data: 0x1234_5678,
                resp: 0,
            });
        }
        Ok(self.own(b, ask))
    }
    fn start(
        &mut self,
        b: usize,
        path: &Path,
        args: &[String],
    ) -> Result<(), String> {
        let h = &mut self.host[b];
        let program = Program::start(path, args)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        h.program = Some(program);
        h.idle = 0;
        h.count = 0;
        h.longest = 0;
        h.slowest = Ask::default();
        Ok(())
    }
    fn runs(&self, b: usize) -> bool {
        self.host[b].runs()
    }
    /// A board that is silent here still ends the access that is under way, as
    /// the control port would within its own time.
    fn ended(&mut self, b: usize) -> Result<Ended, String> {
        while self.host[b].busy {
            self.step();
        }
        let program = self.host[b].program.take();
        Ok(program.map_or(Ended::Unknown, Program::ended))
    }
    fn pause(&mut self) -> Result<(), String> {
        self.run(200);
        Ok(())
    }
    fn seconds(&self) -> f64 {
        self.clocks as f64 * 20e-9
    }
    fn tell(&self) {
        for (b, h) in self.host.iter().enumerate() {
            let what = if h.slowest.write { "write" } else { "read" };
            println!(
                "  board {b}: the longest of {} accesses took {} host clocks, \
                 a {what} at {:#x}",
                h.count, h.longest, h.slowest.addr
            );
        }
    }
}

/// How a run has to end.
struct Want {
    end: End,
    programs: [Ended; 2],
    /// The board whose half is not held after it.
    left: Option<usize>,
    /// What the message has to have in it.
    why: &'static str,
}

/// The programs are ended by the host, but for the base's of a right run.
impl From<End> for Want {
    fn from(end: End) -> Self {
        let base = match end {
            End::Right => Ended::With(0),
            _ => Ended::ByUs,
        };
        Want {
            end,
            programs: [base, Ended::ByUs],
            left: None,
            why: "",
        }
    }
}

impl Want {
    fn programs(self, base: Ended, half: Ended) -> Self {
        Want {
            programs: [base, half],
            ..self
        }
    }
    /// Neither program was started.
    fn none_started(self) -> Self {
        self.programs(Ended::Unknown, Ended::Unknown)
    }
    fn left(self, b: usize) -> Self {
        Want {
            left: Some(b),
            ..self
        }
    }
    fn why(self, why: &'static str) -> Self {
        Want { why, ..self }
    }
}

/// All that a run is made of here.
#[derive(Clone)]
struct Test {
    programs: [PathBuf; 2],
    args: Vec<String>,
    limits: Limits,
}

impl Test {
    /// The same with another program for a board.
    fn with(&self, b: usize, program: &Path) -> Self {
        let mut test = self.clone();
        test.programs[b] = program.to_path_buf();
        test
    }

    /// One run, which has to end as it is said here. It leaves each half held
    /// but one that is `left`, and whatever went wrong is over after it.
    fn ends(&self, w: &mut World, what: &str, want: impl Into<Want>) {
        let want = want.into();
        println!("{what}");
        let got = Steps::new(w, self.limits).run(&self.programs, &self.args);
        w.silent = None;
        w.alien = None;
        w.before = None;
        w.each_clock = None;
        w.cut = false;
        STOP.store(false, Ordering::SeqCst);
        println!("  ended with {} {}", got.end as i32, got.why);
        if got.end != want.end {
            fail("not as it should");
        }
        if !got.why.contains(want.why) {
            fail(&format!("it does not say {:?}", want.why));
        }
        if got.ended != want.programs {
            fail(&format!("the programs have ended with {:?}", got.ended));
        }
        for b in 0..2 {
            if w.runs(b) {
                fail("a program is left behind");
            }
            if want.left == Some(b) {
                continue;
            }
            let state = w.look(b, STATE);
            if now_of(state) != HELD || whole(state) {
                fail("a half is left, or called whole");
            }
            // A half in reset has no control port.
            if w.own(b, read(0)).resp == 0 {
                fail("a half that is held has answered");
            }
        }
    }
}

/// Where the base's program writes how many cycles to go on, in FireSim's own
/// map, FireSim-generated.const.h. If that moves, no cable is pulled at a step,
/// and the test fails for it.
const STEP: u32 = 76;

/// In the environment of a program: what it ends with, if it is this one.
const END_WITH: &str = "CUT_BOARDS_END_WITH";

/// Started in the place of a half's program, this ends by itself: with 3, or as
/// END_WITH has it, by a signal if that is less than zero.
fn end_by_itself() -> ! {
    let status = std::env::var(END_WITH)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    if status < 0 {
        sys::signal_self(-status);
    }
    std::process::exit(status)
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a.starts_with("+ask=")) {
        end_by_itself();
    }
    let [_, base, half, short, long] = &argv[..] else {
        eprintln!(
            "usage: cut_boards <base driver> <half driver> <short script> \
             <long script>"
        );
        std::process::exit(2);
    };
    sys::stop_by(sys::SIGTERM);
    let this = std::env::current_exe().expect("the path of this program");
    let brief = Test {
        programs: [PathBuf::from(base), PathBuf::from(half)],
        args: vec![
            format!("+script={short}"),
            "+nopause".to_string(),
            "+strict".to_string(),
        ],
        limits: Limits {
            link: 0.001,
            run: 0.02,
        },
    };
    let mut whole_script = brief.clone();
    whole_script.args[0] = format!("+script={long}");

    let none = |end: End| Want::from(end).none_started();
    brief.ends(
        &mut World::new(true),
        "the halves are swapped",
        none(End::Misplaced),
    );

    let w = &mut World::new(false);
    let right = |w: &mut World| brief.ends(w, "a run", End::Right);
    right(w);

    w.each_clock = Some(Box::new(|w| {
        let h = &w.host[0];
        w.cut = w.made(500)
            && h.busy
            && !h.ours
            && h.ask.write
            && h.ask.addr == STEP;
        !w.cut
    }));
    whole_script.ends(w, "the cable is pulled at a step", End::Broken);
    right(w);

    for k in 0..9 {
        // The first time before any access, and then at another moment each
        // time, in a run that is long enough.
        let n = if k == 0 { 0 } else { 500 + 101 * k };
        let mut left = 7 * k;
        w.each_clock = Some(Box::new(move |w| {
            if w.made(n) {
                w.cut = left == 0;
                left = left.saturating_sub(1);
            }
            !w.cut
        }));
        // Every other time the cable is back, and the link in its next session,
        // before the halves are held. A gate does not leave its break by that.
        if k % 2 == 1 {
            w.before = Some(Box::new(|w, _, ask| {
                if !w.cut || !ask.write || ask.addr != CONTROL {
                    return true;
                }
                w.links(false);
                w.cut = false;
                w.links(true);
                for b in 0..2 {
                    let state = w.look(b, STATE);
                    if now_of(state) != BROKEN || whole(state) {
                        fail("a run has left its break by itself");
                    }
                }
                false
            }));
        }
        whole_script.ends(w, "the cable is pulled", End::Broken);
        right(w);
    }

    // The base's program has read all its values, and has ended well.
    let mut ran = false;
    w.before = Some(Box::new(move |w, _, ask| {
        ran |= w.runs(0);
        if !ran || w.runs(0) || ask.addr != STATE {
            return true;
        }
        w.cut = true;
        w.links(false);
        false
    }));
    brief.ends(
        w,
        "the cable is pulled before the last look",
        Want::from(End::Broken).programs(Ended::With(0), Ended::ByUs),
    );
    right(w);

    // A program that has ended for a wrong value says so, though the run is
    // broken after that: here it is this one, which ends with 3.
    w.before = Some(Box::new(|w, _, ask| {
        if w.runs(0) || !w.runs(1) || ask.addr != STATE {
            return true;
        }
        w.cut = true;
        w.links(false);
        false
    }));
    whole_script.with(0, &this).ends(
        w,
        "the base's program ends before a break",
        Want::from(End::Broken)
            .programs(Ended::With(3), Ended::ByUs)
            .why("the base's program has ended by itself, with 3"),
    );
    right(w);

    // Before the first board is told the number, and between the two.
    for at in 0..2 {
        w.before = Some(Box::new(move |w, b, ask| {
            if b != at || ask.addr != OPEN {
                return true;
            }
            w.another_session();
            false
        }));
        brief.ends(w, "another session before its number is told", End::Right);
    }

    w.before = Some(Box::new(|w, b, ask| {
        if b != 1 || ask.addr != CONTROL || ask.data != GO {
            return true;
        }
        w.cut = true;
        w.links(false);
        w.cut = false;
        false
    }));
    brief.ends(w, "the link falls between the two starts", End::Right);

    // Ctrl-C at a terminal goes to a whole group of processes. The programs
    // must not hear of it, or they would seem to have ended by themselves.
    let group = sys::enter_group(0);
    w.each_clock = Some(Box::new(|w| {
        let now = w.made(1000);
        if now {
            sys::signal_group(sys::SIGTERM);
        }
        !now
    }));
    whole_script.ends(w, "this program is told to stop", End::Stopped);
    sys::enter_group(group);
    right(w);
    w.before = Some(Box::new(|_, _, ask| {
        if ask.addr == LINK {
            sys::signal_self(sys::SIGTERM);
        }
        true
    }));
    brief.ends(
        w,
        "this program is told to stop before the run",
        none(End::Stopped),
    );
    right(w);

    let wrong = |base, half| Want::from(End::Wrong).programs(base, half);
    whole_script.with(1, &this).ends(
        w,
        "the half's program ends by itself",
        wrong(Ended::ByUs, Ended::With(3)),
    );
    right(w);
    whole_script.with(0, &this).ends(
        w,
        "the base's program ends by itself",
        wrong(Ended::With(3), Ended::ByUs),
    );
    right(w);
    // Only the base's program may end well.
    std::env::set_var(END_WITH, "0");
    whole_script.with(1, &this).ends(
        w,
        "the half's program ends well",
        wrong(Ended::ByUs, Ended::With(0)),
    );
    right(w);
    // As a host does that is out of memory, and as `cut_run` does itself.
    std::env::set_var(END_WITH, format!("-{}", sys::SIGKILL));
    whole_script.with(0, &this).ends(
        w,
        "the base's program is killed by another",
        wrong(Ended::With(128 + sys::SIGKILL), Ended::ByUs),
    );
    right(w);
    std::env::remove_var(END_WITH);

    w.cut = true;
    brief.ends(w, "the cable is not in", none(End::NoLink));
    right(w);

    for b in 0..2 {
        w.alien = Some(b);
        brief.ends(
            w,
            "a board has another design",
            none(End::Misplaced).left(b),
        );
        right(w);
    }

    for b in 0..2 {
        w.each_clock = Some(Box::new(move |w| {
            if w.made(1000) {
                w.silent = Some(b);
            }
            w.silent.is_none()
        }));
        whole_script.ends(
            w,
            "a board does not answer any more",
            Want::from(End::NoAnswer).left(b),
        );
        // Its half goes on, and has to be held though the other board, which is
        // asked first, is silent now.
        if b == 1 {
            if now_of(w.look(1, STATE)) == HELD {
                fail("the half of a silent board is held");
            }
            w.silent = Some(0);
            brief.ends(
                w,
                "a board is silent and the other half runs",
                none(End::NoAnswer).left(0),
            );
        }
        right(w);
    }

    let hurried = Test {
        limits: Limits {
            link: 0.001,
            run: 0.0005,
        },
        ..whole_script.clone()
    };
    hurried.ends(w, "a run has too little time", End::TooLong);
    right(w);

    whole_script.ends(w, "the long run", End::Right);
}
