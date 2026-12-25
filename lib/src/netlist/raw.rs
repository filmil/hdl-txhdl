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
use super::{Expr, Lowered, Stmt, Target};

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
        for (_, e) in &mut wires {
            // A named wire is declared at its value's own width, so it is
            // the cut. The lowering refuses a type on a `let`, so none is
            // wider than its value.
            s.settle(e, true);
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
                self.settle(a, true);
                self.l.width(m)
            }
        };
        if self.settle(e, false) == Held::Raw {
            self.extend(e, to);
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
        let w = self.l.ewidth(e);
        if w == 0 || to == 0 || w == to || truth(e) {
            return;
        }
        let a = std::mem::replace(e, Expr::Num(0));
        *e = Expr::Zext(Box::new(a), to);
    }

    /// Settles the marks in `e`, and says what Rust holds it as. `alone`
    /// says that both languages size `e` by itself, whatever is around
    /// it: a shift's amount and an index, by Verilog's rules and as
    /// VHDL's `to_integer` of a value, and all of a named wire's value.
    fn settle(&self, e: &mut Expr, alone: bool) -> Held {
        match e {
            Expr::Name(n) if self.raw.contains(n) => Held::Raw,
            Expr::Name(_) | Expr::Bits(..) => Held::Own,
            Expr::Num(_) => Held::Num,
            Expr::Raw(a) => {
                self.settle(a, false);
                if alone || !self.grows(a) {
                    *e = std::mem::replace(&mut **a, Expr::Num(0));
                }
                Held::Raw
            }
            // A cast is the value itself or a slice of it.
            Expr::Cast(a, _) => {
                self.settle(a, alone);
                Held::Raw
            }
            Expr::Bin("<<" | ">>" | ">>>", a, b) => {
                self.settle(b, true);
                self.settle(a, false)
            }
            Expr::Index(a, i) => {
                self.settle(a, false);
                self.settle(i, true);
                Held::Own
            }
            Expr::Bin(op, a, b) => {
                let held = self.settle(a, false).with(self.settle(b, false));
                if matches!(*op, "&" | "|" | "^") && held == Held::Raw {
                    self.level(a, b);
                }
                match *op {
                    "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" => held,
                    _ => Held::Own,
                }
            }
            Expr::Cat(a, b) => {
                self.settle(a, false);
                self.settle(b, false);
                Held::Own
            }
            Expr::Not(a) => self.settle(a, false),
            Expr::Slice(a, ..) | Expr::Sext(a, _) | Expr::Zext(a, _) => {
                self.settle(a, false);
                Held::Own
            }
            Expr::Cond(c, a, b) => {
                self.settle(c, false);
                let held = self.settle(a, false).with(self.settle(b, false));
                if held == Held::Raw {
                    self.level(a, b);
                }
                held
            }
        }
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
