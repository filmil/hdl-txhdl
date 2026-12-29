// SPDX-License-Identifier: Apache-2.0
//! The brightness levels a film of `LedLevels` shows (issue 2282).
//!
//! `ledlevels LEVELS [--symbol S]`, in levels_main.rs, prints the
//! report; `ledcam`'s tests take this module in too.
//!
//! LEVELS is the `levels.txt` that `ledcam` writes: one line a picture,
//! its time and the four LEDs' levels, in line order. This finds each
//! calibration, all four lit for 8 to 12 symbols and then all four dark
//! for more than 8, and takes the staircase after it. For
//! each step and LED it gives the mean level of the pictures clear of
//! the step's edges, as a share of the way from the LED's dark to its
//! lit in that calibration, and the spread of those pictures; then, for
//! each LED and level, the mean over the rounds, and how many spreads
//! apart the levels next to each other are, by the spread within a step
//! and by the spread of all the level's pictures, in every round and
//! every neighbourhood, which is what a reader has to live with.
//!
//! The levels must be those read, before any glow is taken out:
//! `ledcam` writes them so. Each step also names the
//! levels of the LED's neighbours on the board, row 3, 2, 1, 0 from the
//! left, so that a level beside a lit neighbour can be told from one
//! beside a dark one.
#![allow(dead_code)]
use std::fmt::Write as _;
use txhdl_parts::ledcam::levels::{level, DUTY, PERIOD, STEP, STEPS};
use txhdl_parts::ledcam::{CAL_LEN, CAL_OFF, CAL_ON};

/// Symbols at each end of a step whose pictures are left out: a picture
/// there may take in two steps.
const EDGE: f64 = 2.0;
/// How far, in symbols, the mixed pictures across an edge may reach
/// from the last picture before it: a symbol, and a hundredth over it,
/// so that two pictures at 30 a second, whose times are rounded, are
/// not cut off by the rounding.
const ACROSS: f64 = 1.01;

/// One step of one LED in one round.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub round: usize,
    /// The step in the staircase, 0 to `STEPS - 1`.
    pub step: usize,
    pub led: usize,
    pub level: usize,
    pub share: f64,
    pub spread: f64,
    pub pictures: usize,
    /// Each picture's share.
    pub shares: Vec<f64>,
}

/// The levels of a film: times and four series.
pub struct Film {
    pub times: Vec<f64>,
    pub levels: [Vec<f64>; 4],
}

pub fn parse(text: &str) -> Result<Film, String> {
    let mut film = Film {
        times: Vec::new(),
        levels: Default::default(),
    };
    for (n, line) in text.lines().enumerate() {
        let f: Vec<f64> = line
            .split_whitespace()
            .map(|w| w.parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|e| format!("line {}: {e}", n + 1))?;
        if f.len() != 5 {
            return Err(format!("line {}: a time and four levels", n + 1));
        }
        if f.iter().any(|x| !x.is_finite()) {
            return Err(format!("line {}: a number not finite", n + 1));
        }
        film.times.push(f[0]);
        for k in 0..4 {
            film.levels[k].push(f[k + 1]);
        }
    }
    Ok(film)
}

fn mean_spread(v: &[f64]) -> (f64, f64) {
    let m = v.iter().sum::<f64>() / v.len() as f64;
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64;
    (m, var.sqrt())
}

fn within(film: &Film, a: f64, b: f64) -> Vec<usize> {
    (0..film.times.len())
        .filter(|&i| film.times[i] >= a && film.times[i] <= b)
        .collect()
}

/// The starts of the calibrations: where all four LEDs are over the
/// middle of their range, within a window of twelve symbols either
/// side, for 8 to 12 symbols, and straight after it all four under it
/// for more than 8: the calibration's all lit and all dark. Row 0 of
/// the staircase lights all four alike, at two thirds and then at all
/// for 16 symbols, but is longer than that and has row 1 after it,
/// where the four are never all dark.
pub fn calibrations(film: &Film, symbol: f64) -> Vec<f64> {
    if !symbol.is_finite() || symbol <= 0.0 {
        return Vec::new();
    }
    let n = film.times.len();
    let mid: Vec<[f64; 4]> = (0..n)
        .map(|i| {
            let w = within(
                film,
                film.times[i] - 12.0 * symbol,
                film.times[i] + 12.0 * symbol,
            );
            std::array::from_fn(|k| {
                let mut v: Vec<f64> =
                    w.iter().map(|&j| film.levels[k][j]).collect();
                v.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
                (v[v.len() / 10] + v[v.len() - 1 - v.len() / 10]) / 2.0
            })
        })
        .collect();
    let over: Vec<bool> = (0..n)
        .map(|i| (0..4).all(|k| film.levels[k][i] > mid[i][k]))
        .collect();
    let under: Vec<bool> = (0..n)
        .map(|i| (0..4).all(|k| film.levels[k][i] < mid[i][k]))
        .collect();
    // The end of the run of `of` from `i`.
    let run = |of: &[bool], i: usize| {
        let mut j = i;
        while j < n && of[j] {
            j += 1;
        }
        j
    };
    let mut found = Vec::new();
    let mut i = 0;
    while i < n {
        if !over[i] {
            i += 1;
            continue;
        }
        let j = run(&over, i);
        let lit = film.times[j - 1] - film.times[i];
        // A picture across the edge may show some LEDs over the middle
        // and some under it: up to a symbol of those is passed over
        // before the dark is counted.
        let mut d = j;
        while d < n
            && !over[d]
            && !under[d]
            && film.times[d] - film.times[j - 1] <= ACROSS * symbol
        {
            d += 1;
        }
        // The dark is counted the same way: a picture across a symbol's
        // edge within it, up to a symbol of them, does not end it.
        let dark = if d < n && under[d] {
            let mut e = d;
            loop {
                e = run(&under, e);
                let mut g = e;
                while g < n
                    && !over[g]
                    && !under[g]
                    && film.times[g] - film.times[e - 1] <= ACROSS * symbol
                {
                    g += 1;
                }
                if g > e && g < n && under[g] {
                    e = g;
                } else {
                    break;
                }
            }
            film.times[e - 1] - film.times[d]
        } else {
            0.0
        };
        if i > 0
            && j < n
            && lit > 8.0 * symbol
            && lit < 12.0 * symbol
            && dark > 8.0 * symbol
        {
            found.push(film.times[i]);
        }
        i = j;
    }
    found
}

/// Each step of each LED after each calibration whose staircase the
/// film holds whole.
pub fn steps(film: &Film, symbol: f64) -> Vec<Step> {
    let end = *film.times.last().unwrap_or(&0.0);
    let mut out = Vec::new();
    for (round, at) in calibrations(film, symbol).into_iter().enumerate() {
        let stairs = at + symbol * CAL_LEN as f64;
        if stairs + symbol * (STEPS * STEP) as f64 > end {
            continue;
        }
        // The start is the first picture over the middle, which may be
        // up to two symbols late, as `calibrations` takes an all-lit of
        // more than 8 of its 10: so each stretch keeps three symbols
        // from its far edge, and the dark starts three after the lit's
        // end, so that neither reaches the next.
        let lit = within(film, at + symbol, at + symbol * (CAL_ON - 3) as f64);
        let dark = within(
            film,
            at + symbol * (CAL_ON + 3) as f64,
            at + symbol * (CAL_ON + CAL_OFF - 3) as f64,
        );
        if lit.is_empty() || dark.is_empty() {
            continue;
        }
        for k in 0..4 {
            let (on, _) = mean_spread(
                &lit.iter().map(|&i| film.levels[k][i]).collect::<Vec<_>>(),
            );
            let (off, _) = mean_spread(
                &dark.iter().map(|&i| film.levels[k][i]).collect::<Vec<_>>(),
            );
            if on - off <= 0.0 {
                continue;
            }
            for s in 0..STEPS {
                let a = stairs + symbol * ((s * STEP) as f64 + EDGE);
                let b = stairs + symbol * (((s + 1) * STEP) as f64 - EDGE);
                let pics: Vec<f64> = within(film, a, b)
                    .iter()
                    .map(|&i| (film.levels[k][i] - off) / (on - off))
                    .collect();
                if pics.is_empty() {
                    continue;
                }
                let (share, spread) = mean_spread(&pics);
                out.push(Step {
                    round,
                    step: s,
                    led: k,
                    level: level(k, s),
                    share,
                    spread,
                    pictures: pics.len(),
                    shares: pics,
                });
            }
        }
    }
    out
}

/// The neighbours of LED `k` on the board's row, 3, 2, 1, 0 from the
/// left.
fn neighbours(k: usize) -> Vec<usize> {
    [k.wrapping_sub(1), k + 1]
        .into_iter()
        .filter(|&j| j < 4)
        .collect()
}

/// The report: each step, then each LED's levels over the rounds.
pub fn report(steps: &[Step]) -> String {
    let mut r = String::new();
    let _ = writeln!(
        r,
        "round step led level duty share spread pictures neighbours"
    );
    for st in steps {
        let nb: Vec<String> = neighbours(st.led)
            .iter()
            .map(|&j| format!("{j}:{}", level(j, st.step)))
            .collect();
        let _ = writeln!(
            r,
            "{} {} {} {} {:.3} {:.3} {:.3} {} {}",
            st.round,
            st.step,
            st.led,
            st.level,
            DUTY[st.level] as f64 / PERIOD as f64,
            st.share,
            st.spread,
            st.pictures,
            nb.join(",")
        );
    }
    let _ = writeln!(
        r,
        "led level duty share spread_in_step spread_all steps \
         apart_in_step apart_all"
    );
    for row in levels(steps) {
        let f =
            |a: Option<f64>| a.map_or("-".to_string(), |a| format!("{a:.1}"));
        let _ = writeln!(
            r,
            "{} {} {:.3} {:.3} {:.3} {:.3} {} {} {}",
            row.led,
            row.level,
            DUTY[row.level] as f64 / PERIOD as f64,
            row.share,
            row.spread_in_step,
            row.spread_all,
            row.steps,
            f(row.apart_in_step),
            f(row.apart_all)
        );
    }
    r
}

/// One LED at one level, over every step it shows it.
#[derive(Clone, Debug)]
pub struct Level {
    pub led: usize,
    pub level: usize,
    /// The mean share of all its pictures.
    pub share: f64,
    /// The mean of the spreads within each step.
    pub spread_in_step: f64,
    /// The spread of all its pictures, every round and neighbourhood.
    pub spread_all: f64,
    pub steps: usize,
    /// How many spreads above the level below it: the gap over the mean
    /// of the two levels' spreads, within a step and over all.
    pub apart_in_step: Option<f64>,
    pub apart_all: Option<f64>,
}

/// Each LED's levels, from the steps.
pub fn levels(steps: &[Step]) -> Vec<Level> {
    let mut out: Vec<Level> = Vec::new();
    for k in 0..4 {
        for l in 0..4 {
            let v: Vec<&Step> = steps
                .iter()
                .filter(|s| s.led == k && s.level == l)
                .collect();
            if v.is_empty() {
                continue;
            }
            let all: Vec<f64> =
                v.iter().flat_map(|s| s.shares.iter().copied()).collect();
            if all.is_empty() {
                continue;
            }
            let (share, spread_all) = mean_spread(&all);
            let spread_in_step =
                v.iter().map(|s| s.spread).sum::<f64>() / v.len() as f64;
            let below = out.last().filter(|b| b.led == k && b.level + 1 == l);
            let apart = |m: f64, a: f64, b: f64| m / ((a + b) / 2.0).max(1e-9);
            let (apart_in_step, apart_all) = match below {
                Some(b) => (
                    Some(apart(
                        share - b.share,
                        spread_in_step,
                        b.spread_in_step,
                    )),
                    Some(apart(share - b.share, spread_all, b.spread_all)),
                ),
                None => (None, None),
            };
            out.push(Level {
                led: k,
                level: l,
                share,
                spread_in_step,
                spread_all,
                steps: v.len(),
                apart_in_step,
                apart_all,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use txhdl_parts::ledcam::levels::DARK;

    /// A made-up film of the design at 30 pictures a second: dark 0.1,
    /// lit 0.9, each level its duty of the way, and a glow of `glow` of
    /// each neighbour's light.
    fn made_up(glow: f64, rounds: usize) -> Film {
        use txhdl_parts::ledcam::levels::ROUND;
        let symbol = 1.0 / 15.0;
        let mut film = Film {
            times: Vec::new(),
            levels: Default::default(),
        };
        let n = rounds * ROUND * 2;
        for i in 0..n {
            let t = 0.5 + i as f64 / 30.0;
            let pos = ((t / symbol) as usize) % ROUND;
            let light: [f64; 4] = std::array::from_fn(|k| {
                if pos < DARK {
                    0.0
                } else if pos < DARK + CAL_ON {
                    1.0
                } else if pos < DARK + CAL_ON + CAL_OFF {
                    0.0
                } else if pos < DARK + CAL_LEN {
                    if (pos - DARK - CAL_ON - CAL_OFF) / 2 == k {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    let s = (pos - DARK - CAL_LEN) / STEP;
                    DUTY[level(k, s)] as f64 / PERIOD as f64
                }
            });
            film.times.push(t);
            for k in 0..4 {
                let g: f64 =
                    neighbours(k).iter().map(|&j| light[j]).sum::<f64>() * glow;
                film.levels[k].push(0.1 + 0.8 * (light[k] + g));
            }
        }
        film
    }

    #[test]
    fn the_levels_of_a_made_up_film_are_its_duties() {
        let film = made_up(0.0, 3);
        let st = steps(&film, 1.0 / 15.0);
        // Four LEDs of STEPS steps each, in two rounds at least.
        assert!(st.len() >= 2 * 4 * STEPS, "{} steps", st.len());
        for s in &st {
            let want = DUTY[s.level] as f64 / PERIOD as f64;
            assert!((s.share - want).abs() < 0.02, "{s:?}");
        }
        print!("{}", report(&st));
    }

    /// A made-up film of n rounds gives n calibrations, at their
    /// times, and none in row 0 of the staircase, where the four are lit
    /// alike for 16 symbols.
    #[test]
    fn one_calibration_a_round_and_no_more() {
        use txhdl_parts::ledcam::levels::ROUND;
        let symbol = 1.0 / 15.0;
        for glow in [0.0, 0.15] {
            let mut film = made_up(glow, 4);
            let want: Vec<f64> = (0..4)
                .map(|r| ((r * ROUND + DARK) as f64) * symbol)
                .filter(|&t| {
                    t > film.times[0] && t < film.times[film.times.len() - 1]
                })
                .collect();
            // One picture at each edge of each calibration's lit
            // stretch takes in both sides: two LEDs over the middle and
            // two under it.
            for &w in &want {
                for edge in [w, w + CAL_ON as f64 * symbol] {
                    if let Some(p) = film.times.iter().position(|&t| t >= edge)
                    {
                        for k in 0..4 {
                            let half = if k < 2 { 0.7 } else { 0.3 };
                            film.levels[k][p] = 0.1 + 0.8 * half;
                        }
                    }
                }
            }
            let cals = calibrations(&film, symbol);
            assert_eq!(
                cals.len(),
                want.len(),
                "glow {glow}: {cals:?} against {want:?}"
            );
            for (c, w) in cals.iter().zip(&want) {
                assert!(
                    (c - w).abs() < symbol,
                    "glow {glow}: {cals:?} against {want:?}"
                );
            }
        }
    }

    #[test]
    fn a_glow_raises_a_level_beside_a_lit_neighbour() {
        let film = made_up(0.15, 3);
        let st = steps(&film, 1.0 / 15.0);
        // A dark LED reads above dark by its neighbours' glow, as a
        // share of its own range in the calibration, which the glow
        // also moves.
        let dark: Vec<&Step> = st.iter().filter(|s| s.level == 0).collect();
        assert!(!dark.is_empty());
        assert!(dark.iter().any(|s| s.share > 0.05), "{dark:?}");
    }
}
