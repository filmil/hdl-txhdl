// SPDX-License-Identifier: Apache-2.0
//! What Vreteno's run under FireSim is made of (issue 2229):
//!
//! * `verilog`: the machine's Verilog, with the program in its memories;
//! * `script <most>`: what a host does with the machine and what it must see,
//!   in steps of up to `most` cycles, by the machine's own Rust run. The lines
//!   are those of `../counter/main.rs`, and the same host program reads them.
//!   `poke A 0 0` chooses what is shown, see `look.rs`, and `want Z V` is the
//!   word shown and whether the hart has halted.
//!
//! The script has the program run four times: up to a reset in the middle and
//! then to its end, and both again. A reset leaves the hart's registers as they
//! are, and a function saves and gives back registers of its caller that the
//! program never wrote. So what an earlier run left would show in the
//! signature. The first of the four is there to leave the same each time, and
//! nothing is wanted of it; then the script is right on a design that was just
//! loaded, and on one that has run before.
mod look;
mod machine;
use machine::Machine;
use std::future::Future;
use txhdl::comp::{set_reset, signal, DefaultClock, Out, Reg, Running, Unit};
use txhdl::netlist::Lowered;
use txhdl::types::{Bit, U};

/// What the program prints.
const SAID: &[u8] = b"hello from rust\n";

/// The pages of `look.rs`.
const SIGNATURE: u16 = 0;
const COUNT: u16 = 1 << 14;
const BYTES: u16 = 2 << 14;

/// The cycle of the reset in the middle, while the program prints.
const CUT: usize = 500;

/// Pseudorandom bits, the same in each run.
struct Random(u64);

impl Random {
    /// A number below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) % n
    }
}

/// The machine, and the lines that a host needs to do the same with it.
struct Script<F: Future<Output = ()>> {
    sim: Running<F>,
    rst: Out<Bit>,
    a: Out<U<16>>,
    /// The registers of `Look`. The run sets a wire at an edge from what stood
    /// before it, and the netlist's is what the register is now, so the
    /// registers are read and not the machine's outputs.
    shown: Reg<U<16>>,
    halted: Reg<Bit>,
    count: Reg<U<7>>,
    signature: Reg<U<16>>,
    /// The signature after each cycle since the reset was let go.
    signatures: Vec<u16>,
    held: bool,
    random: Random,
    out: String,
}

impl<F: Future<Output = ()>> Script<F> {
    fn line(&mut self, l: std::fmt::Arguments) {
        self.out.push_str(&format!("{l}\n"));
    }
    fn look_at(&mut self, a: u16) {
        self.a.set(U::from(a));
        self.line(format_args!("poke {a} 0 0"));
    }
    /// The whole machine's reset: the registers', and the line that the hart,
    /// the timer and the serial port read. The netlist has one input for both.
    fn reset(&mut self, on: bool) {
        set_reset(on);
        self.rst.set(Bit::from(on));
        self.held = on;
        self.line(format_args!("reset {}", u8::from(on)));
    }
    fn step(&mut self, n: u64) {
        assert!(n > 0, "a step of no cycles sends nothing");
        for _ in 0..n {
            self.sim.cycle();
            if !self.held {
                self.signatures.push(self.signature.get().raw() as u16);
            }
        }
        self.line(format_args!("step {n}"));
    }
    /// What the outputs are now. The host waits before it asks, for the board.
    fn want(&mut self) -> u16 {
        let pause = self.random.below(200);
        self.line(format_args!("pause {pause}"));
        let z = self.shown.get().raw() as u16;
        let v = u8::from(self.halted.get().to_bool());
        self.line(format_args!("want {z} {v}"));
        z
    }
    /// The word at `a`, a cycle later.
    fn read(&mut self, a: u16) -> u16 {
        self.look_at(a);
        self.step(1);
        self.want()
    }
    /// The program from a reset until the hart halts, or for `cut` cycles, in
    /// steps of up to `most`. Whatever is looked at on the way, and mostly it
    /// is the signature, has to be what it is here, if anything is `wanted`.
    fn run(&mut self, most: u64, cut: Option<usize>, wanted: bool) {
        self.look_at(SIGNATURE);
        self.reset(true);
        // Not one cycle alone: a load that waits for its answer as the reset
        // comes is still in writeback after that, and retires (issue 2281).
        let held = 2 + self.random.below(3);
        self.step(held);
        if wanted {
            self.want();
        }
        self.reset(false);
        self.signatures.clear();
        while cut.map_or(!self.halts(), |c| self.signatures.len() < c) {
            assert!(self.signatures.len() < 20_000, "the hart does not halt");
            // Of the bytes only those that this run printed: the others are
            // an earlier run's.
            let count = self.count.get().raw() as u64;
            let page = match self.random.below(8) {
                0 => COUNT,
                1 if count > 0 => BYTES + self.random.below(count) as u16,
                _ => SIGNATURE,
            };
            self.look_at(page);
            let left = cut.map_or(most, |c| (c - self.signatures.len()) as u64);
            let n = 1 + self.random.below(most.min(left));
            self.step(n);
            if wanted {
                self.want();
            }
        }
        assert!(cut.is_none() || !self.halts(), "the cut is behind the end");
    }
    fn halts(&self) -> bool {
        self.halted.get().to_bool()
    }
    /// The rest of the serial line, and then all that the program said, and the
    /// signature once more, with the cycles after the halt in it.
    fn said(&mut self) -> Vec<u8> {
        self.step(500);
        let count = self.read(COUNT);
        assert_eq!(count >> 15, 1, "the hart has not halted");
        let count = count & 0x7f;
        assert!(count <= 64, "`Look` keeps no more than 64 bytes");
        let bytes = 0..count;
        let said = bytes.map(|k| self.read(BYTES + k) as u8).collect();
        self.read(SIGNATURE);
        said
    }
}

/// A script, and what each whole run in it printed.
#[derive(Debug, PartialEq)]
struct Told {
    script: String,
    said: Vec<Vec<u8>>,
    /// The signature after each cycle of the last run.
    signatures: Vec<u16>,
}

/// The script, `times` times over on one machine.
fn scripts(
    text: &[u32],
    data: &[u8],
    most: u64,
    cut: usize,
    times: usize,
) -> Vec<Told> {
    let (rst, rst_i) = signal::<Bit, DefaultClock>();
    let (a, a_i) = signal::<U<16>, DefaultClock>();
    let (z_o, _z) = signal::<U<16>, DefaultClock>();
    let (v_o, _v) = signal::<Bit, DefaultClock>();
    let mut machine = Machine::with(text, data);
    let look = &machine.look;
    let (shown, halted) = (look.shown, look.halted);
    let (count, signature) = (look.count, look.sig);
    let mut s = Script {
        sim: Running::new(machine.run((rst_i, a_i), (z_o, v_o))),
        rst,
        a,
        shown,
        halted,
        count,
        signature,
        signatures: Vec::new(),
        held: false,
        random: Random(0x5eed_2229),
        out: String::new(),
    };
    let mut scripts = Vec::new();
    for _ in 0..times {
        s.random = Random(0x5eed_2229);
        s.run(most, Some(cut), false);
        s.run(20.min(most), None, true);
        let mut said = vec![s.said()];
        let first = s.signatures.clone();
        // The reset comes while the program prints, and the next run prints
        // the whole of it again.
        s.run(most, Some(cut), true);
        s.run(most, None, true);
        said.push(s.said());
        // The two whole runs are the same in every cycle that both have. One is
        // longer only by cycles after the halt, since each goes on to the end
        // of the step in which the hart halts.
        let again = &s.signatures;
        let both = first.len().min(again.len());
        let apart = (0..both).find(|&k| first[k] != again[k]);
        assert_eq!(apart, None, "the cycle where a second run differs");
        scripts.push(Told {
            script: std::mem::take(&mut s.out),
            said,
            signatures: s.signatures.clone(),
        });
    }
    scripts
}

/// The script for the program.
fn script(most: u64) -> Told {
    let (text, data) = (hello_program::TEXT, hello_program::DATA);
    scripts(text, data, most, CUT, 1).remove(0)
}

/// The program in the machine's netlist: the hart's own copy, the one on the
/// bus, and the data memory's bytes, a lane each.
fn load(net: &mut Lowered, text: &[u32], data: &[u8]) {
    let text: Vec<u128> = text.iter().map(|&w| w as u128).collect();
    let mut loaded = 0;
    for inst in &mut net.instances {
        match inst.name.as_str() {
            "cpu" => {
                let core = inst.unit.instances.iter_mut();
                for c in core.filter(|c| c.name == "core") {
                    c.unit.init("imem", &text);
                    loaded += 1;
                }
            }
            "rom" => {
                inst.unit.init("words", &text);
                loaded += 1;
            }
            "dmem" => {
                for lane in 0..4 {
                    let byte = |w: &[u8]| *w.get(lane).unwrap_or(&0) as u128;
                    let bytes: Vec<u128> = data.chunks(4).map(byte).collect();
                    inst.unit.init(&format!("lane{lane}"), &bytes);
                }
                loaded += 1;
            }
            _ => {}
        }
    }
    // `Machine::with` puts the program in the same three by another way, for
    // the run. If one of the two is wrong, the netlist and the run differ from
    // the first cycles on, and `plain_test` says so.
    assert_eq!(loaded, 3, "the memories that hold the program");
}

fn verilog() -> String {
    let mut net = Machine::lowered("machine");
    load(&mut net, hello_program::TEXT, hello_program::DATA);
    net.verilog()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("verilog") => print!("{}", verilog()),
        Some("script") => {
            let most = args.get(1).and_then(|n| n.parse().ok());
            let most = most.expect("the most cycles in a step");
            let told = script(most);
            assert_eq!(told.said, [SAID, SAID]);
            print!("{}", told.script);
        }
        _ => {
            eprintln!("usage: vreteno verilog | script <most>");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vreteno32::isa::{addi, halt, ori};

    /// The machine of `vreteno32::run` says the same, and both runs here do.
    #[test]
    fn the_program_says_the_same_as_on_the_other_machine() {
        let (text, data) = (hello_program::TEXT, hello_program::DATA);
        let ran = vreteno32::run::run(text, data, 4000);
        assert_eq!(ran.said.as_bytes(), SAID);
        assert!(ran.halted_at.is_some());
        assert_eq!(script(200).said, [SAID, SAID]);
    }

    /// The size of the steps changes what is looked at, and not the machine.
    #[test]
    fn one_cycle_at_a_time_is_the_same_run() {
        let (one, many) = (script(1), script(200));
        assert_eq!(one.said, [SAID, SAID]);
        let steps = one.script.lines().filter(|l| *l == "step 1").count();
        assert!(steps > 1000, "{steps}");
        // The longer steps go on for longer after the halt.
        let both = one.signatures.len().min(many.signatures.len());
        assert!(both > CUT, "{both}");
        assert_eq!(one.signatures[..both], many.signatures[..both]);
    }

    /// The script says the same on a machine that has just followed it.
    #[test]
    fn the_script_holds_after_another_run() {
        let (text, data) = (hello_program::TEXT, hello_program::DATA);
        let told = scripts(text, data, 200, CUT, 3);
        assert_eq!(told[0], told[1]);
        assert_eq!(told[0], told[2]);
    }

    /// What the host must see of a program that prints nothing.
    fn silent(text: &[u32]) -> String {
        let told = scripts(text, &[], 4, 3, 1).remove(0);
        assert_eq!(told.said, [b"", b""]);
        told.script
    }

    /// The signature shows two writes in the other order, and another
    /// instruction that does the same.
    #[test]
    fn the_signature_sees_the_order_and_the_instruction() {
        let end = [addi(0, 0, 0), addi(0, 0, 0), halt()];
        let program = |first: [u32; 2]| [&first[..], &end[..]].concat();
        let (one, two) = (addi(1, 0, 5), addi(2, 0, 6));
        let as_written = silent(&program([one, two]));
        assert_eq!(as_written, silent(&program([one, two])));
        assert_ne!(as_written, silent(&program([two, one])));
        assert_ne!(as_written, silent(&program([one, ori(2, 0, 6)])));
    }

    #[test]
    fn the_box_names_the_ports_of_the_netlist() {
        let v = verilog();
        let top = v.split("module machine(").nth(1).expect("the machine");
        let ports = top.split(");").next().expect("its ports");
        let ports: Vec<&str> = ports.split(',').map(str::trim).collect();
        let box_has = [
            "input clk",
            "input rst",
            "input [15:0] a",
            "output [15:0] z",
            "output v",
        ];
        assert_eq!(ports, box_has);
    }
}
