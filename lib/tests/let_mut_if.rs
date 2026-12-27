// SPDX-License-Identifier: Apache-2.0
//! A `let mut` assigned under an `if` (issue 2167). The lowering made the
//! assignment whether the condition held or not, so `if c { a = d; }` was
//! `a = d`. Here the netlist is evaluated, for every value of the inputs,
//! and each register's next value is what the Rust run gives it. So is
//! what a `send` under an `if` sends, which was the variable's last value
//! and not the one it had there (issue 2170).
use std::collections::{HashMap, VecDeque};
use txhdl::comp::trace::stop;
use txhdl::comp::{
    chan, signal, until, Clock, DefaultClock, In, Out, Reg, Running, Tx, Unit,
};
use txhdl::netlist::{Expr, Lowered, Stmt, Target};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// A register for each way an assignment may stand under a condition.
#[derive(Trace, Default)]
pub struct Paths {
    pub alone: Reg<U<4>>,
    pub other: Reg<U<4>>,
    pub chain: Reg<U<4>>,
    pub nested: Reg<U<4>>,
    pub count: Reg<U<4>>,
    pub on_self: Reg<U<4>>,
    pub beside: Reg<U<4>>,
    pub early: Reg<U<4>>,
    pub middle: Reg<U<4>>,
    pub last: Reg<U<4>>,
    pub in_arm: Reg<U<4>>,
    pub past_arm: Reg<U<4>>,
    pub inner: Reg<U<4>>,
    pub outer: Reg<U<4>>,
    pub flag: Reg<Bit>,
}

// `a = a + ..`: the lowering takes no `+=`.
#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Paths {
    async fn run(
        &mut self,
        (d, e, c, s): (In<U<4>>, In<U<4>>, In<Bit>, In<U<2>>),
        q: Out<U<4>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let y = e.get();
            let z = c.get();
            let n = s.get();
            let mut a = U::<4>::from(1u8);
            if z == Bit::One {
                a = x;
            }
            self.alone.set(a);
            let mut b = x;
            if z == Bit::One {
                b = b + 1;
            } else {
                b = b + 2;
            }
            self.other.set(b);
            // The last arm of the chain is not there: `n` of three.
            let mut g = y;
            if n == U::<2>::from(0u8) {
                g = x;
            } else if n == U::<2>::from(1u8) {
                g = g + x;
            } else if n == U::<2>::from(2u8) {
                g = U::<4>::from(9u8);
            }
            self.chain.set(g);
            let mut h = y;
            if z == Bit::One {
                h = x;
                if n.bit(0) == Bit::One {
                    h = h + y;
                } else {
                    h = h + 3;
                }
                h = h + 1;
            }
            self.nested.set(h);
            // How many bits of `x` are set.
            let mut k = U::<4>::from(0u8);
            for i in 0..4 {
                if x.bit(i) == Bit::One {
                    k = k + 1;
                }
            }
            self.count.set(k);
            // Each condition reads what the arms assign, so it is to be
            // the value from before them.
            let mut m = x;
            let mut o = y;
            if m == U::<4>::from(0u8) {
                m = U::<4>::from(1u8);
                o = m + 4;
            } else if m == U::<4>::from(1u8) {
                m = m + y;
                o = o + 1;
            } else {
                o = m;
            }
            self.on_self.set(m);
            self.beside.set(o);
            // Read before the assignment, after it, and after the next.
            let mut p = x;
            let first = p;
            if z == Bit::One {
                p = y;
            }
            let then = p;
            p = p + 1;
            self.early.set(first);
            self.middle.set(then);
            self.last.set(p);
            // Driven inside the arm, between two assignments.
            let mut t = y;
            if z == Bit::One {
                t = x + 1;
                self.in_arm.set(t);
                t = t + 1;
            }
            self.past_arm.set(t);
            // A variable of the arm's own, with the name of the one
            // outside, which stays as it was.
            let mut v = x;
            if n.bit(0) == Bit::One {
                v = v + 1;
            }
            if z == Bit::One {
                let mut v = y;
                v = v + 1;
                if n.bit(1) == Bit::One {
                    v = v + 1;
                }
                self.inner.set(v);
            }
            self.outer.set(v);
            let mut w = Bit::Zero;
            if x < y {
                w = z;
            }
            self.flag.set(w);
            q.set(self.alone.get());
        }
    }
}

/// A netlist read as it stands: the value of an expression, and its
/// width, nought for a bare number.
struct Net {
    l: Lowered,
    now: HashMap<String, (u128, usize)>,
}

fn cut(v: u128, w: usize) -> u128 {
    if w == 0 || w >= 128 {
        v
    } else {
        v & ((1 << w) - 1)
    }
}

impl Net {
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
                    "+" => (cut(a.wrapping_add(b), w), w),
                    "&" => (a & b, w),
                    "|" => (a | b, w),
                    "==" => one(a == b),
                    "!=" => one(a != b),
                    "<" => one(a < b),
                    ">" => one(a > b),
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
            Expr::Index(a, i) => ((self.eval(a).0 >> self.eval(i).0) & 1, 1),
            e => panic!("{e:?} is not read here"),
        }
    }

    /// What the statements drive, by the first arm that holds.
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
                // What a wait asks for beside its edge, which holds here.
                Stmt::Guard(c) => assert_ne!(self.eval(c).0, 0),
                _ => panic!("a statement that is not read here"),
            }
        }
    }
}

const REGS: [&str; 15] = [
    "alone", "other", "chain", "nested", "count", "on_self", "beside", "early",
    "middle", "last", "in_arm", "past_arm", "inner", "outer", "flag",
];

/// The registers after an edge, by the Rust run.
fn rust(d: u8, e: u8, c: u8, s: u8) -> [u128; 15] {
    let (d_out, d_in) = signal::<U<4>, DefaultClock>();
    let (e_out, e_in) = signal::<U<4>, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (s_out, s_in) = signal::<U<2>, DefaultClock>();
    let (q_out, _q) = signal::<U<4>, DefaultClock>();
    let mut u = Paths::default();
    let regs = [
        u.alone, u.other, u.chain, u.nested, u.count, u.on_self, u.beside,
        u.early, u.middle, u.last, u.in_arm, u.past_arm, u.inner, u.outer,
    ];
    let flag = u.flag;
    let mut sim = Running::new(u.run((d_in, e_in, c_in, s_in), q_out));
    d_out.set(U::from(d));
    e_out.set(U::from(e));
    c_out.set(Bit::from(c == 1));
    s_out.set(U::from(s));
    sim.cycle();
    stop();
    let mut all = [0; 15];
    all[..14].copy_from_slice(&regs.map(|r| r.get().raw()));
    all[14] = u128::from(flag.get().to_bool());
    all
}

/// The netlist's registers after an edge from nought, for every value of
/// the inputs, against `rust`'s.
fn held<const N: usize>(
    l: Lowered,
    regs: [&str; N],
    bits: &[&str],
    rust: fn(u8, u8, u8, u8) -> [u128; N],
) {
    let mut net = Net {
        l,
        now: HashMap::new(),
    };
    for i in 0..1u32 << 11 {
        let at = |lo: u32, w: u32| ((i >> lo) & ((1 << w) - 1)) as u8;
        let (d, e, c, s) = (at(0, 4), at(4, 4), at(8, 1), at(9, 2));
        for r in regs {
            let w = if bits.contains(&r) { 1 } else { 4 };
            net.now.insert(r.into(), (0, w));
        }
        for (n, v, w) in [("d", d, 4), ("e", e, 4), ("c", c, 1), ("s", s, 2)] {
            net.now.insert(n.into(), (u128::from(v), w));
        }
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        let want = rust(d, e, c, s);
        for (r, want) in regs.iter().zip(want) {
            // One that no arm drives keeps its nought.
            let got = next.get(*r).copied().unwrap_or(0);
            assert_eq!(
                got,
                want,
                "`{r}` at d = {d}, e = {e}, c = {c}, s = {s} in\n{}",
                net.l.verilog()
            );
        }
    }
}

#[test]
fn each_register_is_as_the_rust_run_has_it() {
    held(Paths::lowered("paths"), REGS, &["flag"], rust);
}

/// Where a condition reads what an arm under it assigns, and drives; an
/// `if` inside an `else` and inside an `else if`; a condition that reads
/// what only an inner `if` assigns; an assignment before the variable is
/// shadowed; and a register with the name `send`, which sends nothing.
#[derive(Trace, Default)]
pub struct Deeper {
    pub first: Reg<U<4>>,
    pub second: Reg<U<4>>,
    pub third: Reg<U<4>>,
    pub in_else: Reg<U<4>>,
    pub in_elif: Reg<U<4>>,
    pub by_inner: Reg<U<4>>,
    pub beside: Reg<U<4>>,
    pub shade: Reg<U<4>>,
    pub past: Reg<U<4>>,
    pub send: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Deeper {
    async fn run(
        &mut self,
        (d, e, c, s): (In<U<4>>, In<U<4>>, In<Bit>, In<U<2>>),
        q: Out<U<4>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let y = e.get();
            let z = c.get();
            let n = s.get();
            let mut m = x;
            if m == U::<4>::from(0u8) {
                m = U::<4>::from(1u8);
                self.first.set(m);
            } else if m == U::<4>::from(1u8) {
                m = m + y;
                self.second.set(m);
            } else {
                self.third.set(m);
            }
            let mut h = y;
            if z == Bit::One {
                h = h + 1;
            } else {
                if n.bit(0) == Bit::One {
                    h = x;
                } else {
                    h = h + 2;
                }
                h = h + 1;
            }
            self.in_else.set(h);
            let mut g = y;
            if n == U::<2>::from(0u8) {
                g = x;
            } else if z == Bit::One {
                if n.bit(1) == Bit::One {
                    g = g + 3;
                }
                g = g + 1;
            } else {
                g = U::<4>::from(7u8);
            }
            self.in_elif.set(g);
            let mut k = x;
            let mut o = y;
            if k == U::<4>::from(0u8) {
                if z == Bit::One {
                    k = U::<4>::from(1u8);
                }
                o = k + 1;
            } else if k == U::<4>::from(1u8) {
                o = k + 7;
            }
            self.by_inner.set(k);
            self.beside.set(o);
            let mut v = x;
            if z == Bit::One {
                v = v + 1;
                let mut v = y;
                v = v + 1;
                self.shade.set(v);
            }
            self.past.set(v);
            let mut a = y;
            if self.send.get() == U::<4>::from(0u8) {
                a = x;
                self.send.set(a);
            }
            q.set(a);
        }
    }
}

#[test]
fn a_condition_and_a_nesting_are_as_the_rust_run_has_them() {
    let regs = [
        "first", "second", "third", "in_else", "in_elif", "by_inner", "beside",
        "shade", "past", "send",
    ];
    held(Deeper::lowered("deeper"), regs, &[], |d, e, c, s| {
        let (d_out, d_in) = signal::<U<4>, DefaultClock>();
        let (e_out, e_in) = signal::<U<4>, DefaultClock>();
        let (c_out, c_in) = signal::<Bit, DefaultClock>();
        let (s_out, s_in) = signal::<U<2>, DefaultClock>();
        let (q_out, _q) = signal::<U<4>, DefaultClock>();
        let mut u = Deeper::default();
        let regs = [
            u.first, u.second, u.third, u.in_else, u.in_elif, u.by_inner,
            u.beside, u.shade, u.past, u.send,
        ];
        let mut sim = Running::new(u.run((d_in, e_in, c_in, s_in), q_out));
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        s_out.set(U::from(s));
        sim.cycle();
        stop();
        regs.map(|r| r.get().raw())
    });
}

/// Each condition of a chain is a value from before its first arm: the
/// second one here reads the input, and not what the first arm assigns.
#[test]
fn the_conditions_are_taken_before_the_first_arm() {
    let v = Deeper::lowered("deeper").verilog();
    for want in ["= (d == 4'b0000);", "= (d == 4'b0001);"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// A `send` under an `if` that reads a `let mut`: before an assignment,
/// between two in its arm, in an `else`, nested, of a variable of the arm's
/// own, under a condition on the variable, and one a turn of a loop that
/// carries it. Two in a loop read the loop's variable, one of them with
/// the `let mut`.
#[derive(Trace, Default)]
pub struct Sends {
    pub last: Reg<U<4>>,
}

// `for i in 0..3` with `turn[i]`: the lowering takes a range, no iterator.
#[allow(clippy::assign_op_pattern, clippy::needless_range_loop)]
#[lower]
impl Unit for Sends {
    async fn run(
        &mut self,
        (d, e, c, s): (In<U<4>>, In<U<4>>, In<Bit>, In<U<2>>),
        (early, mid, other, deep, own, on_self, turn, index, both): (
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            [Tx<U<4>>; 3],
            [Tx<U<4>>; 2],
            [Tx<U<4>>; 2],
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let y = e.get();
            let z = c.get();
            let n = s.get();
            let mut a = x;
            if z == Bit::One {
                early.send(a);
            }
            a = a + 1;
            if z == Bit::One {
                a = a + y;
                mid.send(a);
                a = a + 1;
            } else {
                a = y;
                other.send(a);
                if n.bit(0) == Bit::One {
                    a = a + 2;
                    deep.send(a);
                }
                a = a + 4;
            }
            if n.bit(1) == Bit::One {
                let mut b = y;
                b = b + 1;
                own.send(b);
                b = b + 1;
                if z == Bit::One {
                    b = x;
                }
                a = a + b;
            }
            if a == U::<4>::from(5u8) {
                on_self.send(a);
                a = U::<4>::from(0u8);
            }
            for i in 0..3 {
                if x.bit(i) == Bit::One {
                    turn[i].send(a);
                }
                a = a + 3;
            }
            for i in 0..2 {
                if y.bit(i) == Bit::One {
                    index[i].send(x + i);
                    both[i].send(a + i);
                }
                a = a + 7;
            }
            self.last.set(a);
        }
    }
}

#[test]
fn each_send_sends_what_the_variable_held_there() {
    const PORTS: [&str; 13] = [
        "early", "mid", "other", "deep", "own", "on_self", "turn_0", "turn_1",
        "turn_2", "index_0", "index_1", "both_0", "both_1",
    ];
    let mut net = Net {
        l: Sends::lowered("sends"),
        now: HashMap::new(),
    };
    for i in 0..1u32 << 11 {
        let at = |lo: u32, w: u32| ((i >> lo) & ((1 << w) - 1)) as u8;
        let (d, e, c, s) = (at(0, 4), at(4, 4), at(8, 1), at(9, 2));
        let (d_out, d_in) = signal::<U<4>, DefaultClock>();
        let (e_out, e_in) = signal::<U<4>, DefaultClock>();
        let (c_out, c_in) = signal::<Bit, DefaultClock>();
        let (s_out, s_in) = signal::<U<2>, DefaultClock>();
        let ends = PORTS.map(|_| chan::<U<4>, DefaultClock>());
        let [a, b, o, n, w, v, t0, t1, t2, i0, i1, b0, b1] = ends;
        let rx = [
            a.1, b.1, o.1, n.1, w.1, v.1, t0.1, t1.1, t2.1, i0.1, i1.1, b0.1,
            b1.1,
        ];
        let tx = (
            a.0,
            b.0,
            o.0,
            n.0,
            w.0,
            v.0,
            [t0.0, t1.0, t2.0],
            [i0.0, i1.0],
            [b0.0, b1.0],
        );
        let mut unit = Sends::default();
        let last = unit.last;
        let mut sim = Running::new(unit.run((d_in, e_in, c_in, s_in), tx));
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        s_out.set(U::from(s));
        sim.cycle();
        let got = rx.map(|r| r.recv().map(|v| v.raw()));
        stop();
        net.now.insert("last".into(), (0, 4));
        for (n, v, w) in [("d", d, 4), ("e", e, 4), ("c", c, 1), ("s", s, 2)] {
            net.now.insert(n.into(), (u128::from(v), w));
        }
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        for (p, got) in PORTS.iter().zip(got) {
            let valid = next[&format!("{p}_valid")] != 0;
            let sent = valid.then(|| next[&format!("{p}_data")]);
            assert_eq!(
                sent,
                got,
                "`{p}` at d = {d}, e = {e}, c = {c}, s = {s} in\n{}",
                net.l.verilog()
            );
        }
        assert_eq!(next["last"], last.get().raw());
    }
}

/// Sends that are under no `if`, in a body whose wait asks for the room:
/// their drives are written in their place. One stands between two
/// assignments, and one in each turn of a loop.
#[derive(Trace, Default)]
pub struct Plain {
    pub last: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern, clippy::needless_range_loop)]
#[lower]
impl Unit for Plain {
    async fn run(
        &mut self,
        d: In<U<4>>,
        (top, each): (Tx<U<4>>, [Tx<U<4>>; 2]),
    ) {
        loop {
            until(DefaultClock::rising, || top.ready().to_bool()).await;
            let mut a = d.get();
            a = a + 1;
            top.send(a);
            a = a + 2;
            for i in 0..2 {
                each[i].send(a);
                a = a + 5;
            }
            self.last.set(a);
        }
    }
}

#[test]
fn a_send_under_no_if_sends_what_the_variable_held_there() {
    let mut net = Net {
        l: Plain::lowered("plain"),
        now: HashMap::new(),
    };
    for d in 0..16u8 {
        let (d_out, d_in) = signal::<U<4>, DefaultClock>();
        let [t, a, b] = [0; 3].map(|_| chan::<U<4>, DefaultClock>());
        let mut unit = Plain::default();
        let last = unit.last;
        let mut sim = Running::new(unit.run(d_in, (t.0, [a.0, b.0])));
        d_out.set(U::from(d));
        sim.cycle();
        let got = [t.1, a.1, b.1].map(|r| r.recv().map(|v| v.raw()));
        stop();
        net.now.insert("d".into(), (u128::from(d), 4));
        net.now.insert("last".into(), (0, 4));
        for p in ["top", "each_0", "each_1"] {
            net.now.insert(format!("{p}_ready"), (1, 1));
        }
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        for (p, got) in ["top", "each_0", "each_1"].iter().zip(got) {
            assert_eq!(next[&format!("{p}_valid")], 1, "`{p}` at d = {d}");
            assert_eq!(Some(next[&format!("{p}_data")]), got, "`{p}` at {d}");
        }
        assert_eq!(next["last"], last.get().raw());
    }
}

/// More places for a `send` under an `if`: only its condition reads the
/// `let mut`, which changes after the `if`; a plain `let` of its arm is
/// sent, with and without the `let mut` in it; an inner arm assigns and
/// sends another value; an arm of an `else if` chain sends after an earlier
/// one that assigns; and the arm in a loop assigns after its `send`.
#[derive(Trace, Default)]
pub struct Places {
    pub last: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern, clippy::needless_range_loop)]
#[lower]
impl Unit for Places {
    async fn run(
        &mut self,
        (d, e, c, s): (In<U<4>>, In<U<4>>, In<Bit>, In<U<2>>),
        (cond, with, without, inner, later, chain, turn): (
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            Tx<U<4>>,
            [Tx<U<4>>; 3],
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let x = d.get();
            let y = e.get();
            let z = c.get();
            let n = s.get();
            let mut a = x;
            if a == U::<4>::from(5u8) {
                cond.send(y);
            }
            a = a + 1;
            if z == Bit::One {
                let b = a + 1;
                with.send(b);
                a = a + 2;
            }
            if n.bit(0) == Bit::One {
                let b = y + 1;
                without.send(b);
            }
            if z == Bit::One {
                if a == U::<4>::from(9u8) {
                    inner.send(y);
                    a = U::<4>::from(0u8);
                }
                a = a + 1;
            }
            if n.bit(1) == Bit::One {
                a = y;
            } else if a == U::<4>::from(4u8) {
                later.send(a);
                a = a + 6;
            } else if a == y {
                chain.send(x);
            }
            for i in 0..3 {
                if x.bit(i) == Bit::One {
                    turn[i].send(a);
                    a = a + 3;
                }
            }
            self.last.set(a);
        }
    }
}

#[test]
fn each_send_is_as_the_rust_run_has_it_in_more_places() {
    const PORTS: [&str; 9] = [
        "cond", "with", "without", "inner", "later", "chain", "turn_0",
        "turn_1", "turn_2",
    ];
    let mut net = Net {
        l: Places::lowered("places"),
        now: HashMap::new(),
    };
    let mut sends = [0; 9];
    for i in 0..1u32 << 11 {
        let at = |lo: u32, w: u32| ((i >> lo) & ((1 << w) - 1)) as u8;
        let (d, e, c, s) = (at(0, 4), at(4, 4), at(8, 1), at(9, 2));
        let (d_out, d_in) = signal::<U<4>, DefaultClock>();
        let (e_out, e_in) = signal::<U<4>, DefaultClock>();
        let (c_out, c_in) = signal::<Bit, DefaultClock>();
        let (s_out, s_in) = signal::<U<2>, DefaultClock>();
        let ends = PORTS.map(|_| chan::<U<4>, DefaultClock>());
        let [q, w, o, n, l, h, t0, t1, t2] = ends;
        let rx = [q.1, w.1, o.1, n.1, l.1, h.1, t0.1, t1.1, t2.1];
        let tx = (q.0, w.0, o.0, n.0, l.0, h.0, [t0.0, t1.0, t2.0]);
        let mut unit = Places::default();
        let last = unit.last;
        let mut sim = Running::new(unit.run((d_in, e_in, c_in, s_in), tx));
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        s_out.set(U::from(s));
        sim.cycle();
        let got = rx.map(|r| r.recv().map(|v| v.raw()));
        stop();
        net.now.insert("last".into(), (0, 4));
        for (n, v, w) in [("d", d, 4), ("e", e, 4), ("c", c, 1), ("s", s, 2)] {
            net.now.insert(n.into(), (u128::from(v), w));
        }
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        for (k, (p, got)) in PORTS.iter().zip(got).enumerate() {
            let valid = next[&format!("{p}_valid")] != 0;
            let sent = valid.then(|| next[&format!("{p}_data")]);
            assert_eq!(
                sent, got,
                "`{p}` at d = {d}, e = {e}, c = {c}, s = {s}"
            );
            sends[k] += u32::from(valid);
        }
        assert_eq!(next["last"], last.get().raw());
    }
    // Each channel is seen with a `send` and without one.
    for (p, n) in PORTS.iter().zip(sends) {
        assert!(n > 0 && n < 1 << 11, "`{p}` sends {n} times");
    }
}

/// A `let mut` and an unrolled `for` in a body of three waits (issue 2163):
/// a value carried round a loop into a register and into an output, in one
/// state and, by the same name, in the next; an output driven between two
/// assignments; and a state under an `if` that waits, with its own.
#[derive(Trace, Default)]
pub struct Waits {
    pub first: Reg<U<4>>,
    pub second: Reg<U<4>>,
    pub third: Reg<U<4>>,
    pub inner: Reg<U<4>>,
    pub turns: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Waits {
    async fn run(
        &mut self,
        (d, e, c): (In<U<4>>, In<U<4>>, In<Bit>),
        (q, p): (Out<U<4>>, Out<U<4>>),
    ) {
        loop {
            DefaultClock::rising().await;
            // How many bits of `d` are set.
            let mut a = U::<4>::from(0u8);
            for i in 0..4 {
                if d.get().bit(i) == Bit::One {
                    a = a + 1;
                }
            }
            self.first.set(a);
            q.set(a);
            a = a + 2;
            p.set(a);
            a = a + 1;
            self.turns.set(self.turns.get() + a);
            DefaultClock::rising().await;
            let mut a = e.get();
            if c.get() == Bit::One {
                a = a + d.get();
            }
            q.set(a);
            a = a + 5;
            self.second.set(a);
            if c.get() == Bit::One {
                let mut b = d.get();
                b = b + 3;
                self.inner.set(b);
                p.set(b);
                b = b + 1;
                q.set(b);
                DefaultClock::rising().await;
                let mut b = e.get();
                for i in 0..2 {
                    b = b + i;
                }
                self.inner.set(b);
            }
            DefaultClock::rising().await;
            let mut z = self.first.get();
            z = z + self.second.get();
            self.third.set(z);
        }
    }
}

/// The netlist run edge by edge beside the Rust run, with inputs that
/// change at each edge: every register, and what each output shows.
#[test]
fn a_body_of_several_waits_is_as_the_rust_run_has_it() {
    let regs = ["first", "second", "third", "inner", "turns"];
    for seed in 0..64u32 {
        let (d_out, d_in) = signal::<U<4>, DefaultClock>();
        let (e_out, e_in) = signal::<U<4>, DefaultClock>();
        let (c_out, c_in) = signal::<Bit, DefaultClock>();
        let (q_out, q) = signal::<U<4>, DefaultClock>();
        let (p_out, p) = signal::<U<4>, DefaultClock>();
        let mut unit = Waits::default();
        let held =
            [unit.first, unit.second, unit.third, unit.inner, unit.turns];
        let mut sim =
            Running::new(unit.run((d_in, e_in, c_in), (q_out, p_out)));
        let l = Waits::lowered("waits");
        let mut net = Net {
            now: HashMap::new(),
            l,
        };
        for (f, kind, w, _) in &net.l.fields {
            if kind.is_some() {
                net.now.insert(f.to_string(), (0, *w));
            }
        }
        let mut x = seed.wrapping_mul(0x9e37_79b9) | 1;
        for edge in 0..12 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let (d, e, c) = (x & 15, (x >> 4) & 15, (x >> 8) & 1);
            d_out.set(U::from(d));
            e_out.set(U::from(e));
            c_out.set(Bit::from(c == 1));
            net.now.insert("d".into(), (u128::from(d), 4));
            net.now.insert("e".into(), (u128::from(e), 4));
            net.now.insert("c".into(), (u128::from(c), 1));
            sim.cycle();
            let mut next = HashMap::new();
            for pr in &net.l.procs {
                net.run(&pr.body, &mut next);
            }
            let at = format!("seed {seed}, edge {edge}");
            for (r, reg) in regs.iter().zip(held) {
                let was = net.now[*r].0;
                let got = next.get(*r).copied().unwrap_or(was);
                assert_eq!(got, reg.get().raw(), "`{r}` at {at}");
            }
            assert_eq!(next["q"], q.get().raw(), "`q` at {at}");
            assert_eq!(next["p"], p.get().raw(), "`p` at {at}");
            for (n, v) in next {
                if let Some(old) = net.now.get_mut(&n) {
                    old.0 = v;
                }
            }
        }
        stop();
    }
}

/// The other places of a body that waits: `let mut`s in the statements after
/// an `if` that waits, which more states than one share; in the body of a
/// loop that waits; and sent on a channel from two states, each time before
/// an assignment.
#[derive(Trace, Default)]
pub struct Carried {
    pub arm: Reg<U<4>>,
    pub joined: Reg<U<4>>,
    pub sum: Reg<U<4>>,
    pub last: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Carried {
    async fn run(
        &mut self,
        (d, e, c): (In<U<4>>, In<U<4>>, In<Bit>),
        (q, tx): (Out<U<4>>, Tx<U<4>>),
    ) {
        loop {
            DefaultClock::rising().await;
            if c.get() == Bit::One {
                let mut b = d.get();
                b = b + 1;
                self.arm.set(b);
                b = b + 1;
                if tx.ready().to_bool() {
                    tx.send(b);
                }
                b = b + 1;
                q.set(b);
                DefaultClock::rising().await;
            }
            let mut t = e.get();
            for i in 0..3 {
                if d.get().bit(i) == Bit::One {
                    t = t + i;
                }
            }
            self.joined.set(t);
            t = t + 2;
            q.set(t);
            for _ in 0..3 {
                DefaultClock::rising().await;
                let mut k = self.sum.get();
                k = k + d.get();
                self.sum.set(k);
                k = k + 1;
                q.set(k);
            }
            DefaultClock::rising().await;
            let mut w = self.joined.get();
            w = w + self.sum.get();
            if tx.ready().to_bool() {
                tx.send(w);
            }
            w = w + 1;
            self.last.set(w);
        }
    }
}

#[test]
fn a_let_mut_in_each_place_of_a_body_that_waits() {
    let regs = ["arm", "joined", "sum", "last"];
    let (d_out, d_in) = signal::<U<4>, DefaultClock>();
    let (e_out, e_in) = signal::<U<4>, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (q_out, q) = signal::<U<4>, DefaultClock>();
    let (tx, rx) = chan::<U<4>, DefaultClock>();
    let mut unit = Carried::default();
    let held = [unit.arm, unit.joined, unit.sum, unit.last];
    let mut sim = Running::new(unit.run((d_in, e_in, c_in), (q_out, tx)));
    let mut net = Net {
        now: HashMap::new(),
        l: Carried::lowered("carried"),
    };
    for (f, _, w, _) in &net.l.fields {
        net.now.insert(f.to_string(), (0, *w));
    }
    let mut x = 1u32;
    let mut sent = [0; 2];
    // What is in the channel, which has room for two, and how often a state
    // that sends found none.
    let mut inside = VecDeque::new();
    let mut full = [0; 2];
    // A take below is made after the edge, so the next edge finds its place
    // still taken.
    let mut ready = true;
    for edge in 0..8192 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let (d, e, c) = ((x >> 8) & 15, (x >> 12) & 15, (x >> 16) & 1);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        net.now.insert("d".into(), (u128::from(d), 4));
        net.now.insert("e".into(), (u128::from(e), 4));
        net.now.insert("c".into(), (u128::from(c), 1));
        net.now.insert("tx_ready".into(), (u128::from(ready), 1));
        let state = net.now["at_wait"].0;
        sim.cycle();
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        let at = format!("edge {edge}, state {state}, d {d}, e {e}, c {c}");
        for (r, reg) in regs.iter().zip(held) {
            let got = next.get(*r).copied().unwrap_or(net.now[*r].0);
            assert_eq!(got, reg.get().raw(), "`{r}` at {at}");
        }
        assert_eq!(next["q"], q.get().raw(), "`q` at {at}");
        let valid = next["tx_valid"] != 0;
        assert!(ready || !valid, "`tx` offers with no room at {at}");
        if valid {
            inside.push_back(next["tx_data"]);
            sent[usize::from(state != 0)] += 1;
        }
        if !ready {
            full[usize::from(state != 0)] += 1;
        }
        ready = inside.len() < 2;
        // The other end takes at one edge in eight.
        if (x >> 20) & 7 == 0 {
            let got = rx.recv().map(|v| v.raw());
            assert_eq!(inside.pop_front(), got, "`tx` at {at}");
        }
        for (n, v) in next {
            if let Some(old) = net.now.get_mut(&n) {
                old.0 = v;
            }
        }
    }
    stop();
    assert!(sent.iter().all(|n| *n > 100), "sends by state: {sent:?}");
    assert!(full.iter().all(|n| *n > 100), "no room by state: {full:?}");
}

/// What the condition of an `if` that waits reads (issue 2196): a `let mut`
/// that a state inside binds again, a `let` whose wire is not of its name,
/// one bound after an `if` that waits, an outer name in an `else`, and one
/// with a port's name. Behind each `if` is a statement for both ways past it.
#[derive(Trace, Default)]
pub struct Decides {
    pub hit: Reg<U<4>>,
    pub in_state: Reg<U<4>>,
    pub past: Reg<U<4>>,
    pub first: Reg<U<4>>,
    pub again: Reg<U<4>>,
    pub deep: Reg<U<4>>,
    pub arm: Reg<U<4>>,
    pub other: Reg<U<4>>,
    pub renamed: Reg<U<4>>,
}

#[allow(clippy::assign_op_pattern)]
#[lower]
impl Unit for Decides {
    async fn run(
        &mut self,
        (d, e, c): (In<U<4>>, In<U<4>>, In<Bit>),
        q: Out<U<4>>,
    ) {
        loop {
            DefaultClock::rising().await;
            let mut a = d.get();
            a = a + 1;
            if a < e.get() {
                self.hit.set(a);
                DefaultClock::rising().await;
                let mut a = e.get();
                a = a + 2;
                self.in_state.set(a);
            }
            self.past.set(self.past.get() + d.get());
            q.set(self.past.get());
            DefaultClock::rising().await;
            let k = d.get() + 1;
            if k < 9 {
                DefaultClock::rising().await;
            }
            self.first.set(self.first.get() + e.get());
            DefaultClock::rising().await;
            let k = e.get() + 3;
            if k < 9 {
                DefaultClock::rising().await;
            }
            self.again.set(self.again.get() + d.get());
            let mut w = self.again.get();
            w = w + e.get();
            if w < 7 {
                self.deep.set(d.get());
                DefaultClock::rising().await;
            }
            self.deep.set(self.deep.get() + 1);
            DefaultClock::rising().await;
            let b = d.get();
            if c.get() == Bit::One {
                let b = e.get();
                self.arm.set(b);
                DefaultClock::rising().await;
            } else {
                self.other.set(b);
            }
            DefaultClock::rising().await;
            let d = e.get();
            if d < 6 {
                DefaultClock::rising().await;
            }
            self.renamed.set(self.renamed.get() + 1);
        }
    }
}

#[test]
fn a_condition_of_an_if_that_waits_reads_what_stands_there() {
    let regs = [
        "hit", "in_state", "past", "first", "again", "deep", "arm", "other",
        "renamed",
    ];
    let (d_out, d_in) = signal::<U<4>, DefaultClock>();
    let (e_out, e_in) = signal::<U<4>, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (q_out, q) = signal::<U<4>, DefaultClock>();
    let mut unit = Decides::default();
    let held = [
        unit.hit,
        unit.in_state,
        unit.past,
        unit.first,
        unit.again,
        unit.deep,
        unit.arm,
        unit.other,
        unit.renamed,
    ];
    let mut sim = Running::new(unit.run((d_in, e_in, c_in), q_out));
    let mut net = Net {
        now: HashMap::new(),
        l: Decides::lowered("decides"),
    };
    for (f, _, w, _) in &net.l.fields {
        net.now.insert(f.to_string(), (0, *w));
    }
    let mut x = 1u32;
    // The edges in each state, of which there are eleven.
    let mut seen = [0; 11];
    for edge in 0..8192 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let (d, e, c) = ((x >> 8) & 15, (x >> 12) & 15, (x >> 16) & 1);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        c_out.set(Bit::from(c == 1));
        net.now.insert("d".into(), (u128::from(d), 4));
        net.now.insert("e".into(), (u128::from(e), 4));
        net.now.insert("c".into(), (u128::from(c), 1));
        let state = net.now["at_wait"].0;
        seen[state as usize] += 1;
        sim.cycle();
        let mut next = HashMap::new();
        for p in &net.l.procs {
            net.run(&p.body, &mut next);
        }
        let at = format!("edge {edge}, state {state}, d {d}, e {e}, c {c}");
        for (r, reg) in regs.iter().zip(held) {
            let got = next.get(*r).copied().unwrap_or(net.now[*r].0);
            assert_eq!(got, reg.get().raw(), "`{r}` at {at}");
        }
        assert_eq!(next["q"], q.get().raw(), "`q` at {at}");
        for (n, v) in next {
            if let Some(old) = net.now.get_mut(&n) {
                old.0 = v;
            }
        }
    }
    stop();
    assert!(seen.iter().all(|n| *n > 100), "edges by state: {seen:?}");
}
