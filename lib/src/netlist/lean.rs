// SPDX-License-Identifier: Apache-2.0
//! A Lean 4 model of a lowered unit (issue 2105).
//!
//! The model is a Mealy machine over `BitVec`: `State` holds the
//! registers, `Inputs` the input ports and the reset, `Outputs` the
//! output ports, and `step` is one rising edge. It is printed from what
//! the Verilog writer prints: the same escaped and hoisted [`Lowered`],
//! and every expression with the value Verilog gives it. So a proof
//! about the model is a proof about the Verilog, as far as these rules
//! go:
//!
//! - An operator of `+ - * / % & | ^ ~`, the left operand of `<<` and
//!   `>>`, and a choice's branches take the width of their context, the
//!   widest of the operands and what the result is assigned to; a
//!   comparison, `&&`, `||`, `!`, a concatenation, a slice, a bit and a
//!   shift's amount are evaluated at their own widths. Every value is
//!   unsigned.
//! - `<s` and `>>>`, which the writer marks `$signed`, are covered only
//!   as the whole of what is assigned, with no number beside them: `<s`
//!   between two values of one width, assigned to one bit, and `>>>` of
//!   a value assigned at its own width.
//! - A number beside a value of known width is written at that width,
//!   or wider when it needs more bits, as the writer's `vnum` does; any
//!   other number is Verilog's unsized decimal, 32 bits wide. A number
//!   inside a concatenation or in the value a bit is selected from is
//!   refused.
//! - A condition, of an `if`, a choice, `&&`, `||` or a check, holds when
//!   it is not nought.
//! - An assignment cuts its value to the width of what it drives.
//!
//! Where the two still differ, the model is total and the Verilog is
//! not: a division or remainder by nought, a bit index past the top and
//! a slice past the top are `x` in Verilog and a number in `BitVec`.
//!
//! Nothing here is checked by Lean yet, but the model of `ex_formal`'s
//! digit as first printed, which was checked once by hand. The tests hold
//! the generator to its own earlier output; a Lean the build fetches is
//! a later step of issue 2105.
//!
//! The reset follows the netlist. Where the netlist adds the reset port,
//! `Inputs.rst` is a `Bool`, and a reset puts every register back to the
//! value it started at. Where the unit declares `rst` itself, it is an
//! input like any other and the unit's own body answers it. Either way
//! a check, an assumption or a cover point counts only out of reset, as
//! the Verilog's `if (!rst)` gate has it.
//!
//! Covered: one process on one rising clock edge, registers, `In` and
//! `Out` ports on that clock, wires, and the statements `Drive`, `When`,
//! `Case`, `If` and `Check`, each as a test under `lib/lean/` shows it.
//! Everything else is refused with a message that names it, so that a
//! unit the model does not cover fails rather than getting a model that
//! means something else. A unit's every name is written between Lean's
//! guillemets; the model's own names end in a prime.
use super::{Checked, Expr, Lowered, Process, Stmt, Target};
use crate::comp::trace::Kind;
use std::fmt::Write;

/// The Lean text of `l`, in a namespace named after the unit.
///
/// Panics, naming the construct, on a unit the model does not cover.
pub fn lean(unit: &Lowered) -> String {
    // What must be refused before the netlist's own passes see the unit:
    // a loop of wires sends their widths round for ever.
    if let Some(w) = unsupported_raw(unit) {
        panic!(
            "lean: unit `{}` has {w}, which the Lean model does not cover",
            unit.name
        );
    }
    let l = unit.escaped();
    let (procs, wires, temps) = l.hoisted();
    // A temporary the netlist hoists, a slice or a bit of a computed
    // value or a signed product, has no test here: refused.
    if let Some((t, _, _)) = temps.first() {
        panic!(
            "lean: unit `{}` has a value the netlist hoists into a \
             temporary, `{t}`, which the Lean model does not cover",
            l.name
        );
    }
    // Every computed value with the width it is declared at.
    let comb: Vec<(String, usize, Expr)> = wires
        .iter()
        .map(|(n, e)| (n.clone(), l.ewidth(e), e.clone()))
        .collect();
    refuse_unsupported(&l, &procs, &comb);
    let m = Model { l: &l };
    m.print(&procs[0], &comb)
}

/// What the unit as `#[lower]` gave it has that the model does not
/// cover, found before the netlist's passes run, or `None`.
fn unsupported_raw(l: &Lowered) -> Option<String> {
    if l.foreign.is_some() {
        return Some("a foreign module".to_string());
    }
    if !l.instances.is_empty()
        || !l.nets.is_empty()
        || !l.unregistered.is_empty()
    {
        return Some("children".to_string());
    }
    if !l.groups.is_empty() {
        return Some("a port group".to_string());
    }
    if l.procs.len() != 1 {
        return Some("not exactly one process".to_string());
    }
    // Before the netlist's passes, which make an if with no condition
    // its else.
    if l.procs[0].body.iter().any(empty_if) {
        return Some("an if with no condition".to_string());
    }
    let ns = camel(&l.name);
    if !plain(&ns) || SHADOWED.contains(&ns.as_str()) {
        return Some(format!("a name that gives the namespace `{ns}`"));
    }
    let wires: Vec<(String, usize, Expr)> = l
        .wires
        .iter()
        .map(|(n, e)| (n.clone(), 0, e.clone()))
        .collect();
    if let Some(why) = bad_reset(l, &wires) {
        return Some(why);
    }
    // A loop of wires, by name.
    let mut done: Vec<&str> = Vec::new();
    while done.len() < l.wires.len() {
        let before = done.len();
        for (n, e) in &l.wires {
            if done.contains(&n.as_str()) {
                continue;
            }
            let mut names = Vec::new();
            e.names_into(&mut names);
            if names.iter().all(|m| {
                !l.wires.iter().any(|(w, _)| w == m)
                    || done.contains(&m.as_str())
            }) {
                done.push(n);
            }
        }
        if done.len() == before {
            return Some("wires that form a loop".to_string());
        }
    }
    let all: Vec<&Expr> = l
        .wires
        .iter()
        .map(|(_, e)| e)
        .chain(exprs(&l.procs[0].body))
        .collect();
    all.iter().find_map(|e| shape(l, e))
}

/// What `e` holds that has no test: a cast, a signed product, or a
/// slice, a bit or an extension of a computed value.
fn shape(l: &Lowered, e: &Expr) -> Option<String> {
    let named = |x: &Expr| matches!(x, Expr::Name(_));
    match e {
        Expr::Cast(..) => Some("a cast".to_string()),
        Expr::Bin("*", a, b)
            if matches!(**a, Expr::Sext(..))
                || matches!(**b, Expr::Sext(..)) =>
        {
            Some("a signed product".to_string())
        }
        Expr::Slice(a, ..) | Expr::Sext(a, _) | Expr::Zext(a, _)
            if !named(a) =>
        {
            Some("a slice or an extension of a computed value".to_string())
        }
        // A computed value's bit only as the writer's bit of a one-bit
        // value at a number.
        Expr::Index(a, i)
            if !named(a)
                && (!matches!(**i, Expr::Num(_)) || l.ewidth(a) != 1) =>
        {
            Some("a bit of a computed value".to_string())
        }
        Expr::Name(_) | Expr::Num(_) | Expr::Bits(..) => None,
        Expr::Bin(_, a, b) | Expr::Cat(a, b) | Expr::Index(a, b) => {
            shape(l, a).or_else(|| shape(l, b))
        }
        Expr::Cond(c, a, b) => {
            shape(l, c).or_else(|| shape(l, a)).or_else(|| shape(l, b))
        }
        Expr::Not(a)
        | Expr::Slice(a, ..)
        | Expr::Sext(a, _)
        | Expr::Zext(a, _) => shape(l, a),
    }
}

/// What a unit the model does not cover has, or `None`.
fn unsupported(
    l: &Lowered,
    procs: &[Process],
    comb: &[(String, usize, Expr)],
) -> Option<String> {
    let proc_ok = procs.len() == 1;
    let why = if l.foreign.is_some() {
        "a foreign module".to_string()
    } else if !l.instances.is_empty()
        || !l.nets.is_empty()
        || !l.unregistered.is_empty()
    {
        "children".to_string()
    } else if !l.groups.is_empty() {
        "a port group".to_string()
    } else if !proc_ok {
        "not exactly one process".to_string()
    } else if procs[0].falling {
        "a falling edge".to_string()
    } else if let Some((n, k, _, _)) =
        l.fields.iter().find(|(_, k, _, _)| *k != Some(Kind::Reg))
    {
        match k {
            Some(Kind::Mem) => format!("a memory `{n}`"),
            _ => format!("a field `{n}` that is not a register"),
        }
    } else if !l.async_regs.is_empty() {
        "a synchroniser's registers".to_string()
    } else if !l.arrays.is_empty() {
        "an array of registers".to_string()
    } else if !l.aliases.is_empty() || !l.axi_ports.is_empty() {
        "a port traced or written under another name".to_string()
    } else if let Some((n, _, _, _)) = l
        .ports
        .iter()
        .find(|(_, k, _, _)| !matches!(k, Kind::In | Kind::Out))
    {
        format!("a channel or pad port `{n}`")
    } else if let Some((n, _, _, c)) =
        l.ports.iter().find(|(_, _, _, c)| *c != procs[0].clock)
    {
        format!("a port `{n}` on another clock, `{c}`")
    } else if procs[0].body.iter().any(has_guard) {
        "a guard (several waits)".to_string()
    } else if let Some(n) = cond_out(l, &procs[0].body) {
        format!(
            "an output `{n}` driven under a condition, which the netlist \
             writes as an unconditional assign"
        )
    } else if let Some(n) = twice_out(l, &procs[0].body) {
        format!("an output `{n}` driven more than once")
    } else if let Some(n) = undriven_out(l, &procs[0].body) {
        format!("an output `{n}` that is never driven")
    } else if procs[0].body.iter().any(empty_if) {
        "an if with no condition".to_string()
    } else if let Some(why) = bad_reset(l, comb) {
        why
    } else if comb
        .iter()
        .map(|(_, _, e)| e)
        .chain(exprs(&procs[0].body))
        .any(|e| num_in(e, false))
    {
        "an unsized number in a concatenation or a bit select".to_string()
    } else {
        return None;
    };
    Some(why)
}

fn refuse_unsupported(
    l: &Lowered,
    procs: &[Process],
    comb: &[(String, usize, Expr)],
) {
    if let Some(w) = unsupported(l, procs, comb) {
        panic!(
            "lean: unit `{}` has {w}, which the Lean model does not cover",
            l.name
        );
    }
    let ns = camel(&l.name);
    if !plain(&ns) || SHADOWED.contains(&ns.as_str()) {
        panic!(
            "lean: unit `{}` gives the namespace `{ns}`, which Lean cannot \
             take",
            l.name
        );
    }
    // Every name the model binds: none may be one the model itself
    // reads, nor two of them the same.
    let mut seen: Vec<&str> = Vec::new();
    let names = l
        .fields
        .iter()
        .map(|(n, _, _, _)| *n)
        .chain(l.ports.iter().map(|(n, _, _, _)| n.as_str()))
        .chain(comb.iter().map(|(n, _, _)| n.as_str()));
    for n in names {
        if !plain(n) || SHADOWED.contains(&n) || n == ns {
            panic!(
                "lean: unit `{}` has a name `{n}` the Lean model cannot bind",
                l.name
            );
        }
        if seen.contains(&n) {
            panic!("lean: unit `{}` has the name `{n}` twice", l.name);
        }
        seen.push(n);
    }
}

/// Whether `s` is a name made of ASCII letters, digits and `_`, not
/// starting with a digit.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Why the unit's `rst` is not the one-bit input or the added reset
/// the model knows, or `None`.
fn bad_reset(l: &Lowered, comb: &[(String, usize, Expr)]) -> Option<String> {
    let r = crate::comp::RESET_NAME;
    if l.ports
        .iter()
        .any(|(n, k, w, _)| n == r && (*k != Kind::In || *w != 1))
    {
        return Some(format!("a port `{r}` that is not a one-bit input"));
    }
    if l.fields.iter().any(|(n, _, _, _)| *n == r)
        || comb.iter().any(|(n, _, _)| n == r)
    {
        return Some(format!("a register or wire named `{r}`"));
    }
    None
}

/// Whether `s` holds an `if` with no condition, at any depth.
fn empty_if(s: &Stmt) -> bool {
    match s {
        Stmt::If(arms, els) => {
            arms.is_empty()
                || arms.iter().any(|(_, ss)| ss.iter().any(empty_if))
                || els.iter().any(empty_if)
        }
        _ => false,
    }
}

/// Every expression a body reads: conditions, driven values and checks.
fn exprs(body: &[Stmt]) -> Vec<&Expr> {
    let mut out = Vec::new();
    fn walk<'a>(s: &'a Stmt, out: &mut Vec<&'a Expr>) {
        match s {
            Stmt::Drive(_, e) | Stmt::Guard(e) | Stmt::Check(_, e, _) => {
                out.push(e)
            }
            Stmt::When(c, a, b) => {
                out.push(c);
                out.extend(a.iter().chain(b).map(|(_, e)| e));
            }
            Stmt::Case(arms) => {
                for (c, ds) in arms {
                    out.push(c);
                    out.extend(ds.iter().map(|(_, e)| e));
                }
            }
            Stmt::If(arms, els) => {
                for (c, ss) in arms {
                    out.push(c);
                    ss.iter().for_each(|s| walk(s, out));
                }
                els.iter().for_each(|s| walk(s, out));
            }
        }
    }
    body.iter().for_each(|s| walk(s, &mut out));
    out
}

/// Whether `e` has a number inside a concatenation or the value a bit
/// is selected from, at any depth (`inside`: below one already).
fn num_in(e: &Expr, inside: bool) -> bool {
    match e {
        Expr::Num(_) => inside,
        Expr::Name(_) | Expr::Bits(..) => false,
        Expr::Cat(a, b) => num_in(a, true) || num_in(b, true),
        Expr::Index(a, i) => {
            num_in(a, true) || (!matches!(**i, Expr::Num(_)) && num_in(i, true))
        }
        Expr::Bin(_, a, b) => num_in(a, inside) || num_in(b, inside),
        Expr::Cond(c, a, b) => {
            num_in(c, inside) || num_in(a, inside) || num_in(b, inside)
        }
        Expr::Not(a)
        | Expr::Slice(a, _, _)
        | Expr::Sext(a, _)
        | Expr::Zext(a, _)
        | Expr::Cast(a, _) => num_in(a, inside),
    }
}

fn has_guard(s: &Stmt) -> bool {
    match s {
        Stmt::Guard(_) => true,
        Stmt::If(arms, els) => {
            arms.iter().any(|(_, ss)| ss.iter().any(has_guard))
                || els.iter().any(has_guard)
        }
        _ => false,
    }
}

/// The outputs `s` drives, and under a condition or not.
fn outs_driven<'a>(
    l: &Lowered,
    s: &'a Stmt,
    under: bool,
    out: &mut Vec<(&'a str, bool)>,
) {
    let mut push = |t: &'a Target, c: bool| {
        if let Target::Name(n) = t {
            if !l.is_reg(n) {
                out.push((n.as_str(), c));
            }
        }
    };
    match s {
        Stmt::Drive(t, _) => push(t, under),
        Stmt::When(_, a, b) => {
            a.iter().chain(b).for_each(|(t, _)| push(t, true))
        }
        Stmt::Case(arms) => arms
            .iter()
            .flat_map(|(_, ds)| ds)
            .for_each(|(t, _)| push(t, true)),
        Stmt::If(arms, els) => {
            for s in arms.iter().flat_map(|(_, ss)| ss).chain(els) {
                outs_driven(l, s, true, out);
            }
        }
        Stmt::Guard(_) | Stmt::Check(..) => {}
    }
}

fn all_outs<'a>(l: &Lowered, body: &'a [Stmt]) -> Vec<(&'a str, bool)> {
    let mut out = Vec::new();
    for s in body {
        outs_driven(l, s, false, &mut out);
    }
    out
}

fn undriven_out<'a>(l: &'a Lowered, body: &[Stmt]) -> Option<&'a str> {
    let outs = all_outs(l, body);
    l.ports
        .iter()
        .filter(|(_, k, _, _)| *k == Kind::Out)
        .map(|(n, _, _, _)| n.as_str())
        .find(|n| !outs.iter().any(|(m, _)| m == n))
}

fn cond_out<'a>(l: &Lowered, body: &'a [Stmt]) -> Option<&'a str> {
    all_outs(l, body)
        .into_iter()
        .find(|(_, c)| *c)
        .map(|(n, _)| n)
}

fn twice_out<'a>(l: &Lowered, body: &'a [Stmt]) -> Option<&'a str> {
    let outs = all_outs(l, body);
    outs.iter()
        .enumerate()
        .find(|(i, (n, _))| outs[..*i].iter().any(|(m, _)| m == n))
        .map(|(_, (n, _))| *n)
}

/// The width the writer's `vnum` gives `k` beside a value `w` wide.
fn vnum_width(k: u128, w: usize) -> usize {
    w.max(128 - k.leading_zeros() as usize).max(1)
}

/// `s`, `from` bits wide, zero-extended to `to`.
fn ext(s: String, from: usize, to: usize) -> String {
    assert!(
        from <= to,
        "lean: a value of {from} bits in a context of {to}"
    );
    if from == to {
        s
    } else {
        format!("({}.setWidth {to})", atom(s))
    }
}

/// `s` as the receiver of a method call: as it is when it is a name
/// or a whole expression in parentheses, else in parentheses, so that a
/// literal such as `2#8` is never read as `2#(8.toNat)`.
fn atom(s: String) -> String {
    let whole = s.starts_with('(') && s.ends_with(')') && {
        let mut depth = 0i32;
        let mut closed_early = false;
        for (k, c) in s.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 && k + 1 < s.len() {
                        closed_early = true;
                    }
                }
                _ => {}
            }
        }
        !closed_early
    };
    let name = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
        || (s.starts_with('\u{ab}') && s.ends_with('\u{bb}'));
    if whole || name {
        s
    } else {
        format!("({s})")
    }
}

/// A truth value as one bit.
fn bit(b: String) -> String {
    format!("(BitVec.ofBool {b})")
}

/// A Lean `BitVec` literal from bits, most significant first.
fn bits_lit(bits: &str, w: usize) -> String {
    if !bits.contains('1') {
        format!("0#{w}")
    } else {
        format!("0b{bits}#{w}")
    }
}

struct Model<'a> {
    l: &'a Lowered,
}

impl Model<'_> {
    fn name(&self) -> String {
        self.l.name.clone()
    }

    /// A number the writer prints unsized: a 32-bit decimal.
    fn unsized_num(&self, k: u128) {
        assert!(
            k < 1 << 31,
            "lean: unit `{}` has the number {k} where the netlist writes it \
             unsized, beyond what a 32-bit decimal holds",
            self.name()
        );
    }

    /// The width of an operand of a binary operator or a choice whose
    /// other operand has `other`: a number takes the writer's width.
    fn side_w(&self, x: &Expr, w: usize) -> usize {
        match x {
            Expr::Num(k) if w > 0 => vnum_width(*k, w),
            x => self.sw(x),
        }
    }

    /// The operand `x` of an operator whose operands' widths are `w`, at
    /// the width `cw` of its context.
    fn side(&self, x: &Expr, w: usize, cw: usize) -> String {
        match x {
            Expr::Num(k) if w > 0 => format!("{k}#{cw}"),
            x => self.at(x, cw),
        }
    }

    /// The width Verilog gives `e` as the writer prints it, by itself.
    fn sw(&self, e: &Expr) -> usize {
        let l = self.l;
        match e {
            Expr::Name(n) => l.width(n),
            Expr::Num(_) => 32,
            Expr::Bits(w, _) => *w,
            Expr::Bin("<s", ..) => 1,
            Expr::Bin(">>>", a, _) => self.sw(a),
            Expr::Bin(
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||",
                ..,
            ) => 1,
            Expr::Bin(op, a, b) => {
                let w = l.ewidth(a).max(l.ewidth(b));
                match *op {
                    "<<" | ">>" => self.side_w(a, w),
                    _ => self.side_w(a, w).max(self.side_w(b, w)),
                }
            }
            Expr::Not(a) if a.is_bool() => 1,
            Expr::Not(a) => self.sw(a),
            Expr::Cond(_, a, b) => {
                let w = l.ewidth(a).max(l.ewidth(b));
                self.side_w(a, w).max(self.side_w(b, w))
            }
            Expr::Index(..) => 1,
            Expr::Slice(_, _, len) => *len,
            Expr::Cat(a, b) => self.sw(a) + self.sw(b),
            Expr::Sext(a, m) | Expr::Zext(a, m) => match l.ewidth(a) {
                n if n >= *m || n == 0 => self.sw(a),
                _ => *m,
            },
            Expr::Cast(..) => self.refuse("a cast the netlist did not resolve"),
        }
    }

    fn refuse(&self, what: &str) -> ! {
        panic!(
            "lean: unit `{}` has {what}, which the Lean model does not cover",
            self.name()
        )
    }

    /// `e` evaluated by itself, at its own width.
    fn own(&self, e: &Expr) -> String {
        self.at(e, self.sw(e))
    }

    /// Whether `e`, by itself, is not nought: a Lean `Bool`.
    fn truth(&self, e: &Expr) -> String {
        format!("({} != 0#{})", self.own(e), self.sw(e))
    }

    /// The value Verilog gives `e` in a context `w` bits wide, which is
    /// at least `sw(e)`.
    fn at(&self, e: &Expr, w: usize) -> String {
        let l = self.l;
        match e {
            Expr::Name(n) => ext(id(n), l.width(n), w),
            Expr::Num(k) => {
                self.unsized_num(*k);
                format!("{k}#{w}")
            }
            Expr::Bits(bw, b) => ext(bits_lit(b, *bw), *bw, w),
            // Only where `assign` takes them whole.
            Expr::Bin("<s" | ">>>", ..) => self.refuse(
                "a signed operator inside another expression or widened",
            ),
            Expr::Bin(op, a, b) => {
                let ws = l.ewidth(a).max(l.ewidth(b));
                if ws == 0 {
                    self.refuse("an operator between two unsized numbers");
                }
                match *op {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                        let m = self.side_w(a, ws).max(self.side_w(b, ws));
                        let (x, y) = (self.side(a, ws, m), self.side(b, ws, m));
                        let c = match *op {
                            "==" => format!("({x} == {y})"),
                            "!=" => format!("({x} != {y})"),
                            "<" => format!("(BitVec.ult {x} {y})"),
                            ">" => format!("(BitVec.ult {y} {x})"),
                            "<=" => format!("(BitVec.ule {x} {y})"),
                            _ => format!("(BitVec.ule {y} {x})"),
                        };
                        ext(bit(c), 1, w)
                    }
                    "&&" | "||" => {
                        let t = |x: &Expr| {
                            let xw = self.side_w(x, ws);
                            format!("({} != 0#{xw})", self.side(x, ws, xw))
                        };
                        let c = if *op == "&&" { "&&" } else { "||" };
                        ext(bit(format!("({} {c} {})", t(a), t(b))), 1, w)
                    }
                    "<<" | ">>" => {
                        let bw = self.side_w(b, ws);
                        let amount = self.side(b, ws, bw);
                        let o = if *op == "<<" { "<<<" } else { ">>>" };
                        let amount = atom(amount);
                        format!("({} {o} {amount}.toNat)", self.side(a, ws, w))
                    }
                    "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" => {
                        let (x, y) = (self.side(a, ws, w), self.side(b, ws, w));
                        let o = match *op {
                            "&" => "&&&",
                            "|" => "|||",
                            "^" => "^^^",
                            o => o,
                        };
                        format!("({x} {o} {y})")
                    }
                    o => self.refuse(&format!("the operator `{o}`")),
                }
            }
            Expr::Not(a) if a.is_bool() => {
                ext(bit(format!("({} == 0#{})", self.own(a), self.sw(a))), 1, w)
            }
            Expr::Not(a) => format!("(~~~{})", self.at(a, w)),
            Expr::Cond(c, a, b) => {
                let ws = l.ewidth(a).max(l.ewidth(b));
                let side = |x: &Expr| match x {
                    Expr::Num(k) if ws == 0 => {
                        self.unsized_num(*k);
                        format!("{k}#{w}")
                    }
                    x => self.side(x, ws, w),
                };
                format!(
                    "(if {} then {} else {})",
                    self.truth(c),
                    side(a),
                    side(b)
                )
            }
            // The writer's bit of a one-bit value is the value itself,
            // or nought past it.
            Expr::Index(a, i)
                if l.ewidth(a) == 1 && matches!(**i, Expr::Num(_)) =>
            {
                if self.sw(a) != 1 {
                    self.refuse(
                        "a bit of a value the netlist and Verilog size apart",
                    );
                }
                if matches!(**i, Expr::Num(0)) {
                    ext(self.own(a), 1, w)
                } else {
                    format!("0#{w}")
                }
            }
            Expr::Index(a, i) => {
                let at = match &**i {
                    Expr::Num(k) => k.to_string(),
                    i => format!("{}.toNat", atom(self.own(i))),
                };
                let x = atom(self.own(a));
                ext(bit(format!("({x}.getLsbD {at})")), 1, w)
            }
            Expr::Slice(a, lo, len) => ext(
                format!("({}.extractLsb' {lo} {len})", atom(self.own(a))),
                *len,
                w,
            ),
            Expr::Cat(a, b) => {
                if matches!(**a, Expr::Num(_)) || matches!(**b, Expr::Num(_)) {
                    self.refuse("an unsized number in a concatenation");
                }
                ext(
                    format!("({} ++ {})", self.own(a), self.own(b)),
                    self.sw(e),
                    w,
                )
            }
            Expr::Sext(a, m) | Expr::Zext(a, m) => match l.ewidth(a) {
                n if n >= *m || n == 0 => self.at(a, w),
                n => {
                    if self.sw(a) != n {
                        self.refuse(
                            "an extension of a value whose width the \
                             netlist and Verilog see apart",
                        );
                    }
                    let f = if matches!(e, Expr::Sext(..)) {
                        "signExtend"
                    } else {
                        "setWidth"
                    };
                    ext(format!("({}.{f} {m})", atom(self.own(a))), *m, w)
                }
            },
            Expr::Cast(..) => self.refuse("a cast the netlist did not resolve"),
        }
    }

    /// `e` assigned to something `w` bits wide: evaluated at the wider of
    /// the two, then cut to `w`.
    fn assign(&self, e: &Expr, w: usize) -> String {
        // `<s` and `>>>` only as the whole of what is assigned, at their
        // operands' own width, none of them a number: the one form the
        // tests cover.
        if let Expr::Bin(op @ ("<s" | ">>>"), a, b) = e {
            let (wa, wb) = (self.sw(a), self.sw(b));
            let num = |x: &Expr| matches!(x, Expr::Num(_));
            let fits = if *op == "<s" {
                w == 1 && wa == wb && self.l.ewidth(a) == wa
            } else {
                w == wa && self.l.ewidth(a) == wa
            };
            if !fits || num(a) || num(b) {
                self.refuse(&format!(
                    "`{op}` beside a number, between two widths or \
                         assigned to another width"
                ));
            }
            let (x, y) = (atom(self.own(a)), atom(self.own(b)));
            return if *op == "<s" {
                bit(format!("(BitVec.slt {x} {y})"))
            } else {
                format!("({x}.sshiftRight {y}.toNat)")
            };
        }
        let cw = w.max(self.sw(e));
        let v = self.at(e, cw);
        if cw > w {
            format!("({}.setWidth {w})", atom(v))
        } else {
            v
        }
    }

    fn print(&self, p: &Process, comb: &[(String, usize, Expr)]) -> String {
        let l = self.l;
        let mut o = String::new();
        let ns = camel(&l.name);
        let reset = crate::comp::RESET_NAME;
        let declared = l
            .ports
            .iter()
            .any(|(n, k, _, _)| n == reset && *k == Kind::In);
        let regs: Vec<(&str, usize)> =
            l.fields.iter().map(|(n, _, w, _)| (*n, *w)).collect();
        let mut ins: Vec<(&str, usize)> = Vec::new();
        let mut outs: Vec<(&str, usize)> = Vec::new();
        for (n, k, w, _) in &l.ports {
            match k {
                Kind::In => ins.push((n.as_str(), *w)),
                _ => outs.push((n.as_str(), *w)),
            }
        }
        let _ = writeln!(
            o,
            "-- Generated by txhdl::netlist::lean from unit `{}`.",
            l.name
        );
        let _ = writeln!(o, "namespace {}\n", id(&ns));
        let added_rst: &[(&str, &str)] =
            if declared { &[] } else { &[(reset, "Bool")] };
        structure(&mut o, "State", &regs, &[]);
        structure(&mut o, "Inputs", &ins, added_rst);
        structure(&mut o, "Outputs", &outs, &[]);
        let _ = writeln!(o, "/-- The registers before the first edge. -/");
        let inits: Vec<String> = regs
            .iter()
            .map(|(n, w)| {
                format!("{} := {}", id(n), bits_lit(l.reg_init(n), *w))
            })
            .collect();
        let _ = writeln!(o, "def init : State := {{ {} }}\n", inits.join(", "));
        let _ = writeln!(
            o,
            "/-- One edge: the state after it, the outputs before it, \
             and\n    whether every check and every assumption held, and \
             which cover\n    points were reached, out of reset. -/"
        );
        let _ = writeln!(
            o,
            "structure Result where\n  state : State\n  out : Outputs\n  \
             asserts : Bool\n  assumes : Bool\n  covers : List String\n"
        );
        let _ = writeln!(o, "/-- One rising edge of `{}`. -/", p.clock);
        let _ = writeln!(
            o,
            "def step (s' : State) (i' : Inputs) : Result := Id.run do"
        );
        for (n, _) in &regs {
            let _ = writeln!(o, "  let {} := s'.{}", id(n), id(n));
        }
        for (n, _) in &ins {
            let _ = writeln!(o, "  let {} := i'.{}", id(n), id(n));
        }
        let in_reset = if declared {
            format!("{} != 0#1", id(reset))
        } else {
            format!("i'.{}", id(reset))
        };
        for (n, w, e) in ordered(l, comb) {
            assert!(
                *w > 0,
                "lean: unit `{}` has a wire `{n}` of no width",
                l.name
            );
            let _ = writeln!(
                o,
                "  let {} : BitVec {w} := {}",
                id(n),
                self.assign(e, *w)
            );
        }
        let _ = writeln!(o, "  let mut n' := s'");
        let defaults: Vec<String> = outs
            .iter()
            .map(|(n, w)| format!("{} := 0#{w}", id(n)))
            .collect();
        let _ = writeln!(
            o,
            "  let mut o' : Outputs := {{ {} }}",
            defaults.join(", ")
        );
        let _ = writeln!(
            o,
            "  let mut asserts' := true\n  let mut assumes' := true"
        );
        let _ = writeln!(o, "  let mut covers' : List String := []");
        for st in &p.body {
            self.stmt(&mut o, st, "  ");
        }
        let _ = writeln!(o, "  if {in_reset} then");
        if !declared {
            let _ = writeln!(o, "    n' := {}.init", id(&ns));
        }
        let _ = writeln!(
            o,
            "    asserts' := true\n    assumes' := true\n    covers' := []"
        );
        let _ = writeln!(
            o,
            "  return {{ state := n', out := o', asserts := asserts', \
             assumes := assumes', covers := covers' }}\n"
        );
        let _ = writeln!(o, "/-- The outputs of a run, edge by edge. -/");
        let _ = writeln!(
            o,
            "def run : State -> List Inputs -> List Outputs\n  \
             | _, [] => []\n  \
             | s, i :: is => (step s i).out :: run (step s i).state \
             is\n"
        );
        let _ = writeln!(o, "end {}", id(&ns));
        o
    }

    fn drive(&self, o: &mut String, t: &Target, e: &Expr, ind: &str) {
        match t {
            Target::Name(n) => {
                let v = self.assign(e, self.l.width(n));
                let to = if self.l.is_reg(n) { "n'" } else { "o'" };
                let name = id(n);
                let _ =
                    writeln!(o, "{ind}{to} := {{ {to} with {name} := {v} }}");
            }
            Target::Word(..) => self.refuse("a memory write"),
        }
    }

    fn drives(&self, o: &mut String, ds: &[(Target, Expr)], ind: &str) {
        for (t, e) in ds {
            self.drive(o, t, e, ind);
        }
        if ds.is_empty() {
            let _ = writeln!(o, "{ind}pure ()");
        }
    }

    fn stmt(&self, o: &mut String, st: &Stmt, ind: &str) {
        let inner = format!("{ind}  ");
        match st {
            Stmt::Drive(t, e) => self.drive(o, t, e, ind),
            Stmt::When(c, a, b) => {
                let _ = writeln!(o, "{ind}if {} then", self.truth(c));
                self.drives(o, a, &inner);
                if !b.is_empty() {
                    let _ = writeln!(o, "{ind}else");
                    self.drives(o, b, &inner);
                }
            }
            Stmt::Case(arms) => {
                for (k, (c, ds)) in arms.iter().enumerate() {
                    let kw = if k == 0 { "if" } else { "else if" };
                    let _ = writeln!(o, "{ind}{kw} {} then", self.truth(c));
                    self.drives(o, ds, &inner);
                }
            }
            Stmt::If(arms, els) => {
                for (k, (c, ss)) in arms.iter().enumerate() {
                    let kw = if k == 0 { "if" } else { "else if" };
                    let _ = writeln!(o, "{ind}{kw} {} then", self.truth(c));
                    for s in ss {
                        self.stmt(o, s, &inner);
                    }
                    let _ = writeln!(o, "{inner}pure ()");
                }
                if !els.is_empty() {
                    let _ = writeln!(o, "{ind}else");
                    for s in els {
                        self.stmt(o, s, &inner);
                    }
                    let _ = writeln!(o, "{inner}pure ()");
                }
            }
            Stmt::Check(k, c, m) => {
                let v = self.truth(c);
                let m = m.replace('\n', " ");
                let _ = match k {
                    Checked::Assert => {
                        writeln!(o, "{ind}asserts' := asserts' && {v} -- {m}")
                    }
                    Checked::Assume => {
                        writeln!(o, "{ind}assumes' := assumes' && {v} -- {m}")
                    }
                    Checked::Cover => {
                        writeln!(
                            o,
                            "{ind}if {v} then covers' := {} :: covers'",
                            lean_str(&m)
                        )
                    }
                };
            }
            Stmt::Guard(_) => self.refuse("a guard (several waits)"),
        }
    }
}

fn structure(
    o: &mut String,
    name: &str,
    fs: &[(&str, usize)],
    extra: &[(&str, &str)],
) {
    let _ = writeln!(o, "structure {name} where");
    for (n, w) in fs {
        let _ = writeln!(o, "  {} : BitVec {w}", id(n));
    }
    for (n, t) in extra {
        let _ = writeln!(o, "  {} : {t}", id(n));
    }
    let _ = writeln!(o, "deriving Repr, DecidableEq\n");
}

/// The computed values in an order where each comes after those it
/// reads.
fn ordered<'a>(
    l: &Lowered,
    comb: &'a [(String, usize, Expr)],
) -> Vec<&'a (String, usize, Expr)> {
    let mut done: Vec<&String> = Vec::new();
    let mut out = Vec::new();
    while out.len() < comb.len() {
        let before = out.len();
        for c in comb {
            let (n, _, e) = c;
            if done.contains(&n) {
                continue;
            }
            let mut names = Vec::new();
            e.names_into(&mut names);
            let ready = names.iter().all(|m| {
                !comb.iter().any(|(w, _, _)| w == m) || done.contains(&m)
            });
            if ready {
                done.push(n);
                out.push(c);
            }
        }
        assert!(
            out.len() > before,
            "lean: the wires of `{}` form a loop",
            l.name
        );
    }
    out
}

/// A Lean string literal.
fn lean_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The names the model itself reads inside `step`, which a unit's name
/// would hide: refused rather than quoted.
const SHADOWED: &[&str] = &[
    "BitVec", "Bool", "Id", "List", "Outputs", "Inputs", "State", "Result",
    "String", "decide", "false", "pure", "true",
];

/// A name of the unit as a Lean identifier: always between Lean's
/// guillemets, so that no word Lean keeps for itself can be one. A name
/// is only ever ASCII letters, digits and `_` (`plain`), which the
/// guillemets hold.
fn id(n: &str) -> String {
    format!("\u{ab}{n}\u{bb}")
}

fn camel(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests;
