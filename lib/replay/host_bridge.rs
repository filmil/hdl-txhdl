// SPDX-License-Identifier: Apache-2.0
//! The host's end of the network on chip, [`HostBridge`], run between a host
//! and a network that this program plays, for its netlists to be held to
//! (issue 2396).
//!
//! What it is held to in Rust: every beat of a write leaves as a write of its
//! own, at its own address, to the node that address is for, and the host gets
//! one answer once the last of them is answered, an error if one was. A
//! wrapping write does not leave, and its host is told once all of its beats
//! are in. A read leaves as it is, and its beats come back as they are. The
//! host never has two writes, or two reads, out under one identifier, as
//! `AxiHost` never has.
//!
//! Two things are held to what the unit says of itself and not to AXI: it does
//! not act on `size`, so the beats of a narrow write are a word apart too, and
//! a split write of which a beat got `DecErr` is answered `SlvErr`.
mod common;
use common::Rng;
use std::collections::VecDeque;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, DefaultClock, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::bus::axi::{Addr, BurstKind, Resp, B, R, W};
use txhdl_parts::bus::noc::bridge::HostBridge;
use txhdl_parts::bus::noc::pkt::{Chan, Pkt};

const COL: usize = 2;
const ROW: usize = 1;
type P = Pkt<2, 2, 16, 32, 4, 2>;
/// `0x1000` and on is at column 3, row 0, `0x2000` and on at column 0, row 2,
/// and the rest at column 1, row 3.
type Bridge = HostBridge<
    COL,
    ROW,
    2,
    2,
    16,
    32,
    4,
    2,
    0x1000,
    0xf000,
    3,
    0,
    0x2000,
    0xf000,
    0,
    2,
    0,
    0,
    1,
    3,
>;
type Phase = Addr<16, 2>;

/// Clocks of random inputs, after the cases by hand and before the end, where
/// what is still owed is answered.
const RANDOM: usize = 8000;
const HAND: usize = 800;
const END: usize = 500;

/// The node an address is for.
fn node(addr: u16) -> (usize, usize) {
    match addr >> 12 {
        1 => (3, 0),
        2 => (0, 2),
        _ => (1, 3),
    }
}

/// An address phase of `beats` beats.
fn phase(
    r: &mut Rng,
    id: usize,
    addr: u16,
    beats: usize,
    burst: BurstKind,
) -> Phase {
    Addr {
        id: U::from(id),
        addr: U::from(addr),
        len: U::from(beats - 1),
        size: U::from(r.below(3)),
        burst,
        lock: Bit::from_bool(r.now(4)),
        cache: U::from(r.below(16)),
        prot: U::from(r.below(8)),
        qos: U::from(r.below(16)),
        region: U::from(r.below(16)),
    }
}

/// The packet that the phase `a` leaves in: whole for a read, and for a beat of
/// a write at `addr` with that beat.
fn packet(a: &Phase, addr: u16, beat: Option<W<32, 4>>) -> P {
    let (x, y) = node(addr);
    P {
        dx: U::from(x),
        dy: U::from(y),
        sx: U::from(COL),
        sy: U::from(ROW),
        chan: if beat.is_some() { Chan::W } else { Chan::Ar },
        id: a.id,
        addr: U::from(addr),
        len: if beat.is_some() { U::from(0u8) } else { a.len },
        size: a.size,
        burst: if beat.is_some() {
            BurstKind::Incr
        } else {
            a.burst
        },
        lock: a.lock,
        cache: a.cache,
        prot: a.prot,
        qos: a.qos,
        region: a.region,
        data: beat.map_or(U::from(0u8), |b| b.data),
        strb: beat.map_or(U::from(0u8), |b| b.strb),
        last: Bit::One,
        resp: Resp::Okay,
    }
}

/// A write that is out: what has still to come before its answer may, which is
/// the network's answers or, for one that is refused, its beats at the bridge;
/// whether it was split, and what the host is to get.
#[derive(Clone, Copy)]
struct Out {
    owed: usize,
    long: bool,
    refused: bool,
    want: Resp,
}

fn bad(resp: Resp) -> bool {
    resp != Resp::Okay && resp != Resp::ExOkay
}

fn main() {
    let (aw_tx, aw) = chan::<Phase, DefaultClock>();
    let (ar_tx, ar) = chan::<Phase, DefaultClock>();
    let (w_tx, w) = chan::<W<32, 4>, DefaultClock>();
    let (rsp_tx, rsp) = chan::<P, DefaultClock>();
    let (req, req_rx) = chan::<P, DefaultClock>();
    let (b, b_rx) = chan::<B<2>, DefaultClock>();
    let (r, r_rx) = chan::<R<32, 2>, DefaultClock>();
    // The bridge's side of the beats, to see how many wait there.
    let w_seen = w.clone();
    let mut bridge = Bridge::default();
    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<DefaultClock>();
        wave.add("aw", &aw);
        wave.add("ar", &ar);
        wave.add("w", &w);
        wave.add("rsp", &rsp);
        wave.add("bridge", &bridge);
        wave.add("req", &req_rx);
        wave.add("b", &b_rx);
        wave.add("r", &r_rx);
        wave.start();
    }
    let mut sim = Running::new(bridge.run((aw, ar, w, rsp), (req, b, r)));

    let mut rng = Rng(0x2396_0002);
    use BurstKind::{Fixed, Incr, Wrap};
    // By hand: one beat to each range of the map, four beats that are split
    // and cross from the first range into the second, a fixed write, a
    // wrapping one, one beat after it, twenty beats, and 256, which is the
    // most that there is (issue 2412), with a long write behind them.
    let mut hand: VecDeque<(u16, usize, BurstKind)> = [
        (0x1004, 1, Incr),
        (0x2008, 1, Incr),
        (0x8000, 1, Incr),
        (0x1ff8, 4, Incr),
        (0x2010, 3, Fixed),
        (0x1020, 4, Wrap),
        (0x1040, 1, Incr),
        (0x2fe0, 20, Incr),
        (0x1400, 256, Incr),
        (0x2400, 2, Incr),
    ]
    .into();
    let mut hand_reads: VecDeque<(u16, usize, BurstKind)> =
        [(0x1100, 1, Incr), (0x2200, 4, Incr), (0x0300, 2, Wrap)].into();
    // What is out, by identifier.
    let mut writes: [Option<Out>; 4] = [None; 4];
    let mut reads = [false; 4];
    // The address phases and the beats the host still has to send, each on its
    // own and with its write's identifier, the writes whose beats wait at the
    // bridge, and the packets that have to leave.
    let mut phases = VecDeque::<(usize, Phase)>::new();
    let mut beats = VecDeque::<(usize, W<32, 4>)>::new();
    let mut waiting = VecDeque::<usize>::new();
    let (mut want_w, mut want_ar) =
        (VecDeque::<P>::new(), VecDeque::<P>::new());
    // The packets at the network's other side that it has still to answer: a
    // write's with its identifier, a read's with the beats left of it.
    let mut far = Vec::<(Chan, usize, usize)>::new();
    let mut want_r = VecDeque::<R<32, 2>>::new();
    let (mut asked, mut split, mut refused, mut failed) = (0, 0, 0, 0);
    let (mut left, mut told, mut early) = (0, 0, 0);
    for t in 0..HAND + RANDOM + END {
        // How often, in eighths, the host sends an address, the network
        // answers, and each of them takes what is offered. Where addresses are
        // rare, a write's beats come before its own.
        let (send, serve, take) = match t {
            _ if t < HAND => (8, 6, 8),
            _ if t < HAND + RANDOM => match (t - HAND) / 500 % 5 {
                0 => (6, 5, 6),
                1 => (8, 2, 8),
                2 => (8, 8, 3),
                3 => (1, 8, 8),
                _ => (8, 8, 8),
            },
            _ => (8, 8, 8),
        };
        // Any address, most of them in the two ranges, some of them at the end
        // of one.
        let any = |rng: &mut Rng| {
            let low = [rng.bits() as u16 & 0xffc, 0xff8][rng.below(2)];
            let high = [0x1000, 0x2000, 0x0000, 0xf000][rng.below(4)];
            let burst = [Incr, Incr, Fixed, Wrap][rng.below(4)];
            let most = [6, 6, 6, 20][rng.below(4)];
            // Only an incrementing burst has more than sixteen beats.
            let n = 1 + rng.below(most);
            let n = if burst == Incr { n } else { n.min(16) };
            Some((high | low, n, burst))
        };
        // A channel holds two words, and has room until both are there. The
        // beats that it holds no more were taken by the bridge.
        let holds = [w_seen.valid(), !w_tx.ready()];
        let holds = holds.into_iter().filter(|b| b.to_bool()).count();
        while waiting.len() > holds {
            let id = waiting.pop_front().expect("more than it holds");
            let o = writes[id].as_mut().expect("answered before its beat");
            o.owed -= usize::from(o.refused);
        }
        if let Some(id) = writes.iter().position(|o| o.is_none()) {
            let next = match t {
                _ if t < HAND => hand.pop_front(),
                _ if t < HAND + RANDOM => any(&mut rng),
                _ => None,
            };
            if let Some((addr, n, burst)) = next {
                let a = phase(&mut rng, id, addr, n, burst);
                phases.push_back((id, a));
                asked += 1;
                split += usize::from(n > 1 && burst != Wrap);
                refused += usize::from(burst == Wrap);
                for k in 0..n {
                    let beat = W {
                        data: U::from(rng.bits()),
                        strb: U::from(rng.below(16)),
                        last: Bit::from_bool(k + 1 == n),
                    };
                    beats.push_back((id, beat));
                    let step = if burst == Fixed { 0 } else { 4 * k as u16 };
                    if burst != Wrap {
                        let to = addr.wrapping_add(step);
                        want_w.push_back(packet(&a, to, Some(beat)));
                    }
                }
                writes[id] = Some(Out {
                    owed: n,
                    long: n > 1 && burst != Wrap,
                    refused: burst == Wrap,
                    want: [Resp::Okay, Resp::SlvErr]
                        [usize::from(burst == Wrap)],
                });
            }
        }
        if aw_tx.ready().to_bool() && rng.now(send) {
            if let Some((_, a)) = phases.pop_front() {
                aw_tx.send(a);
            }
        }
        if w_tx.ready().to_bool() && rng.now(send.max(6)) {
            if let Some((id, beat)) = beats.pop_front() {
                w_tx.send(beat);
                waiting.push_back(id);
                early += usize::from(phases.iter().any(|p| p.0 == id));
            }
        }
        let id = reads.iter().position(|o| !o);
        if let (Some(id), true) =
            (id, ar_tx.ready().to_bool() && rng.now(send.min(4)))
        {
            let next = match t {
                _ if t < HAND => hand_reads.pop_front(),
                _ if t < HAND + RANDOM => any(&mut rng),
                _ => None,
            };
            if let Some((addr, n, burst)) = next {
                let a = phase(&mut rng, id, addr, n, burst);
                ar_tx.send(a);
                asked += 1;
                want_ar.push_back(packet(&a, addr, None));
                reads[id] = true;
            }
        }
        // A packet on the network, the whole of it.
        if let Some(mut got) = req_rx.recv_if(Bit::from_bool(rng.now(take))) {
            left += 1;
            let n = got.len.raw() as usize + 1;
            far.push((got.chan, got.id.raw() as usize, n));
            let want = match got.chan {
                Chan::W => want_w.pop_front(),
                _ => {
                    // A read has no data, and what is there means nothing.
                    (got.data, got.strb) = (U::from(0u8), U::from(0u8));
                    want_ar.pop_front()
                }
            };
            let want = want.expect("a packet nobody asked for");
            // A packet has no comparison of its own.
            let (got, want) = (format!("{got:?}"), format!("{want:?}"));
            assert_eq!(got, want, "clock {t}");
        }
        // The network answers any packet it has, in any order.
        if !far.is_empty() && rsp_tx.ready().to_bool() && rng.now(serve) {
            let at = rng.below(far.len());
            let (kind, id, n) = far[at];
            let some = [Resp::ExOkay, Resp::SlvErr, Resp::DecErr];
            let resp = match rng.below(8) {
                k @ 0..=2 => some[k],
                _ => Resp::Okay,
            };
            let (data, last) = (rng.bits(), kind == Chan::W || n == 1);
            rsp_tx.send(P {
                dx: U::from(COL),
                dy: U::from(ROW),
                chan: if kind == Chan::W { Chan::B } else { Chan::R },
                id: U::from(id),
                data: U::from(data),
                last: Bit::from_bool(last),
                resp,
                ..P::default()
            });
            if kind == Chan::W {
                let o = writes[id].as_mut().expect("a write that is out");
                o.owed -= 1;
                if !o.long {
                    o.want = resp;
                } else if bad(resp) {
                    o.want = Resp::SlvErr;
                }
            } else {
                want_r.push_back(R {
                    id: U::from(id),
                    data: U::from(data),
                    resp,
                    last: Bit::from_bool(last),
                });
            }
            if last {
                far.swap_remove(at);
            } else {
                far[at].2 -= 1;
            }
        }
        // The host is told.
        if let Some(got) = b_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let id = got.id.raw() as usize;
            let o = writes[id].take().expect("an answer to no write");
            assert_eq!(o.owed, 0, "clock {t}: {id} is answered too early");
            assert_eq!(got.resp, o.want, "clock {t}: the answer to {id}");
            failed += usize::from(o.long && bad(o.want));
            told += 1;
        }
        if let Some(got) = r_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let want = want_r.pop_front().expect("a beat nobody sent");
            assert_eq!(got, want, "clock {t}");
            if got.last.to_bool() {
                reads[got.id.raw() as usize] = false;
                told += 1;
            }
        }
        sim.cycle();
    }
    assert!(
        hand.is_empty() && hand_reads.is_empty(),
        "a case did not run"
    );
    assert!(
        phases.is_empty() && beats.is_empty(),
        "a write did not leave"
    );
    assert!(waiting.is_empty(), "a beat was not taken");
    assert!(want_w.is_empty() && want_ar.is_empty(), "a packet was lost");
    assert!(far.is_empty() && want_r.is_empty(), "an answer was lost");
    assert_eq!(asked, told, "asked and told");
    assert!(split > 50, "{split} writes were split");
    assert!(refused > 50, "{refused} writes were refused");
    assert!(failed > 50, "{failed} long writes were answered an error");
    assert!(early > 50, "{early} beats came before their address");
    println!("{asked} requests, {left} packets, {told} answers");
    println!("{split} writes split, {refused} refused");
    stop();
    txhdl::netlist::write_vhdl_from_env(&Bridge::lowered("host_bridge"));
}
