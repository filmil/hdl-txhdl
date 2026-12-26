// SPDX-License-Identifier: Apache-2.0
//! A `let mut` assigned under an `if` (issue 2167). The lowering made the
//! assignment whether the condition held or not, so `if c { a = d; }` was
//! `a = d`. Here the netlist is evaluated, for every value of the inputs,
//! and each register's next value is what the Rust run gives it.
use std::collections::HashMap;
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, Clock, DefaultClock, In, Out, Reg, Running, Unit};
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
