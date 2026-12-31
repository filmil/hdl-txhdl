// SPDX-License-Identifier: Apache-2.0
//! What a video of LED 4 says about a FireSim build, in words (issue 2258).
//!
//!   bazel run //firesim/ax7a200b:status_read -- WORKDIR/out/line3.bin
//!
//! `line3.bin` is what `//tools/ledcam` read from LED 4: the bytes of its good
//! frames, eight each. Each state is printed once, however often it came, in
//! the order of the video. `board_status.rs` has the table of the bytes.
//!
//! The first three bytes, the design and the build, are the same in every frame
//! of a video, so they show where a frame begins. Bytes that belong to no frame
//! are counted, and the frames after them are read all the same.
use board_status::{BYTES, VERSION};

/// The accesses that may wait, in the order of byte 4 and of the errors 4 to
/// 9.
const ACCESSES: [&str; 6] = [
    "a control write",
    "a control read",
    "a stream write",
    "a stream read",
    "a memory write",
    "a memory read",
];

/// The names of the bits that are set, or `none`.
fn names(byte: u8, of: &[&str], none: &str) -> String {
    let set: Vec<&str> = of
        .iter()
        .enumerate()
        .filter(|(k, _)| byte >> k & 1 != 0)
        .map(|(_, n)| *n)
        .collect();
    if set.is_empty() {
        none.to_string()
    } else {
        set.join(", ")
    }
}

/// A count of four bits, which stops at 15.
fn count(n: u8) -> String {
    if n == 15 {
        "15 or more".into()
    } else {
        n.to_string()
    }
}

/// The first error, by its code.
fn error(code: u8) -> String {
    match code {
        0 => "none".into(),
        1 => "the board's clock was lost".into(),
        2 => "the PHY's clock was lost after a good frame had come".into(),
        3 => "the memory was not calibrated for five seconds".into(),
        4..=9 => format!(
            "{} waited for a second with no answer",
            ACCESSES[code as usize - 4]
        ),
        10 => "an answer on a bus said failed".into(),
        _ => format!("code {code}, which this program does not know"),
    }
}

/// One frame in words.
fn describe(f: &[u8; BYTES]) -> String {
    let design = match f[0] >> 4 {
        1 => "GCD".into(),
        2 => "the counter".into(),
        3 => "Rocket".into(),
        4 => "Vreteno".into(),
        n => format!("design {n}, which this program does not know"),
    };
    // Bit 2, the link, is always 0 in this version, so it is not told.
    let far = names(
        f[3],
        &[
            "the board's clock is locked",
            "the PHY's clock is locked",
            "the link is up",
            "the memory's clock is locked",
            "the memory is calibrated",
            "the simulator is out of reset",
            "a good frame has come",
            "an answer has gone",
        ],
        "nothing yet",
    );
    format!(
        "design:       {design}, build {:02x}{:02x}\n\
         how far:      {far}\n\
         waiting now:  {}\n\
         first error:  {}\n\
         runs:         {}\n\
         frames lost:  {} for want of room, {} for a bad check, at the most \
         between two resets of the receiver\n\
         PHY's clock:  lost {} times\n",
        f[2],
        f[1],
        names(f[4], &ACCESSES, "nothing"),
        error(f[5] & 15),
        count(f[5] >> 4),
        count(f[6] & 15),
        count(f[6] >> 4),
        count(f[7] & 15),
    )
}

/// Whether eight bytes can be a frame: the version of the table, a design's
/// number, an error that there is, and the bits that are always 0.
fn could_be(f: &[u8]) -> bool {
    f[0] as u32 & 15 == VERSION
        && f[0] >> 4 != 0
        && f[3] & 4 == 0
        && f[4] >> 6 == 0
        && f[5] & 15 <= 10
        && f[7] >> 4 == 0
}

/// The first three bytes of the frames: of those that could begin one, the
/// ones that come most often, and of equals the first.
fn sign(bytes: &[u8]) -> Option<&[u8]> {
    let could = || bytes.windows(BYTES).filter(|f| could_be(f));
    let mut best: Option<(&[u8], usize)> = None;
    for f in could() {
        let n = could().filter(|g| g[..3] == f[..3]).count();
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((&f[..3], n));
        }
    }
    best.map(|(t, _)| t)
}

/// What stands in a video's bytes, in order: a frame, or bytes that belong to
/// none.
#[derive(Debug, PartialEq)]
enum Part {
    Frame([u8; BYTES]),
    Stray(usize),
}

/// The frames of a video, and what is between them.
///
/// Where the first three bytes stand again before the next frame has begun, a
/// frame was cut short, or it is whole and its state happens to hold them, by
/// itself or with the bytes behind it. It is taken for whole if the same eight
/// bytes stand right before or behind it, or if the video ends with it, and is
/// no frame otherwise.
///
/// So a state of that kind that one frame alone told is passed over, unless it
/// is the last, also where only a count moves from frame to frame. And what is
/// left of a frame that was cut short may make eight bytes with the next one
/// that pass for a state which never was. `//tools/ledcam` writes whole frames
/// alone, those whose check fits, so that takes a damaged one whose check fits
/// by chance.
fn parts(bytes: &[u8]) -> Vec<Part> {
    let sign = sign(bytes);
    let mut out: Vec<Part> = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let whole = |f: &[u8; BYTES], after: &[u8]| {
            let Some(t) = sign.filter(|t| f.starts_with(t)) else {
                return false;
            };
            let mut later = rest[1..].windows(3).take(BYTES - 1);
            could_be(f)
                && (!later.any(|u| u == t)
                    || after.is_empty()
                    || after.starts_with(f)
                    || out.last() == Some(&Part::Frame(*f)))
        };
        let first = rest.split_first_chunk::<BYTES>();
        if let Some((f, after)) = first.filter(|(f, after)| whole(f, after)) {
            out.push(Part::Frame(*f));
            rest = after;
            continue;
        }
        if let Some(Part::Stray(n)) = out.last_mut() {
            *n += 1;
        } else {
            out.push(Part::Stray(1));
        }
        rest = &rest[1..];
    }
    out
}

/// Every state of a video in words, each with the frames that told it.
fn tell(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("no frame was read".into());
    }
    let parts = parts(bytes);
    if !parts.iter().any(|p| matches!(p, Part::Frame(_))) {
        return Err(format!(
            "none of the {} bytes begins a frame of this program's table, \
             version {VERSION}: is this LED 4 of a FireSim build?",
            bytes.len()
        ));
    }
    let mut out = String::new();
    let mut at = 0;
    for same in parts.chunk_by(|a, b| a == b) {
        match &same[0] {
            Part::Stray(n) => {
                out += &format!("{n} bytes that belong to no frame\n\n");
            }
            Part::Frame(f) => {
                let (first, last) = (at + 1, at + same.len());
                at = last;
                out += &match same.len() {
                    1 => format!("frame {first}\n"),
                    _ => format!("frames {first} to {last}\n"),
                };
                out += &describe(f);
                out.push('\n');
            }
        }
    }
    Ok(out)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file] = &args[..] else {
        eprintln!("usage: status_read WORKDIR/out/line3.bin");
        std::process::exit(2);
    };
    // Under `bazel run` the caller's directory is in this variable, and a
    // relative path is meant from there.
    let from = std::env::var_os("BUILD_WORKING_DIRECTORY").unwrap_or_default();
    let told = std::fs::read(std::path::Path::new(&from).join(file))
        .map_err(|e| format!("cannot read it: {e}"))
        .and_then(|b| tell(&b));
    match told {
        Ok(text) => print!("{text}"),
        Err(e) => {
            eprintln!("{file}: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rocket with a control write that waits, as the run of issue 2007 would
    /// have shown it.
    const HANG: [u8; 8] = [0x31, 0xef, 0xbe, 0xfb, 0x01, 0x44, 0x20, 0x00];

    #[test]
    fn a_hang_in_words() {
        let t = tell(&HANG).unwrap();
        for want in [
            "frame 1\n",
            "design:       Rocket, build beef\n",
            "waiting now:  a control write\n",
            "first error:  a control write waited for a second with no answer\n",
            "runs:         4\n",
            "frames lost:  0 for want of room, 2 for a bad check, at the most",
            "PHY's clock:  lost 0 times\n",
        ] {
            assert!(t.contains(want), "no {want:?} in\n{t}");
        }
        assert!(!t.contains("the link is up"));
    }

    /// Equal frames are told once, and another state after them.
    #[test]
    fn each_state_once() {
        let dead = [0x31, 0xef, 0xbe, 0, 0, 0, 0xff, 0x0f];
        let t = tell(&[HANG, HANG, HANG, dead].concat()).unwrap();
        assert!(t.starts_with("frames 1 to 3\n"), "{t}");
        assert!(
            t.contains("frame 4\ndesign:       Rocket, build beef\n"),
            "{t}"
        );
        assert!(t.contains("how far:      nothing yet\n"), "{t}");
        assert!(t.contains("15 or more for want of room"), "{t}");
        let gcd = describe(&[0x11, 0, 0, 0, 0, 0, 0, 0]);
        assert!(gcd.starts_with("design:       GCD, build 0000\n"), "{gcd}");
    }

    /// A frame that is cut short, by a byte or by all but one, or that has a
    /// byte wrong at its beginning, costs itself and not those after it. The
    /// frame is one whose later bytes could begin a frame too.
    #[test]
    fn what_is_between_the_frames() {
        let f = [0x31, 0xef, 0xbe, 0x7b, 0x01, 0x41, 0x00, 0x00];
        let whole = [f, f].concat();
        let mut wrong = f;
        wrong[0] = 0x30;
        for (bad, n) in [(&f[..7], 7), (&f[..1], 1), (&wrong[..], 8)] {
            let video = [&whole[..], bad, &whole[..]].concat();
            let got = parts(&video);
            let want = [
                Part::Frame(f),
                Part::Frame(f),
                Part::Stray(n),
                Part::Frame(f),
                Part::Frame(f),
            ];
            assert_eq!(got, want, "{n} bytes between");
            let t = tell(&video).unwrap();
            assert!(t.contains(&format!("{n} bytes that belong")), "{t}");
            assert!(t.contains("frames 3 to 4\n"), "{t}");
        }
    }

    /// Frames that hold their own first three bytes, inside or over the seam to
    /// the next one, are read, also when one between them was cut short, to any
    /// length. Its bytes may make a whole frame with the first ones behind it,
    /// so where it stood is not asked.
    #[test]
    fn a_state_like_a_beginning() {
        // The counter with the build 0000, whose PHY's clock is not locked.
        let inside = [0x21, 0, 0, 0x21, 0, 0, 0, 0];
        let seam = [0x21, 0x01, 0x21, 0x3b, 0, 0x10, 0x21, 0x01];
        for f in [inside, seam] {
            assert_eq!(parts(&f), [Part::Frame(f)], "alone");
            let whole = [f, f].concat();
            let two = [Part::Frame(f), Part::Frame(f)];
            assert_eq!(parts(&whole), two);
            for n in 1..BYTES {
                let video = [&whole[..], &f[..n], &whole[..]].concat();
                let got = parts(&video);
                let count = |p: Part| got.iter().filter(|q| **q == p).count();
                let (frames, cut) = (count(Part::Frame(f)), Part::Stray(n));
                assert_eq!((frames, count(cut)), (4, 1), "{n} of {got:x?}");
                assert_eq!(got.len(), 5, "{n} of {got:x?}");
            }
        }
    }

    /// What that costs: a state of that kind that one frame alone told is
    /// passed over, here as a count moves, unless the video ends with it.
    #[test]
    fn a_state_like_a_beginning_seen_once() {
        let first = [0x21, 0, 0, 0x21, 0, 0, 0, 0];
        let mut last = first;
        last[6] = 1;
        let want = [Part::Stray(BYTES), Part::Frame(last)];
        assert_eq!(parts(&[first, last].concat()), want);
    }

    /// Eight bytes that begin like the frames and cannot be one are none.
    #[test]
    fn the_right_beginning_is_not_enough() {
        let mut no = HANG;
        no[7] = 0x10;
        let want = [Part::Frame(HANG), Part::Stray(BYTES), Part::Frame(HANG)];
        assert_eq!(parts(&[HANG, no, HANG].concat()), want);
    }

    /// The texts of the LED part's own board, and an empty file, are refused.
    #[test]
    fn what_it_cannot_read() {
        let none = tell(b"L3 00L3 01L3 02L3 03L3 04").unwrap_err();
        assert!(none.contains("none of the 25 bytes"), "{none}");
        assert_eq!(tell(b"").unwrap_err(), "no frame was read");
    }
}
