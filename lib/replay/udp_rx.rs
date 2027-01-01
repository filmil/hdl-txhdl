// SPDX-License-Identifier: Apache-2.0
//! The UDP receive filter, [`UdpRx`], run over frames that pass and frames that
//! each of its checks refuses, for its netlists to be held to (issue 2396).
//! In Rust it is held to what each frame was made to be.
mod common;
use common::Rng;
use std::collections::VecDeque;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, signal, DefaultClock, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::eth::EthByte;
use txhdl_parts::udprx::{UdpCfg, UdpRx};

const MAC: [u8; 6] = [0x02, 0x00, 0x5e, 0x10, 0x20, 0x30];
const IP: [u8; 4] = [10, 0, 0, 2];
/// A multicast group, and the address its frames go to: the group's low 23
/// bits under a fixed prefix.
const GROUP: [u8; 4] = [239, 129, 2, 3];
const GROUP_MAC: [u8; 6] = [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03];
const PORT: u16 = 5000;

/// Random frames after those by hand.
const RANDOM: usize = 100;

/// The bytes at which a good frame is changed, and by what, each to be refused
/// by a check of its own. The header's sum is made right again after all but
/// the last, so that the sum is not what refuses it.
const SPOILT: [(&str, usize, u8); 23] = [
    ("another MAC's first byte", 0, 0x10),
    ("its second", 1, 0x80),
    ("its third", 2, 0x01),
    ("its fourth", 3, 0x20),
    ("its fifth", 4, 0x04),
    ("its last", 5, 0x01),
    ("a type that is not IPv4", 13, 0x06),
    ("a type's high byte", 12, 0x80),
    ("another version", 14, 0x20),
    ("options", 14, 0x03),
    ("a total length too short", 17, 0x3f),
    ("more fragments", 20, 0x20),
    ("a high offset", 20, 0x10),
    ("an offset", 21, 0x01),
    ("TCP", 23, 0x17),
    ("another address's first byte", 30, 0x01),
    ("its second", 31, 0x40),
    ("its third", 32, 0x02),
    ("its last", 33, 0x01),
    ("another port", 37, 0x01),
    ("another port's high byte", 36, 0x01),
    ("a UDP length over the packet's", 38, 0x01),
    ("a bad sum", 24, 0x01),
];

/// Where the IPv4 header's sum is, and the header.
const SUM: usize = 24;

/// The header's sum made right: the ones' complement of the sum of its pairs.
fn sum_right(f: &mut [u8]) {
    (f[SUM], f[SUM + 1]) = (0, 0);
    let pairs = f[14..34].chunks(2);
    let mut s: u32 = pairs
        .map(|p| u32::from(u16::from_be_bytes([p[0], p[1]])))
        .sum();
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    let s = !(s as u16);
    f[SUM..SUM + 2].copy_from_slice(&s.to_be_bytes());
}

/// A good frame to `mac` and `ip`, padded to sixty bytes as the receiver of a
/// short one offers it.
fn frame(mac: [u8; 6], ip: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let n = payload.len() as u16;
    let mut f = mac.to_vec();
    f.extend([2, 0, 0, 0, 0, 0x99, 0x08, 0x00, 0x45, 0]);
    f.extend((28 + n).to_be_bytes());
    f.extend([0x12, 0x34, 0x40, 0, 64, 17, 0, 0, 10, 0, 0, 1]);
    f.extend(ip);
    f.extend(4321u16.to_be_bytes());
    f.extend(PORT.to_be_bytes());
    f.extend((8 + n).to_be_bytes());
    f.extend([0, 0]);
    f.extend(payload);
    f.resize(f.len().max(60), 0);
    sum_right(&mut f);
    f
}

fn cfg(ip: [u8; 4]) -> UdpCfg {
    let [a, b, c, d, e, f] = MAC;
    UdpCfg {
        mac: U::from(u64::from_be_bytes([0, 0, a, b, c, d, e, f])),
        ip: U::from(u32::from_be_bytes(ip)),
        port: U::from(PORT),
    }
}

fn main() {
    let (rx_tx, rx) = chan::<EthByte, DefaultClock>();
    let (tx, tx_rx) = chan::<EthByte, DefaultClock>();
    let (cfg_out, cfg_in) = signal::<UdpCfg, DefaultClock>();
    let (count, passed) = signal::<U<32>, DefaultClock>();
    cfg_out.set(cfg(IP));
    let mut filter = UdpRx::default();
    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<DefaultClock>();
        wave.add("rx", &rx);
        wave.add("cfg", &cfg_in);
        wave.add("filter", &filter);
        wave.add("tx", &tx_rx);
        wave.add("count", &passed);
        wave.start();
    }
    let mut sim = Running::new(filter.run((rx, cfg_in), (tx, count)));

    let mut rng = Rng(0x2396_0004);
    let some = |rng: &mut Rng, n: usize| -> Vec<u8> {
        (0..n).map(|_| rng.bits() as u8).collect()
    };
    // The frames, each with the address the filter is set to and the payload
    // that has to come out, if any.
    let mut frames = VecDeque::<([u8; 4], Vec<u8>, Option<Vec<u8>>)>::new();
    // The longest has a length of more than eight bits in both headers.
    for n in [10, 1, 5, 18, 19, 40, 300] {
        let p = some(&mut rng, n);
        frames.push_back((IP, frame(MAC, IP, &p), Some(p)));
    }
    // The frame ends before its datagram does.
    let p = some(&mut rng, 40);
    let mut cut = frame(MAC, IP, &p);
    cut.truncate(42 + 25);
    frames.push_back((IP, cut, Some(p[..25].to_vec())));
    // An empty datagram, and a frame that ends in its header.
    frames.push_back((IP, frame(MAC, IP, &[]), None));
    frames.push_back((IP, frame(MAC, IP, &[1, 2])[..40].to_vec(), None));
    // One that ends with its header, and a datagram said to be shorter than a
    // UDP header is.
    let p = some(&mut rng, 12);
    frames.push_back((IP, frame(MAC, IP, &p)[..42].to_vec(), None));
    for n in [0, 7] {
        let mut f = frame(MAC, IP, &p);
        f[39] = n;
        frames.push_back((IP, f, None));
    }
    // The datagram's own sum, which is not looked at.
    let mut f = frame(MAC, IP, &p);
    (f[40], f[41]) = (0x12, 0x34);
    frames.push_back((IP, f, Some(p.clone())));
    // To the group: at its address, and at the filter's own; at an address with
    // the bit above the group's 23 set, or with the last byte of another; and
    // to another group, whose low 23 bits are the same.
    frames.push_back((GROUP, frame(GROUP_MAC, GROUP, &p), Some(p.clone())));
    frames.push_back((GROUP, frame(MAC, GROUP, &p), None));
    for (at, by) in [(3, 0x80), (5, 0x01)] {
        let mut mac = GROUP_MAC;
        mac[at] ^= by;
        frames.push_back((GROUP, frame(mac, GROUP, &p), None));
    }
    frames.push_back((GROUP, frame(GROUP_MAC, [239, 1, 2, 3], &p), None));
    // To one address while the filter is set to the group, and the other way
    // round.
    frames.push_back((GROUP, frame(MAC, IP, &p), None));
    frames.push_back((IP, frame(GROUP_MAC, GROUP, &p), None));
    let spoil = |rng: &mut Rng, which: usize, n: usize| -> Vec<u8> {
        let (what, at, by) = SPOILT[which];
        let mut f = frame(MAC, IP, &some(rng, n));
        f[at] ^= by;
        if what != "a bad sum" {
            sum_right(&mut f);
        }
        f
    };
    for which in 0..SPOILT.len() {
        frames.push_back((IP, spoil(&mut rng, which, 20), None));
    }
    for _ in 0..RANDOM {
        let n = 1 + rng.below(35);
        if rng.now(3) {
            // Under four bytes the changed total length would be enough.
            let (which, n) = (rng.below(SPOILT.len()), n.max(4));
            frames.push_back((IP, spoil(&mut rng, which, n), None));
        } else {
            let p = some(&mut rng, n);
            frames.push_back((IP, frame(MAC, IP, &p), Some(p)));
        }
    }
    let total = frames.len();
    let good = frames.iter().filter(|f| f.2.is_some()).count();

    // The bytes still to come out, each with whether it is its datagram's last,
    // and the frame that is being sent.
    let mut want = VecDeque::<(u8, bool)>::new();
    let mut now = VecDeque::<u8>::new();
    let (mut ip, mut quiet, mut t) = (IP, 0, 0);
    while quiet < 30 {
        assert!(t < 20_000, "the filter stopped: {} to go", frames.len());
        // How often, in eighths, a byte is sent and one is taken.
        let (send, take) = [(8, 8), (8, 3), (5, 8), (6, 6)][t / 700 % 4];
        quiet += 1;
        // The next frame, once the filter is set to its address. That changes
        // only when the filter has been quiet for a while.
        if now.is_empty() {
            if let Some((to, _, _)) = frames.front() {
                if *to == ip || quiet > 10 {
                    ip = *to;
                    cfg_out.set(cfg(ip));
                    let (_, f, p) = frames.pop_front().expect("it is there");
                    now = f.into();
                    let p = p.unwrap_or_default();
                    let n = p.len();
                    want.extend(
                        p.into_iter().enumerate().map(|(i, b)| (b, i + 1 == n)),
                    );
                }
            }
        }
        if rx_tx.ready().to_bool() && rng.now(send) {
            if let Some(b) = now.pop_front() {
                rx_tx.send(EthByte {
                    data: U::from(b),
                    last: Bit::from_bool(now.is_empty()),
                });
                quiet = 0;
            }
        }
        if let Some(got) = tx_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let got = (got.data.raw() as u8, got.last.to_bool());
            assert_eq!(Some(got), want.pop_front(), "clock {t}");
            quiet = 0;
        }
        sim.cycle();
        t += 1;
    }
    assert!(want.is_empty(), "{} bytes did not come out", want.len());
    assert!(now.is_empty() && frames.is_empty(), "a frame was not taken");
    assert_eq!(passed.get().raw() as usize, good);
    println!("{total} frames in {t} clocks, {good} datagrams passed on");
    stop();
    txhdl::netlist::write_vhdl_from_env(&UdpRx::lowered("udp_rx"));
}
