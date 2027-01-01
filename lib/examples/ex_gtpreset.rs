// SPDX-License-Identifier: Apache-2.0
//! The resets of a serial transceiver, of its PLL, and of a link on it.
//!
//! A GTP transceiver starts only when its resets come in a fixed order,
//! and its receiver's reset has two writes to one of its registers in the
//! middle. Four units of `//lib/parts` do that: `PllReset`, `TxReset`,
//! `RxReset`, and `LinkReset` for the `BoardLink` behind it. Here they
//! stand around a few lines that answer as the transceiver's guide says
//! it does, with every wait made short.
//!
//! The run has four parts. The clock generator becomes steady and all of
//! it starts. The host asks for a reset of the link. The PLL loses its
//! lock by itself, both ways are reset, and the link is told to restart
//! once the line is in order again. Last the host asks for a reset of the
//! receiver, and the transmitter goes on. The run prints each change of
//! what the units say. The build simulates the four netlists against this
//! run under nvc and Verilator.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    now, signal, tie, Clock, DefaultClock, In, Out, Running, Unit,
};
use txhdl::join;
use txhdl::types::{Bit, U};
use txhdl_parts::gtp::{LinkReset, PllReset, RxReset, TxReset, WIDTH_BIT};

/// The host's clock, three times slower than the board's.
pub struct ClkHost;
impl Clock for ClkHost {
    const NAME: &'static str = "clk_host";
    const PERIOD: u64 = 6;
    const PHASE: u64 = 2;
}

type Pll = PllReset![LOCK = 200, Domain = DefaultClock];
type Tx = TxReset![LATEST = 400, Domain = DefaultClock];
type Rx = RxReset![RECOVERY = 12, LATEST = 400, Domain = DefaultClock];
type Link = LinkReset![HostClock = ClkHost, BoardClock = DefaultClock];

/// When something happens, in the board's clocks.
const STEADY: u32 = 8;
const ASK_LINK: u32 = 260;
const LOSE_LOCK: u32 = 380;
const ASK_RX: u32 = 600;
const END: u32 = 770;

/// Clocks the PLL takes to lock.
const LOCKING: u32 = 40;
/// Clocks `RXPMARESETDONE` is low after the receiver's reset.
const PMA_LOW: u32 = 40;
/// Clocks from good clocks to `TXRESETDONE` and to `RXRESETDONE`.
const DONE: u32 = 10;
/// Clocks between two changes of the bit that says the line is in order.
const TURN: u32 = 30;
/// Clocks an access to a register takes.
const ACCESS: u32 = 5;
/// The register with the width, before the start.
const WIDTH: u16 = 0x5a35;

/// What the units say to the transceiver.
struct Told {
    pll_down: bool,
    pll_reset: bool,
    tx_reset: bool,
    tx_ready: bool,
    gate: bool,
    rx_reset: bool,
    rx_ready: bool,
    enable: bool,
    write: bool,
    written: u16,
}

/// The transceiver with its PLL, as far as the units see it: clocks until
/// each of its answers is high.
struct Transceiver {
    lock: u32,
    tx_done: u32,
    pma: u32,
    done: u32,
    next_turn: u32,
    turn: bool,
    register: u16,
    /// The clocks an access still takes, and what it writes.
    access: Option<(u32, Option<u16>)>,
    answered: bool,
}

/// One clock less to wait, or all of `from` again.
fn wait(left: &mut u32, goes_on: bool, from: u32) {
    *left = if goes_on {
        left.saturating_sub(1)
    } else {
        from
    };
}

impl Transceiver {
    fn new() -> Self {
        Transceiver {
            lock: LOCKING,
            tx_done: DONE,
            pma: PMA_LOW,
            done: DONE,
            next_turn: TURN,
            turn: false,
            register: WIDTH,
            access: None,
            answered: false,
        }
    }

    fn step(&mut self, told: &Told) {
        let bit = self.register & WIDTH_BIT as u16 != 0;
        wait(&mut self.lock, !told.pll_down && !told.pll_reset, LOCKING);
        let locked = self.lock == 0;
        let sends = locked && !told.tx_reset && told.tx_ready;
        wait(&mut self.tx_done, sends, DONE);
        // The receiver's reset ends with the bit low, and the signal rises
        // with the bit high again.
        let in_reset = told.rx_reset || !locked;
        let low = self.pma;
        wait(&mut self.pma, !in_reset, PMA_LOW);
        assert!(in_reset || low < PMA_LOW || !bit, "let go too early");
        assert!(low == 0 || self.pma > 0 || bit, "written too late");
        let hears = self.pma == 0 && told.gate && told.rx_ready;
        wait(&mut self.done, hears, DONE);
        wait(&mut self.next_turn, self.done == 0, TURN);
        if self.next_turn == 0 {
            self.turn = !self.turn;
            self.next_turn = TURN;
        }
        // The register behind its port.
        self.answered = false;
        assert!(told.enable || !told.write, "a write without an access");
        if told.enable {
            self.access = Some((ACCESS, told.write.then_some(told.written)));
        }
        if let Some((left, value)) = self.access {
            self.access = (left > 1).then_some((left - 1, value));
            if left == 1 {
                self.register = value.unwrap_or(self.register);
                self.answered = true;
            }
        }
    }
}

/// A wire of one bit on the board's clock.
fn wire() -> (Out<Bit>, In<Bit>) {
    signal()
}

fn main() {
    // What the clock generator, the transceiver and the host say. Nobody
    // asks for a reset of the transmitter.
    let (steady_out, steady) = wire();
    let (lock_out, lock) = wire();
    let (tx_done_out, tx_done) = wire();
    let (rx_ask_out, rx_ask) = wire();
    let (pma_out, pma) = wire();
    let (done_out, done) = wire();
    let (turn_out, turn) = wire();
    let (answered_out, answered) = wire();
    let (link_ask_out, link_ask) = wire();
    let tx_ask = tie::<Bit, DefaultClock>(Bit::Zero);
    let (read_out, read) = signal::<U<16>, DefaultClock>();
    // What the units say.
    let (pll_down_out, pll_down) = wire();
    let (pll_reset_out, pll_reset) = wire();
    let (up_out, up) = wire();
    let (tx_reset_out, tx_reset) = wire();
    let (tx_ready_out, tx_ready) = wire();
    let (tx_runs_out, tx_runs) = wire();
    let (gate_out, gate) = wire();
    let (rx_reset_out, rx_reset) = wire();
    let (rx_ready_out, rx_ready) = wire();
    let (runs_out, runs) = wire();
    let (restart_out, restart) = wire();
    let (late_out, late) = wire();
    let (enable_out, enable) = wire();
    let (write_out, write) = wire();
    let (link_rst_out, link_rst) = wire();
    let (written_out, written) = signal::<U<16>, DefaultClock>();
    let (begin_ok_out, begin_ok) = signal::<Bit, ClkHost>();

    let (mut pll, mut tx) = (Pll::default(), Tx::default());
    let (mut rx, mut link) = (Rx::default(), Link::default());
    let watched = [
        ("pll_down", pll_down.clone()),
        ("pll_reset", pll_reset.clone()),
        ("up", up.clone()),
        ("tx_reset", tx_reset.clone()),
        ("tx_ready", tx_ready.clone()),
        ("tx_runs", tx_runs.clone()),
        ("gate", gate.clone()),
        ("rx_reset", rx_reset.clone()),
        ("rx_ready", rx_ready.clone()),
        ("runs", runs.clone()),
        ("restart", restart.clone()),
        ("link_rst", link_rst.clone()),
    ];

    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.clock::<ClkHost>();
        w.add("steady", &steady);
        w.add("lock", &lock);
        w.add("tx_ask", &tx_ask);
        w.add("tx_done", &tx_done);
        w.add("rx_ask", &rx_ask);
        w.add("pma", &pma);
        w.add("done", &done);
        w.add("turn", &turn);
        w.add("answered", &answered);
        w.add("read", &read);
        w.add("link_ask", &link_ask);
        for (name, wire) in &watched {
            w.add(name, wire);
        }
        w.add("late", &late);
        w.add("enable", &enable);
        w.add("write", &write);
        w.add("written", &written);
        w.add("begin_ok", &begin_ok);
        w.add("pll", &pll);
        w.add("tx", &tx);
        w.add("rx", &rx);
        w.add("link", &link);
        w.start();
    }

    // The PLL's unit is first, since a wire reaches in the same clock only
    // what is polled after it.
    let mut sim = Running::new(join!(
        pll.run((steady, lock), (pll_down_out, pll_reset_out, up_out)),
        tx.run(
            (pll_down.clone(), up.clone(), tx_ask, tx_done),
            (tx_reset_out, tx_ready_out, tx_runs_out),
        ),
        rx.run(
            (
                pll_down.clone(),
                up.clone(),
                rx_ask,
                pma,
                done,
                turn,
                answered,
                read,
            ),
            (
                gate_out,
                rx_reset_out,
                rx_ready_out,
                runs_out,
                restart_out,
                late_out,
                enable_out,
                write_out,
                written_out,
            ),
        ),
        link.run(link_ask, (link_rst_out, begin_ok_out)),
    ));

    let mut lane = Transceiver::new();
    let mut was = [false; 13];
    let mut restarts = 0;
    for clock in 0..END {
        if clock == LOSE_LOCK {
            println!("t={:>4} the lock is lost", now());
            lane.lock = LOCKING;
        }
        steady_out.set(clock >= STEADY);
        lock_out.set(lane.lock == 0);
        tx_done_out.set(lane.tx_done == 0);
        pma_out.set(lane.pma == 0);
        done_out.set(lane.done == 0);
        turn_out.set(lane.turn);
        answered_out.set(lane.answered);
        read_out.set(U::from(lane.register));
        rx_ask_out.set(clock == ASK_RX);
        link_ask_out.set(clock == ASK_LINK);
        let t = now();
        sim.cycle();

        let on_host = ("begin_ok", begin_ok.get());
        let is = watched.iter().map(|(name, wire)| (*name, wire.get()));
        for ((name, bit), was) in is.chain([on_host]).zip(&mut was) {
            if bit.to_bool() != *was {
                *was = bit.to_bool();
                println!("t={t:>4} {name} {}", *was as u8);
            }
        }
        restarts += u32::from(restart.get().to_bool());
        assert!(clock < ASK_RX || tx_runs.get().to_bool(), "it goes on");
        lane.step(&Told {
            pll_down: pll_down.get().to_bool(),
            pll_reset: pll_reset.get().to_bool(),
            tx_reset: tx_reset.get().to_bool(),
            tx_ready: tx_ready.get().to_bool(),
            gate: gate.get().to_bool(),
            rx_reset: rx_reset.get().to_bool(),
            rx_ready: rx_ready.get().to_bool(),
            enable: enable.get().to_bool(),
            write: write.get().to_bool(),
            written: written.get().raw() as u16,
        });
    }
    assert!((runs.get() & begin_ok.get()).to_bool(), "all of it runs");
    assert_eq!(restarts, 1, "for the lock that was lost, and no other");
    assert!(!late.get().to_bool());
    assert_eq!(lane.register, WIDTH);

    stop();
    // The ports of one name on several units have names of their own in
    // the trace.
    let mut pll = Pll::lowered("pll_reset");
    pll.trace_as("down", "pll_down");
    pll.trace_as("reset", "pll_reset");
    let mut tx = Tx::lowered("tx_reset");
    for (port, scope) in [
        ("down", "pll_down"),
        ("ask", "tx_ask"),
        ("done", "tx_done"),
        ("reset", "tx_reset"),
        ("ready", "tx_ready"),
        ("runs", "tx_runs"),
    ] {
        tx.trace_as(port, scope);
    }
    let mut rx = Rx::lowered("rx_reset");
    for (port, scope) in [
        ("down", "pll_down"),
        ("ask", "rx_ask"),
        ("reset", "rx_reset"),
        ("ready", "rx_ready"),
    ] {
        rx.trace_as(port, scope);
    }
    let mut link = Link::lowered("link_reset");
    link.trace_as("ask", "link_ask");
    txhdl::netlist::write_netlists_from_env(&[&pll, &tx, &rx, &link]);
    print!("\n{}", Link::verilog("link_reset"));
}
