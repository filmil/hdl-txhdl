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
use super::*;
use txhdl::comp::{chan, signal, DefaultClock, Running, Unit};
use txhdl::types::U;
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
            std::array::from_fn(|k| {
                let at = t + k as f64 * cam.roll;
                let on = leds.lit(k, at - cam.exposure, at);
                let v =
                    gain * (0.1 + 0.8 * on) + 0.8 * cam.noise * rng.normal();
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
/// into pictures (ledcam/FILMING.md). Only when `LEDCAM_PICTURES` is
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
