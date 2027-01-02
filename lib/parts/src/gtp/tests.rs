// SPDX-License-Identifier: Apache-2.0
//! The units around a model of two transceivers and their PLL. The model is
//! written from the guide, UG482 (v1.9), and says no more than it does: the
//! tests show that the units do what the guide asks, and not that the
//! silicon does.
use super::*;
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use txhdl::comp::{
    now, rising, set_reset, settle, signal, DefaultClock, Running, Tick,
};

/// The board's clock of the resets.
type Board = DefaultClock;

/// Times for the simulation, in the order of the real ones.
const SHORT_LOCK: usize = 200;
const SHORT_RECOVERY: usize = 50;
const SHORT_LATEST: usize = 400;

/// Clocks the model's PLL takes to lock.
const LOCKING: u32 = 60;
/// Clocks an access to a register takes (p. 69).
const ACCESS: u32 = 5;
/// Clocks between a circuit's clocks being good and its "done".
const DONE: u32 = 10;
/// Clocks `RXPMARESETDONE` is low after a reset, at least: 0.66 us (p. 55).
const PMA_LOW: u32 = 83;
/// Clocks that a lock which is lost needs to get through the units.
const NEWS: u32 = 6;
/// The register before the start, with ten bits a character.
const WIDTH: u16 = 0x5a35 | WIDTH_BIT as u16;

/// Many more clocks than all the resets need one after the other.
const LONG: usize = 3_000;

/// A small random source with a fixed seed, xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 8) % n
    }
}

/// What the units say to one lane.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Told {
    tx_reset: bool,
    tx_ready: bool,
    tx_runs: bool,
    gate: bool,
    reset: bool,
    ready: bool,
    runs: bool,
    restart: bool,
    late: bool,
    enable: bool,
    write: bool,
    written: u16,
}

/// What the units say in a clock.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Seen {
    down: bool,
    reset: bool,
    up: bool,
    lanes: [Told; 2],
}

/// What a lane and its host say to the units.
#[derive(Clone, Copy, Default)]
struct Given {
    tx_ask: bool,
    tx_done: bool,
    ask: bool,
    pma: bool,
    done: bool,
    turn: bool,
    answered: bool,
    read: u16,
}

/// One lane of the transceivers, with the line that comes in on it.
struct Lane {
    /// The guide has `RXPMARESETDONE` fall with the reset (p. 53), and it
    /// has us wait for the fall after it (p. 55). `None` is the first, and
    /// a number the second, that many clocks after.
    falls_after: Option<u32>,
    /// Clocks that it is low.
    low: u32,
    /// The line's clock runs.
    clock: bool,
    /// Clocks between two changes of the line's bit.
    every: u32,
    /// The transmitter's reset ends.
    sends: bool,
    /// The line's bit changes with every clock while nobody listens.
    noise: bool,
    /// Clocks an access to the register takes.
    takes: u32,
    /// The register's port answers.
    answers: bool,
    /// The receiver's reset ends.
    hears: bool,

    register: u16,
    /// The clocks an access still takes, and what it writes.
    access: Option<(u32, Option<u16>)>,
    /// Clocks until the signal falls, once the reset is over.
    fall_in: Option<u32>,
    /// Clocks until it rises, once it is low.
    rise_in: u32,
    /// The bit was not back when it rose.
    late: bool,
    done_in: u32,
    tx_done_in: u32,
    turn_in: u32,
    /// Changes of the line's bit since the receiver runs.
    turns: u32,
    /// There was one. Unlike the count, no test takes it back.
    turned: bool,
    /// Accesses to the register, the ones without an answer too.
    accesses: u32,
    /// How often the link was told to restart.
    restarts: u32,
    /// How often each side was reset.
    resets: u32,
    tx_resets: u32,
    /// Clocks that the gate has been closed, or open; that the receiver's
    /// clock has been good; and that each side's reset has been what it is.
    closed: u32,
    open: u32,
    good: u32,
    same: u32,
    tx_same: u32,

    told: Told,
    given: Given,
}

impl Lane {
    fn new(falls_after: Option<u32>) -> Self {
        Lane {
            falls_after,
            low: PMA_LOW,
            clock: true,
            every: 30,
            sends: true,
            noise: false,
            takes: ACCESS,
            answers: true,
            hears: true,
            register: WIDTH,
            access: None,
            fall_in: None,
            rise_in: PMA_LOW,
            late: false,
            done_in: DONE,
            tx_done_in: DONE,
            turn_in: 0,
            turns: 0,
            turned: false,
            accesses: 0,
            restarts: 0,
            resets: 0,
            tx_resets: 0,
            closed: 0,
            open: 0,
            good: 0,
            same: 0,
            tx_same: 0,
            told: Told::default(),
            given: Given::default(),
        }
    }

    /// What the guide asks of the units, for what they say now. `unlocked`
    /// counts the clocks since the PLL was locked, and `excused` is true
    /// where the logic itself was reset.
    fn check(&self, told: &Told, unlocked: u32, excused: bool) {
        let was = &self.told;
        if told.reset && !was.reset {
            assert!(self.closed >= HOLD, "reset under an open gate");
        }
        if was.reset && !told.reset && !excused {
            assert!(unlocked < NEWS, "receiver let go without a lock");
            assert!(self.same >= HOLD, "a short reset");
            assert!(self.access.is_none(), "let go during a write");
            assert_eq!(self.register & WIDTH_BIT as u16, 0, "bit is high");
        }
        if told.gate {
            assert!(!told.reset, "gate open in reset");
            assert!(self.good >= SHORT_RECOVERY as u32, "gate opened early");
            assert!(unlocked < NEWS, "gate open without a lock");
        }
        if told.ready {
            assert!(told.gate, "ready without a clock");
            assert!(self.open >= HOLD, "ready with the first clocks");
        }
        if told.enable {
            assert!(self.access.is_none(), "two accesses at once");
            assert!(!was.enable, "an access of two clocks");
        }
        assert!(told.enable || !told.write, "a write without an access");
        if told.restart {
            assert!(self.turned, "a restart before the line is in order");
        }
        if was.tx_reset && !told.tx_reset && !excused {
            assert!(unlocked < NEWS, "transmitter let go without a lock");
            assert!(self.tx_same >= HOLD, "a short reset");
        }
        assert!(!(told.tx_reset && told.tx_ready), "ready in reset");
        assert!(!told.late || self.low < PMA_LOW, "the bit was late");
        if told.tx_ready && !was.tx_ready {
            assert!(!told.tx_reset && self.tx_same >= HOLD, "ready early");
        }
        assert_eq!(self.register | WIDTH_BIT as u16, WIDTH, "other bits");
    }

    fn step(&mut self, told: Told, locked: bool) {
        self.resets += u32::from(told.reset && !self.told.reset);
        self.tx_resets += u32::from(told.tx_reset && !self.told.tx_reset);
        self.restarts += u32::from(told.restart);
        self.closed = if told.gate { 0 } else { self.closed + 1 };
        self.open = if told.gate { self.open + 1 } else { 0 };
        self.same = if told.reset == self.told.reset {
            self.same + 1
        } else {
            1
        };
        self.tx_same = if told.tx_reset == self.told.tx_reset {
            self.tx_same + 1
        } else {
            1
        };
        self.told = told;
        // The transmitter.
        if told.tx_reset || !told.tx_ready || !self.sends || !locked {
            self.given.tx_done = false;
            self.tx_done_in = DONE;
        } else if self.tx_done_in > 0 {
            self.tx_done_in -= 1;
        } else {
            self.given.tx_done = true;
        }
        // The receiver's own reset, which goes on while the PLL is locked.
        // It is before the access, so that a rise in the same clock as the
        // answer is late.
        if told.reset {
            if self.falls_after.is_none() {
                self.given.pma = false;
            }
            self.fall_in = self.falls_after;
            self.rise_in = self.low;
        } else if locked && self.given.pma {
            if let Some(left) = self.fall_in {
                self.fall_in = left.checked_sub(1);
                self.given.pma = left > 0;
            }
        } else if locked {
            self.rise_in = self.rise_in.saturating_sub(1);
            if self.rise_in == 0 {
                self.given.pma = true;
                self.fall_in = None;
                self.late = self.register & WIDTH_BIT as u16 == 0;
            }
        }
        self.good = if self.given.pma && !told.reset {
            self.good + 1
        } else {
            0
        };
        // Behind the gate. Without its clock nothing changes there.
        if told.gate && self.clock {
            let good = told.ready && self.given.pma && !self.late;
            if told.reset || !good || !self.hears {
                self.given.done = false;
                self.done_in = DONE;
            } else if self.done_in > 0 {
                self.done_in -= 1;
            } else {
                self.given.done = true;
            }
            if !told.runs {
                self.turn_in = self.every;
            } else if self.turn_in > 1 {
                self.turn_in -= 1;
            } else {
                self.turn_in = self.every;
                self.given.turn = !self.given.turn;
                self.turns += 1;
                self.turned = true;
            }
        }
        if !told.runs {
            self.turns = 0;
            self.turned = false;
            self.given.turn ^= self.noise;
        }
        // The register behind its port.
        self.given.answered = false;
        self.accesses += u32::from(told.enable);
        if told.enable && self.answers {
            let write = told.write.then_some(told.written);
            self.access = Some((self.takes, write));
        }
        if let Some((left, write)) = self.access {
            self.access = (left > 1).then_some((left - 1, write));
            if left == 1 {
                self.register = write.unwrap_or(self.register);
                self.given.read = self.register;
                self.given.answered = true;
            }
        }
    }
}

/// The units of a pair of lanes and the transceivers they reset.
struct World {
    run: Running<Pin<Box<dyn Future<Output = ()>>>>,
    /// Sets the clock generator's lock and the PLL's, and what the lanes say.
    set: Box<dyn Fn(bool, bool, [Given; 2])>,
    get: Box<dyn Fn() -> Seen>,
    steady: bool,
    locked: bool,
    /// Clocks until the PLL is locked, once it may.
    lock_in: Option<u32>,
    /// Resets of the PLL after which it does not lock.
    refused: u32,
    /// Clocks since the PLL was locked.
    unlocked: u32,
    /// The clock generator's lock in the two clocks before. The unit hears
    /// of it that much later, through two flip-flops.
    heard: [bool; 2],
    /// Clocks that the PLL has been powered down with a steady clock, as
    /// far as the unit has heard.
    asleep: u32,
    /// Clocks that the PLL has been in reset.
    held: u32,
    /// Resets of the PLL.
    resets: u32,
    /// Clocks in which the logic's reset may show.
    excused: u32,
    lanes: [Lane; 2],
    seen: Seen,
}

/// The units of one lane, joined, and the ends that the model holds.
type LaneEnds = (
    Pin<Box<dyn Future<Output = ()>>>,
    Box<dyn Fn(Given)>,
    Box<dyn Fn() -> Told>,
);

/// Builds [`LaneEnds`] on the PLL's `down` and `up`. `LATEST` is the
/// receiver's.
fn lane<const LATEST: usize>(
    down: In<Bit, Board>,
    up: In<Bit, Board>,
) -> LaneEnds {
    let (tx_ask, tx_ask_in) = signal::<Bit, Board>();
    let (tx_done, tx_done_in) = signal::<Bit, Board>();
    let (ask, ask_in) = signal::<Bit, Board>();
    let (pma, pma_in) = signal::<Bit, Board>();
    let (done, done_in) = signal::<Bit, Board>();
    let (turn, turn_in) = signal::<Bit, Board>();
    let (answered, answered_in) = signal::<Bit, Board>();
    let (read, read_in) = signal::<U<16>, Board>();
    let (tx_reset, tx_reset_in) = signal::<Bit, Board>();
    let (tx_ready, tx_ready_in) = signal::<Bit, Board>();
    let (tx_runs, tx_runs_in) = signal::<Bit, Board>();
    let (gate, gate_in) = signal::<Bit, Board>();
    let (reset, reset_in) = signal::<Bit, Board>();
    let (ready, ready_in) = signal::<Bit, Board>();
    let (runs, runs_in) = signal::<Bit, Board>();
    let (restart, restart_in) = signal::<Bit, Board>();
    let (late, late_in) = signal::<Bit, Board>();
    let (enable, enable_in) = signal::<Bit, Board>();
    let (write, write_in) = signal::<Bit, Board>();
    let (written, written_in) = signal::<U<16>, Board>();
    let units = async move {
        let mut tx =
            <TxReset![LATEST = SHORT_LATEST, Domain = Board]>::default();
        let mut rx = <RxReset![
            RECOVERY = SHORT_RECOVERY,
            LATEST = LATEST,
            Domain = Board
        ]>::default();
        join!(
            tx.run(
                (down.clone(), up.clone(), tx_ask_in, tx_done_in),
                (tx_reset, tx_ready, tx_runs),
            ),
            rx.run(
                (
                    down,
                    up,
                    ask_in,
                    pma_in,
                    done_in,
                    turn_in,
                    answered_in,
                    read_in,
                ),
                (
                    gate, reset, ready, runs, restart, late, enable, write,
                    written,
                ),
            ),
        )
        .await;
    };
    let set = move |given: Given| {
        tx_ask.set(given.tx_ask);
        tx_done.set(given.tx_done);
        ask.set(given.ask);
        pma.set(given.pma);
        done.set(given.done);
        turn.set(given.turn);
        answered.set(given.answered);
        read.set(U::from(given.read));
    };
    let get = move || Told {
        tx_reset: tx_reset_in.get().to_bool(),
        tx_ready: tx_ready_in.get().to_bool(),
        tx_runs: tx_runs_in.get().to_bool(),
        gate: gate_in.get().to_bool(),
        reset: reset_in.get().to_bool(),
        ready: ready_in.get().to_bool(),
        runs: runs_in.get().to_bool(),
        restart: restart_in.get().to_bool(),
        late: late_in.get().to_bool(),
        enable: enable_in.get().to_bool(),
        write: write_in.get().to_bool(),
        written: written_in.get().raw() as u16,
    };
    (Box::pin(units), Box::new(set), Box::new(get))
}

impl World {
    /// The first lane's signal falls with the reset, and the second's some
    /// clocks after it.
    fn new() -> Self {
        while !Board::rising_at(now()) {
            settle();
        }
        let (steady, steady_in) = signal::<Bit, Board>();
        let (lock, lock_in) = signal::<Bit, Board>();
        let (down, down_in) = signal::<Bit, Board>();
        let (reset, reset_in) = signal::<Bit, Board>();
        let (up, up_in) = signal::<Bit, Board>();
        let (units0, set0, get0) =
            lane::<SHORT_LATEST>(down_in.clone(), up_in.clone());
        let (units1, set1, get1) =
            lane::<SHORT_LATEST>(down_in.clone(), up_in.clone());
        World {
            run: Running::new(Box::pin(async move {
                let mut pll =
                    <PllReset![LOCK = SHORT_LOCK, Domain = Board]>::default();
                join!(
                    pll.run((steady_in, lock_in), (down, reset, up)),
                    units0,
                    units1,
                )
                .await;
            })),
            set: Box::new(move |is_steady, locked, [given0, given1]| {
                steady.set(is_steady);
                lock.set(locked);
                set0(given0);
                set1(given1);
            }),
            get: Box::new(move || Seen {
                down: down_in.get().to_bool(),
                reset: reset_in.get().to_bool(),
                up: up_in.get().to_bool(),
                lanes: [get0(), get1()],
            }),
            steady: true,
            heard: [true; 2],
            locked: false,
            lock_in: None,
            refused: 0,
            unlocked: NEWS,
            asleep: 0,
            held: 0,
            resets: 0,
            excused: 0,
            lanes: [Lane::new(None), Lane::new(Some(4))],
            seen: Seen::default(),
        }
    }

    /// The same, when all of it works.
    fn working() -> Self {
        let mut world = World::new();
        world.until("the start", World::works);
        world
    }

    /// A clock of the board.
    fn step(&mut self) {
        let given = [self.lanes[0].given, self.lanes[1].given];
        (self.set)(self.steady, self.locked, given);
        self.run.cycle();
        let seen = (self.get)();
        let was = self.seen;
        // The PLL. Its reset and its power down take the lock at once.
        if seen.reset && !was.reset {
            assert!(self.asleep >= AWAKE || !was.down, "woken early");
            self.resets += 1;
        }
        if was.reset && !seen.reset && !seen.down {
            assert!(self.held >= HOLD, "a short reset of the PLL");
        }
        self.held = if seen.reset { self.held + 1 } else { 0 };
        let [before, steady] = self.heard;
        self.heard = [self.steady, before];
        self.asleep = if seen.down && steady {
            self.asleep + 1
        } else {
            0
        };
        if seen.down || seen.reset {
            self.locked = false;
            self.lock_in = (self.resets > self.refused).then_some(LOCKING);
        } else if let Some(left) = self.lock_in {
            self.lock_in = left.checked_sub(1);
            self.locked = left == 0;
        }
        self.unlocked = if self.locked { 0 } else { self.unlocked + 1 };
        for (lane, told) in self.lanes.iter_mut().zip(seen.lanes) {
            let begins = (told.reset && !lane.told.reset)
                || (told.tx_reset && !lane.told.tx_reset);
            // A unit hears of the power down one clock after it decided. So
            // the two may begin together, and then the reset outlasts it.
            assert!(!(begins && was.down), "a reset too early");
            lane.check(&told, self.unlocked, self.excused > 0);
            lane.step(told, self.locked);
            lane.given.ask = false;
            lane.given.tx_ask = false;
        }
        self.excused = self.excused.saturating_sub(1);
        self.seen = seen;
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
        }
    }

    /// Runs until `what` is true.
    fn until(&mut self, name: &str, what: impl Fn(&World) -> bool) {
        for _ in 0..LONG {
            if what(self) {
                return;
            }
            self.step();
        }
        panic!("{name} never came: {:?}", self.seen);
    }

    /// Both lanes run in both ways, with the line in order for some time,
    /// and the register is as it was.
    fn works(&self) -> bool {
        self.seen.up
            && self.lanes.iter().all(|lane| {
                lane.told.tx_runs
                    && lane.told.runs
                    && lane.turns >= 2
                    && lane.register == WIDTH
            })
    }

    /// The PLL loses its lock, and has it again only after a reset.
    fn lose(&mut self) {
        self.locked = false;
        self.lock_in = None;
        self.renew();
    }

    /// The logic is reset for one clock.
    fn reset_logic(&mut self) {
        set_reset(true);
        self.excused = 2;
        self.step();
        set_reset(false);
        self.renew();
    }

    /// [`World::works`] is to look at what comes from here on.
    fn renew(&mut self) {
        for lane in &mut self.lanes {
            lane.turns = 0;
        }
    }

    fn restarts(&self) -> [u32; 2] {
        [self.lanes[0].restarts, self.lanes[1].restarts]
    }
}

/// Clocks from an `ask` until the receiver runs, and some more.
fn length_of_a_pass() -> usize {
    let mut world = World::working();
    world.lanes[0].given.ask = true;
    world.steps(5);
    assert!(!world.seen.lanes[0].runs);
    let mut clocks = 5;
    while !world.seen.lanes[0].runs {
        world.step();
        clocks += 1;
        assert!(clocks < LONG);
    }
    clocks + 5
}

/// Nothing comes before its turn. How long each waits is checked with every
/// clock of every test here, in `World::step` and `Lane::check`.
#[test]
fn the_start_is_in_order() {
    type Step = (&'static str, fn(&World) -> bool);
    let receiver: [Step; 12] = [
        ("the PLL's power", |w| w.seen.reset),
        ("the reset", |w| w.lanes[0].told.reset),
        ("the write", |w| w.lanes[0].register != WIDTH),
        ("the lock", |w| w.seen.up),
        ("the release", |w| !w.lanes[0].told.reset),
        ("the write back", |w| w.lanes[0].register == WIDTH),
        ("the end of the reset", |w| w.lanes[0].given.pma),
        ("the clock", |w| w.lanes[0].told.gate),
        ("the word that it is good", |w| w.lanes[0].told.ready),
        ("the receiver's answer", |w| w.lanes[0].given.done),
        ("the line", |w| w.lanes[0].told.runs),
        ("its order", |w| w.lanes[0].turns > 0),
    ];
    let transmitter: [Step; 6] = [
        ("the reset", |w| w.lanes[0].told.tx_reset),
        ("the lock", |w| w.seen.up),
        ("the release", |w| !w.lanes[0].told.tx_reset),
        ("the word that the clock is good", |w| {
            w.lanes[0].told.tx_ready
        }),
        ("the transmitter's answer", |w| w.lanes[0].given.tx_done),
        ("the line", |w| w.lanes[0].told.tx_runs),
    ];
    for steps in [&receiver[..], &transmitter[..]] {
        let mut world = World::new();
        world.step();
        assert!(world.seen.down);
        for (name, what) in steps {
            // A release is not early before there was a reset.
            assert!(!what(&world), "{name} came early");
            world.until(name, what);
        }
        world.until("the rest", World::works);
        assert_eq!(world.resets, 1);
        assert_eq!(world.restarts(), [0, 0]);
    }
}

/// The signal may fall with the reset or any time after it.
#[test]
fn both_readings_of_the_fall() {
    let mut world = World::working();
    for after in (0..50).map(Some).chain([None]) {
        world.lanes[0].falls_after = after;
        world.lanes[0].given.ask = true;
        world.renew();
        world.until("the receiver", World::works);
        assert!(!world.seen.lanes[0].late);
    }
    assert_eq!(world.lanes[0].resets, 52);
}

/// The PLL loses its lock at each clock of a receiver's reset, and so while
/// the bit is low, too. The other receiver runs then.
#[test]
fn a_lock_lost_at_each_clock() {
    let length = length_of_a_pass();
    let mut world = World::working();
    let mut low = 0;
    for at in 0..length {
        let before = world.restarts();
        world.lanes[0].given.ask = true;
        world.steps(at);
        low += u32::from(world.lanes[0].register != WIDTH);
        world.lose();
        world.until("the lanes", World::works);
        assert_eq!(world.restarts(), before.map(|n| n + 1), "at {at}");
    }
    assert!(low > 0);
}

/// The same with a reset of the logic, which knows nothing after it.
#[test]
fn a_reset_of_the_logic_at_each_clock() {
    let length = length_of_a_pass();
    let mut world = World::working();
    let mut low = 0;
    for at in 0..length {
        world.lanes[0].given.ask = true;
        world.steps(at);
        low += u32::from(world.lanes[0].register != WIDTH);
        world.reset_logic();
        world.until("the lanes", World::works);
        assert_eq!(world.restarts(), [0, 0], "at {at}");
    }
    assert!(low > 0);
}

/// A PLL that does not lock is reset again.
#[test]
fn a_lock_that_does_not_come() {
    let mut world = World::new();
    world.refused = 3;
    world.until("the lanes", World::works);
    assert_eq!(world.resets, 4);
    assert_eq!(world.lanes[0].tx_resets, 1);
}

/// The clock generator loses its lock: all from the start.
#[test]
fn a_clock_that_is_not_steady() {
    let mut world = World::working();
    world.steady = false;
    world.renew();
    world.until("the PLL's end", |w| w.seen.down);
    world.steps(3 * AWAKE as usize);
    assert!(world.seen.down);
    world.steady = true;
    world.until("the lanes", World::works);
    assert_eq!(world.resets, 2);
    assert_eq!(world.restarts(), [1, 1]);
}

/// A reset of one side of a lane is seen nowhere else.
#[test]
fn one_side_alone() {
    let mut world = World::working();
    let others = |seen: Seen, receiver: bool| {
        let mut seen = seen;
        let lane = &mut seen.lanes[0];
        *lane = if receiver {
            Told {
                tx_reset: lane.tx_reset,
                tx_ready: lane.tx_ready,
                tx_runs: lane.tx_runs,
                ..Told::default()
            }
        } else {
            Told {
                tx_reset: false,
                tx_ready: false,
                tx_runs: false,
                ..*lane
            }
        };
        seen
    };
    for receiver in [true, false] {
        let before = others(world.seen, receiver);
        let given = &mut world.lanes[0].given;
        given.ask = receiver;
        given.tx_ask = !receiver;
        world.renew();
        let mut clocks = 0;
        while !world.works() {
            world.step();
            assert_eq!(others(world.seen, receiver), before);
            clocks += 1;
            assert!(clocks < LONG);
        }
        assert_eq!(world.lanes[0].resets, 2);
        assert_eq!(world.lanes[0].tx_resets, 2 - u32::from(receiver));
    }
    assert_eq!(world.lanes[1].resets, 1);
    assert_eq!(world.lanes[1].tx_resets, 1);
    assert_eq!(world.restarts(), [0, 0]);
}

/// A line's clock that stands still leaves every level as it is, and so
/// `RXRESETDONE` high through the next reset.
#[test]
fn a_line_that_stands_still() {
    let mut world = World::working();
    world.lanes[0].clock = false;
    world.steps(SHORT_LATEST - 40);
    assert!(world.seen.lanes[0].runs);
    world.until("the watchdog", |w| w.seen.lanes[0].reset);
    // Again and again, as long as the clock stands still.
    for _ in 0..LONG {
        world.step();
        assert!(world.lanes[0].given.done && !world.seen.lanes[0].runs);
    }
    assert!(world.lanes[0].resets > 3);
    world.lanes[0].clock = true;
    world.until("the line", World::works);
    assert_eq!(world.lanes[1].resets, 1);
    assert_eq!(world.restarts(), [0, 0]);
}

/// Changes of the line's bit count only while the receiver runs: they
/// neither hold the watchdog nor tell the link to restart. One from just
/// before it runs, which is still on its way through the flip-flops, does
/// not count either.
#[test]
fn a_bit_that_turns_while_nobody_listens() {
    let mut world = World::working();
    world.lanes[0].noise = true;
    world.lanes[0].clock = false;
    world.steps(LONG);
    assert!(world.lanes[0].resets > 3);
    world.lose();
    world.steps(LONG);
    assert_eq!(world.lanes[0].restarts, 0);
    world.lanes[0].clock = true;
    world.until("the line", World::works);
    assert_eq!(world.restarts(), [1, 1]);
}

/// A good line with rare changes is left alone, up to the limit.
#[test]
fn a_line_with_long_frames() {
    let cases = [(SHORT_LATEST - 1, false), (SHORT_LATEST + 1, true)];
    for (every, again) in cases {
        let mut world = World::working();
        world.lanes[0].every = every as u32;
        // The change that is under way comes with the old time.
        world.steps(3 * SHORT_LATEST);
        assert_eq!(world.lanes[0].resets > 1, again, "every {every}");
    }
}

/// A transmitter that does not answer is reset again.
#[test]
fn a_transmitter_that_does_not_answer() {
    let mut world = World::working();
    world.lanes[0].sends = false;
    world.steps(5 * SHORT_LATEST);
    assert!(world.lanes[0].tx_resets > 3);
    assert!(!world.seen.lanes[0].tx_runs);
    world.lanes[0].sends = true;
    world.until("the transmitter", World::works);
    assert_eq!(world.lanes[0].resets, 1);
    assert_eq!(world.lanes[1].tx_resets, 1);
}

/// The other lane heard nothing of the trouble, and no link was restarted.
fn first_lane_alone(world: &World) {
    assert_eq!(world.lanes[1].resets, 1);
    assert_eq!(world.restarts(), [0, 0]);
}

/// An access to the register whose answer never comes: the first of the
/// three, the second or the third. The unit tries again with a closed gate.
#[test]
fn a_register_that_does_not_answer() {
    for good in 0..3 {
        let mut world = World::working();
        let last = world.lanes[0].accesses + good + 1;
        world.lanes[0].given.ask = true;
        world.until("the access", |w| w.lanes[0].accesses == last);
        world.lanes[0].access = None;
        world.lanes[0].answers = false;
        world.steps(5 * SHORT_LATEST);
        assert!(world.lanes[0].accesses > last + 3);
        assert!(!world.seen.lanes[0].gate);
        world.lanes[0].answers = true;
        world.renew();
        world.until("the receiver", World::works);
        first_lane_alone(&world);
    }
}

/// A second request at each clock of the pass that the first one began,
/// with accesses that take longer than the unit waits before its reset. The
/// new pass begins none before the old one's answer.
#[test]
fn a_slow_access_that_is_cut_off() {
    let length = length_of_a_pass();
    for takes in [HOLD + 1, 40] {
        let mut world = World::working();
        world.lanes[0].takes = takes;
        let mut cut = 0;
        for at in 0..length + 3 * takes as usize {
            world.lanes[0].given.ask = true;
            world.steps(at);
            let access = world.lanes[0].access;
            cut += u32::from(access.is_some_and(|(left, _)| left > HOLD));
            world.lanes[0].given.ask = true;
            world.step();
            world.renew();
            world.until("the receiver", World::works);
            assert!(!world.seen.lanes[0].late);
        }
        assert!(cut > 0 || takes < 40);
        first_lane_alone(&world);
    }
}

/// `RXPMARESETDONE` does not fall after the reset, or does not rise again.
#[test]
fn an_end_of_the_reset_that_does_not_come() {
    let never = u32::MAX;
    let cases = [(Some(never), PMA_LOW), (None, never), (Some(4), never)];
    for (falls_after, low) in cases {
        let mut world = World::working();
        world.lanes[0].falls_after = falls_after;
        world.lanes[0].low = low;
        world.lanes[0].given.ask = true;
        world.steps(6 * SHORT_LATEST);
        assert!(world.lanes[0].resets > 3);
        assert!(!world.seen.lanes[0].gate && !world.seen.lanes[0].late);
        world.lanes[0].falls_after = None;
        world.lanes[0].low = PMA_LOW;
        world.renew();
        world.until("the receiver", World::works);
        first_lane_alone(&world);
    }
}

/// `RXRESETDONE` stays low, though the line's clock runs.
#[test]
fn a_receiver_that_does_not_answer() {
    let mut world = World::working();
    world.lanes[0].hears = false;
    world.lanes[0].given.ask = true;
    world.steps(6 * SHORT_LATEST);
    assert!(world.lanes[0].resets > 3);
    assert!(!world.seen.lanes[0].runs);
    world.lanes[0].hears = true;
    world.renew();
    world.until("the receiver", World::works);
    first_lane_alone(&world);
}

/// The host hears of a bit that was not back in time, and of no other. The
/// signal may be low for one clock only.
#[test]
fn a_bit_that_comes_late() {
    let mut late = 0;
    let cases = (1..PMA_LOW).flat_map(|low| [(low, None), (low, Some(4))]);
    for (low, falls_after) in cases {
        let mut world = World::working();
        world.lanes[0].low = low;
        world.lanes[0].falls_after = falls_after;
        world.lanes[0].given.ask = true;
        world.steps(3);
        // Long enough for one reset, and too short for the watchdog.
        world.steps(SHORT_LATEST - 50);
        assert_eq!(world.lanes[0].resets, 2);
        assert_eq!(world.seen.lanes[0].late, world.lanes[0].late, "{low}");
        assert!(!world.seen.lanes[1].late);
        late += u32::from(world.lanes[0].late);
        world.lanes[0].given.ask = true;
        world.renew();
        world.steps(3);
        world.lanes[0].low = PMA_LOW;
        world.until("the receiver", World::works);
        assert!(!world.seen.lanes[0].late);
    }
    assert!(late > 0 && late < 2 * (PMA_LOW - 1), "{late}");
}

/// Everything at once, at any time.
#[test]
fn random_trouble() {
    let mut rng = Rng(2320);
    let mut world = World::working();
    for round in 0..40 {
        for _ in 0..60 {
            let lane = rng.below(2) as usize;
            match rng.below(12) {
                0..=2 => world.lanes[lane].given.ask = true,
                3..=5 => world.lanes[lane].given.tx_ask = true,
                6 | 7 => world.lose(),
                8 | 9 => world.reset_logic(),
                10 => world.steady = false,
                _ => world.lanes[lane].clock = false,
            }
            let most = if rng.below(4) == 0 { 300 } else { 30 };
            world.steps(rng.below(most) as usize);
            world.steady = true;
            if rng.below(3) == 0 {
                world.lanes[lane].clock = true;
            }
        }
        world.lanes[0].clock = true;
        world.lanes[1].clock = true;
        world.renew();
        world.until("the lanes", World::works);
        world.steps(rng.below(50) as usize);
        assert!(world.works(), "round {round}");
    }
}

/// The receiver's reset waits for longer than the 2^18 clocks that the other
/// two units count to. Its register doesn't answer, so it begins anew.
#[test]
fn a_time_of_more_than_18_bits() {
    const LONGER: usize = (1 << 18) + 1000;
    while !Board::rising_at(now()) {
        settle();
    }
    let (_down, down_in) = signal::<Bit, Board>();
    let (_up, up_in) = signal::<Bit, Board>();
    let (units, set, get) = lane::<LONGER>(down_in, up_in);
    let mut run = Running::new(units);
    set(Given::default());
    let mut begins = Vec::new();
    for clock in 0..LONGER + 3 * HOLD as usize {
        run.cycle();
        if get().enable {
            begins.push(clock);
        }
    }
    assert_eq!(begins.len(), 2, "{begins:?}");
    assert_eq!(begins[1] - begins[0], LONGER + HOLD as usize);
}

/// The real times against the numbers of the guide and the data sheet, at
/// 8 ns a clock and 40 bits a clock.
#[test]
fn the_real_times() {
    const {
        assert!(AWAKE * 8 >= 500);
        assert!(LOCK * 8 >= 2 * 1_000_000);
        assert!(RECOVERY * 40 >= 2_300_000);
        // The longest frames, 255 clocks, with bad idle beats among them.
        assert!(LATEST > 10 * 8 * 255);
        assert!(LATEST > 2 * RECOVERY);
        assert!(LINE_LATEST * 8 >= 100 * 1_000_000);
    }
}

macro_rules! clocks {
    ($($clock:ident: $name:literal, $period:literal, $phase:literal;)*) => {
        $(
            struct $clock;
            impl Clock for $clock {
                const NAME: &'static str = $name;
                const PERIOD: u64 = $period;
                const PHASE: u64 = $phase;
            }
        )*
    };
}

clocks! {
    First: "first", 4, 0;
    Same: "same", 4, 0;
    Near: "near", 5, 1;
    Slow: "slow", 14, 3;
    Fast: "fast", 1, 0;
    Slowest: "slowest", 41, 7;
    Later: "later", 6_000, 2;
}

thread_local! {
    /// [`Halting`] and [`Missing`] stand still from their next edge on.
    static HALTED: Cell<bool> = const { Cell::new(false) };
}

/// The clock `Near`, which can be stopped. It goes on at the next edge of
/// `Later`.
struct Halting;
impl Clock for Halting {
    const NAME: &'static str = "halting";
    const PERIOD: u64 = Near::PERIOD;
    const PHASE: u64 = Near::PHASE;
    fn rising() -> Tick {
        if HALTED.get() {
            rising::<Later>()
        } else {
            rising::<Self>()
        }
    }
}

/// The clock `Near` too, which can be stopped. A reset in the simulation
/// goes by a clock's period, and not by the edges that were waited for, so
/// it clears what a stopped `Halting` has. This one's edges for that are so
/// rare that a reset fits between two of them, and clears nothing.
struct Missing;
impl Clock for Missing {
    const NAME: &'static str = "missing";
    const PERIOD: u64 = 1_000_000;
    const PHASE: u64 = 999_999;
    fn rising() -> Tick {
        if HALTED.get() {
            rising::<Later>()
        } else {
            rising::<Near>()
        }
    }
}

/// What the two clocks saw of the link's reset.
#[derive(Default)]
struct Edges {
    /// Edges of each with the reset high, since the last `ask`.
    host: Cell<u32>,
    board: Cell<u32>,
    /// The host's last edge with it high saw `begin_ok`.
    begun: Cell<bool>,
    /// How often it ended.
    ends: Cell<u32>,
}

/// A [`LinkReset`] with one that counts the edges of each clock.
struct Link {
    run: Running<Pin<Box<dyn Future<Output = ()>>>>,
    ask: Out<Bit, First>,
    link_rst: In<Bit, First>,
    begin_ok: Box<dyn Fn() -> bool>,
    edges: Rc<Edges>,
}

impl Link {
    fn new<H: Clock + 'static>() -> Self {
        while !First::rising_at(now()) {
            settle();
        }
        let (ask, ask_in) = signal::<Bit, First>();
        let (link_rst, link_rst_in) = signal::<Bit, First>();
        let (begin_ok, begin_ok_in) = signal::<Bit, H>();
        let edges = Rc::new(Edges::default());
        let counts = edges.clone();
        let asked = ask_in.clone();
        let run = async move {
            let mut unit =
                <LinkReset![HostClock = H, BoardClock = First]>::default();
            let (rst, held) = (unit.in_reset, unit.held2);
            join!(
                unit.run(ask_in, (link_rst, begin_ok)),
                async {
                    // The link's reset at the two edges before.
                    let mut was = [true; 2];
                    loop {
                        H::rising().await;
                        let is = rst.get().to_bool();
                        let begins = !held.get().to_bool();
                        // It is two clocks behind. So it may be high while
                        // the link is in reset, but where the reset is low
                        // it has been low at both edges before.
                        let early = was[1] || (was[0] && !is);
                        assert!(!(begins && early), "begun early");
                        was = [is, was[0]];
                        if is {
                            counts.host.set(counts.host.get() + 1);
                            counts.begun.set(begins);
                        }
                    }
                },
                // After the other, so that an edge of the host's in the
                // same tick as an `ask` does not count.
                async {
                    let mut was = true;
                    loop {
                        First::rising().await;
                        let is = rst.get().to_bool();
                        if is {
                            counts.board.set(counts.board.get() + 1);
                        } else if was {
                            let seen = (counts.host.get(), counts.board.get());
                            assert!(seen.0 >= 3 && seen.1 >= 3, "{seen:?}");
                            assert!(!counts.begun.get(), "still begun");
                            counts.ends.set(counts.ends.get() + 1);
                        }
                        was = is;
                        if asked.get().to_bool() {
                            counts.host.set(0);
                            counts.board.set(0);
                        }
                    }
                },
            )
            .await;
        };
        Link {
            run: Running::new(Box::pin(run)),
            ask,
            link_rst: link_rst_in,
            begin_ok: Box::new(move || begin_ok_in.get().to_bool()),
            edges,
        }
    }

    fn steps(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.run.step();
        }
    }

    /// Asks for a reset, for one clock of the board's.
    fn ask(&mut self) {
        self.ask.set(true);
        self.steps(First::PERIOD);
        self.ask.set(false);
    }

    /// Resets the unit for as long.
    fn reset(&mut self) {
        set_reset(true);
        self.steps(First::PERIOD);
        set_reset(false);
        self.edges.host.set(0);
        self.edges.board.set(0);
    }

    /// Runs until the users may begin, with the reset low, and returns the
    /// ticks that took.
    fn begins(&mut self) -> u64 {
        for ticks in 0..20_000 {
            if (self.begin_ok)() && !self.link_rst.get().to_bool() {
                return ticks;
            }
            self.run.step();
        }
        panic!("the reset did not end");
    }
}

/// Two resets, the second at each tick after the first, with each of the two
/// ways to begin one.
fn resets_after_each_other<H: Clock + 'static>() {
    let mut link = Link::new::<H>();
    let length = link.begins();
    assert_eq!(link.edges.ends.get(), 1);
    for at in 0..length + 50 {
        for kind in 0..4 {
            let twice = |link: &mut Link, on: bool| {
                if on {
                    link.reset();
                } else {
                    link.ask();
                }
            };
            twice(&mut link, kind & 1 == 1);
            link.steps(at);
            twice(&mut link, kind & 2 == 2);
            // The end of the first may still show for a moment.
            link.steps(3 * H::PERIOD.min(First::PERIOD * 11) + 8);
            link.begins();
        }
    }
}

macro_rules! resets_after_each_other {
    ($($name:ident: $host:ty;)*) => {
        $(
            #[test]
            fn $name() {
                resets_after_each_other::<$host>();
            }
        )*
    };
}

resets_after_each_other! {
    a_host_with_the_boards_clock: Same;
    a_host_with_nearly_the_boards_clock: Near;
    a_slow_host: Slow;
    a_fast_host: Fast;
    the_slowest_host: Slowest;
    a_host_that_misses_the_units_reset: Missing;
}

/// The host's clock stops at each tick of a reset, and the reset waits.
fn a_host_that_stops<H: Clock + 'static>() {
    let mut link = Link::new::<H>();
    let length = link.begins();
    for at in 0..length {
        for logic in [false, true] {
            link.ask();
            link.steps(at);
            HALTED.set(true);
            // The edge that was waited for already still comes.
            link.steps(Near::PERIOD);
            if logic {
                link.reset();
            } else {
                link.ask();
            }
            // Until just before the clock goes on.
            while !Later::rising_at(now()) {
                assert!(link.link_rst.get().to_bool() || at + 8 > length);
                link.run.step();
            }
            assert!(link.link_rst.get().to_bool());
            HALTED.set(false);
            link.steps(3 * Near::PERIOD + 8);
            link.begins();
        }
    }
}

#[test]
fn a_host_that_stops_is_waited_for() {
    a_host_that_stops::<Halting>();
}

#[test]
fn a_host_that_stops_and_misses_the_units_reset() {
    a_host_that_stops::<Missing>();
}
