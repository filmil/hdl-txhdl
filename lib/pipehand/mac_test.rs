// SPDX-License-Identifier: Apache-2.0
//! The pipeline written by hand, held to the function it stands for, in
//! the run and as its netlist under Verilator.
use mac_verilog::Mac as Netlist;
use pipehand::{Mac, MacIn};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use txhdl::comp::{chan, set_reset, DefaultClock, Running, Unit};
use txhdl::types::{Value, U};

type Process<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// The two ends outside a pipeline: offer a call if there is room for it,
/// and take a result if there is one.
struct Ends {
    offer: Box<dyn Fn(MacIn) -> bool>,
    take: Box<dyn Fn() -> Option<u64>>,
}

/// What the outside does in a clock: offer a call, take a result, reset.
#[derive(Clone, Copy)]
struct Clocked {
    offer: bool,
    room: bool,
    reset: bool,
}

/// Random numbers, the same in every run.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The function itself.
fn mac(call: MacIn) -> u64 {
    let (a, b) = (call.a.raw() as u64, call.b.raw() as u64);
    (a * b).wrapping_add(call.c.raw() as u64)
}

/// Run a pipeline through a plan, hold each result to the function's, in
/// the order of the calls, and give the clock each came in and its value. A
/// reset forgets the calls before it, so a result of one of them is wrong.
/// After the plan the output is open and no call comes, until every call has
/// had its result.
fn play(unit: Process<'_>, ends: &Ends, plan: &[Clocked]) -> Vec<(usize, u64)> {
    let mut sim = Running::new(unit);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut want: VecDeque<u64> = VecDeque::new();
    let mut came = Vec::new();
    let drain = Clocked {
        offer: false,
        room: true,
        reset: false,
    };
    for (t, now) in plan.iter().chain(&[drain; 24]).enumerate() {
        set_reset(now.reset);
        if now.reset {
            want.clear();
        } else {
            if now.room {
                if let Some(got) = (ends.take)() {
                    let due = want.pop_front().expect("a result of no call");
                    assert_eq!(got, due, "at clock {t}");
                    came.push((t, got));
                }
            }
            if now.offer {
                let call = MacIn {
                    a: U::from(rng.next() as u32),
                    b: U::from(rng.next() as u32),
                    c: U::from(rng.next()),
                };
                if (ends.offer)(call) {
                    want.push_back(mac(call));
                }
            }
        }
        sim.cycle();
    }
    set_reset(false);
    assert!(want.is_empty(), "{} calls without a result", want.len());
    came
}

/// The Rust run, of so many lines.
fn run<const LINES: usize>(plan: &[Clocked]) -> Vec<(usize, u64)> {
    let mut unit = Mac::<LINES>::default();
    let (tx, inp) = chan::<MacIn, DefaultClock>();
    let (out, rx) = chan::<U<64>, DefaultClock>();
    let ends = Ends {
        offer: Box::new(move |call| {
            let room = tx.ready().to_bool();
            if room {
                tx.send(call);
            }
            room
        }),
        take: Box::new(move || rx.recv().map(|v| v.raw() as u64)),
    };
    play(Box::pin(unit.run(inp, out)), &ends, plan)
}

/// The netlist, of four lines, whose input holds a call as its bits.
fn netlist(plan: &[Clocked]) -> Vec<(usize, u64)> {
    let mut unit = Netlist::default();
    let (tx, inp) = chan::<U<128>, DefaultClock>();
    let (out, rx) = chan::<U<64>, DefaultClock>();
    let ends = Ends {
        offer: Box::new(move |call| {
            let room = tx.ready().to_bool();
            if room {
                let bits = u128::from_str_radix(&call.vcd(), 2);
                tx.send(U::<128>::from(bits.expect("bits")));
            }
            room
        }),
        take: Box::new(move || rx.recv().map(|v| v.raw() as u64)),
    };
    play(Box::pin(unit.run(inp, out)), &ends, plan)
}

const GO: Clocked = Clocked {
    offer: true,
    room: true,
    reset: false,
};

/// Random offers and random room: each result is the function's, in order,
/// and the netlist gives it in the same clock as the run.
#[test]
fn each_result_is_the_functions_and_in_order() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for (offers, rooms) in [(4, 4), (2, 4), (4, 2), (3, 3), (1, 3)] {
        let plan: Vec<Clocked> = (0..500)
            .map(|_| {
                let x = rng.next() >> 20;
                Clocked {
                    offer: x % 4 < offers,
                    room: (x >> 8) % 4 < rooms,
                    reset: false,
                }
            })
            .collect();
        let (a, b) = (run::<4>(&plan), netlist(&plan));
        assert!(a.len() > 80, "{} results", a.len());
        assert_eq!(a, b, "the run and the netlist");
        run::<3>(&plan);
        run::<2>(&plan);
        run::<1>(&plan);
    }
}

/// How many results come in a hundred clocks, once the first is through.
fn in_a_hundred(came: &[(usize, u64)]) -> usize {
    came.iter().filter(|(t, _)| (50..150).contains(t)).count()
}

/// Four lines take a call at every clock, and three in three out of four.
#[test]
fn four_lines_take_a_call_at_every_clock() {
    let plan = [GO; 160];
    assert_eq!(in_a_hundred(&run::<4>(&plan)), 100);
    assert_eq!(in_a_hundred(&netlist(&plan)), 100);
    assert_eq!(in_a_hundred(&run::<3>(&plan)), 75);
}

/// The output is shut for far longer than there are lines. The calls stop,
/// and then every result comes, in order, with a call at every clock again.
#[test]
fn a_shut_output_loses_nothing() {
    let mut plan = [GO; 300];
    for now in &mut plan[60..100] {
        now.room = false;
    }
    let (a, b) = (run::<4>(&plan), netlist(&plan));
    assert_eq!(a, b, "the run and the netlist");
    assert!(!a.iter().any(|(t, _)| (60..100).contains(t)));
    let after = a.iter().filter(|(t, _)| (150..250).contains(t)).count();
    assert_eq!(after, 100, "it runs on at full speed");
}

/// A reset with calls on their way: nothing of them comes out after it. It
/// comes in every clock from the first call on, so at every stage, with the
/// output open and with the output shut.
#[test]
fn a_reset_forgets_the_calls_on_their_way() {
    for room in [true, false] {
        for at in 1..14 {
            let mut plan = [GO; 60];
            for (t, now) in plan.iter_mut().enumerate() {
                now.room = room || t > at;
                now.reset = t == at;
            }
            let (a, b) = (run::<4>(&plan), netlist(&plan));
            assert_eq!(a, b, "the run and the netlist, a reset at {at}");
            let after = a.iter().filter(|(t, _)| *t > at).count();
            assert!(after > 30, "{after} results after a reset at {at}");
        }
    }
}

/// Every net that the net `from` of a module depends on in the same clock.
fn depends(verilog: &str, from: &str) -> Vec<String> {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric() && c != '_')
            .map(String::from)
            .collect()
    };
    let mut seen = vec![from.to_string()];
    let mut next = 0;
    while next < seen.len() {
        let head = format!("assign {} = ", seen[next]);
        let lines = verilog.lines().map(str::trim);
        for line in lines.filter_map(|l| l.strip_prefix(&head)) {
            for w in words(line) {
                if !seen.contains(&w) {
                    seen.push(w);
                }
            }
        }
        next += 1;
    }
    seen
}

/// Whether a call is taken does not depend on the output's room in the same
/// clock, so a row of pipelines makes no long path.
#[test]
fn a_call_is_taken_whatever_the_output_does() {
    let v = Mac::<4>::lowered("mac").verilog();
    let has = |from: &str, to: &str| depends(&v, from).iter().any(|w| w == to);
    assert!(has("inp_ready", "wait0_busy"), "{v}");
    assert!(!has("inp_ready", "out_ready"), "{v}");
    // The search does find the room where it matters.
    assert!(has("out_valid", "out_ready"), "{v}");
}
