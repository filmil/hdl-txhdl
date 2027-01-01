// SPDX-License-Identifier: Apache-2.0
//! From pictures to symbols, for the round of [`super::round`] (issue
//! 2282): the levels each picture shows of the four LEDs in, the lit or
//! dark of each LED in each symbol out, ready for
//! [`super::round::text_of`].
//!
//! The reader finds each prefix's mark, takes its symbol grid from the
//! mark's two edges, and learns from the prefix what each LED shows:
//! - dark, from the mark's two dark parts;
//! - lit at each of the three levels, from its slots alone;
//! - how much of each LED's light falls on each other LED, from the same
//!   slots: the glow.
//!
//! Each symbol after it is then read from the pictures wholly inside it:
//! of the 16 ways the four could be lit, the one whose levels, glow
//! included, lie nearest to what was seen. The four patterns of
//! neighbours lit together show how well the glow adds up; the reader
//! prints nothing, but [`Learned::pattern_error`] says it.
//!
//! Still missing, for the board's reader: the frames come in here with
//! the LEDs in their order already. The slots of each LED alone are
//! there to find that order, so ledcam's own ordering is to take it from
//! these slots, in place of the old calibration's.
//!
//! What a picture shows is given as a share of the way from the darkest
//! to the brightest that LED's spot showed, as the reader of the board's
//! video writes it; nothing here needs it in any unit.
use super::round::{
    prefix, Symbol, ALONE, FULL, MARK, MARK_EACH, PREFIX, SLOT,
};

/// One picture: when it began, and what it showed of each LED.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// When the picture began, in seconds.
    pub t: f64,
    /// What it showed of each LED.
    pub level: [f64; 4],
}

/// The reader's settings: the symbol's length, and how long a picture
/// takes in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// The symbol's length, in seconds.
    pub symbol: f64,
    /// How long each picture takes in light, in seconds.
    pub exposure: f64,
}

/// What a prefix taught the reader.
#[derive(Clone, Debug, PartialEq)]
pub struct Learned {
    /// When the prefix began, in seconds.
    pub start: f64,
    /// What each LED showed dark.
    pub dark: [f64; 4],
    /// What LED `k` showed alone at lit level `j`: `lit[j][k]`.
    pub lit: [[f64; 4]; 3],
    /// Of LED `j`'s rise from dark to fully lit, the share LED `k`'s
    /// spot shows: `glow[j][k]`, 0 on the diagonal.
    pub glow: [[f64; 4]; 4],
    /// The largest difference between what the four patterns of
    /// neighbours showed and what the slots alone say they should, as a
    /// share of that LED's rise.
    pub pattern_error: f64,
}

impl Learned {
    /// What the four LEDs should show, lit as `on`, fully, glow included.
    pub fn expect(&self, on: [bool; 4]) -> [f64; 4] {
        std::array::from_fn(|k| {
            let mut v = self.dark[k];
            for (j, &lit) in on.iter().enumerate() {
                if lit {
                    let rise = self.lit[2][j] - self.dark[j];
                    v += if j == k { rise } else { self.glow[j][k] * rise };
                }
            }
            v
        })
    }

    /// Of the 16 ways the four could be lit, the one nearest to `seen`,
    /// each LED's difference counted against its own rise.
    pub fn nearest(&self, seen: [f64; 4]) -> [bool; 4] {
        let rise: [f64; 4] =
            std::array::from_fn(|k| (self.lit[2][k] - self.dark[k]).max(1e-9));
        (0..16u8)
            .map(|c| std::array::from_fn(|k| c >> k & 1 != 0))
            .min_by(|a: &[bool; 4], b: &[bool; 4]| {
                let d = |on: [bool; 4]| {
                    let e = self.expect(on);
                    (0..4)
                        .map(|k| ((seen[k] - e[k]) / rise[k]).powi(2))
                        .sum::<f64>()
                };
                d(*a).total_cmp(&d(*b))
            })
            .unwrap_or([false; 4])
    }
}

/// What the pictures wholly inside `[a, b)` showed, on average; or, if
/// none is, the picture nearest the middle. `None` if no picture is near.
fn seen(frames: &[Frame], grid: &Grid, a: f64, b: f64) -> Option<[f64; 4]> {
    let margin = 0.05 * grid.symbol;
    let lo = frames.partition_point(|f| f.t < a - grid.symbol);
    let near = &frames[lo..];
    let near = &near[..near.partition_point(|f| f.t < b + grid.symbol)];
    let inside: Vec<&Frame> = near
        .iter()
        .filter(|f| f.t >= a + margin && f.t + grid.exposure <= b - margin)
        .collect();
    if !inside.is_empty() {
        let n = inside.len() as f64;
        return Some(std::array::from_fn(|k| {
            inside.iter().map(|f| f.level[k]).sum::<f64>() / n
        }));
    }
    let mid = (a + b) / 2.0;
    near.iter()
        .filter(|f| (f.t + grid.exposure / 2.0 - mid).abs() < grid.symbol / 2.0)
        .min_by(|x, y| {
            (x.t + grid.exposure / 2.0 - mid)
                .abs()
                .total_cmp(&(y.t + grid.exposure / 2.0 - mid).abs())
        })
        .map(|f| f.level)
}

/// The darkest and brightest the four together showed in the video,
/// taken as the 2nd and 98th hundredths of their sum, so that a few
/// noisy pictures do not move them.
fn sum_bounds(frames: &[Frame]) -> (f64, f64) {
    let mut v: Vec<f64> = frames.iter().map(|f| f.level.iter().sum()).collect();
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    (at(0.02), at(0.98))
}

/// The time of the edge where the pictures change from one side to the
/// other, all four LEDs together; `frames[i]` is the first picture past
/// the old side. If that picture saw some of each, the edge is where
/// its exposure turned, by how far it had gone; else halfway between it
/// and the picture before.
fn edge(frames: &[Frame], grid: &Grid, i: usize) -> f64 {
    let sum = |f: &Frame| f.level.iter().sum::<f64>();
    let (prev, f) = (frames[i - 1], frames[i]);
    let halfway = (prev.t + grid.exposure + f.t) / 2.0;
    let Some(next) = frames.get(i + 1) else {
        return halfway;
    };
    let (old, new) = (sum(&prev), sum(next));
    if (new - old).abs() < 1e-9 {
        return halfway;
    }
    let part = (sum(&f) - old) / (new - old);
    if (0.1..0.9).contains(&part) {
        f.t + grid.exposure * (1.0 - part)
    } else {
        halfway
    }
}

/// When each prefix in the pictures begins: where all four were dark for
/// about `MARK_EACH` symbols, then lit as long, then dark as long, and
/// each LED then showed the most of the four in its own slot at full, as
/// far as the video goes. The grid is taken from the lit part's two
/// edges.
pub fn marks(frames: &[Frame], grid: &Grid) -> Vec<f64> {
    if frames.len() < 3 {
        return Vec::new();
    }
    // All four lit or all dark, by their sum: each LED's own middle moves
    // with its gain, which a hand-held phone swings by a fifth, and an LED
    // lit alone at a low gain can fall under it. All four lit stays over
    // half the way, its gains swung or not, also when the phone's
    // exposure moves all four at once: 0.8 of 1.2 is two thirds. The
    // dark stays under a quarter, whatever the gain. One LED lit alone,
    // with its glow, is near a quarter, and reads as dark or as neither.
    // The prefix's patterns, two LEDs lit with their glow, are about half
    // the way and can pass for all four; with the next mark's dark after
    // them, they look like a mark, which the slots after it tell apart.
    let (lo, hi) = sum_bounds(frames);
    let state = |f: &Frame| -> Option<bool> {
        let s: f64 = f.level.iter().sum();
        if s > lo + 0.5 * (hi - lo) {
            Some(true)
        } else if s < lo + 0.25 * (hi - lo) {
            Some(false)
        } else {
            None
        }
    };
    // Runs of pictures all lit or all dark, (state, first, last), across
    // up to two pictures that are neither: one across an edge, or one
    // that noise moved.
    let mut runs: Vec<(bool, usize, usize)> = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        let Some(s) = state(f) else { continue };
        match runs.last_mut() {
            Some(r) if r.0 == s && i <= r.2 + 3 => r.2 = i,
            _ => runs.push((s, i, i)),
        }
    }
    let long = |r: &(bool, usize, usize)| {
        frames[r.2].t - frames[r.1].t >= (MARK_EACH as f64 - 1.5) * grid.symbol
    };
    let mut out = Vec::new();
    for w in runs.windows(3) {
        let (d0, l, d1) = (&w[0], &w[1], &w[2]);
        if !d0.0
            && l.0
            && !d1.0
            && long(d0)
            && long(l)
            && long(d1)
            && l.1 <= d0.2 + 3
            && d1.1 <= l.2 + 3
        {
            let up = edge(frames, grid, d0.2 + 1);
            let down = edge(frames, grid, l.2 + 1);
            let each = MARK_EACH as f64 * grid.symbol;
            // The prefix began one dark part before the lit part.
            let lit_start = (up + (down - each)) / 2.0;
            let start = lit_start - each;
            if !slots_agree(frames, grid, start) {
                continue;
            }
            out.push(start);
        }
    }
    out
}

/// Whether what follows a mark found at `start` is a prefix's: in each
/// LED's slot at full, that LED rose the most of the four over its own
/// dark in the mark. It asks no level, so no gain moves it, and no LED's
/// colour, reach or spot bright in the dark. A run of the patterns before
/// the next mark's dark, taken for a mark, has that dark and the mark
/// where the slots would be, and fails. A slot with no picture near it,
/// as where the video ends, counts for the mark.
fn slots_agree(frames: &[Frame], grid: &Grid, start: f64) -> bool {
    let part =
        |from: usize, to: usize| part_mean(frames, grid, start, from, to);
    let (Some(d0), Some(d1)) = (part(0, MARK_EACH), part(2 * MARK_EACH, MARK))
    else {
        return true;
    };
    let dark: [f64; 4] = std::array::from_fn(|k| (d0[k] + d1[k]) / 2.0);
    (0..4).all(|k| {
        let s = MARK + (k * 3 + 2) * SLOT;
        part(s, s + SLOT).is_none_or(|v| {
            (0..4).all(|j| j == k || v[k] - dark[k] > v[j] - dark[j])
        })
    })
}

/// What the pictures showed over symbols `from..to` of the prefix that
/// begins at `start`, on average, the first symbol left out as its
/// edge; `None` if none of them has a picture.
fn part_mean(
    frames: &[Frame],
    grid: &Grid,
    start: f64,
    from: usize,
    to: usize,
) -> Option<[f64; 4]> {
    let v: Vec<[f64; 4]> = (from + 1..to)
        .filter_map(|i| {
            let a = start + i as f64 * grid.symbol;
            seen(frames, grid, a, a + grid.symbol)
        })
        .collect();
    if v.is_empty() {
        return None;
    }
    let n = v.len() as f64;
    Some(std::array::from_fn(|k| {
        v.iter().map(|x| x[k]).sum::<f64>() / n
    }))
}

/// What the prefix that begins at `start` teaches; `None` if a part of
/// it has no picture (the mark's three parts, the slots and the
/// patterns), or if an LED's rise at full is not more than a fifth of
/// the largest of the four's.
///
/// `lit` are the round's lit levels, as [`super::round::prefix`] takes
/// them, the highest `FULL`.
pub fn learn(
    frames: &[Frame],
    grid: &Grid,
    start: f64,
    lit: [u16; 3],
) -> Option<Learned> {
    let mean =
        |from: usize, to: usize| part_mean(frames, grid, start, from, to);
    let d0 = mean(0, MARK_EACH)?;
    // The lit part is not counted, but a prefix not seen lit was not
    // seen: a mark found in it may be something else.
    mean(MARK_EACH, 2 * MARK_EACH)?;
    let d1 = mean(2 * MARK_EACH, MARK)?;
    let dark: [f64; 4] = std::array::from_fn(|k| (d0[k] + d1[k]) / 2.0);
    // What all four showed in each slot: LED k alone at level j.
    let mut slot_seen = [[[0.0; 4]; 3]; 4];
    for (k, per) in slot_seen.iter_mut().enumerate() {
        for (j, v) in per.iter_mut().enumerate() {
            let s = MARK + (k * 3 + j) * SLOT;
            *v = mean(s, s + SLOT)?;
        }
    }
    let lit_seen: [[f64; 4]; 3] =
        std::array::from_fn(|j| std::array::from_fn(|k| slot_seen[k][j][k]));
    // An LED that showed little rise at full, as a false mark, a dead
    // LED or one covered, teaches nothing: every share and level below is
    // counted against that rise, and a rise that is only noise would
    // weigh its LED's errors over the others'. Its rise must be more than
    // a fifth of the largest of the four's, which is a lit LED's while
    // one is uncovered, also with three covered; a gain swung by a fifth
    // stays well above that. A rise that is not a number fails as well.
    let rises: [f64; 4] = std::array::from_fn(|k| lit_seen[2][k] - dark[k]);
    let largest = rises.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let low = |x: f64, floor: f64| x.is_nan() || x <= floor;
    if low(largest, 1e-9) || rises.iter().any(|&r| low(r, 0.2 * largest)) {
        return None;
    }
    let glow: [[f64; 4]; 4] = std::array::from_fn(|j| {
        let rise = (lit_seen[2][j] - dark[j]).max(1e-9);
        std::array::from_fn(|k| {
            if j == k {
                0.0
            } else {
                (slot_seen[j][2][k] - dark[k]) / rise
            }
        })
    });
    let mut learned = Learned {
        start,
        dark,
        lit: lit_seen,
        glow,
        pattern_error: 0.0,
    };
    // The patterns: what each should show, from the slots, against what
    // it showed. The levels below full are taken as seen alone, with the
    // glow scaled to each.
    let ideal = prefix(lit);
    let level_of = |d: u16, k: usize| -> f64 {
        if d == 0 {
            return 0.0;
        }
        let j = lit.iter().position(|&l| l == d).unwrap_or(2);
        (learned.lit[j][k] - learned.dark[k])
            / (learned.lit[2][k] - learned.dark[k]).max(1e-9)
    };
    let mut worst: f64 = 0.0;
    for p in 0..4 {
        let s = MARK + ALONE + p * SLOT;
        let v = mean(s, s + SLOT)?;
        let duty: Symbol = ideal[s];
        let off = (0..4)
            .map(|k| {
                let e = learned.dark[k]
                    + (0..4)
                        .map(|j| {
                            let rise = learned.lit[2][j] - learned.dark[j];
                            let part = level_of(duty[j], j) * rise;
                            if j == k {
                                part
                            } else {
                                learned.glow[j][k] * part
                            }
                        })
                        .sum::<f64>();
                let rise = (learned.lit[2][k] - learned.dark[k]).max(1e-9);
                ((v[k] - e) / rise).abs()
            })
            .fold(0.0, f64::max);
        worst = worst.max(off);
    }
    learned.pattern_error = worst;
    Some(learned)
}

/// The symbols the pictures show, as lit or dark, on the grid of the
/// prefixes found, for [`super::round::text_of`]: each prefix as it was
/// sent, as the reader knows it, and each other symbol read with what the
/// nearest prefix before it taught, or the first prefix for those before
/// it. Also what each prefix taught. Empty if no prefix is found.
pub fn symbols(
    frames: &[Frame],
    grid: &Grid,
    lit: [u16; 3],
) -> (Vec<[bool; 4]>, Vec<Learned>) {
    let starts = marks(frames, grid);
    let learned: Vec<Learned> = starts
        .iter()
        .filter_map(|&s| learn(frames, grid, s, lit))
        .collect();
    let Some(first) = learned.first() else {
        return (Vec::new(), learned);
    };
    let ideal: Vec<[bool; 4]> = prefix(lit)
        .iter()
        .map(|s| s.map(|d| d * 2 > FULL))
        .collect();
    let t0 = frames.first().map_or(0.0, |f| f.t);
    let t1 = frames.last().map_or(0.0, |f| f.t + grid.exposure);
    let mut out = Vec::new();
    // A symbol with no picture near it keeps its place, as all dark, and
    // the grid goes on: the code corrects whole moments lost, and the
    // next prefix must fall where it was sent.
    let read = |l: &Learned, a: f64| {
        seen(frames, grid, a, a + grid.symbol)
            .map_or([false; 4], |v| l.nearest(v))
    };
    // Before the first prefix: whole symbols back to the video's start.
    let mut before = Vec::new();
    for i in 1.. {
        let a = first.start - i as f64 * grid.symbol;
        if a < t0 {
            break;
        }
        before.push(read(first, a));
    }
    before.reverse();
    out.extend(before);
    for (n, l) in learned.iter().enumerate() {
        out.extend_from_slice(&ideal);
        // To the next prefix, by whole symbols, or to the last picture.
        let last = match learned.get(n + 1) {
            Some(next) => {
                ((next.start - l.start) / grid.symbol).round() as usize
            }
            None => ((t1 - l.start) / grid.symbol).floor() as usize,
        };
        for i in PREFIX..last {
            out.push(read(l, l.start + i as f64 * grid.symbol));
        }
    }
    (out, learned)
}

#[cfg(test)]
mod tests {
    use super::super::ecc::{N, PAYLOAD};
    use super::super::round::{groups, round, text_of, Text};
    use super::*;

    /// A small generator of test data, so that the tests need no crate.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            let (a, b) = (self.unit().max(1e-12), self.unit());
            (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
        }
    }

    /// Prints how long a test took when it ends, passed or failed, so
    /// that a slower test shows in the log: parts_ledcam_test has one
    /// limit for them all, and a CI host is about three times slower than
    /// a quiet one.
    struct Timed(&'static str, std::time::Instant);

    impl Timed {
        fn new(name: &'static str) -> Self {
            Timed(name, std::time::Instant::now())
        }
    }

    impl Drop for Timed {
        fn drop(&mut self) {
            println!(
                "pictures: {} took {:.1} s",
                self.0,
                self.1.elapsed().as_secs_f64()
            );
        }
    }

    /// The lit levels of the tests, none of them the board's choice.
    const LIT: [u16; 3] = [200, 500, FULL];
    /// 15 symbols a second, a picture every thirtieth taking in a
    /// sixtieth.
    const GRID: Grid = Grid {
        symbol: 1.0 / 15.0,
        exposure: 1.0 / 60.0,
    };

    /// A video held by hand, as a model: what makes it hard.
    #[derive(Clone, Copy, Debug)]
    struct Hand {
        /// Of each LED's light, the share its neighbours' spots show.
        glow: f64,
        /// Each picture's noise, as a share of the LED's rise.
        noise: f64,
        /// How far each LED's gain swings, slowly, over 20 s.
        swing: f64,
        /// How far the board's clock is off the phone's, as a share.
        clock: f64,
        /// How far each picture's time is off its own, at most, seconds.
        jitter: f64,
        /// Whether pictures are lost, as a phone loses them: one in a
        /// hundred alone, and five in a row once a minute.
        drops: bool,
        /// The phone's own exposure, one gain for all four LEDs.
        phone: Phone,
    }

    /// How a phone's exposure moves all four LEDs' gains at once.
    #[derive(Clone, Copy, Debug)]
    enum Phone {
        /// It does not.
        Steady,
        /// By `by` either way, over `period` seconds.
        Swing { by: f64, period: f64 },
        /// From `from` to `to` in one second from `at`.
        Step { at: f64, from: f64, to: f64 },
    }

    impl Phone {
        /// The gain at `t`.
        fn gain(self, t: f64) -> f64 {
            match self {
                Phone::Steady => 1.0,
                Phone::Swing { by, period } => {
                    1.0 + by * (2.0 * std::f64::consts::PI * t / period).sin()
                }
                Phone::Step { at, from, to } => {
                    from + (to - from) * (t - at).clamp(0.0, 1.0)
                }
            }
        }
    }

    /// The light of an LED at a duty, as the phone sees it: brighter than
    /// the duty below full.
    fn light(d: u16) -> f64 {
        (d as f64 / FULL as f64).powf(0.6)
    }

    /// The pictures of `symbols` sent from `t_sent`, taken from `t_from`
    /// for `secs`: each LED's spot sees itself and its neighbours'
    /// glow, through a gain of its own, over each picture's exposure.
    fn video(
        symbols: &[Symbol],
        t_sent: f64,
        t_from: f64,
        secs: f64,
        h: Hand,
        seed: u64,
    ) -> Vec<Frame> {
        let mut r = Rng(seed);
        let gain: [f64; 4] = [0.9, 1.0, 1.1, 0.95];
        let phase: [f64; 4] = std::array::from_fn(|k| 1.7 * k as f64);
        let sym = GRID.symbol * (1.0 + h.clock);
        let at = |t: f64| -> [f64; 4] {
            let i = ((t - t_sent) / sym).floor();
            if i < 0.0 || i as usize >= symbols.len() {
                return [0.0; 4];
            }
            symbols[i as usize].map(light)
        };
        let n = (secs * 30.0) as usize;
        // Five in a row once a minute, somewhere in each minute.
        let bursts: Vec<usize> = (0..n.div_ceil(1800))
            .map(|m| m * 1800 + (r.unit() * 1795.0) as usize)
            .collect();
        let mut frames: Vec<Frame> = (0..n)
            .map(|f| {
                let t = t_from + f as f64 / 30.0;
                let t_true = t + h.jitter * (2.0 * r.unit() - 1.0);
                // The exposure, in eight steps.
                let mut own = [0.0; 4];
                for s in 0..8 {
                    let v = at(t_true + (s as f64 + 0.5) / 8.0 * GRID.exposure);
                    for (o, x) in own.iter_mut().zip(v) {
                        *o += x / 8.0;
                    }
                }
                let level = std::array::from_fn(|k| {
                    let mut v = own[k];
                    if k > 0 {
                        v += h.glow * own[k - 1];
                    }
                    if k < 3 {
                        v += h.glow * own[k + 1];
                    }
                    let g = gain[k]
                        * h.phone.gain(t)
                        * (1.0
                            + h.swing
                                * (2.0 * std::f64::consts::PI * t / 20.0
                                    + phase[k])
                                    .sin());
                    0.05 + 0.6 * g * v + 0.6 * gain[k] * h.noise * r.normal()
                });
                Frame { t, level }
            })
            .collect();
        if h.drops {
            let mut f = 0;
            frames.retain(|_| {
                let lost = r.unit() < 0.01
                    || bursts.iter().any(|&b| (b..b + 5).contains(&f));
                f += 1;
                !lost
            });
        }
        frames
    }

    fn message(n: usize) -> Vec<u8> {
        (0..n * PAYLOAD).map(|i| (i * 53 + 7) as u8).collect()
    }

    fn whole(got: &Option<Text>, t: &[u8], n: usize) -> bool {
        got.as_ref().is_some_and(|got| {
            got.end_known
                && got.groups.len() == n
                && got
                    .groups
                    .iter()
                    .zip(groups(t))
                    .all(|(g, w)| *g == Some(w.payload))
        })
    }

    /// Three rounds with nothing hard about them: every symbol is read
    /// right, the glow is learned, and the text is whole.
    #[test]
    fn clean_pictures_are_read() {
        let _t = Timed::new("clean_pictures_are_read");
        let t = message(8);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        for _ in 0..3 {
            sent.extend_from_slice(&r);
        }
        let h = Hand {
            glow: 0.22,
            noise: 0.0,
            swing: 0.0,
            clock: 0.0,
            jitter: 0.0,
            drops: false,
            phone: Phone::Steady,
        };
        let secs = sent.len() as f64 * GRID.symbol + 1.0;
        let frames = video(&sent, 0.013, 0.0, secs, h, 1);
        let (on, learned) = symbols(&frames, &GRID, LIT);
        assert_eq!(learned.len(), 3, "{learned:?}");
        for l in &learned {
            // LED 1's light on LED 0, scaled by their gains: 0.22 * 0.9.
            assert!((l.glow[1][0] - 0.22 * 0.9).abs() < 0.03, "{:?}", l.glow);
            assert!(l.glow[0][2].abs() < 0.03, "{:?}", l.glow);
        }
        let want: Vec<[bool; 4]> =
            sent.iter().map(|s| s.map(|d| d * 2 > FULL)).collect();
        let wrong = on.iter().zip(&want).filter(|(a, b)| a != b).count();
        assert!(
            on.len() >= want.len(),
            "{} symbols of {}",
            on.len(),
            want.len()
        );
        assert_eq!(wrong, 0);
        assert!(whole(&text_of(&on), &t, 8));
    }

    /// An empty text, prefixes only, with the glow and the noise of the
    /// hand-held videos, its gains steady or swung: a mark is found at
    /// each prefix and nowhere else. The slots of one LED alone read as
    /// dark by the four's sum. The neighbours' patterns, two LEDs lit
    /// with their glow, are about half the way to all four, and with the
    /// next mark's dark just after them they pass for a mark: the slots
    /// after it, which are not a prefix's, must tell it apart.
    #[test]
    fn an_empty_text_shows_only_its_marks() {
        let r = round(&[], LIT);
        let mut sent = Vec::new();
        for _ in 0..4 {
            sent.extend_from_slice(&r);
        }
        for swing in [0.0, 0.2] {
            let h = Hand {
                glow: 0.22,
                noise: 0.05,
                swing,
                clock: 0.0,
                jitter: 0.0,
                drops: false,
                phone: Phone::Steady,
            };
            let secs = sent.len() as f64 * GRID.symbol + 1.0;
            let frames = video(&sent, 0.013, 0.0, secs, h, 3);
            let found = marks(&frames, &GRID);
            let want: Vec<f64> = (0..4)
                .map(|i| 0.013 + (i * r.len()) as f64 * GRID.symbol)
                .collect();
            assert_eq!(
                found.len(),
                want.len(),
                "swing {swing}: {found:?}, want {want:?}"
            );
            for (f, w) in found.iter().zip(&want) {
                assert!(
                    (f - w).abs() < 0.5 * GRID.symbol,
                    "swing {swing}: {found:?}, want {want:?}"
                );
            }
        }
    }

    /// The phone's exposure moving all four LEDs at once, by a fifth
    /// either way over 20 s and over 6 s, and in a step from 0.8 to 1.2
    /// within a second in the middle of a prefix: in an empty text a mark
    /// is found at each prefix and nowhere else, and a text of 8 groups
    /// is read whole.
    #[test]
    fn the_phone_s_exposure_moves_no_mark() {
        let _t = Timed::new("the_phone_s_exposure_moves_no_mark");
        let empty = round(&[], LIT);
        let t = message(8);
        let full = round(&t, LIT);
        for r in [&empty, &full] {
            let mut sent = Vec::new();
            for _ in 0..4 {
                sent.extend_from_slice(r);
            }
            let middle = 0.013 + (r.len() + PREFIX / 2) as f64 * GRID.symbol;
            for phone in [
                Phone::Swing {
                    by: 0.2,
                    period: 20.0,
                },
                Phone::Swing {
                    by: 0.2,
                    period: 6.0,
                },
                Phone::Step {
                    at: middle,
                    from: 0.8,
                    to: 1.2,
                },
            ] {
                let h = Hand {
                    glow: 0.22,
                    noise: 0.05,
                    swing: 0.0,
                    clock: 0.0,
                    jitter: 0.0,
                    drops: false,
                    phone,
                };
                let secs = sent.len() as f64 * GRID.symbol + 1.0;
                let frames = video(&sent, 0.013, 0.0, secs, h, 9);
                let found = marks(&frames, &GRID);
                let want: Vec<f64> = (0..4)
                    .map(|i| 0.013 + (i * r.len()) as f64 * GRID.symbol)
                    .collect();
                let len = r.len();
                assert_eq!(
                    found.len(),
                    want.len(),
                    "{len} symbols a round, {phone:?}: {found:?}, want {want:?}"
                );
                for (f, w) in found.iter().zip(&want) {
                    assert!(
                        (f - w).abs() < 0.5 * GRID.symbol,
                        "{len} symbols a round, {phone:?}: {found:?}, want {want:?}"
                    );
                }
                if r.len() > PREFIX {
                    let (on, _) = symbols(&frames, &GRID, LIT);
                    assert!(whole(&text_of(&on), &t, 8), "{phone:?}");
                }
            }
        }
    }

    /// A spot bright in the dark, LED 1's above LED 0's when lit: each
    /// mark is still found, as the slots go by each LED's rise over its
    /// own dark, not by the level.
    #[test]
    fn a_spot_bright_in_the_dark_moves_no_mark() {
        let t = message(8);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        for _ in 0..3 {
            sent.extend_from_slice(&r);
        }
        let h = Hand {
            glow: 0.22,
            noise: 0.05,
            swing: 0.0,
            clock: 0.0,
            jitter: 0.0,
            drops: false,
            phone: Phone::Steady,
        };
        let secs = sent.len() as f64 * GRID.symbol + 1.0;
        let frames: Vec<Frame> = video(&sent, 0.013, 0.0, secs, h, 13)
            .into_iter()
            .map(|mut f| {
                f.level[1] += 1.0;
                f
            })
            .collect();
        let found = marks(&frames, &GRID);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(whole(&text_of(&symbols(&frames, &GRID, LIT).0), &t, 8));
    }

    /// An LED covered, at the hand-held videos' noise: each prefix
    /// teaches nothing, since that LED's rise is noise, and nothing is
    /// read with it; nor with three covered. The same video uncovered
    /// teaches at every prefix.
    #[test]
    fn a_covered_led_teaches_nothing() {
        let t = message(8);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        for _ in 0..3 {
            sent.extend_from_slice(&r);
        }
        let h = Hand {
            glow: 0.22,
            noise: 0.05,
            swing: 0.0,
            clock: 0.0,
            jitter: 0.0,
            drops: false,
            phone: Phone::Steady,
        };
        let secs = sent.len() as f64 * GRID.symbol + 1.0;
        let frames = video(&sent, 0.013, 0.0, secs, h, 5);
        let starts: Vec<f64> = (0..3)
            .map(|i| 0.013 + (i * r.len()) as f64 * GRID.symbol)
            .collect();
        for &s in &starts {
            assert!(learn(&frames, &GRID, s, LIT).is_some(), "uncovered, {s}");
        }
        // LED 0 covered: its spot shows the dark and the noise only, as
        // `video` makes them.
        let mut rng = Rng(11);
        let covered: Vec<Frame> = frames
            .iter()
            .map(|f| {
                let mut level = f.level;
                level[0] = 0.05 + 0.6 * 0.9 * h.noise * rng.normal();
                Frame { t: f.t, level }
            })
            .collect();
        for &s in &starts {
            assert!(learn(&covered, &GRID, s, LIT).is_none(), "covered, {s}");
        }
        let (on, learned) = symbols(&covered, &GRID, LIT);
        assert!(learned.is_empty(), "{learned:?}");
        assert!(on.is_empty());
        // Three covered: the middle of the four rises is then noise too,
        // and the largest, LED 3's, is what the floor goes by.
        let three: Vec<Frame> = frames
            .iter()
            .map(|f| {
                let mut level = f.level;
                for (k, g) in [0.9, 1.0, 1.1].into_iter().enumerate() {
                    level[k] = 0.05 + 0.6 * g * h.noise * rng.normal();
                }
                Frame { t: f.t, level }
            })
            .collect();
        for &s in &starts {
            assert!(learn(&three, &GRID, s, LIT).is_none(), "three, {s}");
        }
    }

    /// Videos held by hand, at several noises: each symbol's errors, and
    /// what the round's reader made of them, printed. No text may be
    /// read wrong; at the noises up to 0.1 of a rise, every text whole.
    #[test]
    fn handheld_pictures_are_read_and_counted() {
        let _t = Timed::new("handheld_pictures_are_read_and_counted");
        let t = message(8);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        for _ in 0..6 {
            sent.extend_from_slice(&r);
        }
        let want: Vec<[bool; 4]> =
            sent.iter().map(|s| s.map(|d| d * 2 > FULL)).collect();
        for (noise, drops) in [
            (0.05, false),
            (0.05, true),
            (0.1, false),
            (0.1, true),
            (0.15, false),
            (0.2, false),
            (0.3, false),
        ] {
            let h = Hand {
                glow: 0.22,
                noise,
                swing: 0.2,
                clock: 2e-4,
                jitter: 0.002,
                drops,
                phone: Phone::Steady,
            };
            let secs = sent.len() as f64 * GRID.symbol + 1.0;
            let frames = video(&sent, 0.021, 0.0, secs, h, 7);
            let (on, learned) = symbols(&frames, &GRID, LIT);
            let wrong = on.iter().zip(&want).filter(|(a, b)| a != b).count();
            let got = text_of(&on);
            let wrong_groups = got.as_ref().map_or(0, |g| {
                g.groups
                    .iter()
                    .zip(groups(&t))
                    .filter(|(g, w)| g.is_some_and(|g| g != w.payload))
                    .count()
            });
            let read = got
                .as_ref()
                .map_or(0, |g| g.groups.iter().filter(|g| g.is_some()).count());
            // Each round's groups on their own, before the rounds mend one
            // another: the figure to set against the comparison's table.
            let each = super::super::round::read(&on);
            let sent_groups = groups(&t);
            let read_each = each
                .iter()
                .filter(|(_, g)| {
                    g.as_ref().is_ok_and(|(g, _)| {
                        sent_groups[g.count as usize % 8] == *g
                    })
                })
                .count();
            let wrong_each = each
                .iter()
                .filter(|(_, g)| {
                    g.as_ref().is_ok_and(|(g, _)| {
                        sent_groups[g.count as usize % 8] != *g
                    })
                })
                .count();
            // From the hand-held video's table on #2282: by the halo, one
            // picture's spread is 0.05 to 0.14 of the way from dark to
            // full; by the core, 0.08 to 0.18.
            let case = if noise == 0.1 {
                " (the halo's case)"
            } else if noise == 0.15 {
                " (the core's case)"
            } else {
                ""
            };
            let lost = if drops { ", pictures lost" } else { "" };
            let worst =
                learned.iter().map(|l| l.pattern_error).fold(0.0, f64::max);
            println!(
                "pictures, noise {noise}{case}{lost}: {} prefixes, symbols {} of {} wrong ({:.2} %), patterns off by {worst:.3} at most; groups of all 48 read {read_each}, WRONG {wrong_each}; text: {read} of 8 groups, {wrong_groups} WRONG, whole {}",
                learned.len(),
                wrong,
                want.len(),
                100.0 * wrong as f64 / want.len() as f64,
                whole(&got, &t, 8)
            );
            assert!(on.len() >= want.len(), "noise {noise}: the grid");
            assert_eq!(wrong_groups, 0, "noise {noise}");
            assert_eq!(wrong_each, 0, "noise {noise}");
            if noise <= 0.1 && !drops {
                assert!(whole(&got, &t, 8), "noise {noise}");
            }
        }
    }

    /// How long a video held by hand must be to hold the whole text, from
    /// starts spread over a round and at every symbol near a prefix, on
    /// pictures: the prefix's slots and patterns are needed too, so about
    /// a round and a prefix, where each LED's gain swings by a tenth or
    /// less. Where it swings by a fifth, a start in the last symbols of a
    /// prefix leaves one prefix in a video of a round and a prefix, and
    /// every group is read with its levels, some seconds from it: a group
    /// can be lost, and then its next copy is needed, up to a round more.
    /// With 8 groups, a round of 342 symbols, from 83 into the round, the
    /// prefix is at 259; LED 4 lit is read as dark three times in the
    /// fourth group, 104 to 134, which is lost, and the text holds at 478,
    /// where that group's next copy ends: the round and 136. With a swing
    /// of 0 or 0.1 the same start holds at the round and the prefix. The
    /// video's guide asks for two rounds or more. Printed.
    #[test]
    fn a_video_of_a_round_and_a_prefix_holds_the_text() {
        let _t = Timed::new("a_video_of_a_round_and_a_prefix_holds_the_text");
        let n = 8;
        let t = message(n);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        // Five rounds: the last start and two rounds after it fit.
        for _ in 0..5 {
            sent.extend_from_slice(&r);
        }
        let len = r.len();
        for (swing, bound) in
            [(0.0, len + PREFIX), (0.1, len + PREFIX), (0.2, 2 * len)]
        {
            let h = Hand {
                glow: 0.22,
                noise: 0.05,
                swing,
                clock: 2e-4,
                jitter: 0.002,
                drops: false,
                phone: Phone::Steady,
            };
            let mut longest = 0;
            let mut failed: Vec<String> = Vec::new();
            // Starts every half group over a round, and at every symbol
            // from just before a prefix to its end, where the worst lie:
            // the prefix is cut, and the next one is needed whole.
            let starts = (len..2 * len)
                .step_by(N / 2)
                .chain(2 * len - 3..=2 * len + PREFIX);
            for a in starts {
                let from = a as f64 * GRID.symbol;
                let holds = |l: usize| {
                    let frames = video(
                        &sent,
                        0.0,
                        from,
                        l as f64 * GRID.symbol,
                        h,
                        a as u64,
                    );
                    whole(&text_of(&symbols(&frames, &GRID, LIT).0), &t, n)
                };
                if !holds(2 * len) {
                    let frames = video(
                        &sent,
                        0.0,
                        from,
                        2.0 * len as f64 * GRID.symbol,
                        h,
                        a as u64,
                    );
                    let (on, learned) = symbols(&frames, &GRID, LIT);
                    let starts: Vec<f64> = learned
                        .iter()
                        .map(|l| (l.start - from) / GRID.symbol)
                        .collect();
                    let got = text_of(&on);
                    failed.push(format!(
                        "swing {swing}, from {a}: marks at {:?} symbols in, prefixes at {starts:.2?}, {} symbols, text {:?}",
                        marks(&frames, &GRID)
                            .iter()
                            .map(|t| ((t - from) / GRID.symbol * 100.0).round() / 100.0)
                            .collect::<Vec<_>>(),
                        on.len(),
                        got.map(|g| (g.end_known, g.groups.iter().map(|x| x.is_some()).collect::<Vec<_>>()))
                    ));
                    continue;
                }
                let (mut lo, mut hi) = (0, 2 * len);
                while lo + 1 < hi {
                    let mid = (lo + hi) / 2;
                    if holds(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                longest = longest.max(hi);
            }
            println!(
                "pictures: swing {swing}, {n} groups, a round of {len} symbols: every start tried read within {longest} symbols, the round and {}, {:.1} s",
                longest - len,
                longest as f64 * GRID.symbol
            );
            assert!(failed.is_empty(), "not held by two rounds: {failed:#?}");
            assert!(
                longest <= bound,
                "swing {swing}: {longest}, more than {bound}"
            );
        }
    }

    /// A pair of pictures lost in the third group of a round: the grid
    /// goes on past them, and every group is read.
    #[test]
    fn a_lost_pair_of_pictures_costs_no_group() {
        let _t = Timed::new("a_lost_pair_of_pictures_costs_no_group");
        let t = message(8);
        let r = round(&t, LIT);
        let mut sent = Vec::new();
        for _ in 0..3 {
            sent.extend_from_slice(&r);
        }
        let h = Hand {
            glow: 0.22,
            noise: 0.05,
            swing: 0.0,
            clock: 0.0,
            jitter: 0.0,
            drops: false,
            phone: Phone::Steady,
        };
        let secs = sent.len() as f64 * GRID.symbol + 1.0;
        let mut frames = video(&sent, 0.0, 0.0, secs, h, 3);
        // The middle of the third group of the second round: one symbol's
        // two pictures.
        let at = (r.len() + PREFIX + 2 * N + N / 2) as f64 * GRID.symbol;
        // The pictures are taken every thirtieth from 0, two to a symbol:
        // those that begin at the symbol's start and halfway through it.
        let first = (at * 30.0).round() as i64;
        let before = frames.len();
        frames.retain(|f| {
            let i = (f.t * 30.0).round() as i64;
            i != first && i != first + 1
        });
        assert_eq!(before - frames.len(), 2, "two pictures taken out");
        let (on, _) = symbols(&frames, &GRID, LIT);
        let want: Vec<[bool; 4]> =
            sent.iter().map(|s| s.map(|d| d * 2 > FULL)).collect();
        assert!(
            on.len() >= want.len(),
            "the grid went on: {} of {}",
            on.len(),
            want.len()
        );
        assert!(whole(&text_of(&on), &t, 8));
        // The second round alone, from its own prefix: every group.
        let second = &on[r.len()..2 * r.len() + PREFIX];
        let read = super::super::round::read(second);
        let ok = read.iter().filter(|(_, g)| g.is_ok()).count();
        assert_eq!(ok, 8, "{read:?}");
    }
}
