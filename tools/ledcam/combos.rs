// SPDX-License-Identifier: Apache-2.0
//! The count of a video of `LedCombos` (issue 2282): from the per-picture
//! levels `ledcam` writes, every whole block found, its number, and how
//! each LED's levels read against the block's own header.
//!
//! A block is placed by its calibration, which `levels::calibrations`
//! finds, and named by the two symbols of its number after it, read by
//! lit and dark alone. Each LED's thresholds come from that block's
//! header only: its dark and full level from the calibration, the lower
//! levels from its symbols alone. So a video that starts or ends
//! anywhere still counts every whole block in it, and the camera's
//! drift between blocks is followed.
//!
//! A symbol is read from the picture that sees most of it, as the
//! window fitted on the calibration says, and only if at least half of
//! that picture's stretch lies in it (`FLOOR`). This count is of
//! the reader's levels, the mean of a spot in each LED's core; a
//! measure of the halo at full size is hand work until issue 2317.
use super::levels::{calibrations, Film};
use std::fmt::Write as _;
use txhdl_parts::ledcam::combos::{
    order, symbol, BLOCK, BLOCKS, CAL, DARK, EACH, HEADER, LEVELS, NUMBER,
    PER_BLOCK,
};
use txhdl_parts::ledcam::{CAL_EACH, CAL_OFF, CAL_ON};

/// One whole block found in a video.
#[derive(Debug, Clone)]
pub struct Block {
    /// Its number, 0 to `BLOCKS - 1`.
    pub number: usize,
    /// When its calibration's all-lit stretch starts, in seconds.
    pub at: f64,
    /// Each LED's level as read, by the five levels, as a part of the way
    /// from the header's dark to its full: `header[k][l]`.
    pub header: [[f64; 5]; 4],
    /// Each combination's symbol as read: for each LED, its level (0 to
    /// 4) as sent and its reading as a part of the way.
    pub symbols: Vec<[(usize, f64); 4]>,
    /// Combinations left out, as no picture had at least `FLOOR` of its
    /// stretch in them.
    pub skipped: usize,
    /// For each combination read, its index in the block and the picture
    /// it was read from.
    pub picked: Vec<(usize, Option<usize>)>,
    /// The indices of the combinations left out.
    pub left_out: Vec<usize>,
    /// The first picture over the middle of the calibration, in seconds.
    pub at0: f64,
    /// The fitted window, (offset, width) in symbols, if fitted.
    pub win: Option<(f64, f64)>,
    /// Each LED's dark, from the calibration.
    pub off: [f64; 4],
    /// Each LED's full, from the calibration.
    pub on: [f64; 4],
}

/// The reading nearest time `t`, as a part of LED `k`'s way from `off`
/// to `on`, if within half a symbol `sym` of it.
fn at(
    film: &Film,
    k: usize,
    t: f64,
    off: f64,
    on: f64,
    sym: f64,
) -> Option<f64> {
    let i = film
        .times
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - t).abs().total_cmp(&(b.1 - t).abs()))?
        .0;
    if (film.times[i] - t).abs() > 0.5 * sym {
        return None;
    }
    Some((film.levels[k][i] - off) / (on - off))
}

fn mean(film: &Film, k: usize, a: f64, b: f64) -> Option<f64> {
    let v: Vec<f64> = (0..film.times.len())
        .filter(|&i| film.times[i] >= a && film.times[i] <= b)
        .map(|i| film.levels[k][i])
        .collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Whether LED `k` is lit at `p` symbols after the calibration's start,
/// in the calibration and the dark before it.
fn cal_lit(k: usize, p: f64) -> bool {
    let (on, off) = (CAL_ON as f64, (CAL_ON + CAL_OFF) as f64);
    if p < 0.0 || p >= CAL as f64 {
        false
    } else if p < on {
        true
    } else if p < off {
        false
    } else {
        ((p - off) / CAL_EACH as f64) as usize == k
    }
}

/// The part of `[a, b]`, in symbols after the calibration's start, in
/// which LED `k` is lit.
fn cal_part(k: usize, a: f64, b: f64) -> f64 {
    let mut x = a;
    let mut lit = 0.0;
    while x < b - 1e-12 {
        // The next symbol edge strictly after `x`.
        let mut e = x.floor() + 1.0;
        if e <= x + 1e-12 {
            e += 1.0;
        }
        let y = e.min(b);
        if cal_lit(k, (x + y) / 2.0) {
            lit += y - x;
        }
        x = y;
    }
    lit / (b - a)
}

/// Where each picture looks, fitted on the calibration alone. The first
/// picture over the middle, which `calibrations` gives, may be up to a
/// picture late, half a symbol, and a picture takes in a stretch of
/// time, not a moment; a combination of one symbol stands neither. So
/// picture `i` is taken to see the stretch from `x_i = (t_i - at0) /
/// sym + offset` for `width` symbols, in symbols after the
/// calibration's start, and the offset (-1.25 to +1 symbol by
/// fortieths, so that a picture late by more than half a symbol, at 24
/// pictures a second or beside a dropped one, is still fitted) and the
/// width (a twentieth to a whole symbol by twentieths) are those that
/// best predict, by least squares, each LED's part lit in its stretch,
/// over the pictures from `DARK - 1.25` symbols before the calibration
/// to two symbols before its end: at the least offset a picture's
/// stretch then begins in the dark, and at the most offset and width it
/// ends where the calibration does, so none reaches the combination
/// before the dark or the block's number after the calibration, where
/// LED 3 is lit, which the model takes as dark.
///
/// When no picture in that span crosses an edge, as with pictures in
/// step with the symbols (the calibration's LEDs change only every two
/// symbols), many fits are equally good, and the one taken is the widest
/// stretch they allow: from the least start to the greatest end among
/// them, if that is itself one of them, or else the widest of them, of
/// those the middle offset. The true stretch lies inside the widest, so
/// a picture it puts wholly inside a symbol is wholly inside it in
/// truth: the reader may leave out a picture it could have used, but
/// does not read one that crosses into the next symbol, as one at 29.97
/// pictures a second does as it slides against the symbols, by about a
/// thousandth of a symbol in each symbol, a fifth over a block. A
/// narrower one, such as the middle of their list, may believe such a
/// picture inside. With noise, as in a real video, the best fit is
/// single and this choice does not arise. Nor does it where the true
/// stretch lies off the search's grid and pictures cross an edge only at
/// one end: as a rule no fit is then exact, and the single best one, won
/// by the grid more than by the pictures, may be narrower than the truth
/// (by 0.15 of a symbol at its start in one made-up case, which read no
/// symbol wrong). Where every crossing picture crosses at one fraction,
/// as some rates give, 24 a second among them, a narrower window on the
/// grid can fit exactly. Not fitted on the combinations, which are what
/// is measured.
fn fit_window(
    film: &Film,
    at0: f64,
    sym: f64,
    off: &[f64; 4],
    on: &[f64; 4],
) -> (f64, f64) {
    let (offset, width, _) = fit_window_err(film, at0, sym, off, on);
    (offset, width)
}

/// [`fit_window`], and the error of the fit it takes.
fn fit_window_err(
    film: &Film,
    at0: f64,
    sym: f64,
    off: &[f64; 4],
    on: &[f64; 4],
) -> (f64, f64, f64) {
    let span: Vec<(f64, [f64; 4])> = (0..film.times.len())
        .filter(|&i| {
            let t = film.times[i];
            t >= at0 - sym * (DARK as f64 - 1.25)
                && t <= at0 + sym * (CAL as f64 - 2.0)
        })
        .map(|i| {
            (
                (film.times[i] - at0) / sym,
                std::array::from_fn(|k| {
                    (film.levels[k][i] - off[k]) / (on[k] - off[k])
                }),
            )
        })
        .collect();
    let mut tries: Vec<(f64, f64, f64)> = Vec::new();
    for n in -50..=40 {
        let offset = n as f64 / 40.0;
        for m in 1..=20 {
            let width = m as f64 / 20.0;
            let err: f64 = span
                .iter()
                .map(|(x, v)| {
                    (0..4)
                        .map(|k| {
                            let a = x + offset;
                            (v[k] - cal_part(k, a, a + width)).powi(2)
                        })
                        .sum::<f64>()
                })
                .sum();
            tries.push((offset, width, err));
        }
    }
    let least = tries.iter().map(|x| x.2).fold(f64::INFINITY, f64::min);
    let best: Vec<&(f64, f64, f64)> = tries
        .iter()
        .filter(|x| x.2 <= least * (1.0 + 1e-6) + 1e-9)
        .collect();
    let start = best.iter().map(|x| x.0).fold(f64::INFINITY, f64::min);
    let end = best
        .iter()
        .map(|x| x.0 + x.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    if let Some(w) = best
        .iter()
        .find(|x| near(x.0, start) && near(x.0 + x.1, end))
    {
        return **w;
    }
    let widest = best.iter().map(|x| x.1).fold(f64::NEG_INFINITY, f64::max);
    let of: Vec<&&(f64, f64, f64)> =
        best.iter().filter(|x| near(x.1, widest)).collect();
    **of[of.len() / 2]
}

/// The picture that sees most of symbol `s` after the calibration's
/// start, with the stretch each picture sees as fitted; of pictures that
/// see as much, the one whose stretch is nearest the symbol's middle.
/// None if even that one has less than `floor` of its stretch in the
/// symbol: a picture beside dropped ones may barely touch it, and would
/// read the symbol before or after.
fn pick(
    film: &Film,
    at0: f64,
    sym: f64,
    win: (f64, f64),
    s: usize,
    floor: f64,
) -> Option<usize> {
    let (offset, width) = win;
    let (a, b) = (s as f64, s as f64 + 1.0);
    let mid = s as f64 + 0.5;
    let mut best: Option<(usize, f64, f64)> = None;
    for (i, t) in film.times.iter().enumerate() {
        let x = (t - at0) / sym + offset;
        let inside = (x + width).min(b) - x.max(a);
        if inside <= 0.0 {
            continue;
        }
        let far = (x + width / 2.0 - mid).abs();
        let better = match best {
            None => true,
            Some((_, bi, bf)) => {
                inside > bi + 1e-9 || (inside > bi - 1e-9 && far < bf)
            }
        };
        if better {
            best = Some((i, inside, far));
        }
    }
    best.filter(|x| x.1 >= floor * width - 1e-9).map(|x| x.0)
}

/// The least part of a picture's stretch that must lie in a combination's
/// symbol for the picture to read it.
const FLOOR: f64 = 0.5;

/// Every whole block in the video, in the order found, each placed by
/// its calibration's fitted window.
pub fn blocks(film: &Film, sym: f64) -> Vec<Block> {
    blocks_from(film, sym, true)
}

/// As `blocks`, with the window fitted or, `fit` false, each symbol read
/// at the picture nearest its middle from the first picture over the
/// middle, as `calibrations` gives it: the test shows that this is not
/// enough.
fn blocks_from(film: &Film, sym: f64, fit: bool) -> Vec<Block> {
    let o = order();
    let end = *film.times.last().unwrap_or(&0.0);
    let mut out = Vec::new();
    for at0 in calibrations(film, sym) {
        // The block, `DARK` symbols before its calibration, must lie
        // whole in the video.
        if at0 + sym * (BLOCK - DARK) as f64 > end {
            continue;
        }
        // Dark and full from the calibration: the lit stretch from one
        // symbol after `at0` to three before its end, the dark from three
        // symbols into it to three before its end.
        let mut off = [0.0; 4];
        let mut on = [0.0; 4];
        let mut whole = true;
        for (k, (on_k, off_k)) in on.iter_mut().zip(off.iter_mut()).enumerate()
        {
            match (
                mean(film, k, at0 + sym, at0 + sym * (CAL_ON - 3) as f64),
                mean(
                    film,
                    k,
                    at0 + sym * (CAL_ON + 3) as f64,
                    at0 + sym * (CAL_ON + CAL_OFF - 3) as f64,
                ),
            ) {
                (Some(a), Some(b)) if a > b => {
                    *on_k = a;
                    *off_k = b;
                }
                _ => whole = false,
            }
        }
        if !whole {
            continue;
        }
        // Symbol `s` after the calibration's start, as LED `k`'s part of
        // its way: from the picture that sees most of it, or, not
        // fitted, the picture nearest its middle from the first picture
        // over the middle.
        let win = fit.then(|| fit_window(film, at0, sym, &off, &on));
        // The header's symbols are read from the best picture whatever
        // its part inside, as the header holds runs of alike symbols;
        // each combination only from a picture with at least half its
        // stretch in it, `FLOOR`, or it is left out.
        let read_with = |k: usize, s: usize, floor: f64| -> Option<f64> {
            match win {
                Some(w) => pick(film, at0, sym, w, s, floor)
                    .map(|i| (film.levels[k][i] - off[k]) / (on[k] - off[k])),
                None => at(
                    film,
                    k,
                    at0 + sym * (s as f64 + 0.5),
                    off[k],
                    on[k],
                    sym,
                ),
            }
        };
        let read = |k: usize, s: usize| read_with(k, s, 0.0);
        let start = at0 - win.map_or(0.0, |w| w.0) * sym;
        // The number: LEDs 0 to 2 in binary with LED 3 lit, then the
        // complement of all four, each by over or under half its way.
        // Each is a single symbol between unlike ones, so it is read as a
        // combination is, from a picture at least half inside.
        let bits = |s: usize| -> Option<usize> {
            let mut b = 0;
            for k in 0..4 {
                let v = read_with(k, s, FLOOR)?;
                b |= ((v > 0.5) as usize) << k;
            }
            Some(b)
        };
        let s = CAL;
        let (Some(a), Some(n)) = (bits(s), bits(s + 1)) else {
            continue;
        };
        if a ^ n != 0b1111 || a & 0b1000 == 0 || a & 0b0111 >= BLOCKS {
            continue;
        }
        let number = a & 0b0111;
        // The three middle levels, each LED alone; the dark and full are
        // the calibration's. A level with no picture at all, as a burst
        // of dropped pictures longer than its `EACH` symbols leaves, makes
        // the block's header unknown, and the block is not counted.
        let mut header = [[0.0, 0.0, 0.0, 0.0, 1.0]; 4];
        let mut known = true;
        for (k, h) in header.iter_mut().enumerate() {
            for j in 0..3 {
                let s0 = CAL + NUMBER + (3 * k + j) * EACH;
                let v: Vec<f64> =
                    (0..EACH).filter_map(|e| read(k, s0 + e)).collect();
                if v.is_empty() {
                    known = false;
                } else {
                    h[3 - j] = v.iter().sum::<f64>() / v.len() as f64;
                }
            }
        }
        if !known {
            continue;
        }
        let mut symbols = Vec::with_capacity(PER_BLOCK);
        let mut picked = Vec::with_capacity(PER_BLOCK);
        let mut left_out = Vec::new();
        for i in 0..PER_BLOCK {
            let s = HEADER - DARK + i;
            let sent = symbol(number * BLOCK + HEADER + i, &o);
            let mut row = [(0, 0.0); 4];
            let mut ok = true;
            for (k, r) in row.iter_mut().enumerate() {
                let level =
                    LEVELS.iter().position(|&c| c == sent[k]).unwrap_or(0);
                match read_with(k, s, FLOOR) {
                    Some(v) => *r = (level, v),
                    None => ok = false,
                }
            }
            if ok {
                symbols.push(row);
                picked.push((
                    i,
                    win.and_then(|w| pick(film, at0, sym, w, s, FLOOR)),
                ));
            } else {
                left_out.push(i);
            }
        }
        out.push(Block {
            number,
            at: start,
            header,
            skipped: PER_BLOCK - symbols.len(),
            symbols,
            picked,
            left_out,
            at0,
            win,
            off,
            on,
        });
    }
    out
}

/// For LED `k`, using the levels `use_levels` (indices into `LEVELS`),
/// the symbols read wrong and all those judged: each reading is given
/// the nearest of those levels in its block's header.
pub fn wrong(
    blocks: &[Block],
    k: usize,
    use_levels: &[usize],
) -> (usize, usize) {
    let mut bad = 0;
    let mut all = 0;
    for b in blocks {
        for row in &b.symbols {
            let (sent, v) = row[k];
            if !use_levels.contains(&sent) {
                continue;
            }
            let read = use_levels
                .iter()
                .copied()
                .min_by(|&x, &y| {
                    (b.header[k][x] - v)
                        .abs()
                        .total_cmp(&(b.header[k][y] - v).abs())
                })
                .unwrap_or(0);
            all += 1;
            bad += (read != sent) as usize;
        }
    }
    (bad, all)
}

/// Each symbol LED `k` reads wrong with the levels `use_levels`, and,
/// with `k` 0 only, so that four calls print them once, each
/// combination left out, one line each: the block, its index, the
/// fitted window, the level sent and the one before, the reading and
/// the level it was given, the picture picked with its time, how much
/// of its stretch lies in the symbol, the readings of the pictures
/// before and after, and all four LEDs' levels sent and readings in
/// that picture. For finding the cause, not for counting.
pub fn explain(
    film: &Film,
    blocks: &[Block],
    sym: f64,
    k: usize,
    use_levels: &[usize],
) -> String {
    let o = order();
    let level = |t: usize, j: usize| {
        let c = symbol(t, &o)[j];
        LEVELS.iter().position(|&x| x == c).unwrap_or(0)
    };
    let norm = |b: &Block, j: usize, p: usize| {
        (film.levels[j][p] - b.off[j]) / (b.on[j] - b.off[j])
    };
    let mut r = String::new();
    for b in blocks {
        let first = b.number * BLOCK + HEADER;
        for (row, &(i, p)) in b.symbols.iter().zip(&b.picked) {
            let (sent, v) = row[k];
            if !use_levels.contains(&sent) {
                continue;
            }
            let got = use_levels
                .iter()
                .copied()
                .min_by(|&x, &y| {
                    (b.header[k][x] - v)
                        .abs()
                        .total_cmp(&(b.header[k][y] - v).abs())
                })
                .unwrap_or(0);
            if got == sent {
                continue;
            }
            let t = first + i;
            let before = if i == 0 { 0 } else { level(t - 1, k) };
            let _ = write!(
                r,
                "LED {k} block {} combination {i}: window {:?}, sent {sent} (before {before}), read {v:.3} as {got}",
                b.number, b.win
            );
            if let (Some(p), Some((offset, width))) = (p, b.win) {
                let s = (HEADER - DARK + i) as f64;
                let x = (film.times[p] - b.at0) / sym + offset;
                let inside = (x + width).min(s + 1.0) - x.max(s);
                let _ = write!(
                    r,
                    "; picture {p} at {:.4} s sees [{:.3}, {:.3}] of [{s}, {}], {inside:.3} inside",
                    film.times[p],
                    x,
                    x + width,
                    s + 1.0
                );
                if p > 0 {
                    let _ = write!(r, "; before {:.3}", norm(b, k, p - 1));
                }
                if p + 1 < film.times.len() {
                    let _ = write!(r, ", after {:.3}", norm(b, k, p + 1));
                }
                let _ = write!(r, "; all four sent/read:");
                for j in 0..4 {
                    let _ = write!(r, " {}/{:.3}", level(t, j), norm(b, j, p));
                }
            }
            r.push('\n');
        }
        for &i in b.left_out.iter().filter(|_| k == 0) {
            let s = (HEADER - DARK + i) as f64;
            let (a, e) = (
                b.at0 + sym * (s - b.win.map_or(0.0, |w| w.0)),
                b.at0 + sym * (s + 1.0 - b.win.map_or(0.0, |w| w.0)),
            );
            let near: Vec<String> = film
                .times
                .iter()
                .filter(|&&t| t > a - 2.0 * sym && t < e + 2.0 * sym)
                .map(|t| format!("{t:.4}"))
                .collect();
            let _ = writeln!(
                r,
                "left out: block {} combination {i}, symbol from {a:.4} to {e:.4} s, pictures near: {}",
                b.number,
                near.join(" ")
            );
        }
    }
    r
}

/// The report: the blocks found, and for 2, 3, 4 and 5 levels each LED's
/// symbols wrong among those judged.
pub fn report(blocks: &[Block]) -> String {
    let mut r = String::new();
    let mut numbers: Vec<usize> = blocks.iter().map(|b| b.number).collect();
    numbers.sort();
    numbers.dedup();
    let combos: usize = blocks.iter().map(|b| b.symbols.len()).sum();
    let skipped: usize = blocks.iter().map(|b| b.skipped).sum();
    let _ = writeln!(
        r,
        "blocks {}, numbers {numbers:?}, combinations read {combos}, left out {skipped}",
        blocks.len()
    );
    for b in blocks {
        let _ = writeln!(
            r,
            "block {} at {:.2} s: header {:?}",
            b.number, b.at, b.header
        );
    }
    for (name, set) in [
        ("2 levels {0, 1024}", &[0, 4][..]),
        ("3 levels {0, 64, 1024}", &[0, 2, 4][..]),
        ("4 levels {0, 16, 256, 1024}", &[0, 1, 3, 4][..]),
        ("5 levels", &[0, 1, 2, 3, 4][..]),
    ] {
        let _ = write!(r, "{name}:");
        for k in 0..4 {
            let (bad, all) = wrong(blocks, k, set);
            let _ = write!(r, " LED {k} {bad}/{all}");
        }
        r.push('\n');
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use txhdl_parts::ledcam::combos::{duty, PERIOD, ROUND};

    const SYM: f64 = 1.0 / 15.0;

    /// A made-up video straight in numbers, no pictures: pictures at
    /// `fps` from `first`, each the mean over an exposure of 1/60 s of
    /// each LED's light, 0.1 dark and 0.9 full, no glow and no noise.
    fn numbers(fps: f64, first: f64, seconds: f64) -> Film {
        let o = order();
        let mut f = Film {
            times: Vec::new(),
            levels: Default::default(),
        };
        let light = |k: usize, t: f64| {
            let n = (t / SYM).floor().max(0.0) as usize;
            duty(symbol(n % ROUND, &o)[k]) as f64 / PERIOD as f64
        };
        let exp = 1.0 / 60.0;
        let mut i = 0;
        loop {
            let t = first + i as f64 / fps;
            if t > seconds {
                break;
            }
            f.times.push(t);
            for (k, l) in f.levels.iter_mut().enumerate() {
                // The exposure split at the symbols' edges inside it.
                let mut a = t;
                let mut sum = 0.0;
                while a < t + exp - 1e-12 {
                    // The next edge strictly after `a`: a rounding that
                    // gives `a` itself would never end the loop.
                    let mut edge = ((a / SYM).floor() + 1.0) * SYM;
                    if edge <= a + 1e-12 {
                        edge += SYM;
                    }
                    let b = edge.min(t + exp);
                    sum += light(k, a + 1e-9) * (b - a);
                    a = b;
                }
                l.push(0.1 + 0.8 * sum / exp);
            }
            i += 1;
        }
        f
    }

    /// At 30 and 29.97 pictures a second, from eight phases of the first
    /// picture within a symbol, every fit without error, as where the
    /// pictures are in step with the symbols and many fits are equally
    /// good, holds the true stretch, the 1/60 s from each picture's time,
    /// to within a step of the search's offset: a choice among equal ones
    /// must not be narrower than the truth. A fit with an error, where
    /// the true stretch lies off the grid, is printed and not checked, as
    /// `fit_window` says; some fits are checked at each rate.
    #[test]
    fn the_fit_holds_the_true_stretch() {
        let step = 1.0 / 40.0 + 1e-9;
        for fps in [30.0, 30000.0 / 1001.0] {
            let mut checked = 0;
            for ph in 0..8 {
                let f = numbers(fps, SYM * ph as f64 / 8.0, 80.0);
                let cals = calibrations(&f, SYM);
                assert!(cals.len() >= 5, "{fps}, {ph}/8: {} found", cals.len());
                for at0 in cals {
                    // The calibrations begin `DARK` symbols into each
                    // block; the one nearest `at0` is this one's.
                    let n = ((at0 / SYM - DARK as f64) / BLOCK as f64).round()
                        * BLOCK as f64
                        + DARK as f64;
                    let true_start = at0 / SYM - n;
                    let true_end = true_start + (1.0 / 60.0) / SYM;
                    let (off, width, err) =
                        fit_window_err(&f, at0, SYM, &[0.1; 4], &[0.9; 4]);
                    if err > 1e-12 {
                        println!(
                            "not checked, error {err:.3e}: {fps}, {ph}/8, at {at0:.4}: fitted {off:.3} to {:.3}, true {true_start:.3} to {true_end:.3}",
                            off + width
                        );
                        continue;
                    }
                    checked += 1;
                    assert!(
                        off <= true_start + step
                            && off + width >= true_end - step,
                        "{fps}, {ph}/8, at {at0:.4}: fitted {off:.3} to {:.3}, true {true_start:.3} to {true_end:.3}",
                        off + width
                    );
                }
            }
            println!("{fps} a second: {checked} fits without error checked");
            assert!(checked > 0, "{fps} a second: no fit without error");
        }
    }

    /// At 30 and 29.97 pictures a second, from eight phases of the first
    /// picture within a symbol, every block is found and named and no
    /// symbol is read wrong at five levels, with the window fitted. With
    /// the start as the first picture over the middle, some are read
    /// wrong, which is why it is fitted.
    #[test]
    fn every_phase_reads_every_level() {
        let mut unfitted_wrong = 0;
        for fps in [30.0, 30000.0 / 1001.0] {
            for ph in 0..8 {
                let f = numbers(fps, SYM * ph as f64 / 8.0, 80.0);
                let b = blocks(&f, SYM);
                let mut named: Vec<usize> =
                    b.iter().map(|b| b.number).collect();
                named.sort();
                named.dedup();
                assert_eq!(
                    named,
                    vec![0, 1, 2, 3, 4],
                    "{fps} a second, phase {ph}/8"
                );
                for k in 0..4 {
                    let (bad, all) = wrong(&b, k, &[0, 1, 2, 3, 4]);
                    assert!(
                        all >= 5 * PER_BLOCK,
                        "{fps}, {ph}/8, LED {k}: {all} judged"
                    );
                    assert_eq!(
                        bad, 0,
                        "{fps}, {ph}/8, LED {k}: {bad} of {all} wrong"
                    );
                }
                let u = blocks_from(&f, SYM, false);
                unfitted_wrong += (0..4)
                    .map(|k| wrong(&u, k, &[0, 1, 2, 3, 4]).0)
                    .sum::<usize>();
            }
        }
        println!(
            "unfitted start: {unfitted_wrong} symbols wrong over all phases"
        );
        assert!(
            unfitted_wrong > 0,
            "the unfitted start read everything right"
        );
    }
}
