// SPDX-License-Identifier: Apache-2.0
//! The host's commands, board/bit_errors.tcl, in the pinned OpenOCD against
//! `Readout` behind a model of the FPGA's TAP. A test here plays the lanes.
//!
//! Each rise of OpenOCD's TCK is one clock of the cable in the simulation,
//! and the board's clock runs only along with it, so the readout has no more
//! time than at the fastest cable.
//!
//! The blocks go by a clock of the test's own, in milliseconds, and so does
//! everything else here that takes time. A scan of the readout moves it by
//! as much as the test says, and the host's `sleep` by as much as it sleeps.
//! The host's `clock` reads it. So no result depends on how fast the machine
//! is. A clear counts from the moment its scan ended.
use crate::cable::{edge, Host};
use crate::readout::{readout, Pins};
use remote_bitbang::{serve, Openocd};
use std::future::Future;
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;
use txhdl::comp::Running;
use txhdl::types::{Bit, U};

const IDCODE: u32 = 0x1363_6093;
const IR_LEN: u32 = 6;
const IR_IDCODE: u32 = 0x09;
const IR_USER4: u32 = 0x23;
/// The test's clock, which the design does not have: a scan reads it and
/// moves it on by what it writes.
const IR_CLOCK: u32 = 0x22;

/// The host's two commands that go by the time, by the test's clock.
const CLOCK: &str = "\
    proc clock_scan {ms} {\n\
        irscan xc7.tap 0x22\n\
        expr {\"0x[drscan xc7.tap 32 [format 0x%x $ms]]\" + 0}\n\
    }\n\
    proc clock {milliseconds} { clock_scan 0 }\n\
    proc sleep {ms} { clock_scan $ms; return }";

/// The state of a lane that is good, and of one with no signal.
const GOOD: u16 = 0b0001_0111;
const SILENT: u16 = 0b1010_0001;
const SEEN: u16 = 1 << 3;
const IS_GOOD: u16 = 1 << 2;
const STILL: u16 = 1 << 5;
/// What the cage says of the signal, which decides nothing.
const LOSS: u16 = 1 << 7;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Reset,
    Idle,
    SelectDr,
    CaptureDr,
    ShiftDr,
    Exit1Dr,
    PauseDr,
    Exit2Dr,
    UpdateDr,
    SelectIr,
    CaptureIr,
    ShiftIr,
    Exit1Ir,
    PauseIr,
    Exit2Ir,
    UpdateIr,
}

impl State {
    fn next(self, tms: bool) -> State {
        use State::*;
        let (low, high) = match self {
            Reset => (Idle, Reset),
            Idle | UpdateDr | UpdateIr => (Idle, SelectDr),
            SelectDr => (CaptureDr, SelectIr),
            CaptureDr | ShiftDr => (ShiftDr, Exit1Dr),
            Exit1Dr => (PauseDr, UpdateDr),
            PauseDr => (PauseDr, Exit2Dr),
            Exit2Dr => (ShiftDr, UpdateDr),
            SelectIr => (CaptureIr, Reset),
            CaptureIr | ShiftIr => (ShiftIr, Exit1Ir),
            Exit1Ir => (PauseIr, UpdateIr),
            PauseIr => (PauseIr, Exit2Ir),
            Exit2Ir => (ShiftIr, UpdateIr),
        };
        if tms {
            high
        } else {
            low
        }
    }
}

/// The milliseconds that a wrong word keeps a lane from being good.
const NOT_GOOD: u64 = 134;

/// What the lanes do.
#[derive(Clone, Copy)]
struct Lanes {
    /// Another design is loaded, with nothing behind `USER4`.
    other_design: bool,
    up: bool,
    states: [u16; 2],
    /// The words that a wrong one from the other end spoils.
    spoilt: [u32; 2],
    /// The words that go wrong without one, after a clear.
    wrong: [u32; 2],
    /// Which receivers start anew half a second after a clear.
    restarts: [bool; 2],
    /// The blocks in a millisecond.
    rate: [f64; 2],
    /// The milliseconds that each scan of the readout takes.
    scan: u64,
    /// The milliseconds from a clear to the start of the counts.
    late: u64,
    /// The milliseconds from a clear to a reset of the readout. The wrong
    /// words are none after it. The blocks go on over it here, so that they
    /// don't tell of it.
    reset: Option<u64>,
}

const FINE: Lanes = Lanes {
    other_design: false,
    up: true,
    states: [GOOD; 2],
    spoilt: [2, 3],
    wrong: [0; 2],
    restarts: [false; 2],
    rate: [3906.25; 2],
    scan: 1,
    late: 0,
    reset: None,
};

struct Fpga<F: Future<Output = ()>> {
    host: Host,
    pins: Pins,
    run: Running<F>,
    /// Makes the three above, as they are after a reset.
    fresh: fn() -> (Host, Pins, Running<F>),
    lanes: Lanes,
    /// The test's clock, and the times below by it.
    now: u64,
    /// When the next reset comes.
    reset: Option<u64>,
    /// When the last request came.
    asked: u64,
    /// When the counts began, and the wrong words since.
    began: [u64; 2],
    wrongs: [u32; 2],
    seen: [bool; 2],
    /// When the last wrong word from the other end came.
    broke: [Option<u64>; 2],
    /// When the last clear came.
    cleared: Option<u64>,
    /// Pulses since the start, as `Pins::pulses` has them.
    pulses: [u32; 6],
    state: State,
    ir: u32,
    shift: u32,
    len: u32,
    tms: bool,
    tdi: bool,
    /// The rise after the last fall has been done already, for a read.
    risen: bool,
    out: bool,
}

impl<F: Future<Output = ()>> Fpga<F> {
    /// One rise of TCK. It leaves in `out` what TDO was just before.
    fn rise(&mut self) {
        use State::*;
        let user = self.ir == IR_USER4 && !self.lanes.other_design;
        // Between two scans, or the model's own register would lose its
        // place in one. The design's would too, and the host would see that.
        if self.state == SelectDr && self.reset.is_some_and(|at| at <= self.now)
        {
            self.reset = None;
            (self.host, self.pins, self.run) = (self.fresh)();
            (self.wrongs, self.seen) = ([0; 2], [false; 2]);
        }
        self.host.sel.set(user);
        self.host.capture.set(self.state == CaptureDr);
        self.host.shift.set(self.state == ShiftDr);
        self.host.update.set(self.state == UpdateDr);
        self.host.tdi.set(self.tdi);
        self.play();
        if user && self.state == UpdateDr {
            self.now += self.lanes.scan;
            self.asked = self.now;
        }
        let pins = &self.pins;
        edge(&mut self.run, &mut || pins.count());
        self.out = match self.state {
            ShiftDr if user => self.host.tdo.get() == Bit::One,
            ShiftDr | ShiftIr => self.shift & 1 != 0,
            _ => false,
        };
        match self.state {
            ShiftDr | ShiftIr => {
                self.shift =
                    self.shift >> 1 | u32::from(self.tdi) << (self.len - 1);
            }
            CaptureIr => (self.shift, self.len) = (1, IR_LEN),
            CaptureDr if self.ir == IR_IDCODE => {
                (self.shift, self.len) = (IDCODE, 32);
            }
            CaptureDr if self.ir == IR_CLOCK => {
                let now = u32::try_from(self.now).unwrap();
                (self.shift, self.len) = (now, 32);
            }
            CaptureDr => (self.shift, self.len) = (0, 1),
            UpdateDr if self.ir == IR_CLOCK => {
                self.now += u64::from(self.shift);
            }
            UpdateIr => self.ir = self.shift,
            _ => {}
        }
        self.state = self.state.next(self.tms);
        if self.state == Reset {
            self.ir = IR_IDCODE;
        }
    }

    /// The lanes, one clock of the cable further.
    fn play(&mut self) {
        let taken = self.pins.taken();
        for (all, one) in self.pulses.iter_mut().zip(taken) {
            *all += one;
        }
        self.pins.up.set(self.lanes.up);
        for lane in 0..2 {
            if taken[lane] > 0 {
                self.wrongs[lane] += self.lanes.spoilt[lane];
                if self.lanes.spoilt[lane] > 0 {
                    self.seen[lane] = true;
                    self.broke[lane] = Some(self.now);
                }
            }
            if taken[4 + lane] > 0 {
                self.began[lane] = self.asked + self.lanes.late;
                self.reset = self.lanes.reset.map(|at| self.asked + at);
                self.wrongs[lane] = self.lanes.wrong[lane];
                self.seen[lane] = self.lanes.wrong[lane] > 0;
                self.cleared = Some(self.asked);
            }
            let ms = self.now.saturating_sub(self.began[lane]);
            let blocks = (ms as f64 * self.lanes.rate[lane]) as u64;
            self.pins.blocks[lane].set(U::from(blocks));
            self.pins.wrongs[lane].set(U::from(self.wrongs[lane]));
            let seen = if self.seen[lane] { SEEN } else { 0 };
            let mut state = self.lanes.states[lane] | seen;
            if self.broke[lane].is_some_and(|at| self.now - at < NOT_GOOD) {
                state &= !IS_GOOD;
            }
            let anew = self.lanes.restarts[lane]
                && self.cleared.is_some_and(|at| self.now - at >= 500);
            let starts = 1 + u16::from(anew);
            self.pins.states[lane].set(U::from(state | starts << 8));
        }
    }
}

impl<F: Future<Output = ()>> remote_bitbang::Pins for Fpga<F> {
    fn pins(&mut self, tck: bool, tms: bool, tdi: bool) {
        if tck {
            if !self.risen {
                self.rise();
            }
            self.risen = true;
        } else {
            (self.tms, self.tdi, self.risen) = (tms, tdi, false);
        }
    }

    /// OpenOCD reads before the rise, with TMS and TDI set for it already.
    /// The simulation shows a clock's outputs when it has been run, so the
    /// rise is done here.
    fn tdo(&mut self) -> bool {
        if !self.risen {
            self.rise();
            self.risen = true;
        }
        self.out
    }

    fn reset(&mut self, trst: bool, _srst: bool) {
        if trst {
            (self.state, self.ir) = (State::Reset, IR_IDCODE);
        }
    }
}

/// What a run of the commands left behind.
struct Done {
    ok: bool,
    log: String,
    settings: [u128; 2],
    pulses: [u32; 6],
}

impl Done {
    /// It went well, and said each of these.
    fn good(&self, says: &[&str]) {
        assert!(self.ok, "{}", self.log);
        self.says(says);
    }

    /// It failed, and said each of these.
    fn bad(&self, says: &[&str]) {
        assert!(!self.ok, "{}", self.log);
        self.says(says);
    }

    fn says(&self, says: &[&str]) {
        for line in says {
            assert!(self.log.contains(line), "no `{line}` in\n{}", self.log);
        }
    }
}

/// The commands in OpenOCD, with `lanes` behind the readout.
fn openocd(name: &str, lanes: Lanes, commands: &str) -> Done {
    let var = |name| std::env::var(name).expect("the BUILD file sets it");
    let dir = PathBuf::from(var("TEST_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = format!(
        "gdb_port disabled\n\
         tcl_port disabled\n\
         telnet_port disabled\n\
         adapter driver remote_bitbang\n\
         remote_bitbang host 127.0.0.1\n\
         remote_bitbang port {port}\n\
         transport select jtag\n\
         jtag newtap xc7 tap -irlen {IR_LEN} -expected-id {IDCODE:#010x}\n\
         {CLOCK}\n\
         source {{{}}}\n\
         {commands}\n\
         shutdown\n",
        var("COMMANDS")
    );
    let (host, pins, run) = readout();
    let mut fpga = Fpga {
        host,
        pins,
        run,
        fresh: readout,
        lanes,
        now: 0,
        reset: None,
        asked: 0,
        began: [0; 2],
        wrongs: [0; 2],
        seen: [false; 2],
        broke: [None; 2],
        cleared: None,
        pulses: [0; 6],
        state: State::Reset,
        ir: IR_IDCODE,
        shift: 0,
        len: 1,
        tms: true,
        tdi: false,
        risen: true,
        out: false,
    };
    let limit = Duration::from_secs(60);
    let started = Openocd::start(var("OPENOCD").as_ref(), &script, &dir);
    let started = started.unwrap();
    serve(listener, &mut fpga, limit).unwrap();
    let done = started.finish(limit).unwrap();
    // What the last scan asked for is done some clocks after it.
    for _ in 0..4 {
        fpga.rise();
    }
    Done {
        ok: done.status.expect("it ends by itself").success(),
        log: done.log,
        settings: [fpga.pins.settings(0), fpga.pins.settings(1)],
        pulses: fpga.pulses,
    }
}

#[test]
fn the_status_names_the_cages() {
    let lanes = Lanes {
        states: [GOOD, SILENT],
        ..FINE
    };
    let done = openocd("status", lanes, "sfp_open; sfp_status");
    done.good(&[
        "sfp: the bit error test is there, its PLL is up\n",
        "sfp: SFP1: good\n",
        "sfp: SFP2: the receiver does not run, the line stands still or is \
         not checked, not good, the cage says: no signal\n",
        "sfp: SFP2: pattern 31, invert_tx 0, invert_rx 0, near 0, swing 8, \
         hold 0\n",
        "sfp: the counts were not cleared since the design's last reset\n",
    ]);
    assert_eq!(done.pulses, [0; 6], "it only looks");
    let done = openocd("cleared", FINE, "sfp_open; sfp_clear; sfp_status");
    done.good(&["sfp: the counts were cleared since the design's last reset"]);
}

#[test]
fn another_design_and_a_dead_pll_are_refused() {
    let lanes = Lanes {
        other_design: true,
        ..FINE
    };
    openocd("other", lanes, "sfp_open").bad(&["is the bit error test loaded?"]);
    let lanes = Lanes { up: false, ..FINE };
    openocd("pll", lanes, "sfp_open").bad(&["PLL is not up: BAD"]);
}

#[test]
fn a_setting_goes_to_the_cage_it_names() {
    let commands = "sfp_open; sfp_set both pattern 7 near 1\n\
                    sfp_set 2 swing 12 invert_rx 1; sfp_set 1 hold 1";
    let done = openocd("set", FINE, commands);
    done.good(&["sfp: the settings are 03310621\n"]);
    assert_eq!(done.settings, [0x0621, 0x0331]);
    // Both receivers start anew with each write of the settings.
    assert_eq!(done.pulses, [0, 0, 3, 3, 0, 0]);
    for (name, wrong, says) in [
        ("pattern", "both pattern 9", "7, 15, 23 or 31, not 9"),
        ("swing", "1 swing 16", "swing is 0 to 15, not 16"),
        ("cage", "3 near 1", "a cage is 1, 2 or both, not 3"),
        ("alone", "3", "a cage is 1, 2 or both, not 3"),
        ("glob", "1 pattern ??", "7, 15, 23 or 31, not ??"),
        ("setting", "1 speed 1", "there is no setting speed"),
    ] {
        let done = openocd(name, FINE, &format!("sfp_open; sfp_set {wrong}"));
        done.bad(&[says]);
        assert_eq!(done.settings, [0x0204; 2], "{wrong}");
    }
}

#[test]
fn a_measurement_without_errors() {
    let commands = "sfp_open; sfp_wait 5; sfp_clear; sfp_spoil; sfp_spoilt\n\
                    sfp_measure 1; sfp_restart";
    let done = openocd("measure", FINE, commands);
    done.good(&[
        "sfp: both lanes are good\n",
        "sfp: SFP1 saw the wrong word, as 2: ok\n",
        "sfp: SFP2 saw the wrong word, as 3: ok\n",
        " bits, 0 words with an error, so under ",
    ]);
    assert_eq!(done.log.matches(" a bit: ok\n").count(), 2, "{}", done.log);
    assert_eq!(done.pulses, [1, 1, 1, 1, 3, 3]);
}

/// A passive cable may leave the pin open, and the loopback has no cable.
#[test]
fn a_cage_without_a_signal_fails_nothing() {
    let lanes = Lanes {
        states: [GOOD | LOSS; 2],
        ..FINE
    };
    let commands = "sfp_open; sfp_wait 5; sfp_measure 1; sfp_status";
    let done = openocd("cage", lanes, commands);
    done.good(&[
        "sfp: both lanes are good\n",
        "sfp: SFP1: good, the cage says: no signal\n",
        "sfp: SFP2: good, the cage says: no signal\n",
    ]);
    assert_eq!(done.log.matches(" a bit: ok\n").count(), 2, "{}", done.log);
}

/// What the loopback shows is not said of the cable.
#[test]
fn a_measurement_in_the_loopback_says_so() {
    let commands = "sfp_open; sfp_set 1 near 1; sfp_measure 1";
    openocd("near", FINE, commands)
        .good(&["sfp: SFP1 in the loopback, not the cable: ", "sfp: SFP2: "]);
}

#[test]
fn a_measurement_of_no_time_is_refused() {
    let done = openocd("none", FINE, "sfp_open; sfp_measure 0");
    done.bad(&["a measurement takes a second or more, not 0"]);
}

/// Nothing that is wrong with one lane may pass for a good measurement.
#[test]
fn a_measurement_fails_for_each_reason() {
    let states = [GOOD, SILENT];
    let still = [GOOD | STILL, GOOD];
    for (name, lanes, says, others) in [
        (
            "silent",
            Lanes { states, ..FINE },
            "SFP2: the receiver does not run, ",
            0,
        ),
        (
            "still",
            Lanes {
                states: still,
                ..FINE
            },
            "SFP1: the line stands still or is not checked: BAD",
            0,
        ),
        (
            "wrong",
            Lanes {
                wrong: [0, 1],
                ..FINE
            },
            "1 words with an error: there were errors: BAD",
            1,
        ),
        (
            "restarted",
            Lanes {
                restarts: [true, false],
                ..FINE
            },
            "the receiver started anew: BAD",
            1,
        ),
        (
            "slow",
            Lanes {
                rate: [3906.25, 3500.0],
                ..FINE
            },
            "not what the time makes at 5 Gb/s: BAD",
            1,
        ),
        (
            "fast",
            Lanes {
                rate: [4300.0, 3906.25],
                ..FINE
            },
            "not what the time makes at 5 Gb/s: BAD",
            1,
        ),
        (
            "stopped",
            Lanes {
                rate: [0.0, 3906.25],
                ..FINE
            },
            "not what the time makes at 5 Gb/s: BAD",
            1,
        ),
        // A clear that comes to both lanes when half of the time is over.
        (
            "late",
            Lanes { late: 500, ..FINE },
            "not what the time makes at 5 Gb/s: BAD",
            0,
        ),
        (
            "reset",
            Lanes {
                reset: Some(500),
                ..FINE
            },
            "the design was reset, and its settings are the defaults again: \
             BAD",
            0,
        ),
    ] {
        let done = openocd(name, lanes, "sfp_open; sfp_measure 1");
        done.bad(&[says]);
        // Where one lane is at fault, the other one is good.
        let good = done.log.matches(" a bit: ok\n").count();
        assert_eq!(good, others, "{name}: {}", done.log);
    }
}

/// A reset right after the clear is told at once, and not at the end.
#[test]
fn a_reset_at_the_clear_ends_the_measurement() {
    let lanes = Lanes {
        reset: Some(0),
        ..FINE
    };
    let done = openocd("gone", lanes, "sfp_open; sfp_measure 1");
    done.bad(&["no mark of the clear: the design was reset just now"]);
    assert!(!done.log.contains(" bits, "), "{}", done.log);
}

/// A lane that is not good at the clear does not keep a break in `seen`, and
/// 134 ms later it looks as if nothing had been. So it is told at once.
#[test]
fn a_lane_that_breaks_just_before_the_clear() {
    let commands = "sfp_open\n\
                    rename sfp_clear clear_now\n\
                    proc sfp_clear {} { sfp_write 3 3; clear_now }\n\
                    sfp_measure 1";
    let done = openocd("broken", FINE, commands);
    done.bad(&["sfp: SFP1 just after the clear: not good: BAD"]);
    assert!(!done.log.contains(" bits, "), "{}", done.log);
    // On a slow host it is good again when it is read.
    let done = openocd("broken_slow", Lanes { scan: 30, ..FINE }, commands);
    done.bad(&["sfp: SFP1 was read too long after the clear, 820312 blocks"]);
    assert!(!done.log.contains(" bits, "), "{}", done.log);
}

/// A lane gets good in 2^19 blocks, a little more than 134 ms. The host asks
/// for the blocks of SFP1 7 scans after the clear, and of SFP2 13 scans.
#[test]
fn a_host_that_is_too_slow_after_the_clear_is_refused() {
    let commands = "sfp_open; sfp_measure 1";
    let done = openocd("in_time", Lanes { scan: 10, ..FINE }, commands);
    done.good(&[]);
    assert_eq!(done.log.matches(" a bit: ok\n").count(), 2, "{}", done.log);
    let done = openocd("too_late", Lanes { scan: 11, ..FINE }, commands);
    done.bad(&["sfp: SFP2 was read too long after the clear, 558593 blocks"]);
    assert!(!done.log.contains(" bits, "), "{}", done.log);
}

/// The settings that count are those after the clear. The ones before it may
/// be of before a reset.
#[test]
fn a_measurement_speaks_of_the_settings_it_ran_with() {
    let commands = "sfp_open\n\
                    rename sfp_clear clear_now\n\
                    proc sfp_clear {} { sfp_write 2 0x02040224; clear_now }\n\
                    sfp_measure 1";
    openocd("settings", FINE, commands)
        .good(&["sfp: SFP1 in the loopback, not the cable: ", "sfp: SFP2: "]);
}

/// A checker that sees no error when one was made can't vouch for none.
#[test]
fn a_wrong_word_that_nobody_saw() {
    for (name, spoilt, says) in [
        ("neither", [0, 0], "SFP1 counts 0 words"),
        ("second", [2, 0], "SFP2 counts 0 words"),
        // As many as one block has in which the line stood still.
        ("many", [64, 2], "SFP1 counts 64 words"),
    ] {
        let lanes = Lanes { spoilt, ..FINE };
        let commands = "sfp_open; sfp_clear; sfp_spoil; sfp_spoilt";
        openocd(name, lanes, commands).bad(&[says]);
    }
}

/// The wrong word itself keeps a lane from being good for a while, and its
/// clear comes after that.
#[test]
fn a_wrong_word_is_cleared_when_the_lanes_are_good_again() {
    let spoilt = "sfp_open; sfp_clear; sfp_spoil; sfp_spoilt";
    openocd("again", FINE, &format!("{spoilt}; sfp_status")).good(&[
        "sfp: SFP1 saw the wrong word, as 2: ok\n",
        "sfp: SFP1: good\n",
        "sfp: SFP2: good\n",
    ]);
    for (name, state, says) in [
        ("never", GOOD & !IS_GOOD, "after 1 s, SFP2: not good: BAD"),
        (
            "dead",
            GOOD | STILL,
            "SFP2 stands still or is not checked: BAD",
        ),
    ] {
        let lanes = Lanes {
            states: [GOOD, state],
            ..FINE
        };
        openocd(name, lanes, spoilt).bad(&[says]);
    }
}

/// The clear at the end of `sfp_spoilt` would hide a reset before it.
#[test]
fn a_reset_before_the_wrong_word_is_told() {
    let lanes = Lanes {
        reset: Some(300),
        ..FINE
    };
    // One after the wrong word leaves nothing to count. Of one before it
    // only the mark tells.
    for (name, commands, says) in [
        (
            "unmarked",
            "sfp_open; sfp_clear; sleep 400; sfp_spoil; sfp_spoilt",
            "no sfp_clear since the design's last reset",
        ),
        (
            "uncounted",
            "sfp_open; sfp_clear; sfp_spoil; sleep 400; sfp_spoilt",
            "SFP1 counts 0 words with an error",
        ),
    ] {
        openocd(name, lanes, commands).bad(&[says]);
    }
}
