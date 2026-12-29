// SPDX-License-Identifier: Apache-2.0
//! Two boards joined by one cable, with a frame damaged on the way.
//!
//! Each board holds one end of the link, `BoardLink` from
//! `//lib/parts`. The two boards' clocks are of different rates, and
//! each end receives on the clock of the other. The host of both, on a
//! third clock, waits until both ends are up in one session, writes the
//! session's number to both, and waits until both are open. Then each
//! board sends the other eight words, and one character of A's third is
//! damaged in the cable. Board B drops that frame, A sends it again when
//! no acknowledgement has come, and each user sees eight words in order.
//!
//! The build checks the netlist of A's end against this run, at the
//! ports and at every register, on its three clocks.
use std::cell::Cell;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, now, signal, Clock, In, Out, Running, Rx, Tx, Unit};
use txhdl::join;
use txhdl::types::{Bit, U};
use txhdl_parts::boardlink::{BoardLink, LinkConfig, LinkStatus};

// Every period and every phase here is even, so the testbench made from
// the trace needs only the even ticks (issue 2265).

/// The clock of both hosts.
pub struct ClkHost;
impl Clock for ClkHost {
    const NAME: &'static str = "clk_host";
    const PERIOD: u64 = 20;
    const PHASE: u64 = 6;
}

/// Board A's own clock, on which B receives.
pub struct ClkA;
impl Clock for ClkA {
    const NAME: &'static str = "clk_a";
    const PERIOD: u64 = 8;
}

/// Board B's own clock, on which A receives.
pub struct ClkB;
impl Clock for ClkB {
    const NAME: &'static str = "clk_b";
    const PERIOD: u64 = 10;
    const PHASE: u64 = 2;
}

/// Times for a cable with no length, so that the run is a short one.
pub struct Short;
impl LinkConfig for Short {
    const RESEND: usize = 72;
    const ACK_EVERY: usize = 16;
    const SILENCE: usize = 160;
    const QUIET: usize = 80;
    const WAY: usize = 14;
}

/// One channel of 32-bit words, four characters a clock.
macro_rules! end {
    ($board:ty, $line:ty) => {
        BoardLink![
            Config = Short,
            CHANNELS = 1,
            WIDTH = 32,
            LIMBS = 1,
            BODY = 64,
            BODY_LIMBS = 1,
            CHARS = 4,
            LINE = 32,
            SESSION = 16,
            ADDR = 3,
            DEPTH = 8,
            PTRS = 4,
            HostClock = ClkHost,
            BoardClock = $board,
            LineClock = $line,
        ]
    };
}

type EndA = end!(ClkA, ClkB);
type EndB = end!(ClkB, ClkA);

/// Opens both ends when both are up in one session. It is a part of the
/// order the part's text gives: there is one session here and no user to
/// hold in reset, so it does not look for a fall or for two numbers.
async fn host(
    command: [Tx<U<16>, ClkHost>; 2],
    status: [In<LinkStatus<16>, ClkHost>; 2],
    open: Out<Bit, ClkHost>,
) {
    let mut wrote = false;
    loop {
        ClkHost::rising().await;
        let [a, b] = [0, 1].map(|i| status[i].get());
        let up = (a.up & b.up).to_bool() && a.session == b.session;
        let ready = command.iter().all(|c| c.ready().to_bool());
        if up && !wrote && ready {
            println!("t={:>4} both up in session {}", now(), a.session.raw());
            command.iter().for_each(|c| c.send(a.session));
            wrote = true;
        }
        open.set(a.open & b.open);
    }
}

/// Offers eight words, `first` and those after it, once the link is
/// open.
async fn source(first: u32, open: In<Bit, ClkHost>, tx: Tx<U<32>, ClkHost>) {
    let mut n = 0u32;
    loop {
        ClkHost::rising().await;
        if n < 8 && (open.get() & tx.ready()).to_bool() {
            tx.send(first + n);
            n += 1;
        }
    }
}

/// Takes the words, checks that they are the eight, in order, and says
/// how many came.
async fn sink(first: u32, rx: Rx<U<32>, ClkHost>, came: &Cell<u32>) {
    let mut n = 0;
    loop {
        ClkHost::rising().await;
        if let Some(word) = rx.recv() {
            println!("t={:>4} took {:08x}", now(), word.raw());
            assert_eq!(word.raw() as u32, first + n);
            n += 1;
            came.set(n);
        }
    }
}

/// One lane of the cable. It damages one character of the frame that
/// holds word `damage`, once.
async fn lane<C: Clock>(
    damage: Option<u128>,
    data: In<U<32>, C>,
    k: In<U<4>, C>,
    out: (Out<U<32>, C>, Out<U<4>, C>, Out<Bit, C>),
) {
    let mut damage = damage;
    loop {
        C::rising().await;
        let mut beat = data.get();
        if damage == Some(beat.raw()) {
            println!("t={:>4} damaged {:08x}", now(), beat.raw());
            beat = beat ^ 0x100;
            damage = None;
        }
        out.0.set(beat);
        out.1.set(k.get());
        out.2.set(Bit::One);
    }
}

fn main() {
    let (mut a, mut b) = (EndA::default(), EndB::default());
    let (a_cmd, a_cmd_in) = chan::<U<16>, ClkHost>();
    let (b_cmd, b_cmd_in) = chan::<U<16>, ClkHost>();
    let (a_tx, a_tx_in) = chan::<U<32>, ClkHost>();
    let (b_tx, b_tx_in) = chan::<U<32>, ClkHost>();
    let (a_rx, a_rx_in) = chan::<U<32>, ClkHost>();
    let (b_rx, b_rx_in) = chan::<U<32>, ClkHost>();
    let (a_status, a_status_in) = signal::<LinkStatus<16>, ClkHost>();
    let (b_status, b_status_in) = signal::<LinkStatus<16>, ClkHost>();
    let (a_up, a_up_in) = signal::<Bit, ClkHost>();
    let (b_up, _b_up_in) = signal::<Bit, ClkHost>();
    let (open, open_in) = signal::<Bit, ClkHost>();
    let (_a_restart, a_restart_in) = signal::<Bit, ClkA>();
    let (_b_restart, b_restart_in) = signal::<Bit, ClkB>();
    let (_a_bad, a_bad_in) = signal::<Bit, ClkB>();
    let (_b_bad, b_bad_in) = signal::<Bit, ClkA>();
    let (a_data, a_data_in) = signal::<U<32>, ClkA>();
    let (a_k, a_k_in) = signal::<U<4>, ClkA>();
    let (b_data, b_data_in) = signal::<U<32>, ClkB>();
    let (b_k, b_k_in) = signal::<U<4>, ClkB>();
    let (at_a, at_a_in) = signal::<U<32>, ClkB>();
    let (at_a_k, at_a_k_in) = signal::<U<4>, ClkB>();
    let (at_a_on, at_a_on_in) = signal::<Bit, ClkB>();
    let (at_b, at_b_in) = signal::<U<32>, ClkA>();
    let (at_b_k, at_b_k_in) = signal::<U<4>, ClkA>();
    let (at_b_on, at_b_on_in) = signal::<Bit, ClkA>();

    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<ClkHost>();
        wave.clock::<ClkA>();
        wave.clock::<ClkB>();
        wave.add("command", &a_cmd_in);
        wave.add("tx_0", &a_tx_in);
        wave.add("restart", &a_restart_in);
        wave.add("line_data", &at_a_in);
        wave.add("line_k", &at_a_k_in);
        wave.add("line_bad", &a_bad_in);
        wave.add("line_valid", &at_a_on_in);
        wave.add("end", &a);
        wave.add("rx_0", &a_rx_in);
        wave.add("status", &a_status_in);
        wave.add("channel_up", &a_up_in);
        wave.add("sent_data", &a_data_in);
        wave.add("sent_k", &a_k_in);
        wave.start();
    }

    let read = a_status_in.clone();
    let came = [0; 2].map(Cell::new);
    let mut sim = Running::new(async {
        // The lanes come first: a wire set at an edge reaches only what
        // is polled after it, and the testbench made from the trace
        // gives A's end the line as the trace has it at that edge.
        join!(
            lane(
                Some(0xcafe_0002),
                a_data_in,
                a_k_in,
                (at_b, at_b_k, at_b_on)
            ),
            lane(None, b_data_in, b_k_in, (at_a, at_a_k, at_a_on)),
            a.run(
                (
                    a_cmd_in,
                    [a_tx_in],
                    a_restart_in,
                    at_a_in,
                    at_a_k_in,
                    a_bad_in,
                    at_a_on_in,
                ),
                ([a_rx], a_status, a_up, a_data, a_k),
            ),
            b.run(
                (
                    b_cmd_in,
                    [b_tx_in],
                    b_restart_in,
                    at_b_in,
                    at_b_k_in,
                    b_bad_in,
                    at_b_on_in,
                ),
                ([b_rx], b_status, b_up, b_data, b_k),
            ),
            host([a_cmd, b_cmd], [a_status_in, b_status_in], open),
            source(0xcafe_0000, open_in.clone(), a_tx),
            source(0xbead_0000, open_in, b_tx),
            sink(0xbead_0000, a_rx_in, &came[0]),
            sink(0xcafe_0000, b_rx_in, &came[1]),
        )
        .await;
    });
    for _ in 0..4000 {
        sim.step();
    }
    let again = read.get().resends.raw();
    println!("sent again {again} time(s)");
    assert_eq!(came.each_ref().map(Cell::get), [8, 8]);
    assert!(again > 0, "the damaged word was sent again");

    stop();
    txhdl::netlist::write_vhdl_from_env(&EndA::lowered("board_link"));
}
