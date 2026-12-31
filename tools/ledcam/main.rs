// SPDX-License-Identifier: Apache-2.0
//! The reader for `ledcam` (issue 2247): pictures of the four LEDs in,
//! four byte streams and a report of what was lost out.
//!
//! `ledcam DIR OUT [--times FILE] [--fps F] [--symbol S]
//! [--colour grey|red|green|blue] [--tile X0,Y0,X1,Y1] [--ring R]
//! [--reach PART] [--exposure S] [--verbose]`
//!
//! `DIR` holds the pictures as PGM or PPM files, in the order of their
//! names. `--times` names a text file of one line per picture, its name
//! and its time in seconds; a video holds these times and the tool that
//! cuts it into pictures can write them. Without it the reader assumes
//! an even rate of `--fps` pictures a second and says so, which a
//! dropped picture then puts out by half a symbol. `--symbol` is the
//! symbol time in seconds, a fifteenth by default; the calibration
//! refines it. The bytes of LED `k` go to `OUT/line<k>.bin`.
//!
//! The reader works in time rather than in counts of pictures. It finds
//! the LEDs from the calibration, the stretch where all four are lit
//! longer than data ever lights one, takes the brightness of each LED in
//! each picture, decides lit or dark against a threshold that follows
//! the camera's exposure, and turns the times between changes into runs
//! of symbols. `txhdl_parts::ledcam::read` turns symbols into frames, as
//! the part's own tests do.
//!
//! The board may show the round of issue 2282 instead, with its prefix
//! in place of the calibration. The two begin alike, all four lit and
//! then dark, and differ in where each LED is lit alone; the reader puts
//! the LEDs in order by whichever slots show it, the old calibration's
//! first. By the prefix's, the levels go to the round's reader,
//! `txhdl_parts::ledcam::pictures`, and its symbols to
//! `txhdl_parts::ledcam::round::texts_of`: each text goes to
//! `OUT/text<n>.bin`, by its number, a place not read as zeros, and
//! `OUT/text<n>.places` says which were read; two texts where it changed
//! in the video. A place read with two different groups, a place past the
//! text's end or a second end before it, as two texts of one number give,
//! is a clash: it is not read, the reader says so, and
//! it fails once it has written the texts. `--exposure` is how long a picture takes in, in
//! seconds; half the usual time between pictures if not given.
//!
//! The camera may be held by hand: the reader follows the picture and
//! chooses the LEDs by their calibration, as `track` says, and prints
//! where it looked; `OUT/places.pgm` is the first picture with the four
//! places marked, and `OUT/levels.txt` each picture's time and the four
//! levels read, in line order, as read: before any glow is taken out,
//! which happens only in the decoding. The pictures are read a few times over, one at a time,
//! so a long video in pictures does not have to fit in memory. Colour
//! pictures (PPM) are best: the reader tries grey, red, green and blue
//! by itself and says which it read by; `--colour` tries only one.
//! `--tile`, `--ring`, `--reach` and `--verbose` are for trials: one
//! tile alone, the candidates' and the read spots' reach, and each
//! tile's candidates listed.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use track::Film;

use txhdl_parts::ledcam::pictures::{symbols, Frame, Grid};
use txhdl_parts::ledcam::read::{Deframer, Event};
use txhdl_parts::ledcam::round::{texts_of, Text, MARK_EACH, SLOT};
use txhdl_parts::ledcam::table::duty;
use txhdl_parts::ledcam::{CAL_EACH, CAL_OFF, CAL_ON};

/// A picture in grey, one byte or one word a pixel scaled to `0..1`.
#[derive(Clone, Debug)]
pub struct Picture {
    /// Pixels a row.
    pub width: usize,
    /// Rows.
    pub height: usize,
    /// The grey levels, row by row.
    pub grey: Vec<f32>,
    /// The colours, red, green and blue a pixel, row by row; empty for a
    /// grey picture.
    pub rgb: Vec<f32>,
}

/// A PGM (`P5`) or PPM (`P6`) picture, binary, any depth up to 65535;
/// a colour pixel is the mean of its three.
pub fn parse_pnm(data: &[u8]) -> Result<Picture, String> {
    let mut pos = 0;
    let mut field = || -> Result<String, String> {
        loop {
            while pos < data.len() && data[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < data.len() && data[pos] == b'#' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            break;
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return Err("the header ends early".into());
        }
        Ok(String::from_utf8_lossy(&data[start..pos]).into_owned())
    };
    let magic = field()?;
    let chans = match magic.as_str() {
        "P5" => 1,
        "P6" => 3,
        m => return Err(format!("{m} is neither P5 nor P6")),
    };
    let num = |s: String| s.parse::<usize>().map_err(|e| format!("{s}: {e}"));
    let width = num(field()?)?;
    let height = num(field()?)?;
    let max = num(field()?)?;
    if max == 0 || max > 65535 {
        return Err(format!("a maximum of {max}"));
    }
    if width == 0 || height == 0 {
        return Err(format!("a picture of {width} by {height}"));
    }
    // One whitespace byte ends the header.
    if !data.get(pos).is_some_and(|b| b.is_ascii_whitespace()) {
        return Err("no whitespace after the header".into());
    }
    pos += 1;
    let bytes = if max < 256 { 1 } else { 2 };
    let need = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(chans * bytes))
        .ok_or_else(|| {
            format!("a picture of {width} by {height} is too big")
        })?;
    let body = pos
        .checked_add(need)
        .and_then(|end| data.get(pos..end))
        .ok_or_else(|| format!("{need} bytes of pixels wanted"))?;
    let sample = |i: usize| -> f32 {
        let v = if bytes == 1 {
            body[i] as usize
        } else {
            (body[2 * i] as usize) << 8 | body[2 * i + 1] as usize
        };
        v as f32 / max as f32
    };
    let grey = (0..width * height)
        .map(|p| {
            (0..chans).map(|c| sample(p * chans + c)).sum::<f32>()
                / chans as f32
        })
        .collect();
    let rgb = if chans == 3 {
        (0..width * height * 3).map(sample).collect()
    } else {
        Vec::new()
    };
    Ok(Picture {
        width,
        height,
        grey,
        rgb,
    })
}

/// Where an LED is in the picture: the pixels it covers.
#[derive(Clone, Debug, Default)]
pub struct Spot {
    /// Indices into `Picture::grey`.
    pub pixels: Vec<usize>,
}

impl Spot {
    /// The mean grey over the spot.
    pub fn level(&self, p: &Picture) -> f32 {
        let n = self.pixels.len().max(1) as f32;
        self.pixels.iter().map(|&i| p.grey[i]).sum::<f32>() / n
    }

    /// The centre of the spot, column first.
    fn centre(&self, width: usize) -> (f32, f32) {
        let n = self.pixels.len().max(1) as f32;
        let (x, y) = self.pixels.iter().fold((0.0, 0.0), |(x, y), &i| {
            (x + (i % width) as f32, y + (i / width) as f32)
        });
        (x / n, y / n)
    }
}

/// Each pixel's lowest and highest grey over the pictures seen so far:
/// what the spots are found from, one picture at a time.
#[derive(Clone, Debug, Default)]
pub struct Ranges {
    width: usize,
    height: usize,
    lo: Vec<f32>,
    hi: Vec<f32>,
}

impl Ranges {
    /// Takes in one picture.
    pub fn add(&mut self, p: &Picture) -> Result<(), String> {
        if self.lo.is_empty() {
            self.width = p.width;
            self.height = p.height;
            self.lo = vec![f32::MAX; p.width * p.height];
            self.hi = vec![f32::MIN; p.width * p.height];
        }
        if p.width != self.width || p.height != self.height {
            return Err("the pictures differ in size".into());
        }
        for (i, &g) in p.grey.iter().enumerate() {
            self.lo[i] = self.lo[i].min(g);
            self.hi[i] = self.hi[i].max(g);
        }
        Ok(())
    }

    /// The four brightest-changing spots: the pixels whose range is
    /// above half the largest, grouped where they touch, the four
    /// largest groups. Ordered left to right; the calibration reorders
    /// them.
    pub fn spots(&self) -> Result<Vec<Spot>, String> {
        let (w, h) = (self.width, self.height);
        if self.lo.is_empty() {
            return Err("no pictures".into());
        }
        let range: Vec<f32> =
            self.lo.iter().zip(&self.hi).map(|(l, h)| h - l).collect();
        let top = range.iter().cloned().fold(0.0f32, f32::max);
        if top <= 0.0 {
            return Err("nothing in the pictures changes".into());
        }
        let hot: Vec<bool> = range.iter().map(|&r| r > top / 2.0).collect();
        let mut group = vec![usize::MAX; w * h];
        let mut spots: Vec<Spot> = Vec::new();
        for start in 0..w * h {
            if !hot[start] || group[start] != usize::MAX {
                continue;
            }
            let id = spots.len();
            let mut spot = Spot::default();
            let mut stack = vec![start];
            group[start] = id;
            while let Some(i) = stack.pop() {
                spot.pixels.push(i);
                let (x, y) = (i % w, i / w);
                let mut near = Vec::new();
                if x > 0 {
                    near.push(i - 1);
                }
                if x + 1 < w {
                    near.push(i + 1);
                }
                if y > 0 {
                    near.push(i - w);
                }
                if y + 1 < h {
                    near.push(i + w);
                }
                for j in near {
                    if hot[j] && group[j] == usize::MAX {
                        group[j] = id;
                        stack.push(j);
                    }
                }
            }
            spots.push(spot);
        }
        if spots.len() < 4 {
            return Err(format!("{} spots change, not four", spots.len()));
        }
        spots.sort_by_key(|s| std::cmp::Reverse(s.pixels.len()));
        spots.truncate(4);
        spots.sort_by(|a, b| {
            a.centre(w).0.partial_cmp(&b.centre(w).0).expect("finite")
        });
        Ok(spots)
    }
}

/// The spots of pictures already in memory, as [`Ranges`] finds them.
pub fn find_spots(pics: &[Picture]) -> Result<Vec<Spot>, String> {
    let mut r = Ranges::default();
    for p in pics {
        r.add(p)?;
    }
    r.spots()
}

/// The brightness of four LEDs over time: what the pictures give, and
/// what the camera model of the tests gives without pictures.
#[derive(Clone, Debug, Default)]
pub struct Series {
    /// The time of each picture, in seconds, rising.
    pub times: Vec<f64>,
    /// For each LED, its brightness in each picture.
    pub levels: [Vec<f32>; 4],
}

/// What the reader made of one LED.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// The bytes of every good frame, in order.
    pub bytes: Vec<u8>,
    /// The payload of each good frame, in order.
    pub payloads: Vec<Vec<u8>>,
    /// Good frames.
    pub frames: usize,
    /// Stretches between flags that were not frames.
    pub bad: usize,
    /// Where each of them ended, in seconds into the pictures.
    pub bad_at: Vec<f64>,
    /// Frames missing by their sequence numbers, between good ones.
    pub lost: usize,
    /// Places where the count of lost frames had to start afresh: a
    /// gap in the pictures, or so long without a good frame that the
    /// sequence numbers may have gone round.
    pub gaps: usize,
}

/// What the reader made of all four, and the symbol time it used.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Each LED's line.
    pub lines: [Line; 4],
    /// The calibrations found.
    pub calibrations: usize,
    /// Where each of them starts, in seconds into the pictures.
    pub calibrations_at: Vec<f64>,
    /// The symbol time used, in seconds: the one given, unless the
    /// calibrations measure one far from it.
    pub symbol: f64,
    /// The symbol time the calibrations measure, if any were read.
    pub measured: Option<f64>,
    /// Whether the LEDs were put in order by a calibration, rather than
    /// left to right.
    pub ordered: bool,
    /// For each line, the index of the series it was read from.
    pub order: [usize; 4],
    /// The rule that put them in order, if one did.
    pub rule: Option<Rule>,
    /// Whose slots put them in order, if any did: the old calibration's,
    /// or the round's prefix's.
    pub layout: Option<Layout>,
    /// Each series' share in each other's level, `glow[j][k]` that of
    /// series j in series k, as the calibrations measured it, when the
    /// levels were read again with it taken out.
    pub glow: Option<[[f64; 4]; 4]>,
}

/// The threshold follows the lowest and highest level within this many
/// symbols either side. A phone's exposure drifts within seconds, so it
/// must be short; it must also be longer than the longest stretch of
/// one level, 16 dark in the calibration, or a picture there has only
/// its own level to go by.
const WINDOW: f64 = 12.0;

/// A window whose span is less than this part of the recording's has
/// one level only, and is read against the last threshold that saw two.
const LOW_CONTRAST: f32 = 0.3;

/// How far off, as a fraction, the measured symbol time must be from
/// the given one before it is taken instead.
const FAR: f64 = 0.08;

/// Dark runs longer than this many symbols are not data, which is
/// dark for at most five in a row: a calibration, or a line parked for
/// one. The deframer starts again after one, and the sequence numbers
/// carry over, so a frame lost there is still counted. Every dark stretch
/// before a line starts again, seven symbols and more, is one, so the
/// grid takes a new origin there, where the line starts at a time of
/// its own.
const NOT_DATA: usize = 6;

/// Lit runs longer than this many symbols are a calibration, lit for
/// ten; seven and eight are a flag's six, stretched.
const LIT_MAX: usize = 8;

/// A stretch with no picture longer than this many symbols is a real
/// gap, and the count of lost frames starts afresh after it. The
/// sequence numbers tell up to fifteen lost frames apart; 200 symbols
/// hold only about two frames of eight bytes, or six of one, so the
/// count is given up well before it could be wrong.
const GAP: f64 = 200.0;

/// Symbols without a good frame after which the sequence numbers may
/// have gone round: fifteen of the shortest frames, a byte each, take
/// 32 symbols apiece, so 480 symbols.
const FORGET: f64 = 480.0;

/// How much of an edge's distance from the grid moves the grid, and how
/// much it moves the symbol time.
const KP: f64 = 0.2;
const KI: f64 = 0.002;

/// Lit or dark in each picture: against the middle of the lowest and
/// highest level within `window` seconds either side, which follows the
/// camera's exposure as it drifts. A picture whose level is too near
/// the middle, one exposed across a change, is left out.
fn binarize(times: &[f64], levels: &[f32], window: f64) -> Vec<Option<bool>> {
    let n = times.len();
    let mut out = Vec::with_capacity(n);
    let (mut a, mut b) = (0, 0);
    // The whole recording's span. A window with much less than this has
    // only one level in it, an LED dark or lit for longer than the
    // window, and is read against the last threshold that saw both:
    // stretched to its own lowest and highest, its noise would read as
    // edges.
    let all_lo = levels.iter().cloned().fold(f32::MAX, f32::min);
    let all_hi = levels.iter().cloned().fold(f32::MIN, f32::max);
    let all_span = all_hi - all_lo;
    let mut last_mid: Option<f32> = None;
    for i in 0..n {
        while times[a] < times[i] - window {
            a += 1;
        }
        while b < n && times[b] <= times[i] + window {
            b += 1;
        }
        let w = &levels[a..b];
        let lo = w.iter().cloned().fold(f32::MAX, f32::min);
        let hi = w.iter().cloned().fold(f32::MIN, f32::max);
        let span = hi - lo;
        let v = levels[i];
        if span >= all_span * LOW_CONTRAST && span >= 1e-3 {
            let mid = (hi + lo) / 2.0;
            last_mid = Some(mid);
            let unsure = (v - mid).abs() < span * 0.15;
            out.push((!unsure).then_some(v > mid));
        } else if let Some(mid) = last_mid {
            let unsure = (v - mid).abs() < all_span * 0.15;
            out.push((!unsure).then_some(v > mid));
        } else {
            out.push(None);
        }
    }
    out
}

/// Runs: each stretch of one state, as its state, where it began and
/// where it ended. A change is placed halfway between the last picture
/// of one state and the first of the next.
fn runs(times: &[f64], states: &[Option<bool>]) -> Vec<(bool, f64, f64)> {
    let mut out: Vec<(bool, f64, f64)> = Vec::new();
    let mut last: Option<(bool, f64)> = None;
    for (&t, s) in times.iter().zip(states) {
        let Some(s) = *s else { continue };
        match last {
            Some((ls, lt)) if ls != s => {
                let edge = (lt + t) / 2.0;
                if let Some(r) = out.last_mut() {
                    r.2 = edge;
                }
                out.push((s, edge, t));
            }
            None => out.push((s, t, t)),
            _ => {
                if let Some(r) = out.last_mut() {
                    r.2 = t;
                }
            }
        }
        last = Some((s, t));
    }
    out
}

/// The calibrations in the four LEDs' runs: the times where all four
/// are lit together for longer than data lights any of them. Returns
/// each one's start, and the symbol time its lit stretch implies.
fn calibrations(
    per: &[Vec<(bool, f64, f64)>; 4],
    symbol: f64,
) -> Vec<(f64, f64)> {
    let long = symbol * 8.0;
    // The first and last runs are cut by the start and end of the
    // pictures, so they say nothing of their length.
    let lit: Vec<Vec<(f64, f64)>> = per
        .iter()
        .map(|rs| {
            rs.iter()
                .skip(1)
                .take(rs.len().saturating_sub(2))
                .filter(|r| r.0 && r.2 - r.1 > long)
                .map(|r| (r.1, r.2))
                .collect()
        })
        .collect();
    let mut found = Vec::new();
    for &(s, e) in &lit[0] {
        let starts: Option<Vec<(f64, f64)>> = lit[1..]
            .iter()
            .map(|l| {
                l.iter()
                    .find(|(s2, _)| (s2 - s).abs() < symbol * 2.0)
                    .copied()
            })
            .collect();
        if let Some(others) = starts {
            let mean =
                others.iter().fold(e - s, |a, (s2, e2)| a + (e2 - s2)) / 4.0;
            found.push((s, mean / CAL_ON as f64));
        }
    }
    found
}

/// Where each LED is lit alone, after the stretch of all four lit and
/// the dark one after it: in the old calibration, or in the prefix of the
/// round of issue 2282. The two begin alike, ten symbols all lit and ten
/// all dark, so the same calibrations are found in both, and only the
/// slots differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The old code's calibration: each LED alone for `CAL_EACH` symbols,
    /// in order.
    Calibration,
    /// The round's prefix: each LED alone at its three lit levels, a
    /// `SLOT` each, in order; of the three, the brightest, the last, is
    /// taken.
    Prefix,
}

const _: () = assert!(MARK_EACH == CAL_ON && MARK_EACH == CAL_OFF);

impl Layout {
    /// LED `k`'s slot alone: its start, in symbols from the start of
    /// the stretch of all four lit, and its length.
    fn slot(self, k: usize) -> (usize, usize) {
        match self {
            Layout::Calibration => (CAL_ON + CAL_OFF + CAL_EACH * k, CAL_EACH),
            Layout::Prefix => (2 * MARK_EACH + 3 * SLOT * k + 2 * SLOT, SLOT),
        }
    }
}

/// The order of the LEDs from a calibration that starts at `at`: which
/// spot is lit alone first, second, third and fourth, in the slots of
/// `layout`.
fn order_from(
    series: &Series,
    states: &[Vec<Option<bool>>],
    at: f64,
    symbol: f64,
    layout: Layout,
) -> Option<[usize; 4]> {
    let mut order = [usize::MAX; 4];
    for (k, slot) in order.iter_mut().enumerate() {
        let (start, len) = layout.slot(k);
        let mid = at + symbol * (start as f64 + len as f64 / 2.0);
        let i = series
            .times
            .iter()
            .enumerate()
            .min_by(|a, b| {
                (a.1 - mid)
                    .abs()
                    .partial_cmp(&(b.1 - mid).abs())
                    .expect("finite")
            })?
            .0;
        // The picture must fall in the LED's own slot, and show it alone
        // lit and the other three surely dark.
        if (series.times[i] - mid).abs() > symbol * len as f64 / 2.0 {
            return None;
        }
        let lit: Vec<usize> =
            (0..4).filter(|&j| states[j][i] == Some(true)).collect();
        if lit.len() != 1
            || !(0..4).all(|j| j == lit[0] || states[j][i] == Some(false))
        {
            return None;
        }
        *slot = lit[0];
    }
    let mut seen = order;
    seen.sort();
    (seen == [0, 1, 2, 3]).then_some(order)
}

/// How a calibration put the LEDs in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Each LED's slot shows it alone lit and the other three surely
    /// dark: `order_from`.
    Strict,
    /// Through a strong glow, a lit neighbour may read lit too: each slot
    /// shows its LED rise furthest, by its own range, and well above the
    /// next: `order_by_rise`.
    Rise,
}

/// How far above the next its own LED must rise in a slot, for
/// `order_by_rise`, each by its own way from dark to lit. A neighbour's
/// share of a lit LED was at most 0.36 in the real film (issue 2297),
/// and twice that is 0.72. But each LED's way is measured in the
/// calibration's all-lit stretch, which holds its neighbours' glow too,
/// so the lit LED's own rise comes out less than its whole way and a
/// neighbour's more: at 0.36 on both sides of an inner LED, its rise is
/// 1/1.72 = 0.58 and an outer neighbour's 0.36/1.36 = 0.26, under twice
/// as far apart. So this rule holds a glow of up to about 0.35 on both
/// sides, and no more, even without noise.
const RISE_OVER: f64 = 2.0;
/// The least rise, by its own range, of the LED lit in a slot.
const RISE_MIN: f64 = 0.5;

/// The order of the LEDs from a calibration that starts at `at`, when
/// the strict rule finds none: the calibration's all-lit stretch is
/// already found as strictly as before, by `calibrations`; then in each
/// one-LED slot, the LED that rises furthest above its own dark, as a
/// part of its own way from dark to lit, is the one lit, if it rises at
/// least `RISE_MIN` of that way and `RISE_OVER` times as far as the next.
/// The four slots must give four different LEDs. It needs the levels,
/// and the dark stretch must be steady: each LED within a third of its
/// way of its own mean there, either way.
fn order_by_rise(
    series: &Series,
    at: f64,
    symbol: f64,
    layout: Layout,
) -> Option<[usize; 4]> {
    let within = |a: f64, b: f64| -> Vec<usize> {
        (0..series.times.len())
            .filter(|&i| (a..=b).contains(&series.times[i]))
            .collect()
    };
    let mean = |k: usize, idx: &[usize]| {
        idx.iter().map(|&i| series.levels[k][i] as f64).sum::<f64>()
            / idx.len() as f64
    };
    let lit = within(at + symbol, at + symbol * (CAL_ON - 1) as f64);
    let dark = within(
        at + symbol * (CAL_ON + 1) as f64,
        at + symbol * (CAL_ON + CAL_OFF - 1) as f64,
    );
    if lit.is_empty() || dark.is_empty() {
        return None;
    }
    let on: [f64; 4] = std::array::from_fn(|k| mean(k, &lit));
    let off: [f64; 4] = std::array::from_fn(|k| mean(k, &dark));
    if (0..4).any(|k| on[k] - off[k] <= 0.0) {
        return None;
    }
    let rise = |k: usize, i: usize| {
        (series.levels[k][i] as f64 - off[k]) / (on[k] - off[k])
    };
    if dark.iter().any(|&i| {
        (0..4).any(|k| {
            let r = rise(k, i).abs();
            r.is_nan() || r > 1.0 / 3.0
        })
    }) {
        return None;
    }
    let mut order = [usize::MAX; 4];
    for (k, slot) in order.iter_mut().enumerate() {
        let (first, len) = layout.slot(k);
        let start = at + symbol * first as f64;
        // The pictures wholly in the slot, a quarter symbol in from
        // each edge, and of them the one where the lit LED stands
        // furthest above the rest.
        let mut best: Option<(f64, usize)> = None;
        for i in
            within(start + symbol * 0.25, start + symbol * (len as f64 - 0.25))
        {
            let mut r: Vec<(f64, usize)> =
                (0..4).map(|j| (rise(j, i), j)).collect();
            if r.iter().any(|x| !x.0.is_finite()) {
                continue;
            }
            r.sort_by(|a, b| b.0.partial_cmp(&a.0).expect("finite"));
            // The next one's rise is taken as no less than nothing, so
            // that one dipping below its dark makes no margin.
            let next = r[1].0.max(0.0);
            if r[0].0 >= RISE_MIN && r[0].0 >= RISE_OVER * next {
                let margin = r[0].0 - next;
                if best.is_none_or(|(m, _)| margin > m) {
                    best = Some((margin, r[0].1));
                }
            }
        }
        *slot = best?.1;
    }
    let mut seen = order;
    seen.sort();
    (seen == [0, 1, 2, 3]).then_some(order)
}

/// The order from the first calibration that the strict rule puts in
/// order, and only if none does, from the first that `order_by_rise`
/// does: in the old calibration's slots first, as before, and only then
/// in the prefix's. An old calibration cannot be read as a prefix's by
/// chance in its own slots, nor the other way: the four slots of the
/// old one fall within the prefix's first LED's slots, all of one LED.
fn order_of(
    series: &Series,
    states: &[Vec<Option<bool>>],
    cals: &[(f64, f64)],
    symbol: f64,
) -> Option<([usize; 4], Rule, Layout)> {
    [Layout::Calibration, Layout::Prefix]
        .into_iter()
        .find_map(|layout| {
            cals.iter()
                .find_map(|&(at, _)| {
                    order_from(series, states, at, symbol, layout)
                })
                .map(|o| (o, Rule::Strict))
                .or_else(|| {
                    cals.iter()
                        .find_map(|&(at, _)| {
                            order_by_rise(series, at, symbol, layout)
                        })
                        .map(|o| (o, Rule::Rise))
                })
                .map(|(o, r)| (o, r, layout))
        })
}

/// The prefix's lit levels on the board, as duties: those of the text
/// design, `txhdl_parts::ledcam::text::LIT`.
pub fn board_lit() -> [u16; 3] {
    txhdl_parts::ledcam::text::LIT.map(|c| duty(c) as u16)
}

/// What the round's reader made of the levels.
#[derive(Clone, Debug)]
pub struct RoundRead {
    /// The prefixes that taught the reader.
    pub prefixes: usize,
    /// The symbols read, lit or dark, from the first prefix's grid on.
    pub symbols: usize,
    /// The texts, one for each text number of which a group was read: two
    /// where the text changed in the video.
    pub texts: Vec<Text>,
}

/// The text of the round of issue 2282 in the levels, which must be in
/// line order: the pictures to `pictures::symbols` on a grid of `symbol`,
/// each picture taking in `exposure` from its time, with the prefix lit
/// at `lit`; the symbols to `round::texts_of`. Whether the end of each
/// text is in the video or not, the text says.
pub fn read_round(
    series: &Series,
    symbol: f64,
    exposure: f64,
    lit: [u16; 3],
) -> RoundRead {
    let frames: Vec<Frame> = series
        .times
        .iter()
        .enumerate()
        .map(|(i, &t)| Frame {
            t,
            level: std::array::from_fn(|k| series.levels[k][i] as f64),
        })
        .collect();
    let (on, learned) = symbols(&frames, &Grid { symbol, exposure }, lit);
    RoundRead {
        prefixes: learned.len(),
        symbols: on.len(),
        texts: texts_of(&on),
    }
}

/// How long a picture takes in, when not given: half the usual time
/// between pictures, as a phone's video in daylight or under a lamp.
pub fn exposure_of(times: &[f64]) -> f64 {
    let mut d: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    if d.is_empty() {
        return 1.0 / 60.0;
    }
    d.sort_by(f64::total_cmp);
    d[d.len() / 2] / 2.0
}

/// Decodes four LEDs' brightness over time.
pub fn decode(series: &Series, symbol: f64) -> Report {
    decode_at(series, symbol, true, true)
}

/// A share of a lit LED in its neighbour's level larger than this is
/// not glow, but a picture that falls across two slots: the real film's
/// shares to the neighbours were 0.16 to 0.36.
const GLOW_MAX: f64 = 0.6;

/// How much of each LED's light falls in each other's level, from the
/// calibrations whose own order, by either rule, is the film's,
/// `film_order`. In LED j's own slot, of the
/// pictures that show it the brightest of the four, the one where the
/// others rise least with it gives j's rise and theirs over the levels
/// of the calibration's dark stretch; `shares[j][k]` is k's rise over
/// j's. Each share is the median over the calibrations, and the dark
/// levels with it. Measured on the film itself, one LED lit at a time,
/// so nothing is fitted to the texts (issue 2283).
#[allow(clippy::type_complexity)]
fn glow(
    series: &Series,
    states: &[Vec<Option<bool>>],
    cals: &[(f64, f64)],
    film_order: [usize; 4],
    symbol: f64,
) -> Option<([[f64; 4]; 4], [f64; 4])> {
    let mut seen: [[Vec<f64>; 4]; 4] = Default::default();
    let mut darks: [Vec<f64>; 4] = Default::default();
    let within = |a: f64, b: f64| {
        (0..series.times.len())
            .filter(move |&i| (a..=b).contains(&series.times[i]))
    };
    for &(at, _) in cals {
        // The film has one order. A calibration counts if its own order,
        // by either rule, is that one: so more of them count towards the
        // median, and one read wrong brings in no shares for LEDs that
        // stand elsewhere (issue 2297).
        let own = order_from(series, states, at, symbol, Layout::Calibration)
            .or_else(|| order_by_rise(series, at, symbol, Layout::Calibration));
        if own != Some(film_order) {
            continue;
        }
        let order = film_order;
        // The dark stretch, less a symbol at each end for the edges.
        let dark: Vec<usize> = within(
            at + symbol * (CAL_ON + 1) as f64,
            at + symbol * (CAL_ON + CAL_OFF - 1) as f64,
        )
        .collect();
        if dark.is_empty() {
            continue;
        }
        let d: [f64; 4] = std::array::from_fn(|m| {
            dark.iter()
                .map(|&i| series.levels[m][i] as f64)
                .sum::<f64>()
                / dark.len() as f64
        });
        let mut rows = [[0.0; 4]; 4];
        let mut all = true;
        for (k, &j) in order.iter().enumerate() {
            let start = at + symbol * (CAL_ON + CAL_OFF + CAL_EACH * k) as f64;
            let best = within(
                start - symbol / 2.0,
                start + symbol * (CAL_EACH as f64 + 0.5),
            )
            .filter_map(|i| {
                let v: [f64; 4] =
                    std::array::from_fn(|m| series.levels[m][i] as f64 - d[m]);
                // Only a picture that shows j lit, not one at the slot's
                // edge where noise alone puts j above the others.
                let brightest = (0..4).all(|m| v[m] <= v[j]);
                let lit = states[j][i] == Some(true);
                (brightest && lit && v[j] > 0.0).then(|| {
                    let s: [f64; 4] = std::array::from_fn(|m| v[m] / v[j]);
                    let worst = (0..4)
                        .filter(|&m| m != j)
                        .map(|m| s[m])
                        .fold(f64::MIN, f64::max);
                    (worst, s)
                })
            })
            .min_by(|a, b| a.0.partial_cmp(&b.0).expect("finite"));
            match best {
                Some((_, s)) => rows[j] = s,
                None => all = false,
            }
        }
        if !all {
            continue;
        }
        for j in 0..4 {
            for m in 0..4 {
                seen[j][m].push(rows[j][m]);
            }
            darks[j].push(d[j]);
        }
    }
    if darks[0].is_empty() {
        return None;
    }
    // The median, and of an even count the mean of the middle two, so
    // that of two calibrations neither outweighs the other.
    let median = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        let h = v.len() / 2;
        if v.len().is_multiple_of(2) {
            (v[h - 1] + v[h]) / 2.0
        } else {
            v[h]
        }
    };
    let mut shares = [[0.0; 4]; 4];
    for j in 0..4 {
        for m in 0..4 {
            shares[j][m] = if j == m {
                1.0
            } else {
                median(&seen[j][m]).max(0.0)
            };
            if shares[j][m] > GLOW_MAX && j != m {
                return None;
            }
        }
    }
    Some((shares, std::array::from_fn(|m| median(&darks[m]))))
}

/// The smallest pivot the unmixing takes: a mix nearer singular than
/// this would turn the pictures' noise into large swings, and is not
/// taken out at all. The real film's mix has pivots of 0.94 and more.
const PIVOT_MIN: f64 = 0.3;

/// The inverse of the mix, `a[m][j] = shares[j][m]`, by Gauss-Jordan
/// with partial pivoting, or None where a pivot is under `PIVOT_MIN`.
fn unmix(shares: &[[f64; 4]; 4]) -> Option<[[f64; 4]; 4]> {
    let mut a: [[f64; 8]; 4] = std::array::from_fn(|m| {
        let mut r = [0.0; 8];
        for j in 0..4 {
            r[j] = shares[j][m];
        }
        r[4 + m] = 1.0;
        r
    });
    for c in 0..4 {
        let p = (c..4)
            .max_by(|&x, &y| {
                a[x][c].abs().partial_cmp(&a[y][c].abs()).expect("finite")
            })
            .expect("a row");
        if !a[p][c].is_finite() || a[p][c].abs() < PIVOT_MIN {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for q in 0..8 {
            a[c][q] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                for q in 0..8 {
                    a[r][q] -= f * a[c][q];
                }
            }
        }
    }
    Some(std::array::from_fn(|m| {
        std::array::from_fn(|q| a[m][4 + q])
    }))
}

/// The levels with the glow taken out: each picture's rises over the
/// dark levels are the LEDs' own light mixed by the shares, and the
/// mix is undone with its inverse; None where the mix is too near
/// singular to undo.
fn unglow(
    series: &Series,
    shares: &[[f64; 4]; 4],
    dark: &[f64; 4],
) -> Option<Series> {
    let inv = unmix(shares)?;
    let mut levels: [Vec<f32>; 4] = Default::default();
    for i in 0..series.times.len() {
        let y: [f64; 4] =
            std::array::from_fn(|m| series.levels[m][i] as f64 - dark[m]);
        for j in 0..4 {
            let x: f64 = (0..4).map(|m| inv[j][m] * y[m]).sum();
            levels[j].push((x + dark[j]) as f32);
        }
    }
    Some(Series {
        times: series.times.clone(),
        levels,
    })
}

/// `decode` with one symbol time. When the calibrations measure one far
/// from it, the pictures are read once more with the measured one, from
/// the start, since the thresholds and the calibrations were found with
/// the first; never a third time.
///
/// With `unglow_too`, when a calibration puts the LEDs in order, the
/// share of each in the others' levels is measured there and taken out,
/// and the levels are read once more without it.
fn decode_at(
    series: &Series,
    symbol: f64,
    again: bool,
    unglow_too: bool,
) -> Report {
    let window = symbol * WINDOW;
    let states: Vec<Vec<Option<bool>>> = series
        .levels
        .iter()
        .map(|l| binarize(&series.times, l, window))
        .collect();
    let per: [Vec<(bool, f64, f64)>; 4] =
        std::array::from_fn(|k| runs(&series.times, &states[k]));
    let cals = calibrations(&per, symbol);
    let mut report = Report {
        calibrations: cals.len(),
        calibrations_at: cals.iter().map(|c| c.0).collect(),
        symbol,
        ..Default::default()
    };
    if !cals.is_empty() {
        let mut t: Vec<f64> = cals.iter().map(|c| c.1).collect();
        t.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        let m = t[t.len() / 2];
        report.measured = Some(m);
        // One lit stretch of ten symbols gives the time to about 5 %,
        // and the given one is good to about 1 %: the measured one is
        // taken only where it is far off.
        if (m - symbol).abs() > symbol * FAR {
            if again {
                return decode_at(series, m, false, unglow_too);
            }
            report.symbol = m;
        }
    }
    let sym = report.symbol;
    let order = order_of(series, &states, &cals, sym);
    report.ordered = order.is_some();
    report.rule = order.map(|o| o.1);
    report.layout = order.map(|o| o.2);
    let order = order.map_or([0, 1, 2, 3], |o| o.0);
    report.order = order;
    for (k, &spot) in order.iter().enumerate() {
        report.lines[k] = decode_line(&per[spot], &series.times, sym);
    }
    // The glow taken out, and the levels read again. That reading is
    // kept only if it still puts the LEDs in order and finds no fewer
    // calibrations: a guard against a calibration read so wrong that it
    // spoils them. It does not compare the texts read, which would be
    // choosing by them; a share measured wrong but under GLOW_MAX that
    // keeps the calibrations may still read worse.
    // The glow is measured in the old calibration's slots, for the old
    // code; the round's reader learns its own from its prefix.
    if unglow_too && report.layout == Some(Layout::Calibration) {
        if let Some((shares, dark)) =
            glow(series, &states, &cals, report.order, sym)
        {
            if let Some(clear) = unglow(series, &shares, &dark) {
                let mut r = decode_at(&clear, sym, false, false);
                if r.ordered && r.calibrations >= report.calibrations {
                    r.glow = Some(shares);
                    return r;
                }
            }
        }
    }
    report
}

/// One LED's runs to frames. The reader keeps a grid of symbols: each
/// edge falls a whole number of symbols after the last one's place on
/// the grid, and moves the grid a little toward itself, and the symbol
/// time a little less, so that the errors of the two edges of a run do
/// not add, and the grid follows the camera's clock as it drifts.
fn decode_line(runs: &[(bool, f64, f64)], times: &[f64], symbol: f64) -> Line {
    let mut line = Line::default();
    let mut d = Deframer::new();
    let mut sym = symbol;
    let mut last_seq: Option<u8> = None;
    // The first and last runs are cut by the start and end of the
    // pictures, so they say nothing of their length.
    let inner = if runs.len() > 2 {
        &runs[1..runs.len() - 1]
    } else {
        &[][..]
    };
    let Some(&(_, first, _)) = inner.first() else {
        return line;
    };
    let mut origin = first;
    let mut last_good: Option<f64> = None;
    for &(s, a, b) in inner {
        // A run that spans a real gap in the pictures: start afresh.
        let i = times.partition_point(|&t| t < a).saturating_sub(1);
        let j = (times.partition_point(|&t| t <= b) + 1).min(times.len());
        let gap = times[i..j.max(i)]
            .windows(2)
            .any(|w| w[1] - w[0] > GAP * sym);
        if gap {
            d.reset();
            if last_seq.take().is_some() {
                line.gaps += 1;
            }
            sym = symbol;
            origin = b;
            continue;
        }
        // So long without a good frame that the count may have gone
        // round: it starts afresh at the next one.
        if last_good.is_some_and(|t| b - t > FORGET * sym)
            && last_seq.take().is_some()
        {
            line.gaps += 1;
        }
        let n = ((b - origin) / sym).round().max(1.0);
        let mut err = b - origin - n * sym;
        let mut n = n as usize;
        // Data is dark for at most five symbols and a line starts again
        // after seven and more; data is lit for at most six, the flag's,
        // and the calibration for ten.
        if !s && n > NOT_DATA {
            // Not data, but its ends are: the last zero of the flag
            // before a line parks, and the first zero of the flag it
            // starts again with, each run into the dark. So the run
            // gives one symbol to what came before, and one to what
            // comes after.
            take(&mut d, &mut line, &mut last_seq, s, b);
            d.reset();
            take(&mut d, &mut line, &mut last_seq, s, b);
            origin = b;
            continue;
        }
        if s && n > LIT_MAX {
            d.reset();
            origin = b;
            continue;
        }
        if s && n > 6 {
            // Seven or eight lit can only be the flag's six, stretched:
            // taken as six, and its error moves the grid by half a
            // symbol at most.
            n = 6;
            err = (b - origin - 6.0 * sym).clamp(-0.5 * sym, 0.5 * sym);
        }
        origin += n as f64 * sym + err * KP;
        sym =
            (sym + err * KI).clamp(symbol * (1.0 - FAR), symbol * (1.0 + FAR));
        let frames = line.frames;
        for _ in 0..n {
            take(&mut d, &mut line, &mut last_seq, s, b);
        }
        if line.frames != frames {
            last_good = Some(b);
        }
    }
    line
}

/// One symbol into the deframer, and what it makes of it into the line:
/// a frame, with the frames missed before it by their sequence numbers,
/// or a bad stretch, with where it ended.
fn take(
    d: &mut Deframer,
    line: &mut Line,
    last_seq: &mut Option<u8>,
    s: bool,
    at: f64,
) {
    match d.push(s) {
        Some(Event::Frame { seq, payload }) => {
            if let Some(l) = *last_seq {
                line.lost += ((seq + 16 - l - 1) % 16) as usize;
            }
            *last_seq = Some(seq);
            line.frames += 1;
            line.bytes.extend(&payload);
            line.payloads.push(payload);
        }
        Some(Event::Bad) => {
            line.bad += 1;
            line.bad_at.push(at);
        }
        None => {}
    }
}

/// The pictures of a directory, by name, and their times: from the
/// times file, which must rise, or evenly spaced at `fps`.
fn names_and_times(
    dir: &Path,
    times: Option<&Path>,
    fps: f64,
) -> Result<(Vec<PathBuf>, Vec<f64>, bool), String> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("pgm" | "ppm")
            )
        })
        .collect();
    names.sort();
    if names.is_empty() {
        return Err(format!("{}: no PGM or PPM pictures", dir.display()));
    }
    let Some(f) = times else {
        let ts = (0..names.len()).map(|i| i as f64 / fps).collect();
        return Ok((names, ts, false));
    };
    let text = std::fs::read_to_string(f)
        .map_err(|e| format!("{}: {e}", f.display()))?;
    let mut map = BTreeMap::new();
    for (i, l) in text.lines().enumerate() {
        let mut it = l.split_whitespace();
        let (Some(name), Some(t)) = (it.next(), it.next()) else {
            continue;
        };
        let t: f64 = t
            .parse()
            .map_err(|e| format!("{}:{}: {e}", f.display(), i + 1))?;
        if !t.is_finite() {
            return Err(format!("{}:{}: not a time", f.display(), i + 1));
        }
        map.insert(name.to_string(), t);
    }
    let ts = names
        .iter()
        .map(|n| {
            let key = n.file_name().and_then(|x| x.to_str()).unwrap_or("");
            map.get(key)
                .copied()
                .ok_or_else(|| format!("no time for {key}"))
        })
        .collect::<Result<Vec<f64>, String>>()?;
    if let Some(i) = ts.windows(2).position(|w| w[1] <= w[0]) {
        return Err(format!(
            "{}: the time of {} does not rise after {}",
            f.display(),
            names[i + 1].display(),
            names[i].display()
        ));
    }
    Ok((names, ts, true))
}

/// The pictures of a directory, read from their files when wanted.
struct Files(Vec<PathBuf>);

impl track::Film for Files {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn picture(&self, i: usize) -> Result<Picture, String> {
        read_picture(&self.0[i])
    }
}

/// One picture from its file.
fn read_picture(n: &Path) -> Result<Picture, String> {
    let data = std::fs::read(n).map_err(|e| format!("{}: {e}", n.display()))?;
    parse_pnm(&data).map_err(|e| format!("{}: {e}", n.display()))
}

/// A positive number from the command line, or a loud error.
fn positive(flag: &str, v: Option<&String>) -> Result<f64, String> {
    let v = v.ok_or_else(|| format!("{flag} needs a value"))?;
    match v.parse::<f64>() {
        Ok(x) if x.is_finite() && x > 0.0 => Ok(x),
        _ => Err(format!("{flag} {v}: not a positive number")),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ledcam: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    const USAGE: &str =
        "usage: ledcam DIR OUT [--times FILE] [--fps F] [--symbol S] \
         [--colour grey|red|green|blue] [--tile X0,Y0,X1,Y1] [--ring R] [--reach PART] \
         [--exposure S] [--verbose]";
    let args: Vec<String> = std::env::args().collect();
    let mut pos = Vec::new();
    let (mut times, mut fps, mut symbol) = (None, 30.0, 1.0 / 15.0);
    let mut exposure: Option<f64> = None;
    let mut opt = track::Options::default();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--times" => {
                let f = args.get(i + 1).ok_or("--times needs a file")?;
                times = Some(PathBuf::from(f));
                i += 1;
            }
            "--fps" => {
                fps = positive("--fps", args.get(i + 1))?;
                i += 1;
            }
            "--symbol" => {
                symbol = positive("--symbol", args.get(i + 1))?;
                i += 1;
            }
            "--exposure" => {
                exposure = Some(positive("--exposure", args.get(i + 1))?);
                i += 1;
            }
            "--colour" => {
                let v = args.get(i + 1).ok_or("--colour needs a plane")?;
                let p = track::Plane::parse(v).ok_or_else(|| {
                    format!("--colour {v}: grey, red, green or blue")
                })?;
                opt.planes = vec![p];
                i += 1;
            }
            "--tile" => {
                let v = args.get(i + 1).ok_or("--tile needs X0,Y0,X1,Y1")?;
                let n: Vec<usize> = v
                    .split(',')
                    .map(|x| x.trim().parse::<usize>())
                    .collect::<Result<_, _>>()
                    .map_err(|e| format!("--tile {v}: {e}"))?;
                let [x0, y0, x1, y1] = n.as_slice() else {
                    return Err(format!(
                        "--tile {v}: four numbers, X0,Y0,X1,Y1"
                    ));
                };
                opt.tile = Some((*x0, *y0, *x1, *y1));
                i += 1;
            }
            "--verbose" => opt.verbose = true,
            "--reach" => {
                let v = args.get(i + 1).ok_or("--reach needs a part")?;
                opt.reach = v
                    .parse()
                    .ok()
                    .filter(|r: &f32| *r > 0.0 && *r <= 0.5)
                    .ok_or_else(|| format!("--reach {v}: a part of the spacing, over 0 and at most 0.5"))?;
                i += 1;
            }
            "--ring" => {
                let v = args.get(i + 1).ok_or("--ring needs a number")?;
                opt.ring = v
                    .parse()
                    .ok()
                    .filter(|r| (1..=8).contains(r))
                    .ok_or_else(|| format!("--ring {v}: 1 to 8 pixels"))?;
                i += 1;
            }
            a if a.starts_with('-') && a.len() > 1 => {
                return Err(format!("{a}: no such option; {USAGE}"));
            }
            a => pos.push(a.to_string()),
        }
        i += 1;
    }
    let [dir, out] = pos.as_slice() else {
        return Err(USAGE.into());
    };
    let (names, ts, timed) =
        names_and_times(Path::new(dir), times.as_deref(), fps)?;
    if !timed {
        eprintln!("no times given: assuming an even {fps} pictures a second");
    }
    let film = Files(names);
    let (r, found, series) = track::read_film(&film, &ts, symbol, &opt)?;
    std::fs::create_dir_all(out).map_err(|e| format!("{out}: {e}"))?;
    match found.method {
        track::Method::Followed => println!(
            "followed: read by {}, in the tile {:?}, moved up to {} px; the \
             four chosen by their calibration from {} candidates in all",
            found.plane.name(),
            found.tile.unwrap_or_default(),
            found.moved,
            found.candidates
        ),
        track::Method::Still => println!(
            "NOT FOLLOWED: no four of {} candidates showed a calibration \
             in order; the four widest-changing places are read, as for a \
             camera that stands still",
            found.candidates
        ),
    }
    for (k, (x, y, n)) in found.places.iter().enumerate() {
        println!("line {k} read at column {x:.1}, row {y:.1}, {n} pixels");
    }
    let f = Path::new(out).join("places.pgm");
    std::fs::write(&f, track::marked(&film.picture(0)?, &found))
        .map_err(|e| format!("{}: {e}", f.display()))?;
    let mut text = String::new();
    for (i, t) in series.times.iter().enumerate() {
        text.push_str(&format!("{t:.6}"));
        for l in &series.levels {
            text.push_str(&format!(" {:.4}", l[i]));
        }
        text.push('\n');
    }
    let f = Path::new(out).join("levels.txt");
    std::fs::write(&f, text).map_err(|e| format!("{}: {e}", f.display()))?;
    if !r.ordered {
        eprintln!("no calibration read: LEDs taken left to right");
    }
    if let Some(m) = r.measured {
        if (r.symbol - symbol).abs() > 0.0 {
            eprintln!(
                "the calibrations measure a symbol of {m:.4} s, far from the \
                 {symbol:.4} s given: {m:.4} s is used"
            );
        }
    }
    println!("calibrations {}, symbol {:.4} s", r.calibrations, r.symbol);
    if let (Some(rule), Some(layout)) = (r.rule, r.layout) {
        println!(
            "in order by the {} rule, in the {} slots",
            match rule {
                Rule::Strict => "strict",
                Rule::Rise => "rise",
            },
            match layout {
                Layout::Calibration => "old calibration's",
                Layout::Prefix => "round's prefix's",
            }
        );
    }
    clear_out(Path::new(out))?;
    if r.layout == Some(Layout::Prefix) {
        return write_round(&series, r.symbol, exposure, Path::new(out));
    }
    if let Some(g) = &r.glow {
        // In line order: the share of line j's LED in line k's level.
        let o = r.order;
        let rows: Vec<String> = (0..4)
            .map(|j| {
                (0..4)
                    .filter(|&k| k != j)
                    .map(|k| format!("{k} {:.2}", g[o[j]][o[k]]))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .map(|t| format!("[{t}]"))
            .collect();
        println!(
            "glow taken out, each line's share in the others: {}",
            rows.join(" ")
        );
    }
    for (k, l) in r.lines.iter().enumerate() {
        let f = Path::new(out).join(format!("line{k}.bin"));
        std::fs::write(&f, &l.bytes)
            .map_err(|e| format!("{}: {e}", f.display()))?;
        println!(
            "line {k}: {} bytes in {} frames, {} bad, {} lost, {} gaps",
            l.bytes.len(),
            l.frames,
            l.bad,
            l.lost,
            l.gaps
        );
    }
    Ok(())
}

/// The round's reader on the levels, in line order: prints what it read
/// and writes each text, by its number `n`, to `OUT/text<n>.bin`, each
/// place not read as zeros, and which places were read to
/// `OUT/text<n>.places`.
fn write_round(
    series: &Series,
    symbol: f64,
    exposure: Option<f64>,
    out: &Path,
) -> Result<(), String> {
    let exposure = exposure.unwrap_or_else(|| exposure_of(&series.times));
    let rr = read_round(series, symbol, exposure, board_lit());
    println!(
        "the round of issue 2282: {} prefixes, {} symbols read, each \
         picture taken as {exposure:.4} s",
        rr.prefixes, rr.symbols
    );
    if rr.texts.is_empty() {
        return Err("no group of the round was read".into());
    }
    if rr.texts.len() > 1 {
        println!(
            "the text changed in the video: {} texts, kept apart",
            rr.texts.len()
        );
    }
    // A text of one group beside one of more may be a group misread
    // that passed under another number, not a text of its own.
    let most = rr.texts.iter().map(read_of).max().unwrap_or(0);
    for text in &rr.texts {
        write_text(text, out)?;
        if rr.texts.len() > 1 && read_of(text) == 1 && most > 1 {
            println!(
                "text {}: one group only, beside a text of {most}: it may be \
                 a group misread, not a text",
                text.number
            );
        }
    }
    let clashes: usize = rr.texts.iter().map(|t| t.clashes).sum();
    if clashes > 0 {
        return Err(format!(
            "{clashes} places read with two different groups, past the end or \
             with a second end: two texts of one number in the video, or a \
             text of more than 16 groups"
        ));
    }
    Ok(())
}

/// Removes the texts and lines of an earlier video in `out`, which would
/// look like this one's: a board of either code may follow the other in
/// one OUT, and `ledcam/read.sh` prints lines only where there is no text.
fn clear_out(out: &Path) -> Result<(), String> {
    let names = (0..4).flat_map(|n| {
        [
            format!("text{n}.bin"),
            format!("text{n}.places"),
            format!("line{n}.bin"),
        ]
    });
    for name in names {
        let f = out.join(name);
        match std::fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", f.display())),
        }
    }
    Ok(())
}

/// The groups of a text that were read.
fn read_of(text: &Text) -> usize {
    text.groups.iter().filter(|g| g.is_some()).count()
}

/// One text of the round: printed, and written as `write_round` says.
fn write_text(text: &Text, out: &Path) -> Result<(), String> {
    let (mut bytes, mut places) = (Vec::new(), String::new());
    for (n, g) in text.groups.iter().enumerate() {
        bytes.extend(g.unwrap_or_default());
        places.push_str(&format!(
            "{n} {}\n",
            if g.is_some() { "read" } else { "missing" }
        ));
    }
    let read = read_of(text);
    println!(
        "text {}: {read} of {} groups read, its end {}",
        text.number,
        text.groups.len(),
        if text.end_known {
            "in the video"
        } else {
            "not in the video: more may follow"
        }
    );
    if text.clashes > 0 {
        println!(
            "text {}: {} places read with two different groups, past the end \
             or with a second end: it may be two texts of one number",
            text.number, text.clashes
        );
    }
    let n = text.number;
    for (name, data) in [
        (format!("text{n}.bin"), bytes),
        (format!("text{n}.places"), places.into_bytes()),
    ] {
        let f = out.join(name);
        std::fs::write(&f, data)
            .map_err(|e| format!("{}: {e}", f.display()))?;
    }
    Ok(())
}

mod track;

#[cfg(test)]
mod camera;

// The count of a film of brightness levels, which `ledlevels` prints;
// taken in here for the tests that film `LedLevels` (issue 2282).
#[cfg(test)]
mod levels;
// The count of a video of every combination of brightness levels,
// which `ledcombos` prints; taken in for the test that records
// `LedCombos` (issue 2282).
#[cfg(test)]
mod combos;
