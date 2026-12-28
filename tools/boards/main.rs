// SPDX-License-Identifier: Apache-2.0
//! The boards on the board server, and a load that checks it has the
//! right one (HDL/txhdl#2254).
//!
//! ```text
//! boards --table=FILE check
//! boards --table=FILE names
//! boards --table=FILE get [--board=NAME] FIELD
//! boards --table=FILE dna [--board=NAME] --openocd=PATH [--sysfs=DIR]
//! boards --table=FILE load [--board=NAME] --openocd=PATH
//!        [--sysfs=/sys/bus/usb/devices] BITSTREAM
//! ```
//!
//! The table is `boards.txt` beside this file. `get` prints one field of
//! one board. Without `--board` it takes the only board of a table of
//! one, and stops with the list of names when there are more: with two
//! boards on one server, no script may guess which it means. This is the
//! one place that rule is written; the board scripts ask here, and
//! `load` chooses the same way.
//!
//! `load` runs on the board server. It finds the board's JTAG cable among
//! the attached USB devices by its serial number, and refuses when none
//! has it, or when two attached cables share a serial number, since then
//! OpenOCD may open either. It then runs OpenOCD once, with a script that
//! opens the cable by that serial number, reads the FPGA's device DNA,
//! compares it with the table, and only if it agrees loads the bitstream.
//! A cable moved to the other board is found that way and not trusted.
//! A board whose DNA is still `unknown` is not loaded at all.
//!
//! `dna` is the first read of a board's DNA, for the table: the same
//! cable checks and read, and nothing loaded.
//!
//! The DNA is read by FUSE_DNA, `110010`, which AMD's 7 Series
//! configuration guide, UG470 (v1.17), lists in Table 10-2 as "Read
//! 64-bit Device DNA value"; its chapter 5 says the 64 bits come out bit
//! 0 first, and that bits 63 to 7 are the 57-bit Device DNA. Not
//! XSC_DNA, `010111`, which needs ISC_ENABLE first, and ISC_ENABLE
//! "stops an FPGA design": a check that finds the wrong board must not
//! have stopped what runs on it. The guide does not say whether FUSE_DNA
//! needs ISC_ENABLE. On a200t-1 it gives a word without it, the same in
//! three reads, and a counter design went on through the third
//! (docs/board-checks.md). The table keeps the 64-bit word as this read
//! prints it.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The fields of a board, in the order the table lists them.
pub const FIELDS: [&str; 5] =
    ["name", "dna", "jtag_serial", "uart", "ethernet"];

/// The DNA of a board not yet read.
pub const UNKNOWN: &str = "unknown";

/// Whether a word is a DNA at all: 16 hex digits, and neither all zeros
/// nor all ones, which is what a scan gives when nothing was read (the
/// instruction in BYPASS, or an empty register). Two boards whose reads
/// both failed would otherwise agree.
pub fn is_dna(word: &str) -> bool {
    word.len() == 16
        && word.bytes().all(|c| c.is_ascii_hexdigit())
        && !word.bytes().all(|c| c == b'0')
        && !word.bytes().all(|c| c == b'f' || c == b'F')
}

/// The JTAG cable's USB identity: an FT232H.
const VID: &str = "0403";
const PID: &str = "6014";

/// One board of the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    pub name: String,
    pub dna: String,
    pub jtag_serial: String,
    pub uart: String,
    pub ethernet: String,
}

impl Board {
    /// A field by its name in the table.
    pub fn field(&self, f: &str) -> Option<&str> {
        Some(match f {
            "name" => &self.name,
            "dna" => &self.dna,
            "jtag_serial" => &self.jtag_serial,
            "uart" => &self.uart,
            "ethernet" => &self.ethernet,
            _ => return None,
        })
    }

    fn field_mut(&mut self, f: &str) -> Option<&mut String> {
        Some(match f {
            "name" => &mut self.name,
            "dna" => &mut self.dna,
            "jtag_serial" => &mut self.jtag_serial,
            "uart" => &mut self.uart,
            "ethernet" => &mut self.ethernet,
            _ => return None,
        })
    }
}

/// Why the tool stopped: the message, and the exit status.
#[derive(Debug, PartialEq, Eq)]
pub struct Stop {
    pub status: u8,
    pub message: String,
}

/// A wrong command line or table: status 2.
fn usage(m: impl Into<String>) -> Stop {
    Stop {
        status: 2,
        message: m.into(),
    }
}

/// A load refused before OpenOCD runs: status 3.
fn refuse(m: impl Into<String>) -> Stop {
    Stop {
        status: 3,
        message: m.into(),
    }
}

/// Reads a table. Every board has every field, once; no two boards share
/// a name, a JTAG serial number, a serial port, an Ethernet interface,
/// or a DNA other than `unknown`.
pub fn parse(text: &str) -> Result<Vec<Board>, Stop> {
    let mut boards: Vec<Board> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut open = false;
    for (i, raw) in text.lines().enumerate() {
        let at = i + 1;
        let line = raw.trim();
        if line.starts_with('#') {
            continue;
        }
        if line.is_empty() {
            open = false;
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| usage(format!("line {at}: not `key = value`")))?;
        let (k, v) = (k.trim(), v.trim());
        if v.is_empty() {
            return Err(usage(format!("line {at}: {k} has no value")));
        }
        if !open {
            boards.push(Board::default());
            seen.clear();
            open = true;
        }
        let b = boards.last_mut().expect("a board is open");
        let slot = b
            .field_mut(k)
            .ok_or_else(|| usage(format!("line {at}: no field {k}")))?;
        if !seen.insert(k.to_string()) {
            return Err(usage(format!("line {at}: {k} given twice")));
        }
        *slot = v.to_string();
    }
    if boards.is_empty() {
        return Err(usage("the table has no boards"));
    }
    for (n, b) in boards.iter().enumerate() {
        for f in FIELDS {
            if b.field(f).unwrap_or("").is_empty() {
                return Err(usage(format!("board {} has no {f}", n + 1)));
            }
        }
        let dna = &b.dna;
        if dna != UNKNOWN && !is_dna(dna) {
            return Err(usage(format!(
                "{}: dna {dna} is not `unknown` nor 16 hex digits, other \
                 than all zeros or all ones",
                b.name
            )));
        }
    }
    // Names and serial numbers go into Tcl, a Vivado pattern and a
    // command over ssh: letters, digits, `-` and `_` only, so that none
    // needs quoting anywhere.
    for b in &boards {
        for f in ["name", "jtag_serial"] {
            let v = b.field(f).expect("a field");
            if !v
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            {
                return Err(usage(format!(
                    "{f} {v}: letters, digits, - and _ only"
                )));
            }
        }
    }
    // Vivado's pattern ends in `*`, so a serial number that begins
    // another's would reach both cables.
    for a in &boards {
        for b in &boards {
            if a.name != b.name && b.jtag_serial.starts_with(&a.jtag_serial) {
                return Err(usage(format!(
                    "the jtag_serial {} of {} begins {}'s, {}",
                    a.jtag_serial, a.name, b.name, b.jtag_serial
                )));
            }
        }
    }
    for f in ["name", "jtag_serial", "uart", "ethernet", "dna"] {
        let mut vals = BTreeSet::new();
        for b in &boards {
            let v = b.field(f).expect("a field");
            if f == "dna" && v == UNKNOWN {
                continue;
            }
            if !vals.insert(v.to_ascii_lowercase()) {
                return Err(usage(format!("two boards have the {f} {v}")));
            }
        }
    }
    Ok(boards)
}

/// The board a script means: the one named, or the only one.
pub fn choose<'a>(
    boards: &'a [Board],
    name: Option<&str>,
) -> Result<&'a Board, Stop> {
    let names = || {
        boards
            .iter()
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match name {
        Some(n) => boards.iter().find(|b| b.name == n).ok_or_else(|| {
            usage(format!("no board {n}; the boards are: {}", names()))
        }),
        None if boards.len() == 1 => Ok(&boards[0]),
        None => Err(usage(format!(
            "{} boards: say which with --board=NAME: {}",
            boards.len(),
            names()
        ))),
    }
}

/// The serial numbers of the attached FT232H cables, from a directory
/// laid out as /sys/bus/usb/devices: one entry a device, with the files
/// idVendor, idProduct and serial.
pub fn cables(sysfs: &Path) -> Result<Vec<String>, Stop> {
    let read = |p: PathBuf| {
        std::fs::read_to_string(p).map(|s| s.trim().to_ascii_lowercase())
    };
    let dir = std::fs::read_dir(sysfs)
        .map_err(|e| refuse(format!("{}: {e}", sysfs.display())))?;
    let mut out = Vec::new();
    let mut entries: Vec<PathBuf> =
        dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for d in entries {
        let (Ok(v), Ok(p)) =
            (read(d.join("idVendor")), read(d.join("idProduct")))
        else {
            continue;
        };
        if v != VID || p != PID {
            continue;
        }
        // A cable with no serial number cannot be opened by one, so it
        // is neither the board's cable nor a double of it.
        let s = std::fs::read_to_string(d.join("serial"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if !s.is_empty() {
            out.push(s);
        }
    }
    Ok(out)
}

/// Whether the board's cable can be opened by its serial number alone:
/// attached once, and no two attached cables share a serial number.
pub fn cable_ok(board: &Board, attached: &[String]) -> Result<(), Stop> {
    let mut seen = BTreeSet::new();
    for s in attached {
        if !seen.insert(s.as_str()) {
            return Err(refuse(format!(
                "two attached JTAG cables have the serial number {s:?}; \
                 OpenOCD could open either, so nothing is loaded"
            )));
        }
    }
    if !attached.contains(&board.jtag_serial) {
        return Err(refuse(format!(
            "{}: no attached JTAG cable has the serial number {}; \
             attached: {:?}",
            board.name, board.jtag_serial, attached
        )));
    }
    Ok(())
}

/// What an OpenOCD run does once the DNA is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then<'a> {
    /// Load this bitstream, only if the DNA agrees with the table.
    Load(&'a str),
    /// Nothing: the first read of a board's DNA, for the table.
    Print,
}

/// The OpenOCD script: the cable by its serial number, the DNA read by
/// FUSE_DNA, and then, for a load, the bitstream loaded only in the
/// branch where the DNA agrees. Its lines `BOARDS-DNA`,
/// `BOARDS-MISMATCH` and `BOARDS-LOADED` are what the tool reads back.
pub fn script(board: &Board, then: Then) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "# Written by //tools/boards for {} (HDL/txhdl#2254).",
        board.name
    );
    // The cable: Digilent's HS2 pin setup on an FT232H, which this
    // board's cable enumerates as "Digilent USB Device"; opened by its
    // serial number, never by its name.
    s.push_str("adapter driver ftdi\n");
    s.push_str("ftdi vid_pid 0x0403 0x6014\n");
    let _ = writeln!(s, "adapter serial {}", board.jtag_serial);
    s.push_str("ftdi channel 0\n");
    s.push_str("ftdi layout_init 0x00e8 0x60eb\n");
    s.push_str("reset_config none\n");
    s.push_str("adapter speed 1000\n");
    s.push_str("transport select jtag\n");
    // The XC7 TAP and its pld driver, as OpenOCD ships them.
    s.push_str("source [find cpld/xilinx-xc7.cfg]\n");
    s.push_str("init\n");
    // UG470 Table 10-2: FUSE_DNA, 110010, reads the 64-bit identifier,
    // bit 0 first. Not XSC_DNA, which needs ISC_ENABLE, and ISC_ENABLE
    // stops the design that runs: the check must not harm the board it
    // finds to be the wrong one. Then BYPASS.
    s.push_str("irscan xc7.tap 0x32\n");
    s.push_str("set dna [string tolower [drscan xc7.tap 64 0]]\n");
    s.push_str("irscan xc7.tap 0x3f\n");
    s.push_str("echo \"BOARDS-DNA $dna\"\n");
    match then {
        Then::Print => s.push_str("shutdown\n"),
        Then::Load(bit) => {
            let _ = writeln!(
                s,
                "if {{$dna eq \"{}\"}} {{",
                board.dna.to_ascii_lowercase()
            );
            let _ = writeln!(s, "    pld load 0 {{{bit}}}");
            s.push_str("    echo \"BOARDS-LOADED\"\n");
            s.push_str("    shutdown\n");
            s.push_str("} else {\n");
            s.push_str("    echo \"BOARDS-MISMATCH\"\n");
            s.push_str("    shutdown error\n");
            s.push_str("}\n");
        }
    }
    s
}

/// Whether the log has this mark as a whole line.
fn has_line(log: &str, mark: &str) -> bool {
    log.lines().any(|l| l.trim() == mark)
}

/// The DNA `script` printed, if it did.
pub fn dna_in(log: &str) -> Option<String> {
    log.lines()
        .filter_map(|l| l.trim().strip_prefix("BOARDS-DNA "))
        .map(|d| d.trim().to_ascii_lowercase())
        .next_back()
}

/// The cable checks and OpenOCD on a script, its output kept.
fn openocd_run(
    board: &Board,
    openocd: &Path,
    sysfs: &Path,
    then: Then,
    tmp: &Path,
) -> Result<(bool, String), Stop> {
    cable_ok(board, &cables(sysfs)?)?;
    let path = tmp.join(format!("boards-{}.cfg", std::process::id()));
    std::fs::write(&path, script(board, then))
        .map_err(|e| refuse(format!("{}: {e}", path.display())))?;
    let out = Command::new(openocd)
        .arg("-f")
        .arg(&path)
        .output()
        .map_err(|e| refuse(format!("{}: {e}", openocd.display())));
    let _ = std::fs::remove_file(&path);
    let out = out?;
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), log))
}

/// The first read of a board's DNA: the cable checks, the read, and the
/// line for the table. Nothing is loaded, and the table's DNA, known or
/// not, is not used.
pub fn dna(
    board: &Board,
    openocd: &Path,
    sysfs: &Path,
    tmp: &Path,
) -> Result<String, Stop> {
    let (ok, log) = openocd_run(board, openocd, sysfs, Then::Print, tmp)?;
    match dna_in(&log) {
        Some(d) if ok && is_dna(&d) => {
            Ok(format!("{}: dna = {d}\n", board.name))
        }
        Some(d) if ok => Err(Stop {
            status: 1,
            message: format!(
                "{}: no DNA was read: the scan gave {d}, which is no \
                 board's\n--- openocd ---\n{log}",
                board.name
            ),
        }),
        _ => Err(Stop {
            status: 1,
            message: format!(
                "{}: no DNA was read\n--- openocd ---\n{log}",
                board.name
            ),
        }),
    }
}

/// A load: the checks, then OpenOCD on the script. Returns what to
/// print.
pub fn load(
    board: &Board,
    openocd: &Path,
    sysfs: &Path,
    bit: &Path,
    tmp: &Path,
) -> Result<String, Stop> {
    if !is_dna(&board.dna) {
        return Err(refuse(format!(
            "{}: its DNA is {}, so it cannot be told from another \
             board; read it first (docs/board-checks.md)",
            board.name, board.dna
        )));
    }
    if !bit.is_file() {
        return Err(usage(format!("{}: no such bitstream", bit.display())));
    }
    let bit = bit
        .canonicalize()
        .map_err(|e| usage(format!("{}: {e}", bit.display())))?;
    let bit = bit
        .to_str()
        .ok_or_else(|| usage("a bitstream path in UTF-8"))?;
    if bit.contains(['{', '}', '\\', '\n']) {
        return Err(usage(
            "a bitstream path with braces, a backslash or a newline",
        ));
    }
    let (ok, log) = openocd_run(board, openocd, sysfs, Then::Load(bit), tmp)?;
    let fail = |status, m: String| Stop {
        status,
        message: format!("{m}\n--- openocd ---\n{log}"),
    };
    let Some(dna) = dna_in(&log) else {
        return Err(fail(1, format!("{}: no DNA was read", board.name)));
    };
    if !is_dna(&dna) {
        return Err(fail(
            1,
            format!(
                "{}: no DNA was read: the scan gave {dna}, which is no \
                 board's; not loaded",
                board.name
            ),
        ));
    }
    if dna != board.dna.to_ascii_lowercase()
        || has_line(&log, "BOARDS-MISMATCH")
    {
        return Err(fail(
            4,
            format!(
                "{}: the cable {} reaches a board with DNA {dna}, not {}: \
                 not loaded",
                board.name, board.jtag_serial, board.dna
            ),
        ));
    }
    if !ok || !has_line(&log, "BOARDS-LOADED") {
        return Err(fail(1, format!("{}: OpenOCD did not load", board.name)));
    }
    Ok(format!(
        "{}: DNA {dna} agrees; {} loaded\n",
        board.name, bit
    ))
}

/// The command line, without the program's name.
pub fn run(args: &[String]) -> Result<String, Stop> {
    let mut table = None;
    let mut board = None;
    let mut openocd = None;
    let mut sysfs = PathBuf::from("/sys/bus/usb/devices");
    let mut rest = Vec::new();
    for a in args {
        if let Some(v) = a.strip_prefix("--table=") {
            table = Some(PathBuf::from(v));
        } else if let Some(v) = a.strip_prefix("--board=") {
            board = Some(v.to_string());
        } else if let Some(v) = a.strip_prefix("--openocd=") {
            openocd = Some(PathBuf::from(v));
        } else if let Some(v) = a.strip_prefix("--sysfs=") {
            sysfs = PathBuf::from(v);
        } else if a.starts_with("--") {
            return Err(usage(format!("{a}: no such option")));
        } else {
            rest.push(a.as_str());
        }
    }
    let table = table.ok_or_else(|| usage("--table=FILE is required"))?;
    let text = std::fs::read_to_string(&table)
        .map_err(|e| usage(format!("{}: {e}", table.display())))?;
    let boards = parse(&text)
        .map_err(|s| usage(format!("{}: {}", table.display(), s.message)))?;
    match rest.as_slice() {
        ["check"] => Ok(format!("{} boards\n", boards.len())),
        ["names"] => {
            Ok(boards.iter().map(|b| format!("{}\n", b.name)).collect())
        }
        ["get", field] => {
            let b = choose(&boards, board.as_deref())?;
            let v = b
                .field(field)
                .ok_or_else(|| usage(format!("no field {field}")))?;
            Ok(format!("{v}\n"))
        }
        ["dna"] => {
            let b = choose(&boards, board.as_deref())?;
            let openocd =
                openocd.ok_or_else(|| usage("dna needs --openocd=PATH"))?;
            dna(b, &openocd, &sysfs, &std::env::temp_dir())
        }
        ["load", bit] => {
            let b = choose(&boards, board.as_deref())?;
            let openocd =
                openocd.ok_or_else(|| usage("load needs --openocd=PATH"))?;
            load(b, &openocd, &sysfs, Path::new(bit), &std::env::temp_dir())
        }
        _ => Err(usage(
            "usage: boards --table=FILE check | names | \
             get [--board=NAME] FIELD | \
             dna [--board=NAME] --openocd=PATH [--sysfs=DIR] | \
             load [--board=NAME] --openocd=PATH [--sysfs=DIR] BITSTREAM",
        )),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(s) => {
            eprintln!("boards: {}", s.message);
            ExitCode::from(s.status)
        }
    }
}

#[cfg(test)]
mod tests;
