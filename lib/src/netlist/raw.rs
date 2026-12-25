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
//! makes a wire of it, whose declared width is the cut.
use super::{Expr, Lowered, Stmt, Target};

impl Lowered {
    /// Drops every mark that cuts nothing, and keeps the others.
    pub(super) fn settle_raw(mut self) -> Self {
        let mut wires = self.wires.clone();
        let mut procs = std::mem::take(&mut self.procs);
        for (_, e) in &mut wires {
            // A named wire has its value's own width: it is the cut.
            self.settle(e, true);
        }
        for p in &mut procs {
            self.settle_body(&mut p.body);
        }
        self.wires = wires;
        self.procs = procs;
        self
    }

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
                Stmt::Guard(c) | Stmt::Check(_, c, _) => self.settle(c, false),
            }
        }
    }

    fn settle_drive(&self, t: &mut Target, e: &mut Expr) {
        if let Target::Word(_, a) = t {
            self.settle(a, true);
        }
        self.settle(e, false);
    }

    /// Settles the marks in `e`. `alone` says that both languages size
    /// `e` by itself, whatever is around it: a shift's amount and an
    /// index, by Verilog's rules and as VHDL's `to_integer` of a value,
    /// and all of a named wire's value.
    fn settle(&self, e: &mut Expr, alone: bool) {
        match e {
            Expr::Name(_) | Expr::Num(_) | Expr::Bits(..) => {}
            Expr::Raw(a) => {
                self.settle(a, false);
                if alone || !self.grows(a) {
                    *e = std::mem::replace(&mut **a, Expr::Num(0));
                }
            }
            // A cast is the value itself or a slice of it.
            Expr::Cast(a, _) => self.settle(a, alone),
            Expr::Bin("<<" | ">>" | ">>>", a, b) => {
                self.settle(a, false);
                self.settle(b, true);
            }
            Expr::Index(a, i) => {
                self.settle(a, false);
                self.settle(i, true);
            }
            Expr::Bin(_, a, b) | Expr::Cat(a, b) => {
                self.settle(a, false);
                self.settle(b, false);
            }
            Expr::Not(a)
            | Expr::Slice(a, ..)
            | Expr::Sext(a, _)
            | Expr::Zext(a, _) => self.settle(a, false),
            Expr::Cond(c, a, b) => {
                self.settle(c, false);
                self.settle(a, false);
                self.settle(b, false);
            }
        }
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
            Expr::Bin(">>", a, _) => self.grows(a),
            // A truth value, or `>>>`, which is written inside
            // `$unsigned` and so sized by itself.
            Expr::Bin(..) => false,
            // An extension to the width its operand has is written as the
            // operand, and one to fewer bits is a slice.
            Expr::Sext(a, m) | Expr::Zext(a, m) => {
                matches!(self.ewidth(a), w if w == 0 || w == *m)
                    && self.grows(a)
            }
            Expr::Cast(a, n) => self.ewidth(a) <= *n && self.grows(a),
        }
    }
}
