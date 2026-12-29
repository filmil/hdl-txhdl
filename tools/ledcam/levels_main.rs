// SPDX-License-Identifier: Apache-2.0
//! `ledlevels LEVELS [--symbol S]`: the brightness levels a film of
//! `LedLevels` shows, from the levels.txt that `ledcam` writes (issue
//! 2282). The work is in levels.rs.
mod levels;

use levels::{parse, report, steps};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: ledlevels LEVELS [--symbol S]";
    let mut path = None;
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
    let film = std::fs::read_to_string(&path)
        .map_err(|e| format!("{path}: {e}"))
        .and_then(|t| parse(&t));
    match film {
        Ok(f) => {
            let st = steps(&f, symbol);
            if st.is_empty() {
                eprintln!("no calibration with a whole staircase after it");
                std::process::exit(1);
            }
            print!("{}", report(&st));
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
