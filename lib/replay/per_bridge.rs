// SPDX-License-Identifier: Apache-2.0
//! The peripheral's end of the network on chip, [`PerBridge`], run between
//! hosts and a peripheral that this program plays, for its netlists to be held
//! to (issue 2396).
//!
//! The bridge stands at column 1, row 2, and no host at column 0, row 0: a
//! packet that lost its destination would go there, and would not be missed by
//! a host that stood there.
//!
//! What it is held to in Rust: a request comes out with every field it went in
//! with, under an identifier that is not in use. An answer goes to the node its
//! request came from, under that node's identifier, with every other field as
//! the bridge has it.
mod common;
use common::Rng;
use std::collections::VecDeque;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, DefaultClock, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::bus::axi::{Addr, BurstKind, Resp, B, R, W};
use txhdl_parts::bus::noc::bridge::PerBridge;
use txhdl_parts::bus::noc::pkt::{Chan, Pkt};

const COL: usize = 1;
const ROW: usize = 2;
type P = Pkt<2, 2, 16, 32, 4, 2>;
type Bridge = PerBridge<COL, ROW, 2, 2, 16, 32, 4, 2, 4>;

/// Clocks of random inputs, after the cases by hand and before the end, where
/// what is still owed is answered.
const RANDOM: usize = 8000;
const HAND: usize = 100;
const END: usize = 300;

/// A request, a write or a read of `beats` beats, from the node at `from`. A
/// read may wrap, and no write does, as the host's end lets none through.
fn request(r: &mut Rng, from: (usize, usize), write: bool, beats: usize) -> P {
    use BurstKind::{Fixed, Incr, Wrap};
    P {
        dx: U::from(COL),
        dy: U::from(ROW),
        sx: U::from(from.0),
        sy: U::from(from.1),
        chan: if write { Chan::W } else { Chan::Ar },
        id: U::from(r.below(4)),
        addr: U::from(r.bits() as u16),
        len: U::from(beats - 1),
        size: U::from(r.below(3)),
        burst: [Fixed, Incr, Wrap][r.below(if write { 2 } else { 3 })],
        lock: Bit::from_bool(r.now(4)),
        cache: U::from(r.below(16)),
        prot: U::from(r.below(8)),
        qos: U::from(r.below(16)),
        region: U::from(r.below(16)),
        data: U::from(r.bits()),
        strb: U::from(r.below(16)),
        last: Bit::One,
        resp: Resp::Okay,
    }
}

/// The address phase `p` is to come out as, under the identifier `id`.
fn phase(p: &P, id: U<2>) -> Addr<16, 2> {
    Addr {
        id,
        addr: p.addr,
        len: p.len,
        size: p.size,
        burst: p.burst,
        lock: p.lock,
        cache: p.cache,
        prot: p.prot,
        qos: p.qos,
        region: p.region,
    }
}

/// The packet that answers `p`. The data of a write's answer means nothing and
/// is left at zero.
fn answer(p: &P, data: u32, resp: Resp, last: bool) -> P {
    let write = p.chan == Chan::W;
    P {
        dx: p.sx,
        dy: p.sy,
        sx: U::from(COL),
        sy: U::from(ROW),
        chan: if write { Chan::B } else { Chan::R },
        id: p.id,
        addr: U::from(0u8),
        len: U::from(0u8),
        size: U::from(0u8),
        burst: BurstKind::Incr,
        lock: Bit::Zero,
        cache: U::from(0u8),
        prot: U::from(0u8),
        qos: U::from(0u8),
        region: U::from(0u8),
        data: U::from(if write { 0 } else { data }),
        strb: U::from(0u8),
        last: Bit::from_bool(last),
        resp,
    }
}

fn response(r: &mut Rng) -> Resp {
    [Resp::Okay, Resp::ExOkay, Resp::SlvErr, Resp::DecErr][r.below(4)]
}

fn main() {
    let (req_tx, req) = chan::<P, DefaultClock>();
    let (b_tx, b) = chan::<B<2>, DefaultClock>();
    let (r_tx, r) = chan::<R<32, 2>, DefaultClock>();
    let (aw, aw_rx) = chan::<Addr<16, 2>, DefaultClock>();
    let (ar, ar_rx) = chan::<Addr<16, 2>, DefaultClock>();
    let (w, w_rx) = chan::<W<32, 4>, DefaultClock>();
    let (rsp, rsp_rx) = chan::<P, DefaultClock>();
    let mut bridge = Bridge::default();
    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<DefaultClock>();
        wave.add("req", &req);
        wave.add("b", &b);
        wave.add("r", &r);
        wave.add("bridge", &bridge);
        wave.add("aw", &aw_rx);
        wave.add("ar", &ar_rx);
        wave.add("w", &w_rx);
        wave.add("rsp", &rsp_rx);
        wave.start();
    }
    let mut sim = Running::new(bridge.run((req, b, r), (aw, ar, w, rsp)));

    let mut rng = Rng(0x2396_0001);
    // By hand: a write and a read of four beats, then more requests than there
    // are identifiers, and a read of sixteen beats.
    let mut hand: VecDeque<P> = [
        ((3, 1), true, 1),
        ((2, 3), false, 4),
        ((3, 3), true, 1),
        ((0, 1), false, 1),
        ((1, 0), true, 1),
        ((3, 1), false, 2),
        ((2, 0), false, 16),
    ]
    .into_iter()
    .map(|(from, write, beats)| request(&mut rng, from, write, beats))
    .collect();
    // The requests sent and not yet seen at the peripheral, by kind.
    let (mut writes, mut reads) = (VecDeque::<P>::new(), VecDeque::<P>::new());
    let mut beats = VecDeque::<P>::new();
    // What each identifier of the bridge's is out for, and the beats it owes.
    let mut out: [Option<(P, usize)>; 4] = [None; 4];
    // The writes at the peripheral whose data is not there yet, in their
    // order, and the data whose write is not. Neither is answered.
    let mut bare = VecDeque::<usize>::new();
    let mut loose = 0;
    // The packets that have to come back, a write's answers and a read's beats.
    let (mut want_b, mut want_r) = (VecDeque::<P>::new(), VecDeque::<P>::new());
    let (mut sent, mut back, mut waited, mut both) = (0, 0, 0, 0);
    for t in 0..HAND + RANDOM + END {
        // How often, in eighths, a request is sent, an answer is given and a
        // packet is taken. By hand: no answers until every identifier is out,
        // then a stretch in which the packets are not taken.
        let (send, serve, take) = match t {
            0..=19 => (8, 0, 8),
            20..=29 => (8, 8, 0),
            _ if t < HAND => (8, 8, 8),
            _ if t < HAND + RANDOM => match (t - HAND) / 500 % 4 {
                0 => (6, 5, 6),
                1 => (8, 2, 8),
                2 => (8, 8, 3),
                _ => (8, 8, 8),
            },
            _ => (0, 8, 8),
        };
        if rng.now(send) && req_tx.ready().to_bool() {
            let next = match t < HAND {
                true => hand.pop_front(),
                false => {
                    let node = 1 + rng.below(15);
                    let from = (node % 4, node / 4);
                    let write = rng.now(4);
                    let most = [4, 4, 4, 16][rng.below(4)];
                    let long = if write { 1 } else { 1 + rng.below(most) };
                    Some(request(&mut rng, from, write, long))
                }
            };
            if let Some(p) = next {
                req_tx.send(p);
                sent += 1;
                match p.chan {
                    Chan::W => {
                        writes.push_back(p);
                        beats.push_back(p);
                    }
                    _ => reads.push_back(p),
                }
            }
        }
        // A request at the peripheral, each channel taken on its own.
        if let Some(got) = aw_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let p = writes.pop_front().expect("a write nobody asked for");
            let at = got.id.raw() as usize;
            assert_eq!(got, phase(&p, got.id), "clock {t}");
            assert!(out[at].is_none(), "clock {t}: {at} is in use");
            out[at] = Some((p, 1));
            bare.push_back(at);
        }
        if let Some(got) = w_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let p = beats.pop_front().expect("data nobody sent");
            let want = W {
                data: p.data,
                strb: p.strb,
                last: Bit::One,
            };
            assert_eq!(got, want, "clock {t}");
            loose += 1;
        }
        while loose > 0 && bare.pop_front().is_some() {
            loose -= 1;
        }
        if let Some(got) = ar_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let p = reads.pop_front().expect("a read nobody asked for");
            let at = got.id.raw() as usize;
            assert_eq!(got, phase(&p, got.id), "clock {t}");
            assert!(out[at].is_none(), "clock {t}: {at} is in use");
            out[at] = Some((p, p.len.raw() as usize + 1));
        }
        // The bridge holds up the network while every identifier is out.
        if out.iter().all(|o| o.is_some()) && !req_tx.ready().to_bool() {
            waited += 1;
        }
        // The peripheral answers any of what it has whole, in any order.
        let mut gave = 0;
        for write in [true, false] {
            let room = if write { b_tx.ready() } else { r_tx.ready() };
            let mine: Vec<usize> = (0..4)
                .filter(|i| !bare.contains(i))
                .filter(|i| {
                    out[*i].is_some_and(|(p, _)| (p.chan == Chan::W) == write)
                })
                .collect();
            if mine.is_empty() || !room.to_bool() || !rng.now(serve) {
                continue;
            }
            gave += 1;
            let at = mine[rng.below(mine.len())];
            let (p, left) = out[at].expect("it was chosen for that");
            let (data, resp, last) =
                (rng.bits(), response(&mut rng), left == 1);
            let id = U::from(at);
            if write {
                b_tx.send(B { id, resp });
                want_b.push_back(answer(&p, 0, resp, true));
            } else {
                r_tx.send(R {
                    id,
                    data: U::from(data),
                    resp,
                    last: Bit::from_bool(last),
                });
                want_r.push_back(answer(&p, data, resp, last));
            }
            out[at] = if last { None } else { Some((p, left - 1)) };
        }
        both += usize::from(gave == 2);
        // A packet back on the network, the whole of it.
        if let Some(mut got) = rsp_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let want = match got.chan {
                Chan::B => {
                    got.data = U::from(0u8);
                    want_b.pop_front()
                }
                _ => want_r.pop_front(),
            };
            let want = want.expect("an answer nobody gave");
            // A packet has no comparison of its own.
            let (got, want) = (format!("{got:?}"), format!("{want:?}"));
            assert_eq!(got, want, "clock {t}");
            back += 1;
        }
        sim.cycle();
    }
    assert!(hand.is_empty(), "a case did not run");
    assert!(writes.is_empty() && reads.is_empty(), "a request was lost");
    assert!(
        beats.is_empty() && bare.is_empty(),
        "a write's data was lost"
    );
    assert!(
        out.iter().all(|o| o.is_none()),
        "a request was not answered"
    );
    assert!(want_b.is_empty() && want_r.is_empty(), "an answer was lost");
    assert!(waited > 100, "a request waited {waited} clocks");
    assert!(both > 100, "both answers were offered {both} times");
    println!("{sent} requests, {back} packets back, all to their nodes");
    println!("a request waited for an identifier in {waited} clocks");
    stop();
    txhdl::netlist::write_vhdl_from_env(&Bridge::lowered("per_bridge"));
}
