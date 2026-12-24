// SPDX-License-Identifier: Apache-2.0
//! `ex_blinky`'s unit replayed in its Lean model at both of its builds
//! (issue 2112). The example is included unchanged as a module; pass
//! `--sim` or `--board`.
//!
//! The simulated build, of a period of 16, runs for two and a half
//! periods, so its counter wraps twice. The board's wraps once in a
//! hundred million edges and its LED turns once in fifty million, so only
//! its start is replayed, and nothing here says that it does either: that
//! is the simulated build's to show, the same body with other constants.
#[path = "ex_blinky.rs"]
#[allow(dead_code)]
mod blinky_ex;

use blinky_ex::{for_vhdl, Blinky, BlinkyConfig, Board, Sim};
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::Bit;

/// The first `edges` edges of the build `C`.
fn run<C: BlinkyConfig + 'static>(edges: u64) -> Vec<Cycle> {
    let (drive, led) = signal::<Bit, DefaultClock>();
    let mut blinky = Blinky::<C>::default();
    let count = blinky.count;
    assert_eq!(count.get().raw(), 0, "the count starts at nought");
    let mut sim = Running::new(blinky.run((), drive));
    let mut cycles = Vec::new();
    for _ in 0..edges {
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![],
            reset: false,
            state: vec![("count", count.get().raw())],
            words: vec![],
            outputs: vec![("led", u128::from(led.get().to_bool()))],
        });
    }
    stop();
    cycles
}

/// The LED's edges from one level to the other in a run, and the edges
/// that put the count back to nought.
fn turns(cycles: &[Cycle]) -> (usize, usize) {
    let led = cycles.windows(2);
    let led = led.filter(|w| w[0].outputs[0].1 != w[1].outputs[0].1);
    let wraps = cycles.iter().filter(|c| c.state[0].1 == 0);
    (led.count(), wraps.count())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let init = [("count", 0)];
    if args.iter().any(|a| a == "--sim") {
        let cycles = run::<Sim>(5 * Sim::HALF);
        assert_eq!(turns(&cycles), (4, 2), "the LED's turns and the wraps");
        let net = Blinky::<Sim>::lowered("blinky_sim");
        let model = lean(&net);
        // What the example lowers for its VHDL, as `blinky`.
        let mut again = for_vhdl();
        again.name = net.name.clone();
        assert!(lean(&again) == model, "`blinky` has another model");
        print!("{model}{}", lean_replay(&net, &init, &[], &cycles));
    } else if args.iter().any(|a| a == "--board") {
        let cycles = run::<Board>(4);
        assert_eq!(turns(&cycles), (0, 0), "the start of the first period");
        let net = Blinky::<Board>::lowered("blinky_board");
        print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
    } else {
        panic!("expected --sim or --board");
    }
}
