// SPDX-License-Identifier: Apache-2.0
//! `ledcombos LEVELS [--symbol S] [--explain [--levels L]]`: the blocks
//! a video of `LedCombos` shows, and how each LED's levels read, from
//! the levels.txt that `ledcam` writes (issue 2282). With `--explain`,
//! also each symbol read wrong and each combination left out, one line
//! each: wrong at two levels, dark and full, or at the levels `L` names,
//! indices into the five from 0 (dark) to 4 (full), such as `0,2,4`.
//! The work is in combos.rs.
mod combos;
mod levels;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: ledcombos LEVELS [--symbol S] [--explain [--levels L]]";
    let mut path = None;
    let mut explain = false;
    let mut use_levels = vec![0, 4];
    let mut levels_given = false;
    let mut symbol = 1.0 / 15.0;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--symbol" {
            symbol = match args.get(i + 1).and_then(|v| v.parse::<f64>().ok()) {
                Some(s) if s.is_finite() && s > 0.0 => s,
                _ => {
                    eprintln!("--symbol needs a time over 0\n{usage}");
                    std::process::exit(2);
                }
            };
            i += 2;
        } else if args[i] == "--explain" {
            explain = true;
            i += 1;
        } else if args[i] == "--levels" {
            let parsed: Option<Vec<usize>> = args.get(i + 1).and_then(|v| {
                v.split(',').map(|x| x.parse::<usize>().ok()).collect()
            });
            use_levels = match parsed {
                Some(l)
                    if l.len() >= 2
                        && l.iter().all(|&x| x < 5)
                        && l.iter()
                            .enumerate()
                            .all(|(j, x)| !l[..j].contains(x)) =>
                {
                    l
                }
                _ => {
                    eprintln!(
                        "--levels needs two or more different levels of 0 to 4, such as 0,2,4\n{usage}"
                    );
                    std::process::exit(2);
                }
            };
            levels_given = true;
            i += 2;
        } else if path.is_none() {
            path = Some(args[i].clone());
            i += 1;
        } else {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    }
    let Some(path) = path else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    if levels_given && !explain {
        eprintln!("--levels goes with --explain\n{usage}");
        std::process::exit(2);
    }
    let video = std::fs::read_to_string(&path)
        .map_err(|e| format!("{path}: {e}"))
        .and_then(|t| levels::parse(&t));
    match video {
        Ok(v) => {
            let b = combos::blocks(&v, symbol);
            if b.is_empty() {
                eprintln!("no whole block found");
                std::process::exit(1);
            }
            print!("{}", combos::report(&b));
            if explain {
                for k in 0..4 {
                    print!(
                        "{}",
                        combos::explain(&v, &b, symbol, k, &use_levels)
                    );
                }
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
