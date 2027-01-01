// SPDX-License-Identifier: Apache-2.0
//! What the counter's run under FireSim is made of (issue 2229):
//!
//! * `verilog`: the unit's own Verilog;
//! * `circuit <GCD.fir>` and `annotations <GCD.anno.json>`: FireSim's circuit
//!   for its GCD example with the design made a black box, see `circuit.rs`;
//! * `circuit-to-cut <GCD.fir>`: the same with the black box in a module of
//!   its own, where FireAxe cuts the design in two (issue 2245);
//! * `near`, `far`, `pair-circuit <GCD.fir>` and `pair-script <cycles>`: the
//!   same things for two units with a loop between them, see `pair.rs`. With
//!   `again` behind it the script is for a design that has run before;
//! * `sum`, `more`, `through-circuit <GCD.fir>` and `through-script <cycles>`:
//!   the same for two with a path through one of them, see `through.rs`, and
//!   `through_late-script` with the values that the two give when cut apart;
//! * `cut-check <circuit> UNIT=BOX..`: fails if one of the units, or the box of
//!   Verilog around it, has a path within a cycle that FireAxe would not know
//!   of, or if the circuit has another box, see `check.rs`;
//! * `script <most> <long steps>`: what a host does with the counter and what
//!   it must see: a thousand steps of up to `most` cycles, and some of up to
//!   a million. The count is that of the unit's own Rust run, `v` is worked
//!   out from it, and the unit's two outputs are held to it in every cycle
//!   out of reset.
//!
//! A line of the script is one of:
//!
//! * `poke A B E`: the inputs from here on, with no cycle between;
//! * `reset R`: the reset from here on;
//! * `step N`: N cycles run;
//! * `pause M`: the host does nothing for M microseconds. That is for the
//!   board. In simulation the simulator's clock stops with the host, and
//!   `simif_verilated.cc` lets it run on without an access now and then;
//! * `want Z V`: what the outputs are now;
//! * `fresh Z V`: the same, but only true once after the design is loaded,
//!   before any load of the count or reset; a host that runs a script on a
//!   design that has run before passes over it.
//!
//! Between two steps an input is given a value once at most. FireSim's
//! peek-poke bridge offers an input to the design as soon as it is poked, a
//! cycle ahead of the step, so a second poke would change what is on offer;
//! a check in the bridge's Verilog stops the simulation there, and on the
//! board nothing would say so.
mod check;
mod circuit;
mod counter;
mod pair;
mod through;
use counter::Counter;
use std::future::Future;
use txhdl::comp::{
    set_reset, signal, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::{Bit, U};

/// Pseudorandom bits, the same in each run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 16
    }
    /// A number below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The unit, and the lines that a host needs to do the same with it.
struct Script<F: Future<Output = ()>> {
    sim: Running<F>,
    count: Reg<U<16>>,
    a: Out<U<16>>,
    b: Out<U<16>>,
    e: Out<Bit>,
    z: In<U<16>>,
    v: In<Bit>,
    held: bool,
    /// Whether the inputs load the counter, and whether a load or a reset has
    /// passed. Until then the count is what an earlier run left, which only a
    /// design just loaded does not have.
    loads: bool,
    known: bool,
    /// Whether the inputs, and the reset, have been poked since the last step.
    poked: (bool, bool),
    random: Random,
    out: String,
}

impl<F: Future<Output = ()>> Script<F> {
    fn line(&mut self, l: std::fmt::Arguments) {
        self.out.push_str(&format!("{l}\n"));
    }
    fn poke(&mut self, a: u64, b: u64, e: bool) {
        assert!(!self.poked.0, "the inputs are poked twice before a step");
        self.poked.0 = true;
        self.a.set(U::from(a as u16));
        self.b.set(U::from(b as u16));
        self.e.set(Bit::from(e));
        self.loads = e;
        self.line(format_args!("poke {a} {b} {}", u8::from(e)));
    }
    fn reset(&mut self, on: bool) {
        assert!(!self.poked.1, "the reset is poked twice before a step");
        self.poked.1 = true;
        set_reset(on);
        self.held = on;
        self.line(format_args!("reset {}", u8::from(on)));
    }
    fn step(&mut self, n: u64) {
        assert!(n > 0, "a step of no cycles sends nothing");
        self.known |= self.loads || self.held;
        self.poked = (false, false);
        for _ in 0..n {
            let was = self.count.get();
            self.sim.cycle();
            // The run sets a wire at an edge from what stood before it, and
            // the netlist's is what the register is now. So the unit's own
            // outputs are the count of a cycle ago here.
            if !self.held {
                assert_eq!(self.z.get(), was);
                assert_eq!(self.v.get(), Bit::from(was.raw() == 0));
            }
        }
        self.line(format_args!("step {n}"));
    }
    fn pause(&mut self) {
        let m = self.random.below(200);
        self.line(format_args!("pause {m}"));
    }
    fn want(&mut self) {
        self.outputs(if self.known { "want" } else { "fresh" });
    }
    fn outputs(&mut self, what: &str) {
        let z = self.count.get().raw();
        self.line(format_args!("{what} {z} {}", u8::from(z == 0)));
    }
    fn word(&mut self) -> u64 {
        self.random.below(1 << 16)
    }
    /// `a` loaded, and `n` cycles of adding `b`, in one step or in several.
    /// What the outputs are is asked after each poke too, and must not have
    /// changed by it. For `n` of 0 the host waits and asks again. The input
    /// that does not count, `b` in a load and `a` after it, has a value too.
    fn triple(&mut self, n: u64, whole: bool) {
        let (a, b) = (self.word(), self.word());
        let (no_a, no_b) = (self.word(), self.word());
        self.poke(a, no_b, true);
        self.want();
        self.pause();
        // A load that is held for more than a cycle loads the same again.
        let held = 1 + self.random.below(3);
        self.step(held);
        self.want();
        if n == 0 {
            self.pause();
            self.want();
            return;
        }
        self.poke(no_a, b, false);
        self.want();
        if whole {
            self.pause();
            self.step(n);
            self.want();
            return;
        }
        let mut left = n;
        while left > 0 {
            let edge = self.random.below(3) > 0;
            let k = if edge { 1 } else { 1 + self.random.below(left) };
            self.pause();
            self.step(k);
            self.want();
            left -= k;
        }
    }
}

fn script(most: u64, long: u64) -> String {
    let (a, a_in) = signal::<U<16>, DefaultClock>();
    let (b, b_in) = signal::<U<16>, DefaultClock>();
    let (e, e_in) = signal::<Bit, DefaultClock>();
    let (z_out, z) = signal::<U<16>, DefaultClock>();
    let (v_out, v) = signal::<Bit, DefaultClock>();
    let mut unit = Counter::default();
    let count = unit.count;
    let sim = Running::new(unit.run((a_in, b_in, e_in), (z_out, v_out)));
    let mut s = Script {
        sim,
        count,
        a,
        b,
        e,
        z,
        v,
        held: false,
        loads: false,
        known: false,
        poked: (false, false),
        random: Random(0x5eed_2229),
        out: String::new(),
    };
    // Zero from the start, before any reset.
    s.poke(4711, 0, false);
    s.want();
    s.step(3);
    s.want();
    // A reset in the middle of a run wins over a load, holds for as long as
    // it is given, and is over with it.
    for n in [1, 2, 5] {
        s.triple(10, true);
        s.poke(4711, 3, true);
        s.reset(true);
        for _ in 0..n {
            s.step(1);
            s.want();
        }
        s.reset(false);
        s.poke(815, 7, false);
        s.want();
        s.step(1);
        s.want();
    }
    // One reset over a step of several cycles.
    s.triple(10, true);
    s.poke(4711, 3, true);
    s.reset(true);
    s.step(9);
    s.want();
    s.reset(false);
    s.poke(815, 7, false);
    s.step(2);
    s.want();
    // Zero by counting, and past it, so that `v` rises with no reset.
    s.poke(65530, 9, true);
    s.step(1);
    s.want();
    s.poke(815, 2, false);
    for _ in 0..4 {
        s.step(1);
        s.want();
    }
    for k in 0..999 {
        let n = match k % 3 {
            0 => s.random.below(3),
            1 => s.random.below(101),
            _ => s.random.below(most + 1),
        };
        s.triple(n, k % 2 == 0);
    }
    for k in 0..long {
        let n = s.random.below(1_000_001);
        s.triple(n, k % 2 == 0);
    }
    s.out
}

/// The text of the file that the second argument names.
fn file(args: &[String]) -> String {
    let name = args.get(1).expect("a file");
    std::fs::read_to_string(name).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("verilog") => print!("{}", Counter::verilog("counter")),
        Some("circuit") => print!("{}", circuit::circuit(&file(&args))),
        Some("circuit-to-cut") => {
            print!("{}", circuit::circuit_to_cut(&file(&args)))
        }
        Some("pair-circuit") => {
            print!("{}", circuit::pair_circuit(&file(&args)))
        }
        Some("near") => print!("{}", pair::Near::verilog("near")),
        Some("far") => print!("{}", pair::Far::verilog("far")),
        Some("pair-script") => {
            let n = args.get(1).and_then(|n| n.parse().ok());
            let n = n.expect("a number of cycles");
            let again = match args.get(2).map(String::as_str) {
                None => false,
                Some("again") => true,
                other => panic!("`again` or nothing, not {other:?}"),
            };
            print!("{}", pair::script(n, again));
        }
        Some("through-circuit") => {
            print!("{}", circuit::through_circuit(&file(&args)))
        }
        Some("sum") => print!("{}", through::Sum::verilog("sum")),
        Some("more") => print!("{}", through::More::verilog("more")),
        Some(what @ ("through-script" | "through_late-script")) => {
            let n = args.get(1).and_then(|n| n.parse().ok());
            let n = n.expect("a number of cycles");
            print!("{}", through::script(n, what != "through-script"));
        }
        Some("cut-check") => {
            let mut boxes = Vec::new();
            for one in args.iter().skip(2) {
                let (unit, text) = one.split_once('=').expect("UNIT=BOX");
                let net = match unit {
                    "counter" => Counter::lowered(unit),
                    "near" => pair::Near::lowered(unit),
                    "far" => pair::Far::lowered(unit),
                    "sum" => through::Sum::lowered(unit),
                    "more" => through::More::lowered(unit),
                    _ => panic!("no unit `{unit}` here"),
                };
                let text = std::fs::read_to_string(text)
                    .unwrap_or_else(|e| panic!("{text}: {e}"));
                let found = check::paths(unit, &net)
                    .and_then(|()| check::names_alone(unit, &text));
                if let Err(e) = found {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
                boxes.push(text);
            }
            if let Err(e) = check::all_named(&file(&args), &boxes) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some("annotations") => {
            print!("{}", circuit::annotations(&file(&args)))
        }
        Some("script") => {
            let n = |k: usize| -> u64 {
                let n = args.get(k).and_then(|n| n.parse().ok());
                n.expect("two numbers: the most cycles, the long steps")
            };
            print!("{}", script(n(1), n(2)));
        }
        _ => {
            eprintln!(
                "usage: counter verilog | circuit <fir> | circuit-to-cut <fir> \
                 | annotations <json> | script <most> <long steps> \
                 | near | far | pair-circuit <fir> \
                 | pair-script <cycles> [again] \
                 | sum | more | through-circuit <fir> \
                 | through-script <cycles> | through_late-script <cycles> \
                 | cut-check <fir> <unit>=<box>.."
            );
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line that says what is wanted agrees with `a + n * b`, worked
    /// out from the script alone.
    #[test]
    fn the_script_is_what_a_counter_does() {
        assert!(checked(&script(5000, 1), 0, true) > 4000);
    }

    /// The same holds after another run, whatever that left in the counter,
    /// if the lines that are for a fresh design alone are passed over.
    #[test]
    fn the_script_holds_after_another_run() {
        let text = script(20, 0);
        for left in [1, 61651, 65535] {
            assert!(checked(&text, left, false) > 4000);
        }
        // Those lines are the three before the first load, and no more.
        let fresh = text.lines().filter(|l| l.starts_with("fresh"));
        assert_eq!(fresh.count(), 3);
    }

    /// How many lines of `text` say what is wanted, each of them held to a
    /// counter that begins with `z`; those for a fresh one if it is that.
    fn checked(text: &str, mut z: u64, new: bool) -> usize {
        let (mut a, mut b, mut e, mut r) = (0u64, 0u64, 0u64, 0u64);
        let mut wants = 0;
        // What has been poked since the last step.
        let mut poked: Vec<&str> = Vec::new();
        for l in text.lines() {
            let w: Vec<&str> = l.split(' ').collect();
            match w[0] {
                "poke" | "reset" => {
                    assert!(!poked.contains(&w[0]), "twice before a step: {l}");
                    poked.push(w[0]);
                }
                "step" => poked.clear(),
                _ => {}
            }
            let n = |k: usize| w[k].parse::<u64>().unwrap();
            match w[0] {
                "poke" => (a, b, e) = (n(1), n(2), n(3)),
                "reset" => r = n(1),
                "step" => {
                    z = match (n(1), r, e) {
                        (0, _, _) => z,
                        (_, 1, _) => 0,
                        (_, _, 1) => a,
                        (k, _, _) => (z + (k % 65536) * b) % 65536,
                    }
                }
                "fresh" if !new => {}
                "want" | "fresh" => {
                    assert_eq!((n(1), n(2)), (z, u64::from(z == 0)), "{l}");
                    wants += 1;
                }
                "pause" => {}
                _ => panic!("{l}"),
            }
        }
        wants
    }

    #[test]
    fn the_wrapper_names_the_ports_of_the_netlist() {
        let v = Counter::verilog("counter");
        for p in [
            "input clk",
            "input rst",
            "input [15:0] a",
            "input [15:0] b",
            "input e",
            "output [15:0] z",
            "output v",
        ] {
            assert!(v.contains(p), "no `{p}` in\n{v}");
        }
        assert!(v.contains("module counter("), "{v}");
    }
}
