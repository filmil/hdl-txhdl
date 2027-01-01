// SPDX-License-Identifier: Apache-2.0
//! Where a `.raw()` cuts (issue 2151). In Rust `(x + y).raw()` is the
//! sum at the width of `x`, and an integer from there on; a wider place
//! for it does not bring its carry back. An emitter writes an expression
//! with no width of its own, and Verilog then sizes it by its context,
//! so `#[lower]` marks each `.raw()`, `Expr::Raw`, and the marks are
//! settled here, once every width is known.
//!
//! Most are dropped. A mark stays where the value could have more bits
//! in a wider context than it has by itself, and `Lowered::hoisted`
//! makes a wire of it, whose declared width is the cut. So no mark
//! reaches an emitter; the Lean gate, which reads the statements before
//! they are hoisted, refuses a unit with any wire of that kind, and by
//! name a mark it meets.
//!
//! An integer also takes the width of where it goes, `U::from(u128)` in
//! Rust. VHDL does not resize a value to its target, so an integer driven
//! into another width, or joined by `&`, `|`, `^` or a choice to one of
//! another width, is extended here.
//!
//! A number shifted by a value, `1 << i`, and what is computed from it and
//! numbers alone, the mask `(1 << i) - 1`, has no width of its own. It
//! takes that of where all of it goes, or of the integer it masks.
//!
//! What the netlist cannot follow is refused, naming the expression and
//! what to write: arithmetic on an integer, which Rust does in 128 bits or
//! the integer's own, and a number too wide for the value beside it. An
//! integer compared with such a number is the one answer it can have.
//!
//! A choice of plain numbers, `mux(c, 2, 3)`, has no width of its own either,
//! and Verilog would give it 32 bits. Each of its numbers gets the width of
//! the value beside it, as `U::from` gives it in Rust. What is computed from
//! such a choice is refused: Rust does it in the type of the numbers, a `u8`
//! or an `i32`, which the lowering does not see (issue 2310).
//!
//! Not so if the numbers have no type of their own, in `mux(c, 2, 3) + 1` or
//! in `!1`: the macro marks those, `Expr::short`, and what is computed from
//! them with `+`, `-`, `*`, `&`, `|`, `^`, `!` and `<<` has the width of the
//! value it meets, since its low bits come from low bits alone (issue 2392).
use super::{numbits, vexpr, Expr, Lowered, Stmt, Target};

/// What Rust holds a value as.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// Its own type, a `U<N>`, a `Bit` or a truth value.
    Own,
    /// An integer that a `.raw()` or an `as` gave.
    Raw,
    /// A number, which takes its type from what it is beside.
    Num,
}

impl Held {
    /// What an operator on `self` and `other` gives.
    fn with(self, other: Held) -> Held {
        match (self, other) {
            (Held::Raw, _) | (_, Held::Raw) => Held::Raw,
            (Held::Own, _) | (_, Held::Own) => Held::Own,
            _ => Held::Num,
        }
    }
}

/// The marks of one unit being settled.
struct Settler<'a> {
    l: &'a Lowered,
    /// The named wires that hold integers, `let s = x.raw() & 3`.
    raw: Vec<String>,
    /// Whether `raw` is complete, so that what is wrong can be refused.
    known: bool,
}

/// How many bits the number `k` needs.
fn bits_of(k: u128) -> usize {
    128 - k.leading_zeros() as usize
}

/// What an integer below `k`, on the left of `op`, compared with `k`
/// gives, or on the right when `turned`; none for no comparison.
fn below(op: &str, turned: bool) -> Option<bool> {
    match op {
        "==" => Some(false),
        "!=" => Some(true),
        "<" | "<=" => Some(!turned),
        ">" | ">=" => Some(turned),
        _ => None,
    }
}

impl Lowered {
    /// Drops every mark that cuts nothing and keeps the others, and
    /// extends an integer to the width of where it goes.
    pub(super) fn settle_raw(mut self) -> Self {
        let mut wires = self.wires.clone();
        let mut procs = std::mem::take(&mut self.procs);
        let mut s = Settler {
            l: &self,
            raw: Vec::new(),
            known: false,
        };
        // Which wires hold integers, first, and until no more are found:
        // a helper's wires are listed after the `let` that calls it, so
        // one may read another that comes after it.
        loop {
            let found: Vec<String> = wires
                .iter()
                .filter(|(n, _)| !s.raw.contains(n))
                .filter(|(_, e)| s.settle(&mut e.clone(), true) == Held::Raw)
                .map(|(n, _)| n.clone())
                .collect();
            if found.is_empty() {
                break;
            }
            s.raw.extend(found);
        }
        s.known = true;
        for (_, e) in &mut wires {
            // A named wire is declared at its value's own width, so it is
            // the cut. The lowering refuses a type on a `let`, so none is
            // wider than its value.
            s.settle_alone(e);
        }
        for p in &mut procs {
            s.settle_body(&mut p.body);
        }
        self.wires = wires;
        self.procs = procs;
        self
    }
}

impl Settler<'_> {
    fn settle_body(&self, body: &mut [Stmt]) {
        for st in body {
            match st {
                Stmt::Drive(t, e) => self.settle_drive(t, e),
                Stmt::When(c, a, b) => {
                    self.settle(c, false);
                    for (t, e) in a.iter_mut().chain(b) {
                        self.settle_drive(t, e);
                    }
                }
                Stmt::Case(arms) => {
                    for (c, ds) in arms {
                        self.settle(c, false);
                        for (t, e) in ds {
                            self.settle_drive(t, e);
                        }
                    }
                }
                Stmt::If(arms, els) => {
                    for (c, b) in arms {
                        self.settle(c, false);
                        self.settle_body(b);
                    }
                    self.settle_body(els);
                }
                Stmt::Guard(c) | Stmt::Check(_, c, _) => {
                    self.settle(c, false);
                }
            }
        }
    }

    fn settle_drive(&self, t: &mut Target, e: &mut Expr) {
        let to = match t {
            Target::Name(n) => self.l.width(n),
            Target::Word(m, a) => {
                self.settle_place(a);
                self.l.width(m)
            }
        };
        // A target of the value's own width is the cut by itself.
        let alone = to > 0 && self.l.ewidth(e) == to;
        let held = self.settle_open(e, alone);
        if self.known && Self::leaves(e).is_none() {
            self.give(e, to, true, false);
        }
        Self::unmark(e);
        if held == Held::Raw {
            self.extend(e, to);
        } else if self.shifted(e) && !Self::bare(e) {
            // The target gives the numbers their width, so that no writer
            // has to find it. One bit is no vector in VHDL, which shifts
            // nothing else.
            if to < 2 {
                self.refuse_shifted(e);
                return;
            }
            Self::size(e, to);
        }
    }

    /// Whether a shifted number is `1 << i` itself, or a choice of such,
    /// which both writers size by the target.
    fn bare(e: &Expr) -> bool {
        match e {
            Expr::Num(_) => true,
            Expr::Bin("<<", a, _) => matches!(**a, Expr::Num(_)),
            Expr::Cast(a, _) => Self::bare(a),
            Expr::Cond(_, a, b) => Self::bare(a) && Self::bare(b),
            _ => false,
        }
    }

    /// `e`, an integer, as `to` bits. A choice is extended in its
    /// branches, where VHDL can write it, and a number is sized by where
    /// it stands. A truth value is written as bits of any width already.
    fn extend(&self, e: &mut Expr, to: usize) {
        fn truth(e: &Expr) -> bool {
            match e {
                Expr::Cast(a, _) => truth(a),
                e => e.is_bool(),
            }
        }
        if let Expr::Cond(_, a, b) = e {
            self.extend(a, to);
            self.extend(b, to);
            return;
        }
        if self.shifted(e) {
            Self::size(e, to);
            return;
        }
        let w = self.l.ewidth(e);
        if w == 0 || to == 0 || w == to || truth(e) {
            return;
        }
        let a = std::mem::replace(e, Expr::Num(0));
        *e = Expr::Zext(Box::new(a), to);
    }

    /// Settles the marks in `e`, and says what Rust holds it as. `alone`
    /// says that nothing wider than `e` is around it: a shift's amount and
    /// an index, which both languages size by themselves, all of a named
    /// wire's value, and all of what is driven into its own width.
    fn settle(&self, e: &mut Expr, alone: bool) -> Held {
        let held = self.settle_open(e, alone);
        self.refuse_open(e);
        Self::unmark(e);
        held
    }

    /// Settles `e`, which may stay without a width if the value that it meets
    /// can give it one.
    fn settle_open(&self, e: &mut Expr, alone: bool) -> Held {
        let held = self.settle_parts(e, alone);
        if !Self::short(e) && Self::own_not(e).is_none() {
            self.refuse_open(e);
        }
        held
    }

    /// Refuses `e` if it is computed from numbers alone and has no width.
    fn refuse_open(&self, e: &Expr) {
        let plain = Self::leaves(e).is_some();
        if !plain && Self::numbers(e) && self.l.ewidth(e) == 0 {
            self.refuse_unsized(e);
        }
    }

    fn settle_parts(&self, e: &mut Expr, alone: bool) -> Held {
        if Self::own_not(e).is_some() {
            return Held::Num;
        }
        match e {
            Expr::Name(n) if self.raw.contains(n) => Held::Raw,
            Expr::Name(_) | Expr::Bits(..) => Held::Own,
            Expr::Num(_) => Held::Num,
            Expr::Raw(a) if matches!(**a, Expr::Num(_)) => Held::Num,
            Expr::Raw(a) => {
                match &mut **a {
                    // The last value of a loop, `n - 1` of a bound that is
                    // an integer. The loop writes it so, and reads it only
                    // once its range holds a value, so nothing is borrowed.
                    // No Rust source is this: an integer has no `.raw()`.
                    Expr::Bin("-", n, one) if matches!(**one, Expr::Num(1)) => {
                        self.settle(n, false);
                    }
                    a => {
                        self.settle(a, false);
                    }
                }
                if alone || !self.grows(a) {
                    *e = std::mem::replace(&mut **a, Expr::Num(0));
                }
                Held::Raw
            }
            // A cast is the value itself or a slice of it.
            Expr::Cast(a, n) => {
                let held = self.settle(a, alone);
                // Of a choice of numbers, a choice of what the cast leaves.
                if Self::leaves(a).is_some() {
                    Self::cut_leaves(a, *n);
                    *e = std::mem::replace(&mut **a, Expr::Num(0));
                    return Held::Raw;
                }
                if !self.shifted(a) {
                    return Held::Raw;
                }
                // A shifted number is one still, `(1 << i) as usize`, but
                // for a cast that would cut it.
                if *n < 32 {
                    self.refuse_shifted(a);
                }
                held
            }
            Expr::Bin("<<" | ">>" | ">>>", a, b) => {
                self.settle_place(b);
                let held = self.settle_open(a, false);
                let left = matches!(e, Expr::Bin("<<", ..));
                if held == Held::Raw && left {
                    self.refuse_arithmetic(e);
                }
                if self.shifted(e) && !left {
                    self.refuse_shifted(e);
                }
                held
            }
            Expr::Index(a, i) => {
                self.settle(a, false);
                self.settle_place(i);
                Held::Own
            }
            Expr::Bin(op, a, b) => {
                let op = *op;
                let ha = self.settle_open(a, false);
                let hb = self.settle_open(b, false);
                let held = ha.with(hb);
                if matches!(op, "&&" | "||") {
                    return Held::Own;
                }
                let (sa, sb) = (self.shifted(a), self.shifted(b));
                // Under `&` it takes the width of an integer beside it,
                // and beside a typed value Rust has made it one of those.
                let typed = ha == Held::Own || hb == Held::Own;
                let beside = if sa { &*b } else { &*a };
                let masks =
                    op == "&" && !(sa && sb) && self.l.ewidth(beside) > 0;
                // The low bits of these are the same at any width, so of
                // numbers alone they give one that waits for its width as
                // a shifted number does (issue 2159).
                let numbers = held == Held::Num
                    && matches!(op, "+" | "-" | "*" | "&" | "|" | "^");
                if (sa || sb) && !typed && !masks && !numbers {
                    self.refuse_shifted(if sa { a } else { b });
                }
                // What a typed value beside it makes of its width is not
                // followed.
                if typed && (self.computed(a) || self.computed(b)) {
                    self.refuse_shifted(if self.computed(a) { a } else { b });
                }
                if (sa || sb) && numbers {
                    return held;
                }
                // The width of the integer beside it, which has to be a
                // vector's.
                let by_bit = masks && self.l.ewidth(beside) < 2;
                if by_bit && (self.computed(a) || self.computed(b)) {
                    self.refuse_shifted(if self.computed(a) { a } else { b });
                }
                if held == Held::Raw && matches!(op, "+" | "-" | "*") {
                    self.refuse_arithmetic(e);
                }
                let Expr::Bin(_, a, b) = e else {
                    unreachable!("an operator stays one here")
                };
                // Under `&` the bits that a number loses meet zeros.
                let and = op == "&";
                let compares =
                    matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
                match (self.l.ewidth(a), self.l.ewidth(b)) {
                    (0, w @ 1..) => self.give(a, w, hb == Held::Own, and),
                    (w @ 1.., 0) => self.give(b, w, ha == Held::Own, and),
                    // Which bit is the sign, nothing says. An integer has no
                    // `lt_signed`, so none is beside a choice there.
                    (0, 0) if op == "<s" => self.refuse_unsized(e),
                    // Two numbers compared, of which each is exact.
                    (0, 0) if compares => {
                        self.refuse_open(a);
                        self.refuse_open(b);
                        let need = Self::leaves(a).max(Self::leaves(b));
                        self.give_own(a, need);
                        self.give_own(b, need);
                    }
                    _ => {}
                }
                let Expr::Bin(_, a, b) = e else {
                    unreachable!("an operator stays one here")
                };
                if held == Held::Raw {
                    match op {
                        "&" => {
                            // `1 << i` takes the width of the integer
                            // beside it, by its number.
                            if sa {
                                Self::size(a, self.l.ewidth(b));
                            }
                            if sb {
                                Self::size(b, self.l.ewidth(a));
                            }
                            self.level(a, b);
                            self.fit(a, b);
                        }
                        // VHDL gives a quotient the width of what is
                        // divided, whatever the divisor's is.
                        "|" | "^" | "/" | "%" => self.level(a, b),
                        _ => {}
                    }
                }
                if let Some(one) = self.number(e, held) {
                    *e = Expr::Bits(1, if one { "1" } else { "0" }.into());
                }
                match op {
                    "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" => held,
                    _ => Held::Own,
                }
            }
            Expr::Cat(a, b) => {
                self.settle(a, false);
                self.settle(b, false);
                self.refuse_choice(a);
                self.refuse_choice(b);
                Held::Own
            }
            Expr::Not(a) => {
                let truth = a.is_bool();
                let held = self.settle_open(a, false);
                if held == Held::Raw {
                    self.refuse_arithmetic(e);
                } else if let (true, Expr::Bits(1, b)) = (truth, &**a) {
                    // A comparison that has one answer, negated.
                    let not = if b == "1" { "0" } else { "1" };
                    *e = Expr::Bits(1, not.into());
                }
                held
            }
            Expr::Slice(a, ..) | Expr::Sext(a, _) | Expr::Zext(a, _) => {
                self.settle(a, false);
                self.refuse_choice(a);
                Held::Own
            }
            Expr::Cond(c, a, b) => {
                self.settle(c, false);
                let w = self.l.ewidth(a).max(self.l.ewidth(b));
                let of = |x: &Expr| alone && self.l.ewidth(x) == w;
                let (la, lb) = (of(a), of(b));
                let ha = self.settle_open(a, la);
                let hb = self.settle_open(b, lb);
                let held = ha.with(hb);
                match (self.l.ewidth(a), self.l.ewidth(b)) {
                    (0, w @ 1..) => self.give(a, w, hb == Held::Own, false),
                    (w @ 1.., 0) => self.give(b, w, ha == Held::Own, false),
                    _ => {}
                }
                // Beside a typed value, as in an operator.
                if held == Held::Own && (self.computed(a) || self.computed(b)) {
                    self.refuse_shifted(if self.computed(a) { a } else { b });
                }
                if held == Held::Raw {
                    // A branch that is a shifted number waits for the
                    // width of where the choice goes.
                    if !self.shifted(a) && !self.shifted(b) {
                        self.level(a, b);
                    }
                    self.number(e, held);
                }
                held
            }
        }
    }

    /// Whether `e` is a number computed from a shifted one and numbers
    /// alone, such as the mask `(1 << i) - 1`, or a choice with one (issue
    /// 2159). `d + (1 << i)` is none, since `d` is no number.
    fn computed(&self, e: &Expr) -> bool {
        match e {
            Expr::Bin("+" | "-" | "*" | "&" | "|" | "^", ..) => self.shifted(e),
            Expr::Bin("<<", a, _) | Expr::Not(a) | Expr::Cast(a, _) => {
                self.computed(a)
            }
            Expr::Cond(_, a, b) => self.computed(a) || self.computed(b),
            _ => false,
        }
    }

    /// Whether `e` is a number shifted by a value, `1 << i`, or a choice
    /// with one. The number has no width of its own, and `ewidth` gives
    /// that of the shift's amount: extended as a value of that many bits,
    /// it would lose what is shifted above them.
    fn shifted(&self, e: &Expr) -> bool {
        fn number(e: &Expr) -> bool {
            match e {
                Expr::Num(_) => true,
                Expr::Bin("<<" | ">>" | ">>>", a, _)
                | Expr::Not(a)
                | Expr::Cast(a, _) => number(a),
                Expr::Bin("+" | "-" | "*" | "&" | "|" | "^", a, b) => {
                    number(a) && number(b)
                }
                _ => false,
            }
        }
        match e {
            Expr::Cond(_, a, b) => self.shifted(a) || self.shifted(b),
            Expr::Cast(a, _) => self.shifted(a),
            e => number(e) && self.l.ewidth(e) > 0,
        }
    }

    /// Settles a shift's amount or an index, which is sized by itself, so
    /// that a shifted number has no width in it.
    fn settle_alone(&self, e: &mut Expr) {
        self.settle(e, true);
        if self.shifted(e) {
            self.refuse_shifted(e);
        }
    }

    /// Settles what counts places, how far a shift goes, a bit or a word of
    /// a memory. A choice of numbers there has the bits that these need.
    fn settle_place(&self, e: &mut Expr) {
        self.settle_alone(e);
        let need = Self::leaves(e);
        self.give_own(e, need);
    }

    /// The numbers that `e` computes with as `w` bits; a shift's amount
    /// is no part of its value.
    fn size(e: &mut Expr, w: usize) {
        match e {
            Expr::Num(k) if w > 0 => *e = Expr::Bits(w, numbits(*k, w)),
            // Of a marked number.
            Expr::Raw(a) if matches!(**a, Expr::Num(_)) => {
                *e = std::mem::replace(&mut **a, Expr::Num(0));
                Self::size(e, w);
            }
            Expr::Bin("<<", a, _) | Expr::Not(a) | Expr::Cast(a, _) => {
                Self::size(a, w)
            }
            Expr::Bin(_, a, b) | Expr::Cond(_, a, b) => {
                Self::size(a, w);
                Self::size(b, w);
            }
            _ => {}
        }
    }

    /// Whether `e` is computed from numbers alone. What a choice asks, and how
    /// far a shift goes, is no part of it.
    fn numbers(e: &Expr) -> bool {
        match e {
            Expr::Num(_) => true,
            Expr::Raw(a) => matches!(**a, Expr::Num(_)),
            Expr::Not(a)
            | Expr::Cast(a, _)
            | Expr::Bin("<<" | ">>" | ">>>", a, _) => Self::numbers(a),
            Expr::Bin(_, a, b) | Expr::Cond(_, a, b) => {
                Self::numbers(a) && Self::numbers(b)
            }
            _ => false,
        }
    }

    /// The largest number of `e`, a number or a choice of numbers and of such
    /// choices, and none if it is anything else.
    fn leaves(e: &Expr) -> Option<u128> {
        match e {
            Expr::Num(k) => Some(*k),
            Expr::Raw(a) if matches!(**a, Expr::Num(_)) => Self::leaves(a),
            Expr::Cond(_, a, b) => Some(Self::leaves(a)?.max(Self::leaves(b)?)),
            _ => None,
        }
    }

    /// Whether `e` is computed from marked numbers, so that it takes the width
    /// of the value it meets. One without the mark has a type of Rust's, in
    /// which Rust computes.
    fn short(e: &Expr) -> bool {
        match e {
            Expr::Raw(a) => matches!(**a, Expr::Num(_)),
            Expr::Not(a) | Expr::Bin("<<", a, _) => Self::short(a),
            Expr::Cond(_, a, b) => Self::short(a) && Self::short(b),
            Expr::Bin("+" | "-" | "*" | "&" | "|" | "^", a, b) => {
                Self::short(a) && Self::short(b)
            }
            _ => false,
        }
    }

    /// Of `!1u8`, how many bits the number has in Rust.
    fn own_not(e: &Expr) -> Option<usize> {
        match e {
            Expr::Not(a) => match &**a {
                Expr::Cast(k, n) if matches!(**k, Expr::Num(_)) => Some(*n),
                _ => None,
            },
            _ => None,
        }
    }

    /// Takes the marks off a number, or off those of a choice.
    fn unmark(e: &mut Expr) {
        match e {
            Expr::Raw(a) if matches!(**a, Expr::Num(_)) => {
                *e = std::mem::replace(&mut **a, Expr::Num(0));
            }
            Expr::Cond(_, a, b) if Self::numbers(a) && Self::numbers(b) => {
                Self::unmark(a);
                Self::unmark(b);
            }
            _ => {}
        }
    }

    /// The low `w` bits of each number of a choice.
    fn cut_leaves(e: &mut Expr, w: usize) {
        Self::unmark(e);
        match e {
            Expr::Cond(_, a, b) => {
                Self::cut_leaves(a, w);
                Self::cut_leaves(b, w);
            }
            e => Self::cut(e, w),
        }
    }

    /// Gives `e`, a choice of numbers or what is computed from marked ones, the
    /// `w` bits of the value it meets. `own` says that Rust takes the low bits
    /// of a number there, as `U::from` does; an integer beside it has all of
    /// them, and only under an `&`, `and`, does it lose nothing. A number by
    /// itself is sized where it is written, and `number` looks at it.
    fn give(&self, e: &mut Expr, w: usize, own: bool, and: bool) {
        if !self.known {
            return;
        }
        let cuts = own || and;
        // `!1u8` has the low bits of `!1` beside a value that is no wider,
        // and beside an integer, whose type is that of the number.
        if let Some(n) = Self::own_not(e) {
            if !cuts || w == 0 {
                self.refuse_unsized(e);
            }
            if own && n < w {
                self.refuse_own(e, n, w);
            }
            Self::size(e, w);
            if let Expr::Not(a) = e {
                Self::uncast(a);
            }
            return;
        }
        let Some(most) = Self::leaves(e) else {
            if Self::short(e) {
                if !cuts || w == 0 {
                    self.refuse_unsized(e);
                }
                Self::size(e, w);
            }
            return;
        };
        Self::unmark(e);
        if matches!(e, Expr::Num(_)) {
            return;
        }
        let need = bits_of(most);
        assert!(
            cuts || need <= w,
            "`{}` in `{}`: a number of this choice needs {need} bits, and the \
             integer beside it is one of {w} in the netlist, where the rest \
             would be lost. Extend the value before its `.raw()`, \
             `x.zext::<{need}>().raw()` (issue 2310)",
            vexpr(e, self.l),
            self.l.name
        );
        Self::size(e, w);
    }

    /// Gives each number of `e`, a choice of numbers with no value beside it,
    /// the bits that the number `most` needs: VHDL has no choice of integers.
    /// Two at least, since one bit is no vector there.
    fn give_own(&self, e: &mut Expr, most: Option<u128>) {
        if let Some(most) = most {
            self.give(e, bits_of(most).max(2), true, false);
        }
    }

    /// Refuses `e` if it is a choice of numbers, in a place that asks for its
    /// width and has none to give.
    fn refuse_choice(&self, e: &Expr) {
        if matches!(e, Expr::Cond(..)) && Self::leaves(e).is_some() {
            self.refuse_unsized(e);
        }
    }

    /// Refuses `e`, for which the type of its numbers counts.
    fn refuse_unsized(&self, e: &Expr) {
        if !self.known {
            return;
        }
        // What is computed with, `>>`, `/` and `%` looked for.
        fn low(e: &Expr) -> bool {
            match e {
                Expr::Bin(">>" | ">>>" | "/" | "%", ..) => false,
                Expr::Bin(_, a, b) | Expr::Cond(_, a, b) => low(a) && low(b),
                Expr::Not(a) | Expr::Cast(a, _) => low(a),
                _ => true,
            }
        }
        fn number(a: &Expr) -> bool {
            match a {
                Expr::Cast(a, _) | Expr::Raw(a) => number(a),
                a => matches!(a, Expr::Num(_)),
            }
        }
        let one = matches!(e, Expr::Not(a) if number(a));
        let choice = !matches!(e, Expr::Cond(..)) && low(e);
        let give = if choice && !one && !Self::short(e) {
            "Leave out the suffixes, `mux(c, 2, 3) + 1`, or write \
             `U::from(K)` for a constant, and the numbers take that of the \
             value they meet (issue 2392)"
        } else if one {
            "Give the number that of the value it meets, for 8 bits \
             `x & !U::<8>::from(1u8)`, in a generic unit \
             `x & !U::<N>::from(1u8)`, and take `.raw()` last, \
             `(x & !U::<8>::from(1u8)).raw()`"
        } else {
            "Give them one, in a choice all of them and that of the value \
             they meet, for 8 bits `mux(c, U::<8>::from(2u8), U::from(3u8))`"
        };
        panic!(
            "`{}` in `{}`: what comes out depends on the width of the \
             numbers, and the netlist has none for them. {give} (issue 2310)",
            vexpr(e, self.l),
            self.l.name
        );
    }

    /// Refuses `e`, `!1u8` with its `n` bits beside a value of `w`.
    fn refuse_own(&self, e: &Expr, n: usize, w: usize) {
        panic!(
            "`{}` in `{}`: the number has {n} bits in Rust, and the value \
             beside it has {w}, so Rust clears the upper ones as well. Write \
             it without a type, `!1`, and `!U::from(K)` for a constant \
             (issue 2392)",
            vexpr(e, self.l),
            self.l.name
        );
    }

    /// The number of a cast, without the cast.
    fn uncast(e: &mut Expr) {
        if let Expr::Cast(a, _) = e {
            *e = std::mem::replace(&mut **a, Expr::Num(0));
        }
    }

    /// The number of an `&` with an integer, cut to the integer's width:
    /// the bits it loses meet noughts.
    fn fit(&self, a: &mut Expr, b: &mut Expr) {
        Self::cut(a, self.l.ewidth(b));
        Self::cut(b, self.l.ewidth(a));
    }

    fn cut(n: &mut Expr, w: usize) {
        if let Expr::Num(k) = n {
            if (1..128).contains(&w) {
                *k &= (1 << w) - 1;
            }
        }
    }

    /// Looks at a number beside a value that is too narrow for it, in an
    /// operator or a choice. The answer of a comparison, where the value
    /// is an integer; refused elsewhere.
    fn number(&self, e: &Expr, held: Held) -> Option<bool> {
        let (op, a, b) = match e {
            Expr::Bin(op, a, b) => (*op, &**a, &**b),
            Expr::Cond(_, a, b) => ("", &**a, &**b),
            _ => return None,
        };
        let (k, x, turned) = match (a, b) {
            (Expr::Num(_), Expr::Num(_)) => return None,
            (x, Expr::Num(k)) => (*k, x, false),
            (Expr::Num(k), x) => (*k, x, true),
            _ => return None,
        };
        let (w, need) = (self.l.ewidth(x), bits_of(k));
        if !self.known || w == 0 || need <= w {
            return None;
        }
        if held == Held::Raw {
            if let Some(one) = below(op, turned) {
                return Some(one);
            }
            panic!(
                "`{}` in `{}`: the number {k} needs {need} bits, and the \
                 integer beside it is one of {w} in the netlist, where the \
                 rest would be lost. Extend the value before its `.raw()`, \
                 `x.zext::<{need}>().raw()` (issue 2151)",
                vexpr(e, self.l),
                self.l.name
            );
        }
        panic!(
            "`{}` in `{}`: the number {k} needs {need} bits, and the value \
             beside it has {w}, so Rust reads the number as {}. Write that, \
             or extend the value, `x.zext::<{need}>()` (issue 2151)",
            vexpr(e, self.l),
            self.l.name,
            k & ((1 << w) - 1)
        );
    }

    /// Refuses `e`, which computes with an integer.
    fn refuse_arithmetic(&self, e: &Expr) {
        if !self.known {
            return;
        }
        let w = self.l.ewidth(e);
        panic!(
            "`{}` in `{}`: Rust computes this on an integer, after a \
             `.raw()` or an `as`, and keeps bits that the {w} bits of the \
             netlist lose. Compute first, at the width you need, and take \
             `.raw()` last, `(x.zext::<{}>() + 1).raw()` or `(!x).raw()` \
             (issue 2151)",
            vexpr(e, self.l),
            self.l.name,
            w + 1
        );
    }

    /// Refuses `e`, which has a number shifted by a value, `1 << i`, where
    /// its width decides what comes out, or is not known.
    fn refuse_shifted(&self, e: &Expr) {
        if !self.known {
            return;
        }
        panic!(
            "`{}` in `{}`: Rust shifts the number in the width of an \
             integer, and the netlist has no width for it here. Give the \
             number one, `U::<8>::from(1u8) << (i.raw() as usize)`, and \
             compute with that, `(..) - 1` (issue 2151)",
            vexpr(e, self.l),
            self.l.name
        );
    }

    /// Two integers that are to be of one width: the narrower extended.
    fn level(&self, a: &mut Expr, b: &mut Expr) {
        let to = self.l.ewidth(a).max(self.l.ewidth(b));
        self.extend(a, to);
        self.extend(b, to);
    }

    /// Whether `e`, written as it is, could have bits above its own width
    /// in a wider context: a carry, a borrow, a bit shifted out, or the
    /// ones of a `~`.
    fn grows(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(_)
            | Expr::Num(_)
            | Expr::Bits(..)
            | Expr::Index(..)
            | Expr::Slice(..)
            | Expr::Cat(..)
            // A wire of its own by the time it is written.
            | Expr::Raw(_) => false,
            Expr::Not(a) => !a.is_bool(),
            Expr::Bin("+" | "-" | "*" | "<<", ..) => true,
            Expr::Bin("&" | "|" | "^" | "/" | "%", a, b)
            | Expr::Cond(_, a, b) => self.grows(a) || self.grows(b),
            // In a wider context the carry above comes down with it.
            Expr::Bin(">>", a, _) => self.grows(a),
            // A truth value, or `>>>`, which is written inside
            // `$unsigned` and so sized by itself.
            Expr::Bin(..) => false,
            // An extension to the width its operand has is written as the
            // operand, and one to fewer bits is a slice.
            Expr::Sext(a, m) | Expr::Zext(a, m) => {
                matches!(self.l.ewidth(a), w if w == 0 || w == *m)
                    && self.grows(a)
            }
            Expr::Cast(a, n) => self.l.ewidth(a) <= *n && self.grows(a),
        }
    }
}
