// SPDX-License-Identifier: Apache-2.0
//! The steps of a run of a design that is cut over two boards, from the look at
//! what is on them to the hold of both halves at the end.
//!
//! Each board has a gate (`cut_gate.rs`) that holds its half until the host
//! lets it go, and that sees a fall of the link for as long as the half runs. A
//! word that is lost in a fall shows in no value for certain, so a run whose
//! link has fallen is broken, whatever the programs have printed.
use crate::program::Ended;
use crate::{Answer, Ask};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// `gate_regs` in cut_gate.rs, and the words for `control`.
pub const GATE: u32 = 0x4000_0000;
pub const ID: u32 = GATE;
pub const CONTROL: u32 = GATE + 4;
pub const STATE: u32 = GATE + 8;
pub const LINK: u32 = GATE + 12;
pub const OPEN: u32 = GATE + 20;
pub const HOLD: u32 = 0;
pub const GO: u32 = 1;
pub const END: u32 = 2;

/// What `state` says of the half, in its lowest two bits.
pub const HELD: u32 = 0;
pub const RUNNING: u32 = 1;
pub const BROKEN: u32 = 2;

/// What `id` reads at the base, and one more at the other half: cut_netlist.rs.
pub const FIRST_ID: u32 = 0x4355_5400;

pub fn now_of(state: u32) -> u32 {
    state & 3
}
pub fn whole(state: u32) -> bool {
    state >> 2 & 1 != 0
}
pub fn up(link: u32) -> bool {
    link >> 16 & 1 != 0
}
pub fn opened(link: u32) -> bool {
    link >> 17 & 1 != 0
}
pub fn session(link: u32) -> u32 {
    link & 0xffff
}
/// Why the session before ended.
pub fn reason(link: u32) -> u32 {
    link >> 18 & 3
}

/// How a run has ended. The number is the host program's exit status. 2 is for
/// its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The base's program has ended by itself and has found all values right,
    /// and no word was lost.
    Right = 0,
    /// It has not, or a program has ended by itself. No word was lost.
    Wrong = 1,
    /// A board has not the half that it should have.
    Misplaced = 3,
    /// The two links were not open in one session in the time for that.
    NoLink = 4,
    /// The link has fallen amid the run. Nothing that was read counts.
    Broken = 5,
    /// The run took longer than it may.
    TooLong = 6,
    /// This program was told to stop.
    Stopped = 7,
    /// A board does not answer, or not as a gate has to: an error for a read, a
    /// half that is not held, or a session that is not ended when told. Or this
    /// host could not start a program.
    NoAnswer = 8,
}

impl End {
    pub fn name(self) -> &'static str {
        match self {
            End::Right => "RIGHT",
            End::Wrong => "WRONG",
            End::Misplaced => "NO RUN, a half is not where it should be",
            End::NoLink => "NO RUN, the link did not open",
            End::Broken => "BROKEN, nothing that was read counts",
            End::TooLong => "TOO LONG",
            End::Stopped => "STOPPED",
            End::NoAnswer => "NO ANSWER",
        }
    }
}

/// What a run has come to.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub end: End,
    pub why: String,
    /// What the two programs have ended with.
    pub ended: [Ended; 2],
    /// It was a look, and nothing was run.
    pub look: bool,
}

/// The two boards, the base's first. Where one does not answer at all, a call
/// gives up waiting at some time and says so, for an access of the board's
/// program that is under way too. `ended` does not wait for such a board.
pub trait Boards {
    /// An access by this program. It waits for one of the board's program to
    /// end.
    fn access(&mut self, b: usize, ask: Ask) -> Result<Answer, String>;
    /// Starts the program of a board. Its accesses are made from then on.
    fn start(
        &mut self,
        b: usize,
        path: &Path,
        args: &[String],
    ) -> Result<(), String>;
    fn runs(&self, b: usize) -> bool;
    /// `Program::ended`, once an access under way is over.
    fn ended(&mut self, b: usize) -> Result<Ended, String>;
    /// What may have made a program end by itself, an access of its own that
    /// its board has refused, in words that go on behind what it has ended
    /// with: they begin with a comma. Nothing if there was none.
    fn refused(&self, _b: usize) -> String {
        String::new()
    }
    /// Lets the programs go on for a little.
    fn pause(&mut self) -> Result<(), String>;
    /// The seconds that have passed.
    fn seconds(&self) -> f64;
    /// What the accesses of the run were like, on standard output.
    fn tell(&self);
}

/// How long the boards may take, in seconds, to open the link and for the run.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub link: f64,
    pub run: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            link: 10.0,
            run: 3600.0,
        }
    }
}

/// Set by a signal's handler to end the run.
pub static STOP: AtomicBool = AtomicBool::new(false);

fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// How a part of a run ends the whole of it, and why. The other error there is,
/// a `String`, is a board that does not answer as it should.
struct Halt(End, String);

impl From<String> for Halt {
    fn from(why: String) -> Self {
        Halt(End::NoAnswer, why)
    }
}

pub struct Steps<'a, W: Boards> {
    w: &'a mut W,
    limits: Limits,
    /// The boards that have a half, and the programs that were started.
    ours: [bool; 2],
    started: [bool; 2],
}

impl<'a, W: Boards> Steps<'a, W> {
    pub fn new(w: &'a mut W, limits: Limits) -> Self {
        Steps {
            w,
            limits,
            ours: [false; 2],
            started: [false; 2],
        }
    }

    /// A whole run. After it no program is left behind, and each half is held
    /// whose board answers. So a half may still run on a board that does not. A
    /// board whose `id` is that of no half is read and never written: what is
    /// the gate here may be anything there.
    pub fn run(mut self, programs: &[PathBuf; 2], args: &[String]) -> Outcome {
        let halt = self.body(Some((programs, args)));
        self.finish(halt, false)
    }

    /// For before the first run: whether each half is on its board and the
    /// links open in one session. It starts no half and no program.
    pub fn look(mut self) -> Outcome {
        let halt = self.body(None);
        self.finish(halt, true)
    }

    fn finish(mut self, halt: Result<(), Halt>, look: bool) -> Outcome {
        let Halt(mut end, mut why) =
            halt.err().unwrap_or(Halt(End::Right, String::new()));
        let mut ended = [Ended::Unknown; 2];
        for (b, ended) in ended.iter_mut().enumerate() {
            if self.started[b] {
                match self.w.ended(b) {
                    Ok(with) => *ended = with,
                    Err(e) => {
                        end = End::NoAnswer;
                        add(&mut why, &e);
                    }
                }
            }
        }
        for b in 0..2 {
            if !self.ours[b] {
                add(&mut why, &format!("board {b} is left as it was"));
            } else if let Err(e) = self.hold(b) {
                end = End::NoAnswer;
                add(&mut why, &format!("{e}, and its half may still run"));
            }
        }
        if self.started[0] {
            self.w.tell();
        }
        self.judged(Outcome {
            end,
            why,
            ended,
            look,
        })
    }

    /// With what the programs have ended with. One that was not ended here has
    /// seen a wrong value, or something else that it ends for; only the base's
    /// may end well, with 0, and without that no run is right. Of a run that
    /// was broken this tells too if a program had ended by itself, before the
    /// link fell or after it.
    fn judged(&self, mut r: Outcome) -> Outcome {
        let mut wrong = String::new();
        for (b, name) in [(0, "base"), (1, "half")] {
            match r.ended[b] {
                Ended::With(0) if b == 0 => {}
                Ended::With(status) => add(
                    &mut wrong,
                    &format!(
                        "the {name}'s program has ended by itself, with \
                         {status}{}",
                        self.w.refused(b)
                    ),
                ),
                Ended::ByUs | Ended::Unknown => {}
            }
        }
        if r.end == End::Right
            && !r.look
            && !matches!(r.ended[0], Ended::With(_))
        {
            add(&mut wrong, "the base's program has not come to its end");
        }
        if r.end == End::Right && !wrong.is_empty() {
            r.end = End::Wrong;
        }
        if !wrong.is_empty() {
            add(&mut r.why, &wrong);
        }
        r
    }

    fn body(
        &mut self,
        run: Option<(&[PathBuf; 2], &[String])>,
    ) -> Result<(), Halt> {
        // The other board is asked too if one is silent, or its half would be
        // left running if it runs.
        let mut id = [0; 2];
        let mut silent = String::new();
        for (b, id) in id.iter_mut().enumerate() {
            match self.read(b, ID) {
                Ok(read) => *id = read,
                Err(e) => add(&mut silent, &e),
            }
            self.ours[b] = *id == FIRST_ID || *id == FIRST_ID + 1;
        }
        if !silent.is_empty() {
            return Err(silent.into());
        }
        if id != [FIRST_ID, FIRST_ID + 1] {
            return Err(Halt(
                End::Misplaced,
                format!(
                    "the boards read {:x} and {:x}, not {FIRST_ID:x} and {:x}",
                    id[0],
                    id[1],
                    FIRST_ID + 1
                ),
            ));
        }
        let Some((programs, args)) = run else {
            println!(
                "the base's half is on board 0, {:x}, and the other on board \
                 1, {:x}",
                id[0], id[1]
            );
            let until = self.w.seconds() + self.limits.link;
            let number = self.open(until)?;
            println!(
                "session {number} is open and no half runs: {}",
                self.gates()?
            );
            return Ok(());
        };
        // Until the programs run nothing is lost by beginning again, and that
        // is done if the link falls on the way, all within one time. Where a
        // gate has not heard of the fall yet, it takes its start, and `watch`
        // finds the run broken.
        let until = self.w.seconds() + self.limits.link;
        let number = loop {
            let number = self.open(until)?;
            if self.write(0, CONTROL, GO)? && self.write(1, CONTROL, GO)? {
                break number;
            }
        };
        println!("session {number} is open and both halves run");
        for (b, program) in programs.iter().enumerate() {
            self.w.start(b, program, args)?;
            self.started[b] = true;
        }
        self.watch()
    }

    /// Opens both links in one session, with both halves held, and gives its
    /// number.
    ///
    /// A run has a session of its own, or words of the one before could come
    /// into it. So whatever session there is, is ended first, at one board,
    /// whose link stays down until its half is held.
    fn open(&mut self, until: f64) -> Result<u32, Halt> {
        self.hold(1)?;
        if !self.write(0, CONTROL, END)? {
            return Err("the session is not ended".to_string().into());
        }
        while self.links(until)?.iter().any(|&l| up(l)) {}
        self.hold(0)?;
        let mut told = [None; 2];
        loop {
            let link = self.links(until)?;
            let number = link.map(session);
            // The session may be another one between this look and the write,
            // and then its number is told anew. It is told once, unless it is
            // refused.
            if !link.iter().all(|&l| up(l)) || number[0] != number[1] {
                told = [None; 2];
                continue;
            }
            for b in 0..2 {
                if told[b] != Some(number[b])
                    && self.write(b, OPEN, number[b])?
                {
                    told[b] = Some(number[b]);
                }
            }
            if link.iter().all(|&l| opened(l)) {
                return Ok(number[0]);
            }
        }
    }

    /// A look at both links, in a while, or why there is to be none.
    fn links(&mut self, until: f64) -> Result<[u32; 2], Halt> {
        if stopped() {
            return Err(Halt(
                End::Stopped,
                "told to stop before the run".to_string(),
            ));
        }
        if self.w.seconds() > until {
            let why = format!("no open link in time: {}", self.gates()?);
            return Err(Halt(End::NoLink, why));
        }
        self.w.pause()?;
        Ok([self.read(0, LINK)?, self.read(1, LINK)?])
    }

    /// Until the base's program has ended, or the run has.
    fn watch(&mut self) -> Result<(), Halt> {
        let until = self.w.seconds() + self.limits.run;
        loop {
            // A program that has ended is seen before the gates are read, so
            // the gates have been whole for all that it has read.
            let last = !self.w.runs(0) || !self.w.runs(1);
            for b in 0..2 {
                let state = self.read(b, STATE)?;
                if now_of(state) != RUNNING || !whole(state) {
                    let why = format!(
                        "the link has fallen amid the run, seen at board {b}: \
                         {}",
                        self.gates()?
                    );
                    return Err(Halt(End::Broken, why));
                }
            }
            if last {
                return Ok(());
            }
            if stopped() {
                return Err(Halt(
                    End::Stopped,
                    "told to stop amid the run".to_string(),
                ));
            }
            if self.w.seconds() > until {
                let why = format!("the run takes too long: {}", self.gates()?);
                return Err(Halt(End::TooLong, why));
            }
            self.w.pause()?;
        }
    }

    /// Both gates and both links, for a message.
    fn gates(&mut self) -> Result<String, String> {
        let s = [self.read(0, STATE)?, self.read(1, STATE)?];
        let l = [self.read(0, LINK)?, self.read(1, LINK)?];
        Ok(format!(
            "the gates read {:x} and {:x}, the links {:x} and {:x}, which \
             ended for the reasons {} and {} before",
            s[0],
            s[1],
            l[0],
            l[1],
            reason(l[0]),
            reason(l[1])
        ))
    }

    fn hold(&mut self, b: usize) -> Result<(), String> {
        if self.write(b, CONTROL, HOLD)? && now_of(self.read(b, STATE)?) == HELD
        {
            return Ok(());
        }
        Err(format!("the half on board {b} is not held"))
    }
    fn read(&mut self, b: usize, addr: u32) -> Result<u32, String> {
        let ask = Ask {
            write: false,
            addr,
            data: 0,
        };
        match self.w.access(b, ask)? {
            Answer { data, resp: 0 } => Ok(data),
            _ => Err(format!("an error for a read at board {b}")),
        }
    }
    /// Whether it was taken.
    fn write(
        &mut self,
        b: usize,
        addr: u32,
        data: u32,
    ) -> Result<bool, String> {
        let ask = Ask {
            write: true,
            addr,
            data,
        };
        Ok(self.w.access(b, ask)?.resp == 0)
    }
}

/// One reason more.
fn add(why: &mut String, more: &str) {
    if !why.is_empty() {
        why.push_str("; ");
    }
    why.push_str(more);
}
