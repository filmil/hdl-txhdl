// SPDX-License-Identifier: Apache-2.0
//! The widths of `cat!` (issue 2210). Rust holds the operands of a
//! `cat!` to the width its context asks for, but only where it builds the
//! function that has it: a program that lowers a unit and never runs it
//! would not be told. So `#[lower]` marks each `cat!`, and the marks are
//! checked and dropped here, before anything else reads the expression.
//! One that is the value of a `let` has no place to be held to, since the
//! wire is as wide as its value, so what reads that wire is held to it.
//!
//! A mark is an `Expr::Cast` to a width that no integer has. A chain of
//! `concat`, whose width is written beside it, has none and is left as it
//! was.
use super::{Expr, Kind, Lowered, Stmt, Target};

/// The width of a mark.
const MARK: usize = usize::MAX;

impl Expr {
    /// A `cat!`, its operands joined already.
    pub fn joined(e: Expr) -> Expr {
        Expr::Cast(Box::new(e), MARK)
    }
}

/// Whether the result of an operator is as wide as its operands.
fn keeps_width(op: &str) -> bool {
    matches!(op, "+" | "-" | "*" | "%" | "&" | "|" | "^")
}

/// Whether a value is a `cat!`, one of the wires `of` one, or computed
/// from such at its width: a wire of it is as wide as the operands of the
/// `cat!` make it, and not as Rust says.
fn is_joined(e: &Expr, of: &[String]) -> bool {
    match e {
        Expr::Cast(_, MARK) => true,
        Expr::Name(n) => of.contains(n),
        Expr::Not(a) | Expr::Bin("<<" | ">>" | ">>>", a, _) => is_joined(a, of),
        Expr::Cond(_, a, b) => is_joined(a, of) || is_joined(b, of),
        Expr::Bin(op, a, b) if keeps_width(op) => {
            is_joined(a, of) || is_joined(b, of)
        }
        _ => false,
    }
}

/// A unit, and the wires in it that hold a `cat!`.
struct Joins<'a> {
    l: &'a Lowered,
    wires: Vec<String>,
}

impl Lowered {
    /// This unit without the marks of its `cat!`s, each checked.
    pub(super) fn settle_joins(mut self) -> Self {
        let mut wires = self.wires.clone();
        let mut procs = std::mem::take(&mut self.procs);
        // Until no more are found, since a wire may read one that comes
        // after it.
        let mut joined: Vec<String> = Vec::new();
        loop {
            let more: Vec<String> = wires
                .iter()
                .filter(|(n, e)| !joined.contains(n) && is_joined(e, &joined))
                .map(|(n, _)| n.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            joined.extend(more);
        }
        let j = Joins {
            l: &self,
            wires: joined,
        };
        for (_, e) in &mut wires {
            j.settle(e, 0);
        }
        for p in &mut procs {
            j.settle_body(&mut p.body);
        }
        self.wires = wires;
        self.procs = procs;
        self
    }
}

impl Joins<'_> {
    fn settle_body(&self, body: &mut [Stmt]) {
        for st in body {
            match st {
                Stmt::Drive(t, e) => self.settle_drive(t, e),
                Stmt::When(c, a, b) => {
                    self.settle(c, 0);
                    for (t, e) in a.iter_mut().chain(b) {
                        self.settle_drive(t, e);
                    }
                }
                Stmt::Case(arms) => {
                    for (c, ds) in arms {
                        self.settle(c, 0);
                        for (t, e) in ds {
                            self.settle_drive(t, e);
                        }
                    }
                }
                Stmt::If(arms, els) => {
                    for (c, b) in arms {
                        self.settle(c, 0);
                        self.settle_body(b);
                    }
                    self.settle_body(els);
                }
                Stmt::Guard(c) | Stmt::Check(_, c, _) => {
                    self.settle(c, 0);
                }
            }
        }
    }

    fn settle_drive(&self, t: &mut Target, e: &mut Expr) {
        let to = match t {
            Target::Name(n) => self.place(n),
            Target::Word(m, a) => {
                self.settle(a, 0);
                self.place(m)
            }
        };
        self.settle(e, to);
    }

    /// Checks and drops the marks in `e`, which goes where `want` bits
    /// are taken, or 0 where the place says no width.
    fn settle(&self, e: &mut Expr, want: usize) {
        match e {
            Expr::Cast(a, MARK) => {
                self.settle(a, 0);
                self.hold(self.l.ewidth(a), want);
                let inner = std::mem::replace(&mut **a, Expr::Num(0));
                *e = inner;
            }
            // The two sides of an operator, but for a shift, and the two
            // branches of a choice have one width. That is the result's as
            // well, but for a comparison.
            Expr::Bin("<<" | ">>" | ">>>", a, b) => {
                self.settle(a, want);
                self.settle(b, 0);
            }
            Expr::Bin(op, a, b) => {
                let (x, y) = (self.side(a), self.side(b));
                let whole = if keeps_width(op) { want } else { 0 };
                self.settle(a, if whole == 0 { y } else { whole });
                self.settle(b, if whole == 0 { x } else { whole });
            }
            Expr::Cond(c, a, b) => {
                self.settle(c, 0);
                let (x, y) = (self.side(a), self.side(b));
                self.settle(a, if want == 0 { y } else { want });
                self.settle(b, if want == 0 { x } else { want });
            }
            Expr::Not(a) => self.settle(a, want),
            // A struct literal is its fields joined, so a `cat!` in one
            // of them is held by the width of the whole. Not where a
            // field is a bare number, which has no width to add.
            Expr::Cat(..) if want > 0 && self.wrong_whole(e, want) => {
                self.hold(self.l.ewidth(e), want);
            }
            Expr::Index(a, b) | Expr::Cat(a, b) => {
                self.settle(a, 0);
                self.settle(b, 0);
            }
            Expr::Raw(a)
            | Expr::Cast(a, _)
            | Expr::Slice(a, _, _)
            | Expr::Sext(a, _)
            | Expr::Zext(a, _) => self.settle(a, 0),
            Expr::Name(n) if self.wires.contains(n) => {
                self.hold(self.l.width(n), want);
            }
            Expr::Name(_) | Expr::Num(_) | Expr::Bits(..) => {}
        }
    }

    /// Whether `e`, values joined, has a `cat!` among them and is not
    /// `want` bits, each of the values having a width.
    fn wrong_whole(&self, e: &Expr, want: usize) -> bool {
        fn parts<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
            match e {
                Expr::Cat(a, b) => {
                    parts(a, out);
                    parts(b, out);
                }
                e => out.push(e),
            }
        }
        let mut all = Vec::new();
        parts(e, &mut all);
        all.iter().any(|e| is_joined(e, &self.wires))
            && all.iter().all(|e| self.side(e) > 0)
            && self.l.ewidth(e) != want
    }

    /// The width of what `n` names, or 0 for a name that the unit does not
    /// declare, which [`Lowered::width`] takes for one bit.
    fn place(&self, n: &str) -> usize {
        let l = self.l;
        let wire = l.wires.iter().any(|(w, _)| w == n);
        let field = l.fields.iter().any(|(f, k, _, _)| *f == n && k.is_some());
        let port = l.ports.iter().any(|(p, k, _, _)| match k {
            Kind::Tx | Kind::Rx => ["data", "valid", "ready"]
                .iter()
                .any(|end| n == format!("{p}_{end}")),
            _ => p == n,
        });
        if wire || field || port {
            l.width(n)
        } else {
            0
        }
    }

    /// Refuses a `cat!` of `w` bits where `want` are taken.
    fn hold(&self, w: usize, want: usize) {
        assert!(
            want == 0 || w == want,
            "a `cat!` in `{}` joins {w} bits, and {want} are taken where \
             it goes: make the widths of its operands add up to that \
             (issue 2210)",
            self.l.name
        );
    }

    /// The width that one side of an operator asks of the other: none
    /// where it is an integer, which is of any.
    fn side(&self, e: &Expr) -> usize {
        match e {
            Expr::Raw(_) | Expr::Num(_) => 0,
            Expr::Cast(_, n) if *n != MARK => 0,
            Expr::Name(n) => self.place(n),
            e => self.l.ewidth(e),
        }
    }
}
