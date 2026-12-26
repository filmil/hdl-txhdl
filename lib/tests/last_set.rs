// SPDX-License-Identifier: Apache-2.0
//! An output set more than once in a turn has the last value, in the
//! netlist as in the run (issue 2180): between two waits, before an `if`
//! that waits and under it or after it, before a loop that waits and after
//! it, where the loop has no turns, and in a body of one wait, where an
//! unrolled `for` may set it in each turn. The netlist is evaluated edge by
//! edge beside the Rust run, in each state with each value of the inputs.
use std::collections::{HashMap, HashSet};
use txhdl::comp::trace::stop;
use txhdl::comp::{
    signal, Clock, DefaultClock, In, Out, Reg, Regs, Running, Unit,
};
use txhdl::netlist::{Expr, Lowered, Stmt, Target};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// `twice` is set twice between two waits, `under` again under an `if` that
/// waits, `tail` again after one, and `mixed` in each of these places.
#[derive(Trace, Default)]
pub struct Several {
    pub r: Reg<U<2>>,
}

#[lower]
impl Unit for Several {
    async fn run(
        &mut self,
        (d, e, b, c): (In<U<2>>, In<U<2>>, In<Bit>, In<Bit>),
        (twice, under, tail, mixed): (
            Out<U<2>>,
            Out<U<2>>,
            Out<U<2>>,
            Out<U<2>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            twice.set(d.get());
            under.set(d.get());
            tail.set(d.get());
            mixed.set(d.get());
            twice.set(e.get());
            if c.get() == Bit::One {
                under.set(e.get());
                mixed.set(e.get());
                DefaultClock::rising().await;
                mixed.set(d.get() + 1);
            } else if b.get() == Bit::One {
                mixed.set(d.get() + 2);
                self.r.set(self.r.get() + 1);
                self.r.set(e.get());
            }
            tail.set(e.get());
            if b.get() == Bit::One {
                mixed.set(e.get() + 1);
                DefaultClock::rising().await;
                self.r.set(d.get());
            }
            DefaultClock::rising().await;
            twice.set(self.r.get());
        }
    }
}

/// The same in a body of one wait: `twice` set twice, `each` once a turn of
/// a loop, and one output of an array set again after the loop that sets
/// them all.
#[derive(Trace, Default)]
pub struct One {
    pub r: Reg<U<2>>,
}

// `for i in 0..3` with `outs[i]`: the lowering takes a range, no iterator.
#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for One {
    async fn run(
        &mut self,
        (d, e): (In<U<2>>, In<U<2>>),
        (twice, each, outs): (Out<U<2>>, Out<U<2>>, [Out<U<2>>; 3]),
    ) {
        loop {
            DefaultClock::rising().await;
            twice.set(d.get());
            for i in 0..3 {
                each.set(d.get() + i);
                outs[i].set(d.get() + i);
            }
            self.r.set(d.get());
            outs[1].set(e.get());
            twice.set(e.get());
            self.r.set(e.get());
        }
    }
}

/// A loop that waits, with as many turns as a register says. `around` is
/// set before it and after it, which is one turn where the loop has none.
/// `round` is set before the wait of its body and after it: going round,
/// the set after the wait comes first, and the one before it last. `ends`
/// is the same where the body ends in two states, and `steady` is set in
/// every state, each time twice.
#[derive(Trace, Default)]
pub struct Around {
    pub n: Reg<U<2>>,
}

#[lower]
impl Unit for Around {
    async fn run(
        &mut self,
        (d, e, c): (In<U<2>>, In<U<2>>, In<Bit>),
        (around, round, ends, steady): (
            Out<U<2>>,
            Out<U<2>>,
            Out<U<2>>,
            Out<U<2>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            around.set(d.get());
            steady.set(d.get());
            for i in 0..self.n.get().raw() as usize {
                round.set(d.get() + i);
                ends.set(d.get() + 1);
                steady.set(e.get());
                DefaultClock::rising().await;
                round.set(e.get());
                ends.set(e.get());
                steady.set(d.get() + 2);
                if c.get() == Bit::One {
                    ends.set(d.get() + 2);
                    DefaultClock::rising().await;
                    steady.set(d.get() + 3);
                }
                ends.set(e.get() + 3);
                steady.set(e.get() + 1);
            }
            around.set(e.get());
            steady.set(e.get() + 2);
            DefaultClock::rising().await;
            steady.set(e.get());
            steady.set(d.get());
            self.n.set(d.get());
        }
    }
}

/// A set that a later one replaces is checked all the same: this one reads
/// an array past its end.
#[derive(Trace, Default)]
pub struct Past {
    pub r: Regs<U<2>, 2>,
}

#[lower]
impl Unit for Past {
    async fn run(&mut self, d: In<U<2>>, q: Out<U<2>>) {
        loop {
            DefaultClock::rising().await;
            q.set(self.r[2].get());
            q.set(d.get());
        }
    }
}

/// A netlist and what its inputs and registers hold, with their widths.
struct Net {
    l: Lowered,
    now: HashMap<String, (u128, usize)>,
}

fn cut(v: u128, w: usize) -> u128 {
    if w == 0 {
        v
    } else {
        v & ((1 << w) - 1)
    }
}

impl Net {
    fn new(l: Lowered) -> Net {
        let now = l
            .fields
            .iter()
            .map(|(f, _, w, _)| (f.to_string(), (0, *w)))
            .collect();
        Net { l, now }
    }
    fn eval(&self, e: &Expr) -> (u128, usize) {
        match e {
            Expr::Name(n) => match self.now.get(n) {
                Some(v) => *v,
                None => {
                    let wire = self.l.wires.iter().find(|(w, _)| w == n);
                    let (_, e) = wire.unwrap_or_else(|| panic!("no `{n}`"));
                    self.eval(e)
                }
            },
            Expr::Num(k) => (*k, 0),
            Expr::Bits(w, b) => (u128::from_str_radix(b, 2).unwrap(), *w),
            Expr::Bin(op, a, b) => {
                let ((a, wa), (b, wb)) = (self.eval(a), self.eval(b));
                let w = wa.max(wb);
                let one = |t: bool| (u128::from(t), 1);
                match *op {
                    "+" => (cut(a + b, w), w),
                    "-" => (cut(a.wrapping_sub(b), w), w),
                    "==" => one(a == b),
                    "!=" => one(a != b),
                    "<" => one(a < b),
                    "&&" => one(a != 0 && b != 0),
                    "||" => one(a != 0 || b != 0),
                    op => panic!("`{op}` is not read here"),
                }
            }
            Expr::Not(a) => {
                let (a, w) = self.eval(a);
                (cut(!a, w), w)
            }
            Expr::Cond(c, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                let v = if self.eval(c).0 != 0 { a.0 } else { b.0 };
                (v, a.1.max(b.1))
            }
            e => panic!("{e:?} is not read here"),
        }
    }
    /// What the statements drive, each `if` by its first arm that holds.
    fn run(&self, body: &[Stmt], next: &mut HashMap<String, u128>) {
        for st in body {
            match st {
                Stmt::Drive(Target::Name(n), e) => {
                    next.insert(n.clone(), self.eval(e).0);
                }
                Stmt::If(arms, els) => {
                    let arm = arms.iter().find(|(c, _)| self.eval(c).0 != 0);
                    self.run(arm.map_or(els, |(_, b)| b), next);
                }
                _ => panic!("a statement that is not read here"),
            }
        }
    }
    /// One edge: what each net is driven to, kept where it is a register.
    fn edge(&mut self) -> HashMap<String, u128> {
        let mut next = HashMap::new();
        for p in &self.l.procs {
            self.run(&p.body, &mut next);
        }
        for (f, ..) in &self.l.fields {
            if let Some(v) = next.get(*f) {
                self.now.get_mut(*f).unwrap().0 = *v;
            }
        }
        next
    }
    /// Each output has one driver, in both languages.
    fn one_driver(&self, outs: &[&str]) {
        let (v, h) = (self.l.verilog(), self.l.vhdl());
        for q in outs {
            // A word that a language reserves has another name there.
            let port = format!("] {q}\n");
            let found = v.contains(&port) || v.contains(&format!("] {q},"));
            assert!(found, "`{q}` is no port of the netlist: rename it");
        }
        for q in outs {
            let n = v.matches(&format!("assign {q} = ")).count();
            assert_eq!(n, 1, "the drivers of `{q}` in\n{v}");
            let n = h.matches(&format!("  {q} <= ")).count();
            assert_eq!(n, 1, "the drivers of `{q}` in\n{h}");
        }
    }
}

/// Pseudorandom bits, the same in each run.
fn random(x: &mut u32) -> u32 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    *x >> 8
}

#[test]
fn the_last_set_in_a_turn_wins_among_several_waits() {
    let (d_out, d_in) = signal::<U<2>, DefaultClock>();
    let (e_out, e_in) = signal::<U<2>, DefaultClock>();
    let (b_out, b_in) = signal::<Bit, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (twice_out, twice) = signal::<U<2>, DefaultClock>();
    let (under_out, under) = signal::<U<2>, DefaultClock>();
    let (tail_out, tail) = signal::<U<2>, DefaultClock>();
    let (mixed_out, mixed) = signal::<U<2>, DefaultClock>();
    let mut unit = Several::default();
    let r = unit.r;
    let mut sim = Running::new(unit.run(
        (d_in, e_in, b_in, c_in),
        (twice_out, under_out, tail_out, mixed_out),
    ));
    let mut net = Net::new(Several::lowered("several"));
    let names = ["twice", "under", "tail", "mixed"];
    net.one_driver(&names);
    let (mut x, mut seen) = (1, HashSet::new());
    for edge in 0..8192 {
        let i = random(&mut x) & 63;
        let (d, e, b, c) = (i & 3, (i >> 2) & 3, (i >> 4) & 1, i >> 5);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        b_out.set(Bit::from(b == 1));
        c_out.set(Bit::from(c == 1));
        for (n, v, w) in [("d", d, 2), ("e", e, 2), ("b", b, 1), ("c", c, 1)] {
            net.now.insert(n.into(), (u128::from(v), w));
        }
        let state = net.now["at_wait"].0;
        seen.insert((state, i));
        sim.cycle();
        let next = net.edge();
        for (n, q) in names.iter().zip([&twice, &under, &tail, &mixed]) {
            assert_eq!(
                next[*n],
                q.get().raw(),
                "`{n}` at edge {edge}, state {state}, d = {d}, e = {e}, \
                 b = {b}, c = {c} in\n{}",
                net.l.verilog()
            );
        }
        assert_eq!(net.now["r"].0, r.get().raw(), "`r` at edge {edge}");
    }
    stop();
    assert_eq!(seen.len(), 4 * 64, "each state with each input");
}

#[test]
fn the_last_set_in_a_turn_wins_after_one_wait() {
    let (d_out, d_in) = signal::<U<2>, DefaultClock>();
    let (e_out, e_in) = signal::<U<2>, DefaultClock>();
    let (twice_out, twice) = signal::<U<2>, DefaultClock>();
    let (each_out, each) = signal::<U<2>, DefaultClock>();
    let [a, b, c] = [0; 3].map(|_| signal::<U<2>, DefaultClock>());
    let mut unit = One::default();
    let r = unit.r;
    let outs = (twice_out, each_out, [a.0, b.0, c.0]);
    let mut sim = Running::new(unit.run((d_in, e_in), outs));
    let mut net = Net::new(One::lowered("one"));
    let names = ["twice", "each", "outs_0", "outs_1", "outs_2"];
    net.one_driver(&names);
    for i in 0..16u32 {
        let (d, e) = (i & 3, i >> 2);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        net.now.insert("d".into(), (u128::from(d), 2));
        net.now.insert("e".into(), (u128::from(e), 2));
        sim.cycle();
        let next = net.edge();
        for (n, q) in names.iter().zip([&twice, &each, &a.1, &b.1, &c.1]) {
            assert_eq!(next[*n], q.get().raw(), "`{n}` at d = {d}, e = {e}");
        }
        assert_eq!(net.now["r"].0, r.get().raw());
    }
    stop();
}

#[test]
fn the_last_set_in_a_turn_wins_around_a_loop_that_waits() {
    let (d_out, d_in) = signal::<U<2>, DefaultClock>();
    let (e_out, e_in) = signal::<U<2>, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (around_out, around) = signal::<U<2>, DefaultClock>();
    let (round_out, round) = signal::<U<2>, DefaultClock>();
    let (ends_out, ends) = signal::<U<2>, DefaultClock>();
    let (steady_out, steady) = signal::<U<2>, DefaultClock>();
    let mut unit = Around::default();
    let turns = unit.n;
    let mut sim = Running::new(unit.run(
        (d_in, e_in, c_in),
        (around_out, round_out, ends_out, steady_out),
    ));
    let mut net = Net::new(Around::lowered("around"));
    let names = ["around", "round", "ends", "steady"];
    net.one_driver(&names);
    let (mut x, mut seen) = (1, HashSet::new());
    for edge in 0..32768 {
        let i = random(&mut x) & 31;
        let (d, e, c) = (i & 3, (i >> 2) & 3, i >> 4);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        for (n, v, w) in [("d", d, 2), ("e", e, 2), ("c", c, 1)] {
            net.now.insert(n.into(), (u128::from(v), w));
        }
        let (state, n) = (net.now["at_wait"].0, net.now["n"].0);
        let turn = net.now["for0"].0;
        // The turn is read inside the loop alone, in its two states.
        let inner = state == 1 || state == 2;
        seen.insert((state, n, if inner { turn } else { 0 }, i));
        sim.cycle();
        let next = net.edge();
        for (o, q) in names.iter().zip([&around, &round, &ends, &steady]) {
            assert_eq!(
                next[*o],
                q.get().raw(),
                "`{o}` with {n} turns, in turn {turn}, state {state}, edge \
                 {edge}, d = {d}, e = {e}, c = {c} in\n{}",
                net.l.verilog()
            );
        }
        assert_eq!(net.now["n"].0, turns.get().raw(), "`n` at edge {edge}");
    }
    stop();
    // The first state and the last with 0 to 3 turns, and the two of the
    // loop in each turn of 1, 2 and 3, each with each input.
    assert_eq!(seen.len(), (4 + 4 + 2 * (1 + 2 + 3)) * 32);
}

#[test]
#[should_panic(expected = "past its end")]
fn a_set_that_is_replaced_is_checked_too() {
    let _ = Past::lowered("past");
}
