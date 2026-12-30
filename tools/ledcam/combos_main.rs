// SPDX-License-Identifier: Apache-2.0
//! `ledcombos LEVELS [--symbol S]`: the blocks a video of `LedCombos`
//! shows, and how each LED's levels read, from the levels.txt that
//! `ledcam` writes (issue 2282). The work is in combos.rs.
mod combos;
mod levels;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: ledcombos LEVELS [--symbol S]";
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
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
