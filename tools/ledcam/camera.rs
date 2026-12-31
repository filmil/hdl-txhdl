// SPDX-License-Identifier: Apache-2.0
//! A camera with no camera: the part's LEDs, run, filmed by a model of
//! a phone, and read back (issue 2247).
//!
//! The model has the numbers of the design on the issue: a frame rate
//! that is off by up to a percent, jitter on each picture's time, an
//! exposure that averages the LED over its length, a rolling shutter
//! that films each LED at a slightly different time, dropped and
//! repeated pictures, noise, and an exposure that drifts. Its random
//! numbers come from a fixed seed, so a run is the same every time.
use super::track::{self, Film};
use super::*;
use txhdl::comp::{chan, signal, DefaultClock, Running, Unit};
use txhdl::types::U;
use txhdl_parts::ledcam::one::CamOne;
use txhdl_parts::ledcam::read::{encode, idle, Deframer, Event};
use txhdl_parts::ledcam::LedCam;

/// Cycles a symbol in the run; the symbol is a fifteenth of a second,
/// so a cycle is a sixtieth.
const SYM: usize = 4;
const SYMBOL: f64 = 1.0 / 15.0;
const CYCLE: f64 = SYMBOL / SYM as f64;

/// A small random source, splitmix64, so that no crate is needed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in `0..1`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Normal, mean 0, deviation 1.
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit().max(1e-12), self.unit());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

/// The LEDs as the part drove them: for each, the times it changed and
/// the state it changed to, starting dark at time zero.
struct Leds {
    changes: [Vec<(f64, bool)>; 4],
    /// What each line was given, in order, and how far it got.
    sent: [Vec<u8>; 4],
    /// When each line ended each frame it sent, in seconds.
    ends: [Vec<f64>; 4],
}

impl Leds {
    /// How much of `[a, b]` LED `k` was lit, from 0 to 1.
    fn lit(&self, k: usize, a: f64, b: f64) -> f64 {
        let ch = &self.changes[k];
        let mut state = false;
        let mut t = a;
        let mut on = 0.0;
        let start = ch.partition_point(|c| c.0 <= a);
        if start > 0 {
            state = ch[start - 1].1;
        }
        for &(ct, cs) in &ch[start..] {
            if ct >= b {
                break;
            }
            if state {
                on += ct - t;
            }
            t = ct;
            state = cs;
        }
        if state {
            on += b - t;
        }
        on / (b - a).max(1e-9)
    }
}

/// Runs the part for `seconds` with every line given bytes as fast as
/// it takes them, and records its LEDs.
fn run_part(seconds: f64, seed: u64) -> Leds {
    let (tx0, rx0) = chan::<U<8>, DefaultClock>();
    let (tx1, rx1) = chan::<U<8>, DefaultClock>();
    let (tx2, rx2) = chan::<U<8>, DefaultClock>();
    let (tx3, rx3) = chan::<U<8>, DefaultClock>();
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    // 24 s between calibrations, frames of 8, a short frame after 30
    // symbols.
    let mut cam = LedCam::<SYM, 8, 30, 360, 0>::default();
    let seqs = [cam.line0.seq, cam.line1.seq, cam.line2.seq, cam.line3.seq];
    let mut sim =
        Running::new(cam.run((rx0, rx1, rx2, rx3, own, take), pins_o));
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    let txs = [tx0, tx1, tx2, tx3];
    let mut rng = Rng(seed);
    let mut leds = Leds {
        changes: Default::default(),
        sent: Default::default(),
        ends: Default::default(),
    };
    let mut prev = 0u8;
    let mut prev_seq = [0u64; 4];
    let cycles = (seconds / CYCLE) as usize;
    for c in 0..cycles {
        for (k, tx) in txs.iter().enumerate() {
            if tx.ready().to_bool() {
                let b = rng.next() as u8;
                tx.send(U::from(b));
                leds.sent[k].push(b);
            }
        }
        sim.cycle();
        let p = pins.get().raw() as u8;
        for (k, ch) in leds.changes.iter_mut().enumerate() {
            if (p ^ prev) >> k & 1 != 0 {
                ch.push((c as f64 * CYCLE, p >> k & 1 != 0));
            }
        }
        prev = p;
        for (k, (seq, was)) in seqs.iter().zip(prev_seq.iter_mut()).enumerate()
        {
            let q = seq.get().raw() as u64;
            if q != *was {
                leds.ends[k].push(c as f64 * CYCLE);
                *was = q;
            }
        }
    }
    leds
}

/// The phone.
#[derive(Clone, Copy)]
struct Camera {
    fps: f64,
    /// The camera's rate against the board's, as a fraction.
    rate_err: f64,
    /// Deviation of each picture's time, seconds.
    jitter: f64,
    /// Exposure, seconds.
    exposure: f64,
    /// Rolling shutter: LED `k` is filmed `k * roll` seconds later.
    roll: f64,
    /// Chance a picture is dropped.
    drop: f64,
    /// A burst of this many dropped pictures once a minute.
    burst: usize,
    /// Chance a picture repeats the one before.
    repeat: f64,
    /// Noise, as a fraction of the step from dark to lit.
    noise: f64,
    /// How far the exposure drifts, as a fraction.
    drift: f64,
}

const CLEAN: Camera = Camera {
    fps: 30.0,
    rate_err: 0.0,
    jitter: 0.0,
    exposure: 0.002,
    roll: 0.0,
    drop: 0.0,
    burst: 0,
    repeat: 0.0,
    noise: 0.0,
    drift: 0.0,
};

/// The numbers of the design.
const PHONE: Camera = Camera {
    fps: 29.97,
    rate_err: 0.01,
    jitter: 0.002,
    exposure: 0.02,
    roll: 0.0005,
    drop: 0.01,
    burst: 5,
    repeat: 0.005,
    noise: 0.05,
    drift: 0.3,
};

/// Films the LEDs: the series the reader takes, with the true time of
/// each picture kept, and the even times a reader without a times file
/// would assume.
fn film(
    leds: &Leds,
    cam: Camera,
    seconds: f64,
    seed: u64,
) -> (Series, Vec<f64>) {
    film_glowing(leds, cam, seconds, seed, &NO_GLOW)
}

/// No LED's light in another's level.
const NO_GLOW: [[f64; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// `film`, with a part `glow[j][m]` of LED j's light in LED m's level.
fn film_glowing(
    leds: &Leds,
    cam: Camera,
    seconds: f64,
    seed: u64,
    glow: &[[f64; 4]; 4],
) -> (Series, Vec<f64>) {
    let mut rng = Rng(seed);
    let mut s = Series::default();
    let mut even = Vec::new();
    let period = 1.0 / (cam.fps * (1.0 + cam.rate_err));
    let n = (seconds / period) as usize;
    let mut last: Option<[f32; 4]> = None;
    let mut burst_left = 0;
    for i in 0..n {
        let t = 0.5 + i as f64 * period + cam.jitter * rng.normal();
        if cam.burst > 0 && i > 0 && i % (60.0 * cam.fps) as usize == 0 {
            burst_left = cam.burst;
        }
        if burst_left > 0 {
            burst_left -= 1;
            continue;
        }
        if rng.unit() < cam.drop {
            continue;
        }
        let gain = 1.0 + cam.drift * (t * std::f64::consts::TAU / 7.0).sin();
        let levels = if let (true, Some(l)) = (rng.unit() < cam.repeat, last) {
            l
        } else {
            let on: [f64; 4] = std::array::from_fn(|k| {
                let at = t + k as f64 * cam.roll;
                leds.lit(k, at - cam.exposure, at)
            });
            std::array::from_fn(|m| {
                let light: f64 = (0..4).map(|j| glow[j][m] * on[j]).sum();
                let v =
                    gain * (0.1 + 0.8 * light) + 0.8 * cam.noise * rng.normal();
                v as f32
            })
        };
        last = Some(levels);
        // The time of a picture is the middle of its exposure.
        s.times.push(t - cam.exposure / 2.0);
        even.push(s.times.len() as f64 / cam.fps);
        for (out, v) in s.levels.iter_mut().zip(levels.iter()) {
            out.push(*v);
        }
    }
    (s, even)
}

/// Every payload read is a stretch of what was sent, after the one
/// before it: no byte comes out that was not sent. Returns the bytes
/// read.
fn check_sent(line: &Line, sent: &[u8]) -> Result<usize, String> {
    let mut from = 0;
    // With nothing counted lost and no gap, each frame follows the one
    // before it directly.
    let whole = line.lost == 0 && line.gaps == 0;
    for (i, p) in line.payloads.iter().enumerate() {
        if p.is_empty() {
            return Err("an empty payload".into());
        }
        let at = (from..sent.len().saturating_sub(p.len() - 1))
            .find(|&i| sent[i..i + p.len()] == p[..])
            .ok_or_else(|| {
                format!("a payload of {} bytes was never sent", p.len())
            })?;
        if whole && i > 0 && at != from {
            return Err(format!(
                "{} bytes missing before frame {i}, and none counted lost",
                at - from
            ));
        }
        from = at + p.len();
    }
    Ok(line.payloads.iter().map(|p| p.len()).sum())
}

/// With a clean camera every frame that was sent whole while filmed is
/// read, and none is lost.
#[test]
fn clean_camera_reads_everything() {
    let secs = 60.0;
    let leds = run_part(secs, 1);
    let (s, _) = film(&leds, CLEAN, secs - 1.0, 2);
    let r = decode(&s, SYMBOL);
    assert!(r.ordered, "the calibration orders the LEDs");
    assert!(r.calibrations >= 2, "{} calibrations", r.calibrations);
    let m = r.measured.expect("a symbol time measured");
    assert!((m - SYMBOL).abs() < SYMBOL * 0.05, "measured symbol {m}");
    assert!(
        (r.symbol - SYMBOL).abs() < 1e-12,
        "the given symbol is kept"
    );
    println!("calibrations at {:?} s", r.calibrations_at);
    for (k, l) in r.lines.iter().enumerate() {
        println!(
            "line {k}: {} bytes, {} frames, {} lost, {} bad ending at {:?} s",
            l.bytes.len(),
            l.frames,
            l.lost,
            l.bad,
            l.bad_at
        );
    }
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        assert_eq!(l.lost, 0, "line {k}");
        // A calibration is not data, and the reader does not count it
        // as a bad stretch.
        assert_eq!(l.bad, 0, "line {k}");
        // About a byte a second, less the first frame, which the reader
        // joins in the middle. The first run, 2026-12-28, read 64, 56,
        // 56 and 56 bytes on lines 0 to 3, none lost.
        assert!(n >= 45, "line {k}: {n} bytes");
    }
}

/// With the phone of the design and the pictures' times, nothing is
/// given out that was not sent, most of it is read, and every frame
/// missed is counted.
#[test]
fn phone_with_times() {
    let secs = 120.0;
    let leds = run_part(secs, 3);
    let (s, _) = film(&leds, PHONE, secs - 1.0, 4);
    let r = decode(&s, SYMBOL);
    assert!(r.ordered);
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        println!(
            "line {k}: {n} bytes, {} frames, {} bad, {} lost",
            l.frames, l.bad, l.lost
        );
        // The floor is under the lowest of the run with this seed,
        // 2026-12-28: 96, 104, 96 and 112 bytes on lines 0 to 3, with
        // 3, 2, 5 and 2 frames lost.
        assert!(n >= 88, "line {k}: {n} bytes");
        // Every frame missed between two read is counted: the frames
        // read and lost are the frames the line ended between the
        // first picture and the last, give or take those at the ends.
        let (t0, t1) = (s.times[0], s.times[s.times.len() - 1]);
        let filmed = leds.ends[k].iter().filter(|&&t| t > t0 && t < t1).count();
        let seen = l.frames + l.lost;
        assert!(
            seen <= filmed && filmed - seen <= 4,
            "line {k}: {seen} frames read or counted lost, {filmed} sent"
        );
    }
}

/// The same pictures read as if they were evenly spaced: a dropped
/// picture puts the reader out by half a symbol, and it reads much
/// less. This is what the times file is for.
#[test]
fn phone_without_times_does_worse() {
    let secs = 120.0;
    let leds = run_part(secs, 3);
    let (mut s, even) = film(&leds, PHONE, secs - 1.0, 4);
    let with: usize =
        decode(&s, SYMBOL).lines.iter().map(|l| l.bytes.len()).sum();
    s.times = even;
    let r = decode(&s, SYMBOL);
    let mut without = 0;
    for (k, l) in r.lines.iter().enumerate() {
        // Still nothing that was not sent, up to the CRC's rate.
        match check_sent(l, &leds.sent[k]) {
            Ok(n) => without += n,
            Err(e) => println!("line {k}, without times: {e}"),
        }
    }
    println!("bytes read with times {with}, without {without}");
    assert!(without * 2 < with, "with {with}, without {without}");
}

/// Pictures in: the spots are found where the LEDs are, and their
/// levels follow the LEDs.
#[test]
fn spots_in_pictures() {
    let secs = 30.0;
    let leds = run_part(secs, 5);
    let (s, _) = film(&leds, CLEAN, secs - 1.0, 6);
    let mut rng = Rng(7);
    let (w, h) = (24, 8);
    // LED k is a square of two by two at column 3 + 6 * PLACE[k], row
    // 3, so that left to right they are not in their order and only the
    // calibration can put them right; the board around them is dim and
    // noisy.
    const PLACE: [usize; 4] = [2, 0, 3, 1];
    let pics: Vec<Picture> = (0..s.times.len())
        .map(|i| {
            let mut grey: Vec<f32> = (0..w * h)
                .map(|_| 0.1 + 0.01 * rng.normal() as f32)
                .collect();
            for (k, level) in s.levels.iter().enumerate() {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    grey[(3 + dy) * w + 3 + 6 * PLACE[k] + dx] = level[i];
                }
            }
            Picture {
                width: w,
                height: h,
                grey,
                rgb: Vec::new(),
            }
        })
        .collect();
    let spots = find_spots(&pics).expect("four spots");
    for (k, spot) in spots.iter().enumerate() {
        assert_eq!(spot.pixels.len(), 4, "spot {k}");
        // The k-th spot from the left is the LED placed there.
        let led = PLACE.iter().position(|&c| c == k).expect("placed");
        let i = s.times.len() / 2;
        assert!((spot.level(&pics[i]) - s.levels[led][i]).abs() < 1e-6);
    }
    let series = Series {
        times: s.times.clone(),
        levels: std::array::from_fn(|k| {
            pics.iter().map(|p| spots[k].level(p)).collect()
        }),
    };
    let r = decode(&series, SYMBOL);
    assert!(r.ordered);
    for (k, l) in r.lines.iter().enumerate() {
        check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        assert!(l.frames >= 2, "line {k}: {} frames", l.frames);
    }
}

/// A PGM and a PPM, written here, read back.
#[test]
fn pnm_files() {
    let mut pgm = b"P5\n# a comment\n3 2\n255\n".to_vec();
    pgm.extend([0u8, 51, 255, 102, 153, 204]);
    let p = parse_pnm(&pgm).expect("a PGM");
    assert_eq!((p.width, p.height), (3, 2));
    assert!((p.grey[1] - 0.2).abs() < 1e-6);
    let mut ppm = b"P6 1 1 65535\n".to_vec();
    ppm.extend([0xff, 0xff, 0, 0, 0, 0]);
    let p = parse_pnm(&ppm).expect("a PPM");
    assert!((p.grey[0] - 1.0 / 3.0).abs() < 1e-6);
    assert!(parse_pnm(b"P2 1 1 255\n0").is_err());
}

/// The rate of damaged frames that pass the CRC, measured: frames with
/// random symbols flipped, a fixed seed, and enough of them to see it.
/// The design states about one in 256; anything up to twice that is
/// taken as agreeing with it.
#[test]
fn crc_lets_through_about_one_in_256() {
    let mut rng = Rng(11);
    let (mut damaged, mut passed) = (0usize, 0usize);
    for _ in 0..40_000 {
        let payload: Vec<u8> = (0..8).map(|_| rng.next() as u8).collect();
        let seq = (rng.next() & 15) as u8;
        let mut run = (false, 0u8);
        let mut syms = idle(&mut run);
        let frame_at = syms.len();
        syms.extend(encode(seq, &payload, &mut run));
        let end = syms.len();
        syms.extend(idle(&mut run));
        // Four flipped symbols inside the frame, after its flag.
        for _ in 0..4 {
            let i = frame_at + 8 + (rng.next() as usize) % (end - frame_at - 8);
            syms[i] = !syms[i];
        }
        let mut d = Deframer::new();
        let mut bad = false;
        let mut wrong = false;
        for &s in &syms {
            match d.push(s) {
                Some(Event::Frame { seq: q, payload: p }) => {
                    if q != seq || p != payload {
                        wrong = true;
                    }
                }
                Some(Event::Bad) => bad = true,
                None => {}
            }
        }
        if bad || wrong {
            damaged += 1;
        }
        if wrong {
            passed += 1;
        }
    }
    let rate = passed as f64 / damaged as f64;
    println!("{passed} of {damaged} damaged frames passed, {rate:.5}");
    assert!(damaged > 30_000);
    assert!(rate < 2.0 / 256.0, "rate {rate}");
}

/// A line parked for longer than data is ever dark: the last frame
/// before it parks and the first after it starts again are both read.
/// The zero that ends the closing flag, and the zero that begins the
/// next flag, are each part of the long dark run.
#[test]
fn a_long_park_keeps_the_frames_either_side() {
    for dark in [7usize, 9, 16, 40] {
        let mut run = (false, 0u8);
        let mut sym: Vec<bool> = Vec::new();
        // Two flags first: the first run is cut by the first picture.
        sym.extend(idle(&mut run));
        sym.extend(idle(&mut run));
        sym.extend(encode(3, b"before", &mut run));
        sym.extend(idle(&mut run));
        sym.extend(std::iter::repeat_n(false, dark));
        let mut run = (false, 0u8);
        sym.extend(encode(4, b"after", &mut run));
        sym.extend(idle(&mut run));
        sym.extend(idle(&mut run));
        // Four pictures a symbol, a symbol of a second.
        let times: Vec<f64> =
            (0..sym.len() * 4).map(|i| i as f64 / 4.0).collect();
        let states: Vec<Option<bool>> =
            (0..sym.len() * 4).map(|i| Some(sym[i / 4])).collect();
        let l = decode_line(&runs(&times, &states), &times, 1.0);
        assert_eq!(
            l.payloads,
            vec![b"before".to_vec(), b"after".to_vec()],
            "dark {dark}: {l:?}"
        );
        assert_eq!((l.lost, l.bad), (0, 0), "dark {dark}");
    }
}

/// One line's symbols, four pictures a symbol at a symbol a second, at
/// the levels a phone gives, with its noise, read through the
/// thresholds and the runs as the pictures would be.
fn line_through_pictures(
    sym: &[bool],
    noise: f64,
    seed: u64,
    lit: &[usize],
) -> Line {
    let mut rng = Rng(seed);
    let times: Vec<f64> = (0..sym.len() * 4).map(|i| i as f64 / 4.0).collect();
    let levels: Vec<f32> = (0..sym.len() * 4)
        .map(|i| {
            let on = if sym[i / 4] || lit.contains(&i) {
                1.0
            } else {
                0.0
            };
            (0.1 + 0.8 * on + 0.8 * noise * rng.normal()) as f32
        })
        .collect();
    let states = binarize(&times, &levels, WINDOW);
    decode_line(&runs(&times, &states), &times, 1.0)
}

/// A line parked far longer than the thresholds' window, with a phone's
/// noise: the dark stays dark, rather than its noise being stretched to
/// the full range and read as edges, and the frames either side are
/// read.
#[test]
fn a_long_noisy_park_stays_dark() {
    for dark in [30usize, 100, 166] {
        let mut run = (false, 0u8);
        let mut sym: Vec<bool> = Vec::new();
        for _ in 0..4 {
            sym.extend(idle(&mut run));
        }
        sym.extend(encode(3, b"before", &mut run));
        sym.extend(idle(&mut run));
        sym.extend(std::iter::repeat_n(false, dark));
        let mut run = (false, 0u8);
        sym.extend(encode(4, b"after", &mut run));
        for _ in 0..4 {
            sym.extend(idle(&mut run));
        }
        let l = line_through_pictures(&sym, 0.05, dark as u64, &[]);
        assert_eq!(
            l.payloads,
            vec![b"before".to_vec(), b"after".to_vec()],
            "dark {dark}: {l:?}"
        );
        assert_eq!((l.lost, l.bad), (0, 0), "dark {dark}");
    }
}

/// A flag whose six ones a camera saw late to end: the first two or
/// three of the four pictures of the dark symbol after them still lit,
/// so the run measures 6.5 or 6.75 symbols and rounds to seven, while
/// the edges after it keep their places. It is taken as six, and the
/// frames either side are read.
#[test]
fn a_late_flag_end_is_still_a_flag() {
    for late in [2usize, 3] {
        let mut run = (false, 0u8);
        let mut sym: Vec<bool> = Vec::new();
        for _ in 0..4 {
            sym.extend(idle(&mut run));
        }
        sym.extend(encode(3, b"one", &mut run));
        // The flag between the two frames: its last zero is the first
        // dark symbol after its ones.
        let two = encode(4, b"two", &mut run);
        let ones = two.iter().position(|&b| b).expect("a flag");
        let end = sym.len() + ones + 6;
        sym.extend(two);
        for _ in 0..4 {
            sym.extend(idle(&mut run));
        }
        let lit: Vec<usize> = (0..late).map(|j| end * 4 + j).collect();
        let l = line_through_pictures(&sym, 0.0, 1, &lit);
        assert_eq!(
            l.payloads,
            vec![b"one".to_vec(), b"two".to_vec()],
            "{late} pictures late: {l:?}"
        );
        assert_eq!((l.lost, l.bad), (0, 0), "{late} pictures late");
    }
}

/// A film as a phone held by hand gives it, made up: a board with the
/// four LEDs and two steady lights beside them on a textured ground, a
/// screen nearer the phone, full of sharp letters, that moves by a third
/// more than the board and changes its page every few seconds, the glow
/// of a lit LED on its neighbours, a drift of some 20 pixels and a turn
/// of about a degree, a drifting exposure and noise (issue 2283).
struct HandFilm {
    width: usize,
    height: usize,
    pictures: Vec<Vec<u8>>,
}

/// The LEDs in the board's pixels: LED k is at column `LED_X +
/// LED_STEP * HAND_PLACE[k]`, so that left to right they are not in
/// their order.
const LED_X: f64 = 200.0;
const LED_Y: f64 = 160.0;
const LED_STEP: f64 = 10.0;
const LED_R: f64 = 2.5;
const HAND_PLACE: [usize; 4] = [2, 0, 3, 1];
/// A lit LED's glow on its neighbour, as a part of the step from dark to
/// lit: what the first real film showed.
///
/// A stronger glow makes a lit LED's neighbours read lit in its slot of
/// the calibration, so that the strict rule may find no order; the rule
/// by rise is tried then (issue 2297). `a_handheld_film_through_a_strong_glow`
/// reads this film at 0.22, and at 0.35 names the limit.
const GLOW: f64 = 0.12;

/// How far the hand-held video's gain swings about 1, as a phone's
/// exposure follows the light.
const HAND_SWING: f64 = 0.2;

/// The hand-held video's gain at time `t`: `1 + swing * sin(2 pi t / 7)`.
fn hand_gain(t: f64, swing: f64) -> f64 {
    1.0 + swing * (std::f64::consts::TAU * t / 7.0).sin()
}

impl HandFilm {
    fn new(leds: &Leds, times: &[f64], seed: u64) -> Self {
        Self::glowing(leds, times, seed, GLOW)
    }

    /// The film with `glow` at the next LED.
    fn glowing(leds: &Leds, times: &[f64], seed: u64, glow: f64) -> Self {
        Self::made(leds, times, seed, glow, HAND_SWING)
    }

    /// The video with `glow` at the next LED and the camera's gain
    /// swinging by `swing` about 1, as `hand_gain` gives it.
    fn made(
        leds: &Leds,
        times: &[f64],
        seed: u64,
        glow: f64,
        swing: f64,
    ) -> Self {
        let (width, height) = (480usize, 270usize);
        let mut rng = Rng(seed);
        // The board's ground, larger than the picture by the drift.
        let (bw, bh) = (width + 80, height + 80);
        let ph: [f64; 4] = std::array::from_fn(|_| rng.unit() * 6.3);
        let ground: Vec<f32> = (0..bw * bh)
            .map(|i| {
                let (x, y) = ((i % bw) as f64, (i / bw) as f64);
                (0.22
                    + 0.07
                        * (x * 0.21 + ph[0]).sin()
                        * (y * 0.17 + ph[1]).sin()
                    + 0.05 * ((x + y) * 0.43 + ph[2]).sin()
                    + 0.04 * ((x - 2.0 * y) * 0.11 + ph[3]).sin())
                    as f32
            })
            .collect();
        // The glow falls off so that it is GLOW at the next LED.
        let sigma2 = (LED_STEP / 1.5).powi(2);
        let glow_amp = glow / (-(LED_STEP * LED_STEP) / (2.0 * sigma2)).exp();
        let exposure = 0.01;
        let mut pictures = Vec::with_capacity(times.len());
        for (i, &t) in times.iter().enumerate() {
            let mut prng = Rng(seed ^ (i as u64).wrapping_mul(0x9e37_79b9));
            let tau = std::f64::consts::TAU;
            let dx = 12.0 * (tau * t / 9.0).sin()
                + 5.0 * (tau * t / 3.7).sin()
                + 0.7 * prng.normal();
            let dy = 8.0 * (tau * t / 7.0 + 1.0).sin()
                + 3.0 * (tau * t / 2.3).sin()
                + 0.7 * prng.normal();
            let turn = 0.017 * (tau * t / 11.0).sin();
            let (c, s) = (turn.cos(), turn.sin());
            let gain = hand_gain(t, swing);
            let lit: [f64; 4] =
                std::array::from_fn(|k| leds.lit(k, t - exposure, t));
            let page = (t / 6.0) as u64;
            let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
            let mut pic = Vec::with_capacity(width * height);
            for v in 0..height {
                for u in 0..width {
                    // The picture's pixel, turned back about the middle.
                    let (ru, rv) = (u as f64 - cx, v as f64 - cy);
                    let (tx, ty) =
                        (c * ru + s * rv + cx, -s * ru + c * rv + cy);
                    // On the screen, which moves by a third more.
                    let (sx, sy) = (tx - dx * 4.0 / 3.0, ty - dy * 4.0 / 3.0);
                    let level = if (20.0..150.0).contains(&sx)
                        && (20.0..120.0).contains(&sy)
                    {
                        // Letters: cells of 4 by 6, each a 3 by 5 glyph of
                        // bits from the page and the cell.
                        let (cxl, cyl) = ((sx as i64) / 4, (sy as i64) / 6);
                        let (gx, gy) = ((sx as i64) % 4, (sy as i64) % 6);
                        let mut h = Rng((cxl as u64).wrapping_mul(73_856_093)
                            ^ (cyl as u64).wrapping_mul(19_349_663)
                            ^ page.wrapping_mul(83_492_791));
                        let bits = h.next();
                        let on = gx < 3
                            && gy < 5
                            && (bits >> (gy * 3 + gx)) & 1 == 1;
                        (0.8 + 0.05 * (t * 0.7).sin())
                            * if on { 0.95 } else { 0.2 }
                    } else {
                        let (bx, by) = (tx - dx + 40.0, ty - dy + 40.0);
                        let g = if bx >= 0.0
                            && by >= 0.0
                            && (bx as usize) < bw
                            && (by as usize) < bh
                        {
                            ground[by as usize * bw + bx as usize] as f64
                        } else {
                            0.2
                        };
                        let (lx, ly) = (tx - dx, ty - dy);
                        let mut val = g;
                        // Two steady lights.
                        for ax in [LED_X - 25.0, LED_X + 55.0] {
                            let d = ((lx - ax).powi(2) + (ly - LED_Y).powi(2))
                                .sqrt();
                            val += 0.7 * (3.5 - d).clamp(0.0, 1.0);
                        }
                        for (k, &l) in lit.iter().enumerate() {
                            let ex = LED_X + LED_STEP * HAND_PLACE[k] as f64;
                            let d2 = (lx - ex).powi(2) + (ly - LED_Y).powi(2);
                            let disc =
                                (LED_R + 0.5 - d2.sqrt()).clamp(0.0, 1.0);
                            val += 0.7 * l * disc;
                            val += 0.7
                                * l
                                * glow_amp
                                * (-d2 / (2.0 * sigma2)).exp()
                                * (1.0 - disc);
                        }
                        val
                    };
                    let x = gain * level + 0.02 * prng.normal();
                    pic.push((x.clamp(0.0, 1.0) * 255.0) as u8);
                }
            }
            pictures.push(pic);
        }
        HandFilm {
            width,
            height,
            pictures,
        }
    }
}

impl track::Film for HandFilm {
    fn count(&self) -> usize {
        self.pictures.len()
    }
    fn picture(&self, i: usize) -> Result<Picture, String> {
        Ok(Picture {
            width: self.width,
            height: self.height,
            grey: self.pictures[i].iter().map(|&b| b as f32 / 255.0).collect(),
            rgb: Vec::new(),
        })
    }
}

/// The share of each LED in each other's level that the reader measured
/// in the real film's two calibrations, `[j][m]` that of LED j in LED m.
const REAL_GLOW: [[f64; 4]; 4] = [
    [1.0, 0.25, 0.06, 0.09],
    [0.17, 1.0, 0.36, 0.13],
    [0.06, 0.16, 1.0, 0.20],
    [0.03, 0.05, 0.18, 1.0],
];

/// The real film's shares turned end for end, so that the larger lie on
/// the other side, and a test does not rest on one film's numbers.
const OTHER_GLOW: [[f64; 4]; 4] = [
    [1.0, 0.18, 0.05, 0.03],
    [0.20, 1.0, 0.16, 0.06],
    [0.13, 0.36, 1.0, 0.17],
    [0.09, 0.06, 0.25, 1.0],
];

/// Levels filmed with each glow and several noise seeds: the glow the
/// reader measures in the calibrations is the one put in, every line is
/// read right, and more frames come with it taken out than left in.
#[test]
fn a_glow_is_measured_and_taken_out() {
    let secs = 60.0;
    let leds = run_part(secs + 1.0, 41);
    // Every case is read and printed before any is judged, so that a
    // failure shows all six.
    let mut cases = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for (name, glow) in [("real", &REAL_GLOW), ("other", &OTHER_GLOW)] {
        for seed in [42, 43, 44] {
            let (s, _) = film_glowing(&leds, PHONE, secs, seed, glow);
            let r = decode(&s, SYMBOL);
            let why = if r.calibrations == 0 {
                Some("no calibration found".to_string())
            } else if !r.ordered {
                Some(format!("{} calibrations, none in order", r.calibrations))
            } else if r.glow.is_none() {
                Some(format!("in order by {:?}, no glow measured", r.rule))
            } else {
                None
            };
            if let Some(why) = why {
                println!("glow {name}, seed {seed}: {why}");
                failed.push(format!("{name} {seed}: {why}"));
                continue;
            }
            let g = r.glow.expect("measured");
            // The errors with their sign, measured less put in: if they
            // lean one way in every case, the choice of the purest
            // picture biases them; if both ways, it is noise.
            let (mut worst, mut at, mut sum) = (0.0f64, (0, 0), 0.0f64);
            for j in 0..4 {
                for m in (0..4).filter(|&m| m != j) {
                    let e = g[j][m] - glow[j][m];
                    sum += e;
                    if e.abs() > worst {
                        (worst, at) = (e.abs(), (j, m));
                    }
                }
            }
            let signed = g[at.0][at.1] - glow[at.0][at.1];
            let mut frames = 0;
            for (k, l) in r.lines.iter().enumerate() {
                if let Err(e) = check_sent(l, &leds.sent[k]) {
                    failed.push(format!("{name} {seed}, line {k}: {e}"));
                }
                if l.frames < 2 {
                    failed.push(format!(
                        "{name} {seed}, line {k}: {} frames",
                        l.frames
                    ));
                }
                frames += l.frames;
            }
            let left = decode_at(&s, SYMBOL, true, false);
            let left_frames: usize = left
                .lines
                .iter()
                .enumerate()
                .filter(|(k, l)| check_sent(l, &leds.sent[*k]).is_ok())
                .map(|(_, l)| l.frames)
                .sum();
            println!(
                "glow {name}, seed {seed}, in order by {:?}: shares off by \
                 {signed:+.3} at most, that of LED {} in LED {}, {:.3} for {:.3}, and by \
                 {:+.3} on the mean of the twelve; {frames} frames taken \
                 out, {left_frames} left in",
                r.rule.expect("ordered"),
                at.0,
                at.1,
                g[at.0][at.1],
                glow[at.0][at.1],
                sum / 12.0
            );
            cases.push((name, seed, worst, frames, left_frames));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    for (name, seed, worst, frames, left_frames) in cases {
        assert!(worst < GLOW_OFF, "{name} {seed}: shares off by {worst:.3}");
        // More frames with the glow taken out than with it left in:
        // the first run read 27 against 5.
        assert!(
            frames > left_frames,
            "{name} {seed}: {frames} against {left_frames}"
        );
    }
}

/// A film held by hand through a glow stronger than the real film's on
/// both sides, where the strict rule may find no order (issue 2297).
///
/// At 0.22 at the next LED: the LEDs are found and put in order, every
/// line reads right, and the glow is measured within GLOW_OFF of what was
/// put in, on the next LED, and under it on the others. The first run
/// measured one share at 0.310 for 0.22, 0.09 off and so just inside.
///
/// At 0.35 it is a limit, not a pass: the first run found and followed
/// the four but read them in no order, with one spot seven pixels where
/// the others were nine. Only that no text is wrong is asked, every text
/// read on any line being one some LED sent; what was found is printed.
///
/// The two glows are two tests, so that they run side by side.
#[test]
fn a_handheld_film_through_a_strong_glow_of_0_22() {
    let _t = Timed::new("a_handheld_film_through_a_strong_glow_of_0_22");
    let failed = through_a_strong_glow(0.22);
    assert!(failed.is_empty(), "{failed:#?}");
}

/// See [`a_handheld_film_through_a_strong_glow_of_0_22`]: a limit.
#[test]
fn a_handheld_film_through_a_strong_glow_of_0_35() {
    let _t = Timed::new("a_handheld_film_through_a_strong_glow_of_0_35");
    let failed = through_a_strong_glow(0.35);
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Prints how long a test took when it ends, passed or failed, so that a
/// slower test shows in the log.
struct Timed(&'static str, std::time::Instant);

impl Timed {
    fn new(name: &'static str) -> Self {
        Timed(name, std::time::Instant::now())
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        println!("{}: {:.1} s", self.0, self.1.elapsed().as_secs_f64());
    }
}

/// The film of [`a_handheld_film_through_a_strong_glow_of_0_22`] read
/// through `glow`: what failed.
fn through_a_strong_glow(glow: f64) -> Vec<String> {
    let secs = 40.0;
    let leds = run_part(secs + 1.0, 21);
    let (s, _) = film(&leds, PHONE, secs, 22);
    let mut failed: Vec<String> = Vec::new();
    {
        let limit = glow > 0.3;
        let hand = HandFilm::glowing(&leds, &s.times, 23, glow);
        let read = track::read_film(
            &hand,
            &s.times,
            SYMBOL,
            &track::Options::default(),
        );
        let (r, found, _) = match read {
            Ok(x) => x,
            Err(e) => {
                println!("strong glow {glow}: {e}");
                if !limit {
                    failed.push(format!("glow {glow}: {e}"));
                }
                return failed;
            }
        };
        println!(
            "strong glow {glow}: {:?}, in order by {:?}, places {:?}",
            found.method, r.rule, found.places
        );
        // No text wrong, whatever the order: each read on any line was
        // sent by some LED.
        for (k, l) in r.lines.iter().enumerate() {
            for p in &l.payloads {
                let sent = !p.is_empty()
                    && leds
                        .sent
                        .iter()
                        .any(|sent| sent.windows(p.len()).any(|w| w == &p[..]));
                if !sent {
                    failed.push(format!(
                        "glow {glow}, line {k}: {:?} was never sent",
                        String::from_utf8_lossy(p)
                    ));
                }
            }
            println!("  line {k}: {} frames", l.frames);
        }
        if limit {
            return failed;
        }
        if !r.ordered {
            failed.push(format!("glow {glow}: not in order"));
            return failed;
        }
        let Some(g) = r.glow else {
            failed.push(format!("glow {glow}: no glow measured"));
            return failed;
        };
        for j in 0..4 {
            for k in (0..4).filter(|&k| k != j) {
                let share = g[r.order[j]][r.order[k]];
                let apart = HAND_PLACE[j].abs_diff(HAND_PLACE[k]);
                println!("  line {j} in line {k}, {apart} apart: {share:.3}");
                let want = if apart == 1 { glow } else { 0.0 };
                if (share - want).abs() >= GLOW_OFF {
                    failed.push(format!(
                        "glow {glow}: line {j} in {k}: {share:.3} for {want}"
                    ));
                }
            }
        }
        for (k, l) in r.lines.iter().enumerate() {
            if let Err(e) = check_sent(l, &leds.sent[k]) {
                failed.push(format!("glow {glow}, line {k}: {e}"));
            }
            if l.frames < 2 {
                failed.push(format!(
                    "glow {glow}, line {k}: {} frames",
                    l.frames
                ));
            }
        }
    }
    failed
}

/// The unmixing undoes a mix that is strongly one-sided, 0.4 one way and
/// nothing the other, so that a transposed or scaled inverse would show:
/// levels mixed by it come back as they were. A mix too near singular is
/// refused.
#[test]
fn unglow_undoes_a_one_sided_mix() {
    let mut shares = NO_GLOW;
    shares[0][1] = 0.4;
    shares[1][2] = 0.4;
    shares[2][3] = 0.4;
    let dark = [0.1, 0.12, 0.08, 0.11];
    let own: [Vec<f32>; 4] = [
        vec![0.0, 0.8, 0.0, 0.8],
        vec![0.0, 0.0, 0.7, 0.7],
        vec![0.6, 0.0, 0.0, 0.6],
        vec![0.0, 0.5, 0.5, 0.0],
    ];
    let mixed = Series {
        times: vec![0.0, 0.1, 0.2, 0.3],
        levels: std::array::from_fn(|m| {
            (0..4)
                .map(|i| {
                    let light: f64 =
                        (0..4).map(|j| shares[j][m] * own[j][i] as f64).sum();
                    (dark[m] + light) as f32
                })
                .collect()
        }),
    };
    let back = unglow(&mixed, &shares, &dark).expect("undone");
    for m in 0..4 {
        for i in 0..4 {
            let want = dark[m] as f32 + own[m][i];
            assert!(
                (back.levels[m][i] - want).abs() < 1e-5,
                "LED {m}, picture {i}: {} for {want}",
                back.levels[m][i]
            );
        }
    }
    // Two LEDs each wholly in the other: no inverse.
    let mut singular = NO_GLOW;
    singular[0][1] = 1.0;
    singular[1][0] = 1.0;
    assert!(unglow(&mixed, &singular, &dark).is_none());
}

/// How far a share measured in the calibrations may be from the one put
/// in. The camera's exposure of 20 ms, its rolling shutter and its noise
/// move the purest picture of a slot. The first run of the cases that
/// were read in order gave a largest error of +0.082, +0.054 and −0.066,
/// and means over the twelve shares of +0.005, +0.013 and −0.007: both
/// ways, so noise and no bias from choosing the purest picture. The
/// bound stands a little over the largest. It guards against a change
/// that makes the measuring worse; the texts read guard the rest.
const GLOW_OFF: f64 = 0.1;

/// A film held by hand is followed, and its LEDs are chosen by their
/// calibration from among the letters of a screen and steady lights;
/// the rule for a camera that stands still reads next to nothing of it.
#[test]
fn a_handheld_film_with_a_screen() {
    let _t = Timed::new("a_handheld_film_with_a_screen");
    let secs = 40.0;
    let leds = run_part(secs + 1.0, 21);
    let (s, _) = film(&leds, PHONE, secs, 22);
    let hand = HandFilm::new(&leds, &s.times, 23);
    let (r, found, _) =
        track::read_film(&hand, &s.times, SYMBOL, &track::Options::default())
            .expect("read");
    println!(
        "handheld: {:?}, moved {} px, {} candidates, places {:?}, in \
         order by {:?}",
        found.method, found.moved, found.candidates, found.places, r.rule
    );
    assert_eq!(found.method, track::Method::Followed);
    assert!(r.ordered, "a calibration in order");
    // The glow is measured: GLOW on the next LED on the board, and next
    // to nothing on the others.
    let g = r.glow.expect("the glow measured");
    for j in 0..4 {
        for k in (0..4).filter(|&k| k != j) {
            let share = g[r.order[j]][r.order[k]];
            let apart = HAND_PLACE[j].abs_diff(HAND_PLACE[k]);
            println!("handheld glow of line {j} in line {k}, {apart} apart: {share:.3}");
            if apart == 1 {
                assert!(
                    (share - GLOW).abs() < 0.08,
                    "line {j} in {k}: {share:.3}"
                );
            } else {
                assert!(share < 0.08, "line {j} in {k}: {share:.3}");
            }
        }
    }
    // The film drifts by more than an LED is wide, and the four places
    // are the row of LEDs: on one line, LED_STEP apart.
    assert!(found.moved >= 10, "moved only {} px", found.moved);
    let mut xs: Vec<f32> = found.places.iter().map(|p| p.0).collect();
    xs.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    for k in 1..4 {
        let gap = xs[k] - xs[k - 1];
        assert!((gap - LED_STEP as f32).abs() <= 2.0, "places {xs:?}");
    }
    let ys: Vec<f32> = found.places.iter().map(|p| p.1).collect();
    let (lo, hi) = ys
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), &y| (a.min(y), b.max(y)));
    assert!(hi - lo <= 3.0, "rows {ys:?}");
    let mut frames = 0;
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        println!(
            "handheld, line {k}: {n} bytes, {} frames, {} lost, {} bad",
            l.frames, l.lost, l.bad
        );
        frames += l.frames;
        assert!(l.frames >= 2, "line {k}: {} frames", l.frames);
    }
    // Today's rule, the four widest-changing places, unfollowed.
    let mut ranges = Ranges::default();
    for i in 0..hand.count() {
        ranges
            .add(&hand.picture(i).expect("picture"))
            .expect("same size");
    }
    let spots = ranges.spots().expect("four places");
    let mut levels: [Vec<f32>; 4] = Default::default();
    for i in 0..hand.count() {
        let p = hand.picture(i).expect("picture");
        for (k, spot) in spots.iter().enumerate() {
            levels[k].push(spot.level(&p));
        }
    }
    let series = Series {
        times: s.times.clone(),
        levels,
    };
    let old = decode(&series, SYMBOL);
    let old_frames: usize = old.lines.iter().map(|l| l.frames).sum();
    println!("handheld, read as standing still: {old_frames} frames");
    assert!(old_frames * 4 <= frames, "{old_frames} against {frames}");
}

/// A still film read the new way finds the same LEDs as before: the
/// still camera loses nothing by the following.
#[test]
fn a_still_film_is_followed_by_nothing() {
    struct Still {
        pics: Vec<Picture>,
    }
    impl track::Film for Still {
        fn count(&self) -> usize {
            self.pics.len()
        }
        fn picture(&self, i: usize) -> Result<Picture, String> {
            Ok(self.pics[i].clone())
        }
    }
    let secs = 30.0;
    let leds = run_part(secs, 5);
    let (s, _) = film(&leds, CLEAN, secs - 1.0, 6);
    let mut rng = Rng(7);
    let (w, h) = (48, 16);
    const PLACE: [usize; 4] = [2, 0, 3, 1];
    // A ground with no period, so that only one shift fits it.
    let ground: Vec<f32> =
        (0..w * h).map(|_| 0.1 + 0.05 * rng.unit() as f32).collect();
    let pics: Vec<Picture> = (0..s.times.len())
        .map(|i| {
            let mut grey: Vec<f32> = ground
                .iter()
                .map(|g| g + 0.01 * rng.normal() as f32)
                .collect();
            for (k, level) in s.levels.iter().enumerate() {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    grey[(6 + dy) * w + 6 + 9 * PLACE[k] + dx] = level[i];
                }
            }
            Picture {
                width: w,
                height: h,
                grey,
                rgb: Vec::new(),
            }
        })
        .collect();
    let film = Still { pics };
    let (r, found, _) =
        track::read_film(&film, &s.times, SYMBOL, &track::Options::default())
            .expect("read");
    assert_eq!(found.method, track::Method::Followed);
    assert_eq!(found.moved, 0);
    assert!(r.ordered);
    for (k, l) in r.lines.iter().enumerate() {
        check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        assert!(l.frames >= 2, "line {k}: {} frames", l.frames);
        let (x, _, _) = found.places[k];
        let want = (6 + 9 * PLACE[k]) as f32 + 0.5;
        assert!((x - want).abs() <= 1.0, "line {k} at {x}, not {want}");
    }
}

/// A red LED as a phone sees it: lit, white in the middle, where the
/// camera is full, and red around it; dark, it gives back the white
/// light of the room, by as much as the hand turns it, a different
/// amount in every picture. In grey a dark LED then flickers over most
/// of the range a lit one has, and the reader reads at most a quarter
/// as much; in red a dark LED is near 0, and it reads every line.
#[test]
fn a_red_led_is_read_by_its_colour() {
    struct Colour {
        pics: Vec<Picture>,
    }
    impl track::Film for Colour {
        fn count(&self) -> usize {
            self.pics.len()
        }
        fn picture(&self, i: usize) -> Result<Picture, String> {
            Ok(self.pics[i].clone())
        }
    }
    let secs = 30.0;
    let leds = run_part(secs, 11);
    let (s, _) = film(&leds, CLEAN, secs - 1.0, 12);
    let mut rng = Rng(13);
    let (w, h) = (48, 16);
    const PLACE: [usize; 4] = [2, 0, 3, 1];
    let ground: Vec<f32> =
        (0..w * h).map(|_| 0.1 + 0.05 * rng.unit() as f32).collect();
    let pics: Vec<Picture> = (0..s.times.len())
        .map(|i| {
            let mut rgb: Vec<f32> = ground
                .iter()
                .flat_map(|&g| {
                    let g = g + 0.01 * rng.normal() as f32;
                    [g, g, g]
                })
                .collect();
            for (k, level) in s.levels.iter().enumerate() {
                let lit = level[i].clamp(0.0, 1.0);
                let shine = 0.3 + 0.6 * rng.unit() as f32;
                let (cx, cy) = ((7 + 9 * PLACE[k]) as i32, 7i32);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let at =
                            ((cy + dy) as usize * w + (cx + dx) as usize) * 3;
                        let on = if (dx, dy) == (0, 0) {
                            [1.0, 1.0, 1.0]
                        } else {
                            [0.9, 0.15, 0.15]
                        };
                        let off = if (dx, dy) == (0, 0) {
                            shine
                        } else {
                            0.8 * shine
                        };
                        for c in 0..3 {
                            rgb[at + c] = lit * on[c] + (1.0 - lit) * off;
                        }
                    }
                }
            }
            let grey = rgb
                .chunks_exact(3)
                .map(|c| c.iter().sum::<f32>() / 3.0)
                .collect();
            Picture {
                width: w,
                height: h,
                grey,
                rgb,
            }
        })
        .collect();
    let film = Colour { pics };
    let (r, found, _) =
        track::read_film(&film, &s.times, SYMBOL, &track::Options::default())
            .expect("read");
    assert_eq!(found.method, track::Method::Followed);
    assert_eq!(found.plane, track::Plane::Red);
    assert!(r.ordered);
    let mut frames = 0;
    for (k, l) in r.lines.iter().enumerate() {
        check_sent(l, &leds.sent[k])
            .unwrap_or_else(|e| panic!("line {k}: {e}"));
        assert!(l.frames >= 2, "line {k}: {} frames", l.frames);
        frames += l.frames;
    }
    let grey_only = track::Options {
        planes: vec![track::Plane::Grey],
        ..Default::default()
    };
    let (g, _, _) =
        track::read_film(&film, &s.times, SYMBOL, &grey_only).expect("read");
    let grey_frames: usize = g.lines.iter().map(|l| l.frames).sum();
    println!("red LEDs: {frames} frames in red, {grey_frames} in grey alone");
    assert!(grey_frames * 4 <= frames, "{grey_frames} against {frames}");
}

/// The four levels the reader took from a real film of the board, in
/// the red plane, one line a picture: its time and the four levels, in
/// line order. The phone was held by hand; the operator allowed these
/// numbers, and nothing else of the film, into the repository.
const HANDHELD_RED: &str = include_str!("testdata/handheld-red-levels.txt");

/// The fewest texts the levels of the real film must give: a little
/// under the 28 that the reader read from them with the glow taken out,
/// all there are. With it left in, it read 20. The way the glow is
/// measured was worked out on this same film, though from its
/// calibrations and not from its texts.
const HANDHELD_FLOOR: usize = 26;

/// The real film's levels, as a series in line order.
fn handheld_red() -> Series {
    let mut times = Vec::new();
    let mut levels: [Vec<f32>; 4] = Default::default();
    for (n, line) in HANDHELD_RED.lines().enumerate() {
        let f: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(f.len(), 5, "line {}: {line}", n + 1);
        times.push(f[0].parse::<f64>().expect("a time"));
        for k in 0..4 {
            levels[k].push(f[k + 1].parse::<f32>().expect("a level"));
        }
    }
    Series { times, levels }
}

/// The texts of a reading of the real film, counted: each must be its
/// own LED's digit and a count above the one before, or the test fails.
fn handheld_texts(r: &Report, what: &str) -> usize {
    let mut texts = 0;
    for (k, l) in r.lines.iter().enumerate() {
        let mut last: Option<u8> = None;
        for p in &l.payloads {
            let text = String::from_utf8_lossy(p);
            let count = text
                .strip_prefix(&format!("L{k} "))
                .and_then(|c| u8::from_str_radix(c, 16).ok())
                .unwrap_or_else(|| {
                    panic!("{what}, line {k}: {text:?} is wrong")
                });
            assert!(
                last.is_none_or(|n| count > n),
                "{what}, line {k}: {count:02x} after {last:?}"
            );
            last = Some(count);
            texts += 1;
        }
    }
    texts
}

/// The real film's levels decode to the texts the board sent, each with
/// its own LED's digit and the counts rising, and none wrong.
#[test]
fn a_real_handheld_film_in_red() {
    let series = handheld_red();
    let r = decode(&series, SYMBOL);
    assert!(r.ordered, "a calibration in order");
    println!("real film, glow measured: {:?}", r.glow);
    assert!(r.glow.is_some(), "the glow measured in the calibrations");
    let left = decode_at(&series, SYMBOL, true, false);
    let left_texts = handheld_texts(&left, "glow left in");
    for (k, l) in r.lines.iter().enumerate() {
        println!("real film, line {k}: {} texts", l.payloads.len());
    }
    let texts = handheld_texts(&r, "glow taken out");
    println!("real film: {texts} texts, {left_texts} with the glow left in");
    assert!(texts >= HANDHELD_FLOOR, "{texts} texts");
}

/// A part of the real film, read with the glow taken out and left in: the first must give no fewer texts, and none wrong.
fn handheld_part(what: &str, series: &Series) -> (Report, usize, usize) {
    let r = decode(series, SYMBOL);
    let left = decode_at(series, SYMBOL, true, false);
    let (out, kept) = (handheld_texts(&r, what), handheld_texts(&left, what));
    println!(
        "{what}: {} calibrations, glow {}, {out} texts taken out, {kept} left in",
        r.calibrations,
        if r.glow.is_some() { "taken out" } else { "not measured" }
    );
    assert!(out >= kept, "{what}: {out} texts against {kept}");
    (r, out, kept)
}

fn handheld_cut(series: &Series, from: f64, to: f64) -> Series {
    let idx: Vec<usize> = (0..series.times.len())
        .filter(|&i| (from..to).contains(&series.times[i]))
        .collect();
    Series {
        times: idx.iter().map(|&i| series.times[i]).collect(),
        levels: std::array::from_fn(|k| {
            idx.iter().map(|&i| series.levels[k][i]).collect()
        }),
    }
}

/// Each half of the real film holds one calibration: the glow is then
/// measured from that one alone, and neither half reads worse for it.
#[test]
fn one_calibration_is_enough_and_does_no_harm() {
    let series = handheld_red();
    let at = decode_at(&series, SYMBOL, true, false).calibrations_at;
    assert_eq!(at.len(), 2, "two calibrations in the film: {at:?}");
    let mid = (at[0] + at[1]) / 2.0;
    for (what, part) in [
        ("first half", handheld_cut(&series, 0.0, mid)),
        ("second half", handheld_cut(&series, mid, f64::MAX)),
    ] {
        let (r, out, _) = handheld_part(what, &part);
        assert!(r.ordered, "{what}: the calibration in order");
        assert_eq!(r.calibrations, 1, "{what}: one calibration");
        assert!(r.glow.is_some(), "{what}: the glow measured from it");
        assert!(out > 0, "{what}: no texts");
    }
}

/// A calibration read wrong: in the second half, with its one
/// calibration, the next LED is made to rise with the first in the
/// first's slot. By half the first's rise, more than any glow seen, the
/// share is over GLOW_MAX or the order is lost, and nothing is taken
/// out. By a fifth, the share is measured wrong but taken, and the
/// unmixing runs on it. Either way the film must read no worse than
/// with the glow left in.
#[test]
fn a_calibration_read_wrong_does_no_harm() {
    let series = handheld_red();
    let at = decode_at(&series, SYMBOL, true, false).calibrations_at;
    let mut half = handheld_cut(&series, (at[0] + at[1]) / 2.0, f64::MAX);
    let plain = decode_at(&half, SYMBOL, true, false);
    assert!(plain.ordered, "the half's calibration in order");
    let (a, b) = (plain.order[0], plain.order[1]);
    let start =
        plain.calibrations_at[0] + plain.symbol * (CAL_ON + CAL_OFF) as f64;
    let dark = half.levels[a].iter().copied().fold(f32::MAX, f32::min);
    let clean = half.clone();
    for (what, by) in [("by a half", 0.5f32), ("by a fifth", 0.2)] {
        half = clean.clone();
        for i in 0..half.times.len() {
            let t = half.times[i];
            if (start - plain.symbol..start + plain.symbol * 3.0).contains(&t) {
                let rise = (half.levels[a][i] - dark).max(0.0);
                half.levels[b][i] += by * rise;
            }
        }
        let (r, _, _) =
            handheld_part(&format!("a calibration read wrong {what}"), &half);
        // Spoiled by a half, the calibration may give no order at all,
        // as the doc above allows; by a fifth it must still give one.
        if by < 0.3 {
            assert!(r.ordered, "{what}: the calibration in order");
        }
        println!("  {what}: in order by {:?}", r.rule);
        if let Some(g) = r.glow {
            println!("  share of line 0 in line 1 measured {:.3}", g[a][b]);
        }
    }
}

/// The board's design, `LedBoard`, run for `seconds`: its LEDs as the
/// board lights them, a pin low for a lit LED, and the pins as they
/// are, which a design of the wrong polarity would show.
fn run_board(seconds: f64) -> (Leds, Leds) {
    use txhdl_parts::ledcam::board::{LedBoard, POL};
    let (own_o, own) = signal::<U<4>, DefaultClock>();
    let (take_o, take) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    let mut board = LedBoard::<SYM>::default();
    own_o.set(U::from(0u8));
    take_o.set(U::from(15u8));
    let mut sim = Running::new(board.run((own, take), pins_o));
    let empty = || Leds {
        changes: Default::default(),
        sent: Default::default(),
        ends: Default::default(),
    };
    let (mut lit, mut raw) = (empty(), empty());
    let (mut prev_lit, mut prev_raw) = (0u8, 0u8);
    for c in 0..(seconds / CYCLE) as usize {
        sim.cycle();
        let p = pins.get().raw() as u8;
        let t = c as f64 * CYCLE;
        for (leds, prev, cur) in [
            (&mut lit, &mut prev_lit, p ^ POL as u8),
            (&mut raw, &mut prev_raw, p),
        ] {
            for (k, ch) in leds.changes.iter_mut().enumerate() {
                if (cur ^ *prev) >> k & 1 != 0 {
                    ch.push((t, cur >> k & 1 != 0));
                }
            }
            *prev = cur;
        }
    }
    (lit, raw)
}

/// The count a payload carries if it is exactly line `k`'s text, as
/// the board sends it: `L<k> ` and two lowercase hexadecimal digits.
fn board_count(p: &[u8], k: usize) -> Option<u8> {
    let s = std::str::from_utf8(p).ok()?;
    let n = s.strip_prefix(&format!("L{k} "))?;
    let n = u8::from_str_radix(n, 16).ok()?;
    (txhdl_parts::ledcam::board::text(k, n) == p).then_some(n)
}

/// The counts of line `k`'s texts, in the order read; an error for any
/// payload that is not one.
fn board_counts(line: &Line, k: usize) -> Result<Vec<u8>, String> {
    line.payloads
        .iter()
        .map(|p| {
            board_count(p, k).ok_or_else(|| {
                format!(
                    "line {k}: {:?} is not its text",
                    String::from_utf8_lossy(p)
                )
            })
        })
        .collect()
}

/// Every text read is line `k`'s, the counts rise, by no more than the
/// texts a line can send in `seconds`, and where the reader found no
/// gap the counts it skipped are the frames it counts lost. Returns how
/// many texts were read.
fn check_board_line(line: &Line, k: usize, seconds: f64) -> usize {
    let n = board_counts(line, k).unwrap_or_else(|e| panic!("{e}"));
    // A text is at least 60 symbols, 4 s.
    let most = (seconds / 4.0) as usize + 1;
    let mut skipped = 0;
    for w in n.windows(2) {
        let d = w[1].wrapping_sub(w[0]) as usize;
        assert!(
            (1..=most).contains(&d),
            "line {k}: count {} after {}, in {seconds} s",
            w[1],
            w[0]
        );
        skipped += d - 1;
    }
    if line.gaps == 0 {
        assert_eq!(skipped, line.lost, "line {k}: skipped and lost");
    }
    n.len()
}

/// A payload is a text only as the board writes it: an uppercase
/// digit, another line's digit or a short count is not, and says so.
#[test]
fn board_text_is_exact() {
    assert_eq!(board_count(b"L2 1f", 2), Some(0x1f));
    for p in [&b"L2 1F"[..], b"L3 1f", b"L2 f", b"L2 1f "] {
        assert_eq!(board_count(p, 2), None, "{p:?}");
    }
    let line = Line {
        payloads: vec![b"L2 1F".to_vec()],
        ..Line::default()
    };
    assert!(board_counts(&line, 2).is_err());
}

/// The board's design filmed by a clean camera for a minute: the
/// calibrations order the LEDs, and every text sent while filmed is
/// read, on its own line, none lost.
#[test]
fn board_clean_camera() {
    let secs = 60.0;
    let (leds, _) = run_board(secs);
    let (s, _) = film(&leds, CLEAN, secs - 1.0, 11);
    let r = decode(&s, SYMBOL);
    assert!(r.ordered, "the calibration orders the LEDs");
    assert!(r.calibrations >= 2, "{} calibrations", r.calibrations);
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_board_line(l, k, secs);
        println!(
            "clean, line {k}: {n} texts, {} lost, {} bad: {:?}",
            l.lost,
            l.bad,
            String::from_utf8_lossy(&l.bytes)
        );
        assert_eq!((l.lost, l.bad), (0, 0), "line {k}");
        assert!(n >= 8, "line {k}: {n} texts");
    }
}

/// The same with the phone of the design, for a minute, and for the
/// half minute the operator films, from 37 s in, so that the film
/// starts in the middle of things.
#[test]
fn board_phone() {
    let secs = 75.0;
    let (leds, _) = run_board(secs);
    let (s, _) = film(&leds, PHONE, secs - 1.0, 12);
    let r = decode(&s, SYMBOL);
    assert!(r.ordered);
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_board_line(l, k, secs);
        println!(
            "phone, line {k}: {n} texts, {} lost, {} bad, {} gaps",
            l.lost, l.bad, l.gaps
        );
        // The floors are from the model's own numbers on this 74 s
        // film, 11 or 12 texts, at most 2 lost and 3 bad a line, with
        // room for a change of the model's noise.
        assert!(n >= 9, "line {k}: {n} texts");
        assert!(l.lost <= 4, "line {k}: {} lost", l.lost);
        assert!(l.bad <= 5, "line {k}: {} bad", l.bad);
    }
    let keep: Vec<usize> = (0..s.times.len())
        .filter(|&i| s.times[i] >= 37.0 && s.times[i] < 67.0)
        .collect();
    let half = Series {
        times: keep.iter().map(|&i| s.times[i]).collect(),
        levels: std::array::from_fn(|k| {
            keep.iter().map(|&i| s.levels[k][i]).collect()
        }),
    };
    let r = decode(&half, SYMBOL);
    assert!(r.ordered, "a calibration in the half minute");
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_board_line(l, k, 30.0);
        println!("phone, 30 s, line {k}: {n} texts, {} lost", l.lost);
        assert!(n >= 2, "line {k}: {n} texts in 30 s");
    }
}

/// A fault planted: the pins filmed as if a high pin lit the LED, the
/// design of the wrong polarity. No text comes out, so a board whose
/// polarity is wrong fails the test rather than passing it.
#[test]
fn board_wrong_polarity_reads_nothing() {
    let secs = 60.0;
    let (_, raw) = run_board(secs);
    let (s, _) = film(&raw, CLEAN, secs - 1.0, 13);
    let r = decode(&s, SYMBOL);
    // Each payload on its own, against all four lines' texts.
    let mut good = 0;
    for (k, l) in r.lines.iter().enumerate() {
        let here = l
            .payloads
            .iter()
            .filter(|p| (0..4).any(|j| board_count(p, j).is_some()))
            .count();
        println!("inverted, line {k}: {} frames, {here} texts", l.frames);
        good += here;
    }
    assert_eq!(good, 0, "texts read with the wrong polarity");
}

/// A fault planted: LEDs 1 and 2 change places in the picture, as two
/// wires swapped would put them. The calibration puts them right, and
/// each line still reads its own text.
#[test]
fn board_two_leds_exchanged() {
    let secs = 60.0;
    let (leds, _) = run_board(secs);
    let (mut s, _) = film(&leds, CLEAN, secs - 1.0, 14);
    s.levels.swap(1, 2);
    let r = decode(&s, SYMBOL);
    assert!(r.ordered, "the calibration orders the LEDs");
    for (k, l) in r.lines.iter().enumerate() {
        let n = check_board_line(l, k, secs);
        assert!(n >= 8, "line {k}: {n} texts");
    }
}

/// Pictures of the board's design as the phone of the design films it,
/// for 40 s, written as PGM files with a list of their times, for a
/// video made from them to try the steps that turn a phone's video
/// into pictures (ledcam/VIDEO.md). Only when `LEDCAM_PICTURES` is
/// set, into the test's undeclared outputs: a run that makes the video
/// asks for them, and CI does not.
#[test]
fn board_pictures_for_a_video() {
    if std::env::var_os("LEDCAM_PICTURES").is_none() {
        return;
    }
    let dir = PathBuf::from(
        std::env::var_os("TEST_UNDECLARED_OUTPUTS_DIR").expect("outputs"),
    )
    .join("pictures");
    std::fs::create_dir_all(&dir).expect("the directory");
    let secs = 41.0;
    let (leds, _) = run_board(secs);
    let (s, _) = film(&leds, PHONE, secs - 1.0, 15);
    let mut rng = Rng(16);
    // Each LED a square of six by six, not in their order from the
    // left, on a dim and noisy board.
    const PLACE: [usize; 4] = [1, 3, 0, 2];
    let (w, h) = (160, 90);
    let mut times = String::new();
    for (i, &t) in s.times.iter().enumerate() {
        let mut grey: Vec<f32> = (0..w * h)
            .map(|_| 0.1 + 0.01 * rng.normal() as f32)
            .collect();
        for (k, level) in s.levels.iter().enumerate() {
            for dy in 0..6 {
                for dx in 0..6 {
                    grey[(42 + dy) * w + 30 + 30 * PLACE[k] + dx] = level[i];
                }
            }
        }
        let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
        pgm.extend(grey.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
        let name = format!("{:06}.pgm", i + 1);
        std::fs::write(dir.join(&name), pgm).expect("a picture");
        times.push_str(&format!("{name} {t:.6}\n"));
    }
    std::fs::write(dir.join("model_times.txt"), times).expect("the times");
}

/// The LEDs of `LedLevels`, as the documents give them: the dark, the
/// calibration and the staircase, each level a PWM of `PWM_PER_SYMBOL`
/// periods a symbol, short against the camera's exposure, as the
/// board's 390 kHz is (issue 2282).
fn levels_leds(seconds: f64) -> Leds {
    use txhdl_parts::ledcam::levels::{level, DARK, DUTY, PERIOD, ROUND, STEP};
    use txhdl_parts::ledcam::CAL_LEN;
    const PWM_PER_SYMBOL: usize = 64;
    let period = SYMBOL / PWM_PER_SYMBOL as f64;
    let mut leds = Leds {
        changes: Default::default(),
        sent: Default::default(),
        ends: Default::default(),
    };
    let mut state = [false; 4];
    let mut push = |leds: &mut Leds, k: usize, t: f64, on: bool| {
        if state[k] != on {
            leds.changes[k].push((t, on));
            state[k] = on;
        }
    };
    for n in 0..(seconds / SYMBOL) as usize {
        let pos = n % ROUND;
        for p in 0..PWM_PER_SYMBOL {
            let t0 = n as f64 * SYMBOL + p as f64 * period;
            for k in 0..4 {
                let duty = if pos < DARK {
                    0.0
                } else if pos < DARK + CAL_ON {
                    1.0
                } else if pos < DARK + CAL_ON + CAL_OFF {
                    0.0
                } else if pos < DARK + CAL_LEN {
                    let alone = (pos - DARK - CAL_ON - CAL_OFF) / CAL_EACH;
                    if alone == k {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    let s = (pos - DARK - CAL_LEN) / STEP;
                    DUTY[level(k, s)] as f64 / PERIOD as f64
                };
                if duty > 0.0 {
                    push(&mut leds, k, t0, true);
                }
                if duty < 1.0 {
                    push(&mut leds, k, t0 + duty * period, false);
                }
            }
        }
    }
    leds
}

/// The whole way, before a bitstream: a handheld film of `LedLevels`,
/// in pictures, read by the reader, and its levels counted. The reader
/// must find the four by their calibration, though the staircase goes
/// between two levels less often than text does, and every LED's four
/// levels must come out in their order.
#[test]
fn a_film_of_brightness_levels_is_read_and_counted() {
    let _t = Timed::new("a_film_of_brightness_levels_is_read_and_counted");
    let secs = 60.0;
    let leds = levels_leds(secs + 1.0);
    let (s, _) = film(&leds, PHONE, secs, 52);
    let hand = HandFilm::new(&leds, &s.times, 53);
    let (r, found, series) =
        track::read_film(&hand, &s.times, SYMBOL, &track::Options::default())
            .expect("read");
    println!(
        "levels film: {:?}, {} calibrations, ordered {}",
        found.method, r.calibrations, r.ordered
    );
    assert!(r.ordered, "the LEDs found and ordered by a calibration");
    // In the right order, by the LEDs' real places: line k is LED k,
    // which stands at HAND_PLACE[k] in the row. Row 0 of the staircase,
    // all four lit alike for 16 symbols, must not pass for a
    // calibration.
    for (j, pj) in HAND_PLACE.iter().enumerate() {
        for (k, pk) in HAND_PLACE.iter().enumerate().skip(j + 1) {
            let (xj, xk) = (found.places[j].0, found.places[k].0);
            let right = if pj < pk { xj < xk } else { xj > xk };
            assert!(
                right,
                "lines {j} and {k} at {:?}, the LEDs at {HAND_PLACE:?}",
                found.places
            );
        }
    }
    // As `ledcam` writes levels.txt, and as `ledlevels` reads it.
    let mut text = String::new();
    for (i, t) in series.times.iter().enumerate() {
        text.push_str(&format!("{t:.6}"));
        for l in &series.levels {
            text.push_str(&format!(" {:.4}", l[i]));
        }
        text.push('\n');
    }
    let f = super::levels::parse(&text).expect("levels");
    let steps = super::levels::steps(&f, SYMBOL);
    print!("{}", super::levels::report(&steps));
    let mut rounds: Vec<usize> = steps.iter().map(|s| s.round).collect();
    rounds.dedup();
    println!("levels film: {} rounds counted", rounds.len());
    // Five whole rounds fit in the 60 s.
    assert!(rounds.len() >= 4, "{} rounds counted", rounds.len());
    let lv = super::levels::levels(&steps);
    assert_eq!(lv.len(), 16, "four levels of four LEDs");
    for k in 0..4 {
        let shares: Vec<f64> =
            lv.iter().filter(|l| l.led == k).map(|l| l.share).collect();
        for l in 1..4 {
            assert!(
                shares[l] > shares[l - 1],
                "LED {k}: levels {shares:?} out of order"
            );
        }
    }
}

/// The LEDs of `LedCombos` for `seconds`, its round's table as PWM of 64
/// periods a symbol, each period lit for its code's share.
fn combos_leds(seconds: f64) -> Leds {
    use txhdl_parts::ledcam::combos::{duty, order, symbol, PERIOD, ROUND};
    const PWM_PER_SYMBOL: usize = 64;
    let period = SYMBOL / PWM_PER_SYMBOL as f64;
    let o = order();
    let mut leds = Leds {
        changes: Default::default(),
        sent: Default::default(),
        ends: Default::default(),
    };
    let mut state = [false; 4];
    let mut push = |leds: &mut Leds, k: usize, t: f64, on: bool| {
        if state[k] != on {
            leds.changes[k].push((t, on));
            state[k] = on;
        }
    };
    for n in 0..(seconds / SYMBOL) as usize {
        let codes = symbol(n % ROUND, &o);
        for p in 0..PWM_PER_SYMBOL {
            let t0 = n as f64 * SYMBOL + p as f64 * period;
            for (k, &c) in codes.iter().enumerate() {
                let d = duty(c) as f64 / PERIOD as f64;
                if d > 0.0 {
                    push(&mut leds, k, t0, true);
                }
                if d < 1.0 {
                    push(&mut leds, k, t0 + d * period, false);
                }
            }
        }
    }
    leds
}

/// A hand-held video of `LedCombos`, 80 s as the operator is asked
/// for, in pictures made with seed `seed` (the picture times) and
/// `seed + 1` (the hand), the gain swinging by `swing`, read by the
/// reader. Prints the report and each symbol read wrong at two levels
/// and each combination left out; gives the blocks.
fn combos_video(seed: u64, swing: f64) -> Vec<super::combos::Block> {
    let secs = 80.0;
    let leds = combos_leds(secs + 1.0);
    let (s, _) = film(&leds, PHONE, secs, seed);
    let hand = HandFilm::made(&leds, &s.times, seed + 1, GLOW, swing);
    let (r, found, series) =
        track::read_film(&hand, &s.times, SYMBOL, &track::Options::default())
            .expect("read");
    println!(
        "combinations video, seeds {seed}/{}, swing {swing}: {:?}, {} calibrations, ordered {}",
        seed + 1,
        found.method,
        r.calibrations,
        r.ordered
    );
    assert!(r.ordered, "the LEDs found and ordered by a calibration");
    let mut text = String::new();
    for (i, t) in series.times.iter().enumerate() {
        text.push_str(&format!("{t:.6}"));
        for l in &series.levels {
            text.push_str(&format!(" {:.4}", l[i]));
        }
        text.push('\n');
    }
    let f = super::levels::parse(&text).expect("levels");
    let b = super::combos::blocks(&f, SYMBOL);
    print!("{}", super::combos::report(&b));
    for k in 0..4 {
        for line in super::combos::explain(&f, &b, SYMBOL, k, &[0, 4]).lines() {
            println!("seeds {seed}/{}: {line}", seed + 1);
        }
    }
    let mut numbers: Vec<usize> = b.iter().map(|b| b.number).collect();
    numbers.sort();
    numbers.dedup();
    assert_eq!(
        numbers,
        vec![0, 1, 2, 3, 4],
        "seeds {seed}/{}: every block, named",
        seed + 1
    );
    b
}

/// Combinations an 80 s video may leave out, for two reasons. A burst
/// of five dropped pictures, once a minute in the camera model, is a
/// sixth of a second, two and a half symbols: up to three left out, and
/// the video holds one burst. And a single dropped picture leaves out
/// the symbol whose other picture is less than half inside it, which the
/// reader no longer reads from: up to three more such, each a symbol
/// whose two pictures straddle its edges, in the camera model's drops.
const BURST_LEFT_OUT: usize = 6;

/// The whole way, before a bitstream: a hand-held video of `LedCombos`,
/// 80 s as the operator is asked for, in pictures, read by the reader,
/// and its blocks counted, the camera's gain still. All five blocks must
/// be found and named, at most `BURST_LEFT_OUT` combinations left out,
/// and at two levels, dark and full, no symbol read wrong; the other
/// counts are printed, since the camera model has no clipping and they
/// say nothing of a phone.
#[test]
fn a_video_of_every_combination_is_read_and_counted() {
    let b = combos_video(62, 0.0);
    let left: usize = b.iter().map(|b| b.skipped).sum();
    assert!(left <= BURST_LEFT_OUT, "{left} left out");
    for k in 0..4 {
        let (bad, all) = super::combos::wrong(&b, k, &[0, 4]);
        assert!(all >= 5 * 2 * 125 / 5 * 9 / 10, "LED {k}: {all} judged");
        assert_eq!(bad, 0, "LED {k}: {bad} of {all} wrong at two levels");
    }
}

/// The same with the gain swinging as `HAND_SWING`, for four seed pairs,
/// counts printed, nothing held but the blocks found. A gain swing
/// within a block is not followed yet: the reader's thresholds are its
/// block's header, and in this model the swing costs up to 3 in 1,000
/// at two levels (issue 2317). Run by hand:
///   bazel test //tools/ledcam:ledcam_test --test_output=all
///     --test_arg=--ignored --test_arg=swinging_gain
#[test]
#[ignore = "four videos of 80 s; run by hand, see the comment"]
fn videos_with_a_swinging_gain_are_counted() {
    for seed in [62, 72, 82, 92] {
        combos_video(seed, HAND_SWING);
    }
}

/// The board's text round, as the first real video's phone would have
/// seen it, from that video's own numbers: its pictures' times, gaps and
/// all; each LED's darkest and brightest, the 2nd and 98th hundredths of
/// its levels; and the glow its calibrations measured. Each picture takes
/// in the symbols it overlaps for half the time to the next, and gets a
/// noise of up to 3 % of the LED's way either side, the same each run.
/// The video starts 200 symbols into a round. The four LEDs are given to
/// the reader shuffled.
fn real_text_series(shuffle: [usize; 4]) -> (Series, f64) {
    use txhdl_parts::ledcam::round::{round, FULL};
    use txhdl_parts::ledcam::text::MESSAGE;
    let real = handheld_red();
    let r = decode(&real, SYMBOL);
    let glow = r.glow.expect("the real video's glow");
    let sym = r.symbol;
    let n = real.times.len();
    let bounds: [(f64, f64); 4] = std::array::from_fn(|k| {
        let mut v: Vec<f64> =
            real.levels[k].iter().map(|&x| x as f64).collect();
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
        (at(0.02), at(0.98))
    });
    let sent = round(MESSAGE, board_lit());
    let exposure = exposure_of(&real.times);
    // What LED k gave off from time a to time b, as a share of full.
    let shown = |k: usize, a: f64, b: f64| -> f64 {
        let (mut t, mut sum) = (a, 0.0);
        while t < b {
            let i = ((t / sym).floor() as i64 + 200).max(0) as usize;
            let end = (((t / sym).floor() + 1.0) * sym).min(b);
            sum += (end - t) * sent[i % sent.len()][k] as f64 / FULL as f64;
            t = end.max(t + 1e-12);
        }
        sum / (b - a)
    };
    let mut seed: u64 = 0x2282;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    let mut levels: [Vec<f32>; 4] = Default::default();
    for &t in &real.times {
        let own: [f64; 4] = std::array::from_fn(|k| shown(k, t, t + exposure));
        let mut seen = [0.0; 4];
        for (k, s) in seen.iter_mut().enumerate() {
            let (lo, hi) = bounds[k];
            // All four lit reach the brightest, glow included.
            let all: f64 = 1.0
                + (0..4).filter(|&j| j != k).map(|j| glow[j][k]).sum::<f64>();
            let rise = (hi - lo) / all;
            let light = own[k]
                + (0..4)
                    .filter(|&j| j != k)
                    .map(|j| glow[j][k] * own[j])
                    .sum::<f64>();
            *s = lo + rise * (light + 0.03 * noise());
        }
        for (c, l) in levels.iter_mut().enumerate() {
            l.push(seen[shuffle[c]] as f32);
        }
    }
    assert_eq!(levels[0].len(), n);
    (
        Series {
            times: real.times.clone(),
            levels,
        },
        sym,
    )
}

/// The LEDs put in order by the round's prefix, not the old calibration,
/// and the board's text read whole through the tool's path from levels
/// to text, on the first real video's own times, levels and glow.
#[test]
fn the_board_text_through_the_real_videos_numbers() {
    use txhdl_parts::ledcam::text::MESSAGE;
    let shuffle = [2, 0, 3, 1];
    let (series, sym) = real_text_series(shuffle);
    let r = decode(&series, SYMBOL);
    println!(
        "board text: {} calibrations, rule {:?}, slots {:?}, order {:?}",
        r.calibrations, r.rule, r.layout, r.order
    );
    assert_eq!(r.layout, Some(Layout::Prefix), "in order by the prefix");
    for k in 0..4 {
        assert_eq!(shuffle[r.order[k]], k, "line {k}: {:?}", r.order);
    }
    let ordered = Series {
        levels: std::array::from_fn(|k| series.levels[r.order[k]].clone()),
        times: series.times.clone(),
    };
    let rr = read_round(&ordered, sym, exposure_of(&series.times), board_lit());
    assert_eq!(rr.texts.len(), 1, "one text");
    let text = &rr.texts[0];
    assert_eq!(text.number, 0);
    let read = text.groups.iter().filter(|g| g.is_some()).count();
    println!(
        "board text: {} prefixes, {} symbols, {read} of {} groups, end known {}",
        rr.prefixes,
        rr.symbols,
        text.groups.len(),
        text.end_known
    );
    assert!(text.end_known, "the text's end is in the video");
    let bytes: Vec<u8> = text
        .groups
        .iter()
        .flat_map(|g| g.expect("every group"))
        .collect();
    assert_eq!(bytes.as_slice(), MESSAGE.as_slice());
}

/// The real video's own LEDs, shuffled, are still put in order by the
/// old calibration's slots, as before the prefix's were added.
#[test]
fn the_real_video_shuffled_is_ordered_by_its_calibration() {
    let real = handheld_red();
    let shuffle = [3, 1, 0, 2];
    let series = Series {
        levels: std::array::from_fn(|c| real.levels[shuffle[c]].clone()),
        times: real.times.clone(),
    };
    let r = decode(&series, SYMBOL);
    assert_eq!(r.layout, Some(Layout::Calibration));
    for k in 0..4 {
        assert_eq!(shuffle[r.order[k]], k, "line {k}: {:?}", r.order);
    }
}

/// One line on LED 3 beside three LEDs that are the design's own (issue
/// 2258), run for `seconds`. `own` says what the three show at a time.
fn run_one(seconds: f64, own: impl Fn(f64) -> u8) -> Leds {
    let (tx, rx) = chan::<U<8>, DefaultClock>();
    let (own_o, own_in) = signal::<U<4>, DefaultClock>();
    let (pins_o, pins) = signal::<U<4>, DefaultClock>();
    // 20 s between calibrations, as the FireSim tops have it.
    let mut one = CamOne::<SYM, 8, 30, 300, 0>::default();
    let mut sim = Running::new(one.run((rx, own_in), pins_o));
    let mut rng = Rng(2258);
    let mut leds = Leds {
        changes: Default::default(),
        sent: Default::default(),
        ends: Default::default(),
    };
    let mut prev = 0u8;
    for c in 0..(seconds / CYCLE) as usize {
        let t = c as f64 * CYCLE;
        if tx.ready().to_bool() {
            let b = rng.next() as u8;
            tx.send(U::from(b));
            leds.sent[3].push(b);
        }
        own_o.set(U::from(own(t)));
        sim.cycle();
        let p = pins.get().raw() as u8;
        for (k, ch) in leds.changes.iter_mut().enumerate() {
            if (p ^ prev) >> k & 1 != 0 {
                ch.push((t, p >> k & 1 != 0));
            }
        }
        prev = p;
    }
    leds
}

/// The line on LED 3 is read whatever the other three show outside the
/// pattern, and nothing is found on them: dark, all lit, one lit and two
/// dark, blinking slowly each at its own rate, and flickering as a light for
/// traffic does. With the clean camera, and with the phone and its times.
#[test]
fn one_line_beside_three_leds_of_the_design() {
    let blink = |t: f64, period: f64| (t / period) as u64 % 2 == 1;
    type Own = Box<dyn Fn(f64) -> u8>;
    let owns: [(&str, Own); 5] = [
        ("dark", Box::new(|_| 0)),
        ("all lit", Box::new(|_| 7)),
        ("the middle one lit", Box::new(|_| 2)),
        (
            "blinking slowly",
            Box::new(move |t| {
                (blink(t, 1.0) as u8)
                    | ((blink(t, 1.7) as u8) << 1)
                    | ((blink(t, 3.1) as u8) << 2)
            }),
        ),
        (
            "flickering",
            Box::new(move |t| 1 | ((blink(t, 0.12) as u8 * 3) << 1)),
        ),
    ];
    // Every case is told before any fails the test.
    let mut all = Vec::<String>::new();
    for (what, own) in owns {
        let secs = 90.0;
        let leds = run_one(secs, own);
        // One video says little of the phone, whose noise, drops and jitter
        // are random: twenty, each with its own.
        for (who, cam, videos, floor) in
            [("clean", CLEAN, 1, 70), ("phone", PHONE, 20, 45)]
        {
            let (mut read, mut least) = (0, usize::MAX);
            let (mut lost, mut bad, mut found) = (0, 0, 0);
            for seed in 0..videos {
                let (s, _) = film(&leds, cam, secs - 1.0, 21 + seed);
                let r = decode(&s, SYMBOL);
                let line = &r.lines[3];
                let mut wrong = |w: String| {
                    all.push(format!("{what}, {who}, video {seed}: {w}"))
                };
                if let Err(e) = check_sent(line, &leds.sent[3]) {
                    wrong(e);
                }
                if !r.ordered {
                    wrong("the LEDs are not in order".into());
                }
                for (k, l) in r.lines[..3].iter().enumerate() {
                    if l.frames != 0 {
                        wrong(format!("{} frames on LED {k}", l.frames));
                    }
                }
                read += line.bytes.len();
                least = least.min(line.bytes.len());
                lost += line.lost;
                bad += line.bad;
                found += r.calibrations;
            }
            let mean = read / videos as usize;
            println!(
                "{what}, {who}: {mean} bytes a video, at least {least}; in \
                 {videos}: {lost} lost, {bad} bad, {found} calibrations"
            );
            if mean < floor {
                all.push(format!("{what}, {who}: only {mean} bytes a video"));
            }
        }
    }
    assert!(all.is_empty(), "{all:#?}");
}
