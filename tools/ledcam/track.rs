// SPDX-License-Identifier: Apache-2.0
//! Following a handheld film and finding the LEDs in it (issue 2283).
//!
//! A phone held by hand moves the picture by tens of pixels over a
//! minute, more than an LED is wide, and a film of a board holds more
//! that changes than the LEDs: a screen, its letters, lights that never
//! go out. A screen nearer the phone than the board moves more than the
//! board, so no one shift holds for the whole picture. So the reader
//! works in tiles, each a part of the picture with a shift of its own:
//!
//! 1. **Following.** Each tile follows the film by itself, from picture
//!    to picture, its shift against the first picture searched a few
//!    pixels around its own last one, by the mean absolute difference
//!    with each side's mean taken off. A tile with nothing in it to
//!    follow says so and is left out.
//! 2. **Finding.** In each tile, with its shift, and in each plane of
//!    the pictures, grey first, then red, green and blue (see
//!    [`Plane`]), each pixel's lowest and highest level, then how often
//!    it goes from one half of its range to the other, with some
//!    hysteresis, after a run of at least two pictures, and how much of
//!    the time it is near one end or the other. An LED is at one of two
//!    levels and holds each for a symbol; a letter's edge trembles from
//!    picture to picture, and ground that slides passes through every
//!    level. The candidates are the places where that score is highest
//!    within a few pixels, the best [`CANDIDATES`] of the tile. Every
//!    picture is read once a pass for all tiles and planes.
//! 3. **Choosing.** Every four of a tile's candidates are tried for a
//!    calibration in order: all four lit, all four dark, then one at a
//!    time, which nothing else in a picture does. Of all tiles and
//!    planes, the four that show the most are taken, at a tie in the
//!    plane tried first. Tiles of half the picture are tried first, then
//!    of a quarter. A lit red LED is often white in the middle, where
//!    the camera is full, and the glow of its neighbours lights the dark
//!    ones in grey; in red it stands out.
//! 4. **Reading.** A fine shift from a window around the four alone, in
//!    grey, and each LED's level, in the plane taken, from the pixels
//!    within `REACH` of the four's spacing from its middle and nearer
//!    it than any other: a film from nearer reads more pixels by itself.
//!
//! When no tile shows a calibration, the reader falls back to the rule
//! for a camera that stands still, the four widest-changing places in
//! the unfollowed pictures, and says so.
use super::{
    binarize, calibrations, decode, order_by_rise, order_from, runs, Layout,
    Picture,
};
use super::{Ranges, Report, Series, Spot, WINDOW};

/// The slots a calibration may put the LEDs in order by: the old code's,
/// or the round's prefix's, so that four LEDs showing either are found.
const LAYOUTS: [Layout; 2] = [Layout::Calibration, Layout::Prefix];

/// A film: its pictures, one at a time, as often as they are wanted, so
/// that a long film need not fit in memory.
pub trait Film {
    /// How many pictures.
    fn count(&self) -> usize;
    /// Picture `i`.
    fn picture(&self, i: usize) -> Result<Picture, String>;
}

/// A shift of a picture against the first: the first's pixel `(x, y)`
/// is the picture's `(x + dx, y + dy)`.
pub type Shift = (i32, i32);

/// The candidates of a tile tried by the calibration.
pub const CANDIDATES: usize = 16;

/// How far a tile's shift is searched from one picture to the next.
const STEP: i32 = 4;

/// The search around the tile's shift for the fine shift.
const FINE: i32 = 3;

/// A pixel goes over to lit above its middle by this part of its range,
/// and to dark below it by as much.
const HYSTERESIS: f32 = 0.125;

/// A candidate changes over at least this many times after a run of two
/// pictures or more: a few symbols a second for a few seconds.
const MIN_LONG: u32 = 20;

/// Candidates are at least this many pixels apart, and a spot is the
/// pixels within `RING` of its middle whose range is in the upper third
/// of the ranges there: in a colour plane the white middle of a lit LED
/// may change less than the coloured ring around it.
const APART: i32 = 3;
const RING: i32 = 3;

/// The four chosen are read from the pixels within this part of their
/// spacing from each one's middle, and no nearer another of the four:
/// a film from half as far reads twice the reach.
const REACH: f32 = 1.0 / 6.0;

/// How many pixels apart a tile is followed: its texture is coarser
/// than an LED.
const FOLLOW_STEP: usize = 4;

/// A pixel takes part when it is inside the picture, with its tile's
/// shift, in at least this part of the pictures.
const INSIDE: f32 = 0.9;

/// How the four places were found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Followed, and chosen by a calibration in order.
    Followed,
    /// The rule for a camera that stands still: the four widest-changing
    /// places, unfollowed.
    Still,
}

/// Where the reader looked, for the operator to check.
#[derive(Clone, Debug)]
pub struct Found {
    /// How the places were found.
    pub method: Method,
    /// The candidates there were in all tiles and planes tried.
    pub candidates: usize,
    /// Each line's place in the first picture: its centre, column
    /// first, and its pixels read, in line order when a calibration put
    /// them in order.
    pub places: [(f32, f32, usize); 4],
    /// The pixels read for each line, in the first picture.
    pub spots: [Spot; 4],
    /// The greatest shift of any picture near the LEDs, in pixels.
    pub moved: i32,
    /// The tile taken: its box in the first picture.
    pub tile: Option<Area>,
    /// The plane the LEDs were read in.
    pub plane: Plane,
}

/// A plane of the pictures that the LEDs are looked for in: grey, or one
/// colour less the mean of the other two, not under 0. A lit red LED is
/// often white in the middle, where the camera is full, and red around
/// it, and the glow of its neighbours lights the dark ones in grey; in
/// its own colour it stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plane {
    /// The mean of the three colours.
    Grey,
    /// Red less the mean of green and blue.
    Red,
    /// Green less the mean of red and blue.
    Green,
    /// Blue less the mean of red and green.
    Blue,
}

impl Plane {
    /// The planes in the order they are tried.
    pub const ALL: [Plane; 4] =
        [Plane::Grey, Plane::Red, Plane::Green, Plane::Blue];

    /// Its name, as the output and `--colour` give it.
    pub fn name(self) -> &'static str {
        match self {
            Plane::Grey => "grey",
            Plane::Red => "red",
            Plane::Green => "green",
            Plane::Blue => "blue",
        }
    }

    /// The plane of a name.
    pub fn parse(s: &str) -> Option<Plane> {
        Plane::ALL.into_iter().find(|p| p.name() == s)
    }

    /// The plane of a picture, or `None` for a colour plane of a picture
    /// that has no colour.
    pub fn of(self, p: &Picture) -> Option<Vec<f32>> {
        let k = match self {
            Plane::Grey => return Some(p.grey.clone()),
            Plane::Red => 0,
            Plane::Green => 1,
            Plane::Blue => 2,
        };
        if p.rgb.len() != p.grey.len() * 3 {
            return None;
        }
        Some(
            p.rgb
                .chunks_exact(3)
                .map(|c| {
                    (c[k] - (c[(k + 1) % 3] + c[(k + 2) % 3]) / 2.0).max(0.0)
                })
                .collect(),
        )
    }
}

/// What the reader is told besides the film.
#[derive(Clone, Debug)]
pub struct Options {
    /// The planes to try; of two that show as many calibrations in
    /// order, the earlier is taken.
    pub planes: Vec<Plane>,
    /// One tile to read alone, for a trial; else every tile is tried.
    pub tile: Option<Area>,
    /// Lists each tile's candidates.
    pub verbose: bool,
    /// How far a spot reaches from its middle, in pixels.
    pub ring: i32,
    /// How far a chosen LED's spot reaches from its middle, as a part
    /// of the spacing of the four.
    pub reach: f32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            planes: Plane::ALL.to_vec(),
            tile: None,
            verbose: false,
            ring: RING,
            reach: REACH,
        }
    }
}

/// A box of the first picture: columns `x0..x1`, rows `y0..y1`.
pub type Area = (usize, usize, usize, usize);

/// The mean of `p` over `area`, every `step`, leaving out the pixels
/// `skip` marks.
fn mean(
    p: &Picture,
    a: Area,
    step: usize,
    skip: Option<&[bool]>,
    off: Shift,
) -> f32 {
    let (mut s, mut n) = (0.0f64, 0usize);
    for y in (a.1..a.3).step_by(step) {
        for x in (a.0..a.2).step_by(step) {
            // `skip` marks pixels of the first picture; `p`'s pixel is
            // the first's moved by `off`.
            let (fx, fy) = (x as i32 - off.0, y as i32 - off.1);
            let skipped = skip.is_some_and(|k| {
                fx >= 0
                    && fy >= 0
                    && (fx as usize) < p.width
                    && (fy as usize) < p.height
                    && k[fy as usize * p.width + fx as usize]
            });
            if skipped {
                continue;
            }
            s += p.grey[y * p.width + x] as f64;
            n += 1;
        }
    }
    (s / n.max(1) as f64) as f32
}

/// The mean absolute difference of `p`, shifted by `s`, against `r`
/// over `area` of `r`, every `step`, each with its mean taken off, and
/// leaving out the pixels `skip` marks; `None` when less than three
/// quarters of the area falls inside `p`.
#[allow(clippy::too_many_arguments)]
fn sad(
    r: &Picture,
    rm: f32,
    p: &Picture,
    pm: f32,
    s: Shift,
    a: Area,
    step: usize,
    skip: Option<&[bool]>,
) -> Option<f32> {
    let (mut sum, mut n, mut all) = (0.0f32, 0usize, 0usize);
    for y in (a.1..a.3).step_by(step) {
        for x in (a.0..a.2).step_by(step) {
            let i = y * r.width + x;
            if skip.is_some_and(|k| k[i]) {
                continue;
            }
            all += 1;
            let (px, py) = (x as i32 + s.0, y as i32 + s.1);
            if px < 0 || py < 0 || px >= p.width as i32 || py >= p.height as i32
            {
                continue;
            }
            let v = p.grey[py as usize * p.width + px as usize] - pm;
            sum += (v - (r.grey[i] - rm)).abs();
            n += 1;
        }
    }
    (n * 4 >= all * 3 && n > 0).then(|| sum / n as f32)
}

/// The best shift of `p` against `r` within `radius` of `around`, and
/// whether it is clearly better than the shifts around it: its
/// difference under nine tenths of the median of the search. Of two
/// within a hundredth of each other, the nearer to `around` is taken.
fn best(
    r: &Picture,
    p: &Picture,
    around: Shift,
    radius: i32,
    a: Area,
    step: usize,
    skip: Option<&[bool]>,
) -> (Shift, bool) {
    // Each picture's mean over the same part of the board: the area,
    // and in `p` the area moved by the shift looked around.
    let rm = mean(r, a, step, skip, (0, 0));
    let mv = |v: usize, d: i32, hi: usize| {
        (v as i32 + d).clamp(0, hi as i32) as usize
    };
    let pa = (
        mv(a.0, around.0, p.width),
        mv(a.1, around.1, p.height),
        mv(a.2, around.0, p.width),
        mv(a.3, around.1, p.height),
    );
    let pm = if pa.0 < pa.2 && pa.1 < pa.3 {
        mean(p, pa, step, skip, around)
    } else {
        rm
    };
    let mut tried: Vec<(f32, Shift, i32)> = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let s = (around.0 + dx, around.1 + dy);
            if let Some(d) = sad(r, rm, p, pm, s, a, step, skip) {
                tried.push((d, s, dx.abs() + dy.abs()));
            }
        }
    }
    if tried.is_empty() {
        return (around, false);
    }
    // The least difference, then the nearest shift within a hundredth
    // of it, the order of the search aside.
    let least = tried.iter().map(|t| t.0).fold(f32::MAX, f32::min);
    let found = tried
        .iter()
        .filter(|t| t.0 <= least * 1.01)
        .min_by_key(|t| t.2)
        .copied()
        .expect("the least is among them");
    let mut all: Vec<f32> = tried.iter().map(|t| t.0).collect();
    all.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    let median = all[all.len() / 2];
    (found.1, found.0 < median * 0.9)
}

/// The level of the first picture's pixel `(x, y)` in a plane of `w`
/// by `h`, shifted by `s`, if it falls inside.
fn at(
    q: &[f32],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    s: Shift,
) -> Option<f32> {
    let (x, y) = (x as i32 + s.0, y as i32 + s.1);
    (x >= 0 && y >= 0 && x < w as i32 && y < h as i32)
        .then(|| q[y as usize * w + x as usize])
}

/// The mean level of `spot` in a plane, shifted by `s`, over the pixels
/// that fall inside.
fn spot_level(q: &[f32], w: usize, h: usize, spot: &Spot, s: Shift) -> f32 {
    let (mut sum, mut n) = (0.0f32, 0usize);
    for &i in &spot.pixels {
        if let Some(v) = at(q, w, h, i % w, i / w, s) {
            sum += v;
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum / n as f32
    }
}

/// The tiles of a size: boxes of `tw` by `th` that overlap by about
/// half, spread evenly from one edge to the other.
fn tiles(w: usize, h: usize, tw: usize, th: usize) -> Vec<Area> {
    let (tw, th) = (tw.min(w), th.min(h));
    // The starts along one side: as many as half-steps fit, rounded,
    // the first at 0 and the last at the far edge.
    let starts = |len: usize, t: usize| -> Vec<usize> {
        let room = len - t;
        let n = (room as f64 / (t / 2).max(1) as f64).round() as usize;
        if n == 0 {
            return vec![0];
        }
        (0..=n).map(|i| (i * room + n / 2) / n).collect()
    };
    let mut out = Vec::new();
    for y in starts(h, th) {
        for x in starts(w, tw) {
            out.push((x, y, x + tw, y + th));
        }
    }
    out
}

/// How many pixels apart a tile is followed: [`FOLLOW_STEP`], or closer
/// in a tile too small to give some thousand pixels that way.
fn step(a: Area) -> usize {
    let n = (a.2 - a.0) * (a.3 - a.1);
    (1..=FOLLOW_STEP)
        .rev()
        .find(|&s| n / (s * s) >= 1000)
        .unwrap_or(1)
}

/// One tile as the film is read: its shift in each picture, and whether
/// it had something to follow.
struct Tile {
    area: Area,
    shifts: Vec<Shift>,
    textured: bool,
}

/// Follows every tile through the film at once, one picture in memory
/// besides the first.
fn follow(
    film: &dyn Film,
    r: &Picture,
    areas: &[Area],
) -> Result<Vec<Tile>, String> {
    let mut ts: Vec<Tile> = areas
        .iter()
        .map(|&area| Tile {
            area,
            shifts: vec![(0, 0)],
            textured: true,
        })
        .collect();
    let mut clear = vec![0usize; ts.len()];
    for i in 1..film.count() {
        let p = film.picture(i)?;
        if p.width != r.width || p.height != r.height {
            return Err("the pictures differ in size".into());
        }
        for (k, t) in ts.iter_mut().enumerate() {
            let last = *t.shifts.last().expect("one at least");
            let (s, sure) = best(r, &p, last, STEP, t.area, step(t.area), None);
            if sure {
                clear[k] += 1;
            }
            t.shifts.push(s);
        }
    }
    let n = film.count().saturating_sub(1).max(1);
    for (t, c) in ts.iter_mut().zip(clear) {
        t.textured = c * 2 >= n;
    }
    Ok(ts)
}

/// What is counted for each pixel of a tile in one plane.
struct Count {
    lo: Vec<f32>,
    hi: Vec<f32>,
    seen: Vec<u32>,
    state: Vec<i8>,
    run: Vec<u32>,
    long: Vec<u32>,
    ends: Vec<u32>,
}

impl Count {
    fn new(n: usize) -> Count {
        Count {
            lo: vec![f32::MAX; n],
            hi: vec![f32::MIN; n],
            seen: vec![0; n],
            state: vec![0; n],
            run: vec![0; n],
            long: vec![0; n],
            ends: vec![0; n],
        }
    }
}

/// Every tile's candidates in every plane, `[tile][plane]`: the places, a
/// few pixels apart, where pixels go between two levels most, best
/// first. Two passes over the film, each picture read once a pass for
/// all tiles and planes.
fn candidates(
    film: &dyn Film,
    ts: &[Tile],
    planes: &[Plane],
    verbose: bool,
    ring: i32,
) -> Result<Vec<Vec<Vec<Spot>>>, String> {
    let r = film.picture(0)?;
    let (w, h) = (r.width, r.height);
    let dims: Vec<(usize, usize)> = ts
        .iter()
        .map(|t| (t.area.2 - t.area.0, t.area.3 - t.area.1))
        .collect();
    let mut cs: Vec<Vec<Count>> = dims
        .iter()
        .map(|&(tw, th)| planes.iter().map(|_| Count::new(tw * th)).collect())
        .collect();
    let pics = film.count();
    // Pass 1: each pixel's lowest and highest level.
    for i in 0..pics {
        let p = film.picture(i)?;
        let qs: Vec<Option<Vec<f32>>> =
            planes.iter().map(|pl| pl.of(&p)).collect();
        for (t, (c, &(tw, th))) in ts.iter().zip(cs.iter_mut().zip(&dims)) {
            let s = t.shifts[i];
            for (q, c) in qs.iter().zip(c.iter_mut()) {
                let Some(q) = q else { continue };
                for l in 0..tw * th {
                    let (x, y) = (t.area.0 + l % tw, t.area.1 + l / tw);
                    if let Some(v) = at(q, w, h, x, y, s) {
                        c.lo[l] = c.lo[l].min(v);
                        c.hi[l] = c.hi[l].max(v);
                        c.seen[l] += 1;
                    }
                }
            }
        }
    }
    // Pass 2: how often each goes over from one half of its range to the
    // other after a run of two pictures or more, and how often it is
    // near one end.
    let inside = |c: &Count, l: usize| c.seen[l] as f32 >= pics as f32 * INSIDE;
    for i in 0..pics {
        let p = film.picture(i)?;
        let qs: Vec<Option<Vec<f32>>> =
            planes.iter().map(|pl| pl.of(&p)).collect();
        for (t, (c, &(tw, th))) in ts.iter().zip(cs.iter_mut().zip(&dims)) {
            let s = t.shifts[i];
            for (q, c) in qs.iter().zip(c.iter_mut()) {
                let Some(q) = q else { continue };
                for l in 0..tw * th {
                    if !inside(c, l) {
                        continue;
                    }
                    let (x, y) = (t.area.0 + l % tw, t.area.1 + l / tw);
                    let Some(v) = at(q, w, h, x, y, s) else {
                        continue;
                    };
                    let span = c.hi[l] - c.lo[l];
                    if v < c.lo[l] + span / 4.0 || v > c.hi[l] - span / 4.0 {
                        c.ends[l] += 1;
                    }
                    let mid = (c.hi[l] + c.lo[l]) / 2.0;
                    let now = if v > mid + span * HYSTERESIS {
                        1
                    } else if v < mid - span * HYSTERESIS {
                        -1
                    } else {
                        c.state[l]
                    };
                    if now != c.state[l] && c.state[l] != 0 {
                        if c.run[l] >= 2 {
                            c.long[l] += 1;
                        }
                        c.run[l] = 1;
                    } else {
                        c.run[l] += 1;
                    }
                    c.state[l] = now;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(ts.len());
    for (t, (c, &(tw, th))) in ts.iter().zip(cs.iter().zip(&dims)) {
        let mut per = Vec::with_capacity(planes.len());
        for (pl, c) in planes.iter().zip(c) {
            let spots = peaks(c, t.area, tw, th, w, pics, ring);
            if verbose {
                for sp in &spots {
                    let (x, y) = centre(sp, w);
                    eprintln!(
                        "  tile {:?}, {}: candidate at column {x:.0}, row {y:.0}, {} pixels",
                        t.area,
                        pl.name(),
                        sp.pixels.len()
                    );
                }
            }
            per.push(spots);
        }
        out.push(per);
    }
    Ok(out)
}

/// The best [`CANDIDATES`] places of one tile in one plane, each a spot.
fn peaks(
    c: &Count,
    area: Area,
    tw: usize,
    th: usize,
    w: usize,
    pics: usize,
    ring: i32,
) -> Vec<Spot> {
    let n = tw * th;
    let inside: Vec<bool> = c
        .seen
        .iter()
        .map(|&v| v as f32 >= pics as f32 * INSIDE)
        .collect();
    let range = |l: usize| c.hi[l] - c.lo[l];
    let top = (0..n)
        .filter(|&l| inside[l])
        .map(range)
        .fold(0.0f32, f32::max);
    if top <= 0.0 {
        return Vec::new();
    }
    let score: Vec<f32> = (0..n)
        .map(|l| {
            if inside[l] && c.long[l] >= MIN_LONG && range(l) > top / 8.0 {
                c.long[l] as f32 * c.ends[l] as f32 / c.seen[l].max(1) as f32
            } else {
                0.0
            }
        })
        .collect();
    let near = |x: i32, y: i32, r: i32| {
        let mut v = Vec::new();
        for dy in -r..=r {
            for dx in -r..=r {
                let (nx, ny) = (x + dx, y + dy);
                if dx * dx + dy * dy > r * r
                    || nx < 0
                    || ny < 0
                    || nx >= tw as i32
                    || ny >= th as i32
                {
                    continue;
                }
                v.push(ny as usize * tw + nx as usize);
            }
        }
        v
    };
    // The local maxima, at least APART from a higher one.
    let mut found: Vec<(f32, usize)> = Vec::new();
    for l in 0..n {
        let v = score[l];
        if v <= 0.0 {
            continue;
        }
        let (x, y) = ((l % tw) as i32, (l / tw) as i32);
        let top = near(x, y, APART)
            .into_iter()
            .all(|m| m == l || score[m] < v || (score[m] == v && m > l));
        if top {
            found.push((v, l));
        }
    }
    found.sort_by(|a, b| b.0.partial_cmp(&a.0).expect("finite"));
    found.truncate(CANDIDATES);
    found
        .into_iter()
        .map(|(_, l)| {
            let (x, y) = ((l % tw) as i32, (l / tw) as i32);
            let ring: Vec<usize> = near(x, y, ring)
                .into_iter()
                .filter(|&m| inside[m])
                .collect();
            let most = ring.iter().map(|&m| range(m)).fold(0.0f32, f32::max);
            let mut pixels: Vec<usize> = ring
                .into_iter()
                .filter(|&m| range(m) >= most * 2.0 / 3.0)
                .map(|m| (area.1 + m / tw) * w + area.0 + m % tw)
                .collect();
            pixels.sort();
            Spot { pixels }
        })
        .collect()
}

/// Each spot's level in each picture, in a plane, with its own shifts:
/// `[group][spot][picture]`, one pass over the film for all groups.
fn levels_of(
    film: &dyn Film,
    groups: &[(Plane, &[Spot], &[Shift])],
) -> Result<Vec<Vec<Vec<f32>>>, String> {
    let count = film.count();
    let mut out: Vec<Vec<Vec<f32>>> = groups
        .iter()
        .map(|g| vec![Vec::with_capacity(count); g.1.len()])
        .collect();
    for i in 0..count {
        let p = film.picture(i)?;
        let mut planes: Vec<(Plane, Option<Vec<f32>>)> = Vec::new();
        for (g, o) in groups.iter().zip(out.iter_mut()) {
            if g.1.is_empty() {
                continue;
            }
            let q = match planes.iter().find(|(pl, _)| *pl == g.0) {
                Some((_, q)) => q,
                None => {
                    planes.push((g.0, g.0.of(&p)));
                    &planes.last().expect("pushed").1
                }
            };
            let Some(q) = q else {
                return Err(format!(
                    "picture {i} has no {} plane, as the first has",
                    g.0.name()
                ));
            };
            for (k, spot) in g.1.iter().enumerate() {
                o[k].push(spot_level(q, p.width, p.height, spot, g.2[i]));
            }
        }
    }
    Ok(out)
}

/// The four candidates that show the most calibrations in order, as
/// indices into `levels`, with how many; `None` when no four show one.
/// The strict rule is tried over all of them first; only if it puts no
/// four in order is `order_by_rise` tried, which a screen's letters or a
/// lamp could pass more easily (issue 2297).
fn choose(
    times: &[f64],
    levels: &[Vec<f32>],
    symbol: f64,
) -> Option<(usize, [usize; 4])> {
    let window = symbol * WINDOW;
    let states: Vec<Vec<Option<bool>>> =
        levels.iter().map(|l| binarize(times, l, window)).collect();
    let per: Vec<Vec<(bool, f64, f64)>> =
        states.iter().map(|s| runs(times, s)).collect();
    let n = levels.len();
    let bare = Series {
        times: times.to_vec(),
        levels: Default::default(),
    };
    let pass = |strict: bool| {
        let mut found: Option<(usize, [usize; 4])> = None;
        for a in 0..n {
            for b in a + 1..n {
                for c in b + 1..n {
                    for d in c + 1..n {
                        let four = [a, b, c, d];
                        let p4: [Vec<(bool, f64, f64)>; 4] =
                            std::array::from_fn(|k| per[four[k]].clone());
                        let cals = calibrations(&p4, symbol);
                        if cals.is_empty() {
                            continue;
                        }
                        let good = if strict {
                            let s4: Vec<Vec<Option<bool>>> = four
                                .iter()
                                .map(|&k| states[k].clone())
                                .collect();
                            cals.iter()
                                .filter(|&&(t, _)| {
                                    LAYOUTS.iter().any(|&l| {
                                        order_from(&bare, &s4, t, symbol, l)
                                            .is_some()
                                    })
                                })
                                .count()
                        } else {
                            let series = Series {
                                times: times.to_vec(),
                                levels: std::array::from_fn(|k| {
                                    levels[four[k]].clone()
                                }),
                            };
                            cals.iter()
                                .filter(|&&(t, _)| {
                                    LAYOUTS.iter().any(|&l| {
                                        order_by_rise(&series, t, symbol, l)
                                            .is_some()
                                    })
                                })
                                .count()
                        };
                        if good > 0 && found.is_none_or(|f| good > f.0) {
                            found = Some((good, four));
                        }
                    }
                }
            }
        }
        found
    };
    pass(true).or_else(|| pass(false))
}

/// The window for the fine shift: the box of the four spots, widened on
/// every side by twice their spacing, so some five spacings across, and
/// the spots themselves, widened by two pixels, left out.
fn window(w: usize, h: usize, spots: &[Spot]) -> (Area, Vec<bool>) {
    let cs: Vec<(f32, f32)> = spots.iter().map(|s| centre(s, w)).collect();
    let (mut x0, mut y0, mut x1, mut y1) =
        (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in &cs {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let spacing = ((x1 - x0).max(y1 - y0) / 3.0).max(4.0);
    let m = 2.0 * spacing;
    let clamp = |v: f32, hi: usize| v.clamp(0.0, hi as f32) as usize;
    let a = (
        clamp(x0 - m, w),
        clamp(y0 - m, h),
        clamp(x1 + m + 1.0, w),
        clamp(y1 + m + 1.0, h),
    );
    let mut skip = vec![false; w * h];
    for s in spots {
        // The whole group, not only its inner third, is left out: take
        // all pixels near the spot's centre within its reach.
        let (cx, cy) = centre(s, w);
        let reach = s
            .pixels
            .iter()
            .map(|&i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
            })
            .fold(0.0f32, f32::max)
            * 3.0f32.sqrt()
            + 2.0;
        for y in a.1..a.3 {
            for x in a.0..a.2 {
                if ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt()
                    <= reach
                {
                    skip[y * w + x] = true;
                }
            }
        }
    }
    (a, skip)
}

/// The four spots read: around each chosen one's centre, the pixels
/// within `part` of the spacing of the four, at least one, and none
/// nearer another's centre.
fn reach(spots: &[Spot], w: usize, h: usize, part: f32) -> Vec<Spot> {
    let cs: Vec<(f32, f32)> = spots.iter().map(|s| centre(s, w)).collect();
    let d = |a: (f32, f32), b: (f32, f32)| {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
    };
    // The spacing: the middle of each one's distance to its nearest.
    let mut near: Vec<f32> = cs
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            cs.iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .map(|(_, &b)| d(a, b))
                .fold(f32::MAX, f32::min)
        })
        .collect();
    near.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    let spacing = (near[1] + near[2]) / 2.0;
    let r = (spacing * part).max(1.0);
    cs.iter()
        .enumerate()
        .map(|(i, &c)| {
            let mut pixels = Vec::new();
            let (x0, x1) = (
                (c.0 - r).floor().max(0.0) as usize,
                ((c.0 + r).ceil() as usize).min(w - 1),
            );
            let (y0, y1) = (
                (c.1 - r).floor().max(0.0) as usize,
                ((c.1 + r).ceil() as usize).min(h - 1),
            );
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let p = (x as f32, y as f32);
                    let own = d(p, c);
                    if own <= r
                        && cs
                            .iter()
                            .enumerate()
                            .all(|(j, &o)| j == i || d(p, o) > own)
                    {
                        pixels.push(y * w + x);
                    }
                }
            }
            if pixels.is_empty() {
                pixels.push(c.1.round() as usize * w + c.0.round() as usize);
            }
            Spot { pixels }
        })
        .collect()
}

/// The centre of a spot, column first.
fn centre(s: &Spot, w: usize) -> (f32, f32) {
    let n = s.pixels.len().max(1) as f32;
    let (x, y) = s.pixels.iter().fold((0.0, 0.0), |(x, y), &i| {
        (x + (i % w) as f32, y + (i / w) as f32)
    });
    (x / n, y / n)
}

/// Reads a film: follows it in tiles, finds the LEDs in the tile and
/// plane that show their calibration, and decodes them; or, when none
/// does, reads it as a camera that stands still would be read. Returns
/// the report, the places, and the four series.
pub fn read_film(
    film: &dyn Film,
    times: &[f64],
    symbol: f64,
    opt: &Options,
) -> Result<(Report, Found, Series), String> {
    if film.count() != times.len() {
        return Err("as many times as pictures are needed".into());
    }
    if film.count() == 0 {
        return Err("no pictures".into());
    }
    let r = film.picture(0)?;
    let (w, h) = (r.width, r.height);
    // The planes the pictures have.
    let planes: Vec<Plane> = opt
        .planes
        .iter()
        .copied()
        .filter(|p| p.of(&r).is_some())
        .collect();
    if planes.is_empty() {
        return Err("none of the planes asked for is in the pictures".into());
    }
    let mut all_candidates = 0;
    // Tiles of half the picture each way, then of a quarter, and last
    // the whole picture as one tile, for a picture too small to cut.
    for div in [2usize, 4, 1] {
        let areas = match opt.tile {
            Some(a) if div == 2 => {
                if a.0 >= a.2 || a.1 >= a.3 || a.2 > w || a.3 > h {
                    return Err(format!(
                        "the tile {a:?} is not in the picture"
                    ));
                }
                vec![a]
            }
            Some(_) => break,
            None => tiles(w, h, (w / div).max(8), (h / div).max(8)),
        };
        eprintln!(
            "following {} tiles of {} by {} through {} pictures",
            areas.len(),
            areas[0].2 - areas[0].0,
            areas[0].3 - areas[0].1,
            film.count()
        );
        let all = follow(film, &r, &areas)?;
        let ts: Vec<Tile> = all
            .into_iter()
            .filter(|t| {
                if !t.textured {
                    eprintln!("tile {:?}: nothing to follow, left out", t.area);
                }
                t.textured
            })
            .collect();
        if ts.is_empty() {
            continue;
        }
        eprintln!(
            "looking for the LEDs in {} tiles, in {}",
            ts.len(),
            planes
                .iter()
                .map(|p| p.name())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let cands = candidates(film, &ts, &planes, opt.verbose, opt.ring)?;
        let groups: Vec<(Plane, &[Spot], &[Shift])> = ts
            .iter()
            .zip(&cands)
            .flat_map(|(t, per)| {
                // Only the tiles and planes with four candidates or more
                // are read; the others get an empty group.
                planes.iter().zip(per).map(move |(&pl, c)| {
                    let c: &[Spot] = if c.len() >= 4 { c } else { &[] };
                    (pl, c, t.shifts.as_slice())
                })
            })
            .collect();
        let levels = levels_of(film, &groups)?;
        // Over all tiles and planes of this size, the four with the most
        // calibrations in order; at a tie the plane tried first, so that
        // grey wins only where a colour shows no more.
        let mut taken: Option<(usize, usize, usize, Plane, Vec<Spot>)> = None;
        for (k, t) in ts.iter().enumerate() {
            for (j, &pl) in planes.iter().enumerate() {
                let c = &cands[k][j];
                all_candidates += c.len();
                if c.len() < 4 {
                    continue;
                }
                let lv = &levels[k * planes.len() + j];
                match choose(times, lv, symbol) {
                    None => eprintln!(
                        "tile {:?}, {}: {} candidates, no calibration in order",
                        t.area,
                        pl.name(),
                        c.len()
                    ),
                    Some((good, four)) => {
                        eprintln!(
                            "tile {:?}, {}: {} candidates, {good} calibrations in order",
                            t.area,
                            pl.name(),
                            c.len()
                        );
                        let better = taken.as_ref().is_none_or(|t| {
                            good > t.0 || (good == t.0 && j < t.2)
                        });
                        if better {
                            let spots =
                                four.iter().map(|&n| c[n].clone()).collect();
                            taken = Some((good, k, j, pl, spots));
                        }
                    }
                }
            }
        }
        let Some((_, k, _, plane, spots)) = taken else {
            continue;
        };
        let tile = &ts[k];
        let spots = reach(&spots, w, h, opt.reach);
        // The fine shift, in grey, from around the LEDs alone.
        let (area, skip) = window(w, h, &spots);
        let mut shifts = vec![(0, 0)];
        for (i, &c) in tile.shifts.iter().enumerate().skip(1) {
            let p = film.picture(i)?;
            // Where the window has nothing clear to follow, the tile's
            // own shift stands.
            let (s, sure) =
                best(&r, &p, c, FINE, area, 1, Some(skip.as_slice()));
            shifts.push(if sure { s } else { c });
        }
        let mut next = times[0];
        for (i, (&c, &f)) in tile.shifts.iter().zip(&shifts).enumerate() {
            if times[i] >= next {
                eprintln!(
                    "shift at {:6.2} s: the tile {:?}, near the LEDs {:?}",
                    times[i], c, f
                );
                next += 5.0;
            }
        }
        let lv =
            levels_of(film, &[(plane, spots.as_slice(), shifts.as_slice())])?
                .pop()
                .expect("one group");
        let series = Series {
            times: times.to_vec(),
            levels: std::array::from_fn(|k| lv[k].clone()),
        };
        let report = decode(&series, symbol);
        if !report.ordered {
            eprintln!(
                "the four chosen by their calibration lost it when read: \
                 they are taken in the order they were found"
            );
        }
        let ordered: [Spot; 4] =
            std::array::from_fn(|k| spots[report.order[k]].clone());
        let series = in_line_order(series, &report);
        let moved = shifts
            .iter()
            .map(|s| s.0.abs().max(s.1.abs()))
            .max()
            .unwrap_or(0);
        let found = Found {
            method: Method::Followed,
            candidates: all_candidates,
            places: std::array::from_fn(|k| {
                let (x, y) = centre(&ordered[k], w);
                (x, y, ordered[k].pixels.len())
            }),
            spots: ordered,
            moved,
            tile: Some(tile.area),
            plane,
        };
        return Ok((report, found, series));
    }
    still(film, times, symbol, all_candidates)
}

/// The series with its levels put in line order, line `k` first the
/// spot the report gave it, as the places are.
fn in_line_order(s: Series, r: &Report) -> Series {
    Series {
        levels: std::array::from_fn(|k| s.levels[r.order[k]].clone()),
        times: s.times,
    }
}

/// The rule for a camera that stands still.
fn still(
    film: &dyn Film,
    times: &[f64],
    symbol: f64,
    candidates: usize,
) -> Result<(Report, Found, Series), String> {
    let mut ranges = Ranges::default();
    for i in 0..film.count() {
        ranges.add(&film.picture(i)?)?;
    }
    let spots = ranges.spots()?;
    let w = film.picture(0)?.width;
    let mut levels: [Vec<f32>; 4] = Default::default();
    for i in 0..film.count() {
        let p = film.picture(i)?;
        for (k, spot) in spots.iter().enumerate() {
            levels[k].push(spot.level(&p));
        }
    }
    let series = Series {
        times: times.to_vec(),
        levels,
    };
    let report = decode(&series, symbol);
    let ordered: [Spot; 4] =
        std::array::from_fn(|k| spots[report.order[k]].clone());
    let series = in_line_order(series, &report);
    let found = Found {
        method: Method::Still,
        candidates,
        places: std::array::from_fn(|k| {
            let (x, y) = centre(&ordered[k], w);
            (x, y, ordered[k].pixels.len())
        }),
        spots: ordered,
        moved: 0,
        tile: None,
        plane: Plane::Grey,
    };
    Ok((report, found, series))
}

/// The first picture with a box drawn around each place, and above each
/// box as many dots as its line's number and one, for the operator to
/// see where the reader looked: a binary PGM.
pub fn marked(first: &Picture, found: &Found) -> Vec<u8> {
    let (w, h) = (first.width, first.height);
    let mut g: Vec<u8> = first
        .grey
        .iter()
        .map(|&v| (v.clamp(0.0, 1.0) * 191.0) as u8)
        .collect();
    let mut put = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            g[y as usize * w + x as usize] = 255;
        }
    };
    for (k, s) in found.spots.iter().enumerate() {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, 0, 0);
        for &i in &s.pixels {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let (x0, y0, x1, y1) = (x0 - 3, y0 - 3, x1 + 3, y1 + 3);
        for x in x0..=x1 {
            put(x, y0);
            put(x, y1);
        }
        for y in y0..=y1 {
            put(x0, y);
            put(x1, y);
        }
        for d in 0..=k as i32 {
            put(x0 + 2 * d, y0 - 3);
        }
    }
    let mut out = format!("P5\n{w} {h}\n255\n").into_bytes();
    out.extend(g);
    out
}
