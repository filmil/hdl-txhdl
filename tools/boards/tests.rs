// SPDX-License-Identifier: Apache-2.0
//! The table, the choosing and the load, against a false OpenOCD and a
//! false /sys/bus/usb/devices: no test touches a board.

use super::*;
use std::os::unix::fs::PermissionsExt;

/// The table in the tree.
const REAL: &str = include_str!("boards.txt");

const DNA_A: &str = "0123456789abcdef";
const DNA_B: &str = "fedcba9876543210";

/// The DNA of a200t-1, as three reads on it gave it.
const DNA_REAL: &str = "3a1698f841a41257";

/// The real table's a200t-1, by its name, so that the tests hold when
/// another board is added.
fn a200t() -> Board {
    parse(REAL)
        .expect("the table reads")
        .into_iter()
        .find(|b| b.name == "a200t-1")
        .expect("a200t-1 is in the table")
}

/// A table of one board, with this DNA.
fn one(dna: &str) -> String {
    format!(
        "# one board\n\
         name = c\n\
         dna = {dna}\n\
         jtag_serial = 333\n\
         uart = /dev/serial/by-id/usb-c\n\
         ethernet = eth-c\n"
    )
}

/// A table of two, as the server will have.
fn two() -> String {
    format!(
        "# two boards\n\
         name = a\n\
         dna = {DNA_A}\n\
         jtag_serial = 111\n\
         uart = /dev/serial/by-id/usb-a\n\
         ethernet = eth-a\n\
         \n\
         name = b\n\
         dna = {DNA_B}\n\
         jtag_serial = 222\n\
         uart = /dev/serial/by-id/usb-b\n\
         ethernet = eth-b\n"
    )
}

/// A scratch directory of the test's own.
fn scratch(tag: &str) -> PathBuf {
    let base = std::env::var("TEST_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let d = base.join(format!("boards-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch");
    d
}

/// A false sysfs with these devices: (vendor, product, serial).
fn sysfs(dir: &Path, devs: &[(&str, &str, &str)]) -> PathBuf {
    let root = dir.join("usb");
    for (i, (v, p, s)) in devs.iter().enumerate() {
        let d = root.join(format!("1-{i}"));
        std::fs::create_dir_all(&d).expect("device");
        std::fs::write(d.join("idVendor"), format!("{v}\n")).expect("v");
        std::fs::write(d.join("idProduct"), format!("{p}\n")).expect("p");
        std::fs::write(d.join("serial"), format!("{s}\n")).expect("s");
    }
    std::fs::create_dir_all(&root).expect("root");
    root
}

/// A false OpenOCD: it keeps the script it was given, and answers as a
/// board with DNA `dna` would: a script with no load ends after the
/// read, and one with a load runs its comparison by its `if` line.
/// `loads` says whether `pld load` succeeds.
fn openocd(dir: &Path, dna: &str, loads: bool) -> PathBuf {
    let p = dir.join("openocd");
    let kept = dir.join("script.cfg");
    let body = format!(
        "#!/bin/sh\n\
         cp \"$2\" '{kept}'\n\
         echo 'Info : clock speed 1000 kHz'\n\
         echo 'BOARDS-DNA {dna}'\n\
         grep -q 'pld load' \"$2\" || exit 0\n\
         if ! grep -q 'if {{$dna eq \"{dna}\"}}' \"$2\"; then\n\
           echo BOARDS-MISMATCH; exit 1\n\
         fi\n\
         {load}\n",
        kept = kept.display(),
        load = if loads {
            "echo BOARDS-LOADED; exit 0"
        } else {
            "echo 'Error: pld load failed' >&2; exit 1"
        },
    );
    std::fs::write(&p, body).expect("openocd");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
        .expect("chmod");
    p
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The table in the tree reads, with a200t-1 and its DNA.
#[test]
fn the_real_table() {
    let b = a200t();
    assert_eq!(b.jtag_serial, "210251130202");
    assert_eq!(b.dna, DNA_REAL);
    assert!(b.uart.starts_with("/dev/serial/by-id/"));
    assert_eq!(b.ethernet, "fpga-a200t-eth0");
}

/// With one board a script need not name it; with two it must, and is
/// told the names.
#[test]
fn no_default_once_there_are_two() {
    let single = parse(&one(DNA_A)).expect("one");
    assert_eq!(choose(&single, None).expect("the only one").name, "c");
    let two = parse(&two()).expect("two");
    let e = choose(&two, None).expect_err("must name one");
    assert_eq!(e.status, 2);
    assert!(e.message.contains("a, b"), "{}", e.message);
    assert_eq!(choose(&two, Some("b")).expect("b").jtag_serial, "222");
    let e = choose(&two, Some("c")).expect_err("no c");
    assert!(e.message.contains("a, b"), "{}", e.message);
}

/// `get` through the command line, as the scripts call it.
#[test]
fn get_from_the_command_line() {
    let d = scratch("get");
    let t = d.join("two.txt");
    std::fs::write(&t, two()).expect("table");
    let table = format!("--table={}", t.display());
    let out = run(&args(&[&table, "get", "--board=a", "uart"])).expect("a");
    assert_eq!(out, "/dev/serial/by-id/usb-a\n");
    let e = run(&args(&[&table, "get", "uart"])).expect_err("which?");
    assert_eq!(e.status, 2);
    let e = run(&args(&[&table, "get", "--board=a", "colour"])).expect_err("");
    assert!(e.message.contains("no field"));
    assert_eq!(run(&args(&[&table, "names"])).expect("names"), "a\nb\n");
}

/// A table with a doubled name, serial, port, interface or DNA, a field
/// missing or given twice, or a DNA that is not one, is refused.
#[test]
fn bad_tables() {
    let good = two();
    for (from, to, says) in [
        ("name = b", "name = a", "name"),
        ("jtag_serial = 222", "jtag_serial = 111", "jtag_serial"),
        ("usb-b", "usb-a", "uart"),
        ("eth-b", "eth-a", "ethernet"),
        (DNA_B, DNA_A, "dna"),
        ("ethernet = eth-b\n", "", "no ethernet"),
        (
            "ethernet = eth-b\n",
            "ethernet = eth-b\nethernet = x\n",
            "twice",
        ),
        (DNA_B, "57", "16 hex digits"),
        (DNA_B, "0000000000000000", "all zeros"),
        (DNA_B, "FFFFFFFFFFFFFFFF", "all ones"),
        ("name = b", "nombre = b", "no field"),
        ("name = b", "name =", "no value"),
        ("name = b", "name = b'c", "letters, digits"),
        ("jtag_serial = 222", "jtag_serial = 2[2]", "letters, digits"),
        ("jtag_serial = 222", "jtag_serial = 1110", "begins"),
    ] {
        let t = good.replacen(from, to, 1);
        let e = parse(&t).expect_err(says);
        assert_eq!(e.status, 2);
        assert!(e.message.contains(says), "{says}: {}", e.message);
    }
    // Two boards whose DNA is not yet read are not a clash.
    let t = good.replace(DNA_A, UNKNOWN).replace(DNA_B, UNKNOWN);
    assert_eq!(parse(&t).expect("two unknown").len(), 2);
    assert!(parse("# nothing\n").is_err());
}

/// The script opens the cable by its serial number, reads the DNA by
/// FUSE_DNA without ISC_ENABLE, and loads once, only in the branch where
/// the DNA agrees.
#[test]
fn the_script() {
    let b = &parse(&two()).expect("two")[1];
    let s = script(b, Then::Load("/x/top.bit"));
    assert!(s.contains("adapter serial 222\n"));
    assert!(!s.contains("device_desc"), "never by the cable's name");
    assert!(!s.contains("0x10\n"), "no ISC_ENABLE: it stops the design");
    assert!(!s.contains("0x17\n"), "not XSC_DNA");
    let read = s.find("irscan xc7.tap 0x32\n").expect("FUSE_DNA");
    let agree = s
        .find(&format!("if {{$dna eq \"{DNA_B}\"}} {{\n"))
        .expect("if");
    let other = s.find("} else {\n").expect("else");
    let load = "pld load 0 {/x/top.bit}";
    assert_eq!(s.matches(load).count(), 1, "one load");
    let at = s.find(load).expect("load");
    assert!(read < agree && agree < at && at < other, "{s}");
    assert!(s[other..].contains("BOARDS-MISMATCH"));
    assert!(s[other..].contains("shutdown error"));
    // The first read of a DNA loads nothing.
    let p = script(b, Then::Print);
    assert!(p.contains("irscan xc7.tap 0x32\n"));
    assert!(!p.contains("pld load"));
}

/// The first read of a DNA, for the table: the line to paste, and the
/// same cable checks as a load.
#[test]
fn the_first_read_of_a_dna() {
    let d = scratch("first");
    let board = a200t();
    let sys = sysfs(&d, &[("0403", "6014", "210251130202")]);
    let ocd = openocd(&d, DNA_A, true);
    let out = dna(&board, &ocd, &sys, &d).expect("read");
    assert_eq!(out, format!("a200t-1: dna = {DNA_A}\n"));
    let kept = std::fs::read_to_string(d.join("script.cfg")).expect("kept");
    assert!(!kept.contains("pld load"));
    let none = sysfs(&scratch("first-none"), &[]);
    let e = dna(&board, &ocd, &none, &d).expect_err("no cable");
    assert_eq!(e.status, 3);
}

/// The whole load against a false board that agrees.
#[test]
fn a_load_that_agrees() {
    let d = scratch("agree");
    let t = d.join("two.txt");
    std::fs::write(&t, two()).expect("table");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(
        &d,
        &[
            ("0403", "6014", "111"),
            ("0403", "6014", "222"),
            ("1d6b", "0002", ""),
        ],
    );
    let ocd = openocd(&d, DNA_B, true);
    let out = run(&args(&[
        &format!("--table={}", t.display()),
        "load",
        "--board=b",
        &format!("--openocd={}", ocd.display()),
        &format!("--sysfs={}", sys.display()),
        bit.to_str().expect("utf-8"),
    ]))
    .expect("loaded");
    assert!(out.contains("agrees"), "{out}");
    let kept = std::fs::read_to_string(d.join("script.cfg")).expect("kept");
    assert!(kept.contains("adapter serial 222"));
}

/// The cable of board b moved to board a: the DNA read is a's, and
/// nothing is loaded.
#[test]
fn a_dna_that_does_not_agree() {
    let d = scratch("disagree");
    let boards = parse(&two()).expect("two");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(&d, &[("0403", "6014", "111"), ("0403", "6014", "222")]);
    let ocd = openocd(&d, DNA_A, true);
    let e = load(&boards[1], &ocd, &sys, &bit, &d).expect_err("refused");
    assert_eq!(e.status, 4);
    assert!(e.message.contains("not loaded"), "{}", e.message);
}

/// The board's cable is not attached: OpenOCD is not run.
#[test]
fn a_cable_that_is_missing() {
    let d = scratch("missing");
    let boards = parse(&two()).expect("two");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(&d, &[("0403", "6014", "111")]);
    let ocd = openocd(&d, DNA_B, true);
    let e = load(&boards[1], &ocd, &sys, &bit, &d).expect_err("refused");
    assert_eq!(e.status, 3);
    assert!(
        e.message.contains("no attached JTAG cable"),
        "{}",
        e.message
    );
    assert!(!d.join("script.cfg").exists(), "OpenOCD did not run");
}

/// Two attached cables with one serial number: either could be opened,
/// so nothing is, even for the board whose number is not doubled.
#[test]
fn two_cables_with_one_serial() {
    let d = scratch("twins");
    let boards = parse(&two()).expect("two");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(
        &d,
        &[
            ("0403", "6014", "222"),
            ("0403", "6014", "222"),
            ("0403", "6014", "111"),
        ],
    );
    let ocd = openocd(&d, DNA_A, true);
    for b in &boards {
        let e = load(b, &ocd, &sys, &bit, &d).expect_err("refused");
        assert_eq!(e.status, 3);
        assert!(e.message.contains("two attached"), "{}", e.message);
    }
    assert!(!d.join("script.cfg").exists(), "OpenOCD did not run");
}

/// A board whose DNA is unknown is not loaded, even with its cable
/// attached.
#[test]
fn an_unknown_dna_is_not_loaded() {
    let d = scratch("unknown");
    let boards = parse(&one(UNKNOWN)).expect("one");
    assert_eq!(boards[0].dna, UNKNOWN);
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(&d, &[("0403", "6014", "333")]);
    let ocd = openocd(&d, DNA_A, true);
    let e = load(&boards[0], &ocd, &sys, &bit, &d).expect_err("refused");
    assert_eq!(e.status, 3);
    assert!(e.message.contains("unknown"), "{}", e.message);
    assert!(!d.join("script.cfg").exists(), "OpenOCD did not run");
}

/// a200t-1 loads when the read agrees with its DNA in the table, and
/// not when it gives another.
#[test]
fn the_real_board_loads_only_with_its_own_dna() {
    let board = a200t();
    for (tag, word) in [("own", DNA_REAL), ("other", DNA_A)] {
        let d = scratch(&format!("real-{tag}"));
        let bit = d.join("top.bit");
        std::fs::write(&bit, b"bits").expect("bit");
        let sys = sysfs(&d, &[("0403", "6014", "210251130202")]);
        let ocd = openocd(&d, word, true);
        let got = load(&board, &ocd, &sys, &bit, &d);
        if word == DNA_REAL {
            let out = got.expect("loaded");
            assert!(out.contains("agrees"), "{out}");
        } else {
            let e = got.expect_err("refused");
            assert_eq!(e.status, 4);
            assert!(e.message.contains("not loaded"), "{}", e.message);
        }
    }
}

/// OpenOCD reads the right DNA but the load fails: reported, status 1.
#[test]
fn a_load_that_fails() {
    let d = scratch("fails");
    let boards = parse(&two()).expect("two");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(&d, &[("0403", "6014", "111"), ("0403", "6014", "222")]);
    let ocd = openocd(&d, DNA_A, false);
    let e = load(&boards[0], &ocd, &sys, &bit, &d).expect_err("failed");
    assert_eq!(e.status, 1);
    assert!(e.message.contains("pld load failed"), "{}", e.message);
}

/// A read that gives all zeros or all ones read nothing: `dna` says so
/// rather than print it for the table, and a load stops.
#[test]
fn a_scan_of_all_zeros_or_ones_is_no_dna() {
    let boards = parse(&two()).expect("two");
    let real = a200t();
    for word in ["0000000000000000", "ffffffffffffffff"] {
        let d = scratch(&format!("empty-{}", &word[..1]));
        let bit = d.join("top.bit");
        std::fs::write(&bit, b"bits").expect("bit");
        let sys =
            sysfs(&d, &[("0403", "6014", "111"), ("0403", "6014", "222")]);
        let ocd = openocd(&d, word, true);
        let e = load(&boards[0], &ocd, &sys, &bit, &d).expect_err("stops");
        assert_eq!(e.status, 1);
        assert!(e.message.contains("no DNA was read"), "{}", e.message);
        let sys = sysfs(
            &scratch(&format!("empty1-{}", &word[..1])),
            &[("0403", "6014", "210251130202")],
        );
        let e = dna(&real, &ocd, &sys, &d).expect_err("no DNA");
        assert_eq!(e.status, 1);
        assert!(e.message.contains("no DNA was read"), "{}", e.message);
    }
    assert!(is_dna(DNA_A) && !is_dna("ffffFFFFffffFFFF"));
}

/// A bitstream path that would end the Tcl braces early is refused.
#[test]
fn a_bitstream_path_that_breaks_the_braces() {
    let d = scratch("braces");
    let boards = parse(&two()).expect("two");
    let sys = sysfs(&d, &[("0403", "6014", "111")]);
    let ocd = openocd(&d, DNA_A, true);
    for name in ["top\\.bit", "top{.bit", "top}.bit"] {
        let bit = d.join(name);
        std::fs::write(&bit, b"bits").expect("bit");
        let e = load(&boards[0], &ocd, &sys, &bit, &d).expect_err(name);
        assert_eq!(e.status, 2, "{name}");
    }
}

/// A cable with no serial number is no double: two of them do not stop
/// a load of the board whose cable has one.
#[test]
fn cables_with_no_serial_are_left_out() {
    let d = scratch("noserial");
    let boards = parse(&two()).expect("two");
    let bit = d.join("top.bit");
    std::fs::write(&bit, b"bits").expect("bit");
    let sys = sysfs(
        &d,
        &[
            ("0403", "6014", ""),
            ("0403", "6014", ""),
            ("0403", "6014", "111"),
        ],
    );
    assert_eq!(cables(&sys).expect("read"), vec!["111".to_string()]);
    let ocd = openocd(&d, DNA_A, true);
    load(&boards[0], &ocd, &sys, &bit, &d).expect("loaded");
}

/// The marks count only as whole lines: a line that merely holds one is
/// not a load.
#[test]
fn the_marks_are_whole_lines() {
    assert!(has_line("x\n  BOARDS-LOADED \ny", "BOARDS-LOADED"));
    assert!(!has_line("not BOARDS-LOADED yet", "BOARDS-LOADED"));
}

/// The script, run by the pinned OpenOCD's own Tcl with the commands
/// that touch a cable replaced by procs that log their calls: with a
/// DNA that agrees the load is called once, after the read, and with one
/// that does not it is never called.
#[test]
fn the_script_in_openocd_tcl() {
    let Ok(ocd) = std::env::var("OPENOCD") else {
        panic!("OPENOCD names the pinned OpenOCD");
    };
    let b = &parse(&two()).expect("two")[1];
    for (read, loads) in [(DNA_B, true), (DNA_A, false)] {
        let d = scratch(&format!("tcl-{loads}"));
        let gen = d.join("gen.cfg");
        std::fs::write(&gen, script(b, Then::Load("/x/top.bit"))).expect("gen");
        let harness = d.join("harness.tcl");
        std::fs::write(&harness, HARNESS).expect("harness");
        let out = std::process::Command::new(&ocd)
            .arg("-c")
            .arg(format!("set GEN {{{}}}; set READ {read}", gen.display()))
            .arg("-f")
            .arg(&harness)
            .output()
            .expect("openocd runs");
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let calls: Vec<&str> = log
            .lines()
            .filter_map(|l| l.trim().strip_prefix("CALL "))
            .collect();
        assert!(log.contains("HARNESS-END"), "{log}");
        let at = |c: &str| calls.iter().position(|x| x.starts_with(c));
        let scan = at("drscan").unwrap_or_else(|| panic!("no read: {log}"));
        assert!(at("irscan xc7.tap 0x32").expect("FUSE_DNA") < scan);
        let pld: Vec<&&str> =
            calls.iter().filter(|c| c.starts_with("pld")).collect();
        if loads {
            assert_eq!(pld, vec![&"pld load 0 /x/top.bit"], "{log}");
            assert!(at("pld").expect("load") > scan);
            assert!(calls.contains(&"shutdown"), "{log}");
        } else {
            assert!(pld.is_empty(), "no load: {log}");
            assert!(calls.contains(&"shutdown error"), "{log}");
        }
    }
}

/// The harness for `the_script_in_openocd_tcl`: the commands that would
/// reach a cable become procs that print `CALL` and their arguments,
/// `drscan` answers `$READ`, and `shutdown` ends the generated script
/// where OpenOCD's would.
const HARNESS: &str = r#"
rename source real_source
rename shutdown real_shutdown
proc log_call {args} { puts "CALL [join $args { }]" }
foreach c {adapter ftdi reset_config transport init irscan runtest pld} {
    proc $c {args} "log_call $c {*}\$args"
}
proc find {f} { return $f }
proc source {f} { log_call source $f }
proc echo {args} { puts [join $args { }] }
proc drscan {args} { log_call drscan {*}$args; return $::READ }
proc shutdown {args} { log_call shutdown {*}$args; error __shutdown__ }
catch { real_source $GEN } why
puts "HARNESS-END $why"
real_shutdown
"#;
