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
//! - `<s` and `>>>`, which the writer marks `$signed`, are admitted only
//!   in the forms the gate's table lists.
//! - A number beside a value of known width is written at that width, or
//!   wider when it needs more bits, as the writer's `vnum` does. Elsewhere
//!   one below 2^31 is Verilog's unsized decimal, 32 bits wide and signed.
//!   One of 2^31 or more is written at its own width there, which the
//!   model does not have, so it is refused.
//! - A condition, of an `if`, a choice, `&&`, `||` or a check, holds when
//!   it is not nought.
//! - An assignment cuts its value to the width of what it drives.
//!
//! Where the two still differ, the model is total and the Verilog is
//! not: a division or remainder by nought is `x` in Verilog and a number
//! in `BitVec`.
//!
//! Every model the tests hold the generator to, under `lib/lean/`, is
//! elaborated by Lean 4.36.0 in the build, `//lib:lean_models_test`:
//! Lean accepts each with no error, `sorry` or warning. That shows each
//! model is well formed Lean, not that it means what the Verilog means.
//! [`lean_replay`] is that check, for one run: it states that the model
//! starts where the run started, and that on every edge, resets
//! included, it gives the run's registers, memories' words and outputs
//! and its checks and assumptions hold; Lean proves it. It says nothing
//! of inputs the run did not take. So far `ex_formal`'s digit,
//! `ex_mem`'s scratchpad, `ex_with`'s table, `ex_cheat`'s counter,
//! `ex_reset`'s ticker, `ex_start`'s shell with its ticker inside,
//! `ex_subfield`'s unit and `ex_wide`'s accumulator are replayed.
//! `ex_cast`'s ring, a memory of 256 words, is admitted and not
//! replayed, since its replay is minutes of Lean's kernel.
//!
//! A channel port is held as the three plain ports the Verilog writer
//! declares for it, `_data`, `_valid` and `_ready`, each a value per
//! edge; the handshake between two units is not modelled. A replay of a
//! unit with a sending end compares the sender's data only where the
//! run recorded its valid high, as the Verilog testbench does.
//!
//! A memory is a `Vector` of its words in `State`, starting at the
//! words `Mem::with` gave it, given once, and nought after them, as the
//! writer's `initial` loop has it. It is read and written only at an
//! address that cannot fall outside it, a name whose every value is
//! below the number of words or a number below it, since a read outside
//! is `x` in Verilog; a bit of a name is held to the same. A read sees
//! the words before the edge; a write is of a whole word, for the next
//! edge, where a register's drive is admitted, and two writes on one
//! edge land in order, the last winning, as two non-blocking
//! assignments do.
//!
//! The reset follows the netlist. Where the netlist adds the reset port,
//! `Inputs.rst` is a `Bool`, and a reset puts every register back to the
//! value it started at and leaves every memory as it was before the
//! edge, dropping a write made under it. Where the unit declares `rst`
//! itself, it is an input like any other and the unit's own body
//! answers it. Either way a check, an assumption or a cover point counts
//! only out of reset, as the Verilog's `if (!rst)` gate has it.
//!
//! A unit of children and nothing else is a model of models (issue 2112):
//! each child is printed as it prints alone, and the parent's `State`
//! holds theirs, its `init` theirs, and its `step` calls theirs with the
//! inputs the netlist writer joins to each child's ports. A child's input
//! may be tied to a constant, a wire of the parent's that holds the
//! writer's own bits and is read by nothing but child inputs; the call
//! passes the literal. Only a unit that has no logic of its own, no other
//! wire and no unregistered channel between its children, and children
//! the gate admits on their own, is admitted; [`wiring`] says why for any
//! other.
//!
//! What the model admits is the closed table of one function, `gate`,
//! which runs on the unit as the printer sees it and refuses, naming its
//! kind, the first node in no row. Every row has a model under
//! `lib/lean/`. A unit's every name is written between Lean's
//! guillemets; the model's own names end in a prime.
use super::{Checked, Expr, Lowered, Process, Stmt, Target};
use crate::comp::trace::Kind;
use std::fmt::Write;

/// The Lean text of `l`, in a namespace named after the unit.
///
/// Panics, naming what it found, on a unit the gate does not admit.
pub fn lean(unit: &Lowered) -> String {
    if !unit.instances.is_empty() {
        return match wiring(unit) {
            Ok(c) => comp_lean(&c),
            Err(why) => panic!(
                "lean: unit `{}` has {why}, which the Lean model does not \
                 cover",
                unit.name
            ),
        };
    }
    let (l, procs, wires) = match admitted(unit) {
        Ok((l, procs, wires, _)) => (l, procs, wires),
        Err(why) => panic!(
            "lean: unit `{}` has {why}, which the Lean model does not cover",
            unit.name
        ),
    };
    let comb: Vec<(String, usize, Expr)> = wires
        .iter()
        .map(|(n, e)| (n.clone(), l.ewidth(e), e.clone()))
        .collect();
    let m = Model { l: &l };
    m.print(&procs[0], &comb)
}

/// A value in a replay: a `u128`, or, for a value wider than 128 bits,
/// its limbs, low first, as `U::limbs` gives them.
pub trait ReplayValue {
    /// The value's limbs, low first.
    fn limbs(&self) -> Vec<u128>;
}

impl ReplayValue for u128 {
    fn limbs(&self) -> Vec<u128> {
        vec![*self]
    }
}

impl ReplayValue for Vec<u128> {
    fn limbs(&self) -> Vec<u128> {
        self.clone()
    }
}

/// The widest value in an expression, its own or any part's, at the
/// widths the model gives them, for Lean's threshold for powers of two.
fn widest_in(l: &Lowered, e: &Expr) -> usize {
    let parts: Vec<&Expr> = match e {
        Expr::Name(_) | Expr::Num(_) | Expr::Bits(..) => vec![],
        Expr::Not(a)
        | Expr::Slice(a, ..)
        | Expr::Sext(a, _)
        | Expr::Zext(a, _)
        | Expr::Cast(a, _)
        | Expr::Raw(a) => vec![a],
        Expr::Bin(_, a, b) | Expr::Index(a, b) | Expr::Cat(a, b) => {
            vec![a, b]
        }
        Expr::Cond(a, b, c) => vec![a, b, c],
    };
    parts
        .into_iter()
        .map(|p| widest_in(l, p))
        .fold(l.ewidth(e), usize::max)
}

/// The widest value a statement reads or writes, in all of its parts.
fn widest_at(l: &Lowered, s: &Stmt) -> usize {
    let drive = |(t, e): &(Target, Expr)| {
        let at = match t {
            Target::Word(_, a) => widest_in(l, a),
            _ => 0,
        };
        at.max(widest_in(l, e))
    };
    match s {
        Stmt::Drive(Target::Word(_, a), e) => {
            widest_in(l, a).max(widest_in(l, e))
        }
        Stmt::Drive(_, e) => widest_in(l, e),
        Stmt::When(c, a, b) => a
            .iter()
            .chain(b)
            .map(drive)
            .fold(widest_in(l, c), usize::max),
        Stmt::Case(arms) => arms
            .iter()
            .map(|(c, ds)| {
                ds.iter().map(drive).fold(widest_in(l, c), usize::max)
            })
            .max()
            .unwrap_or(0),
        Stmt::If(arms, els) => arms
            .iter()
            .map(|(c, ss)| {
                ss.iter()
                    .map(|s| widest_at(l, s))
                    .fold(widest_in(l, c), usize::max)
            })
            .chain(els.iter().map(|s| widest_at(l, s)))
            .max()
            .unwrap_or(0),
        Stmt::Check(_, c, _) | Stmt::Guard(c) => widest_in(l, c),
    }
}

/// Whether limbs, low first, hold no bit at or above `w`.
fn fits(ls: &[u128], w: usize) -> bool {
    ls.iter().enumerate().all(|(i, v)| {
        let lo = 128 * i;
        if lo >= w {
            *v == 0
        } else {
            w - lo >= 128 || v >> (w - lo) == 0
        }
    })
}

/// Limbs, low first, as a Lean number: in decimal when the value fits
/// one limb, as a `u128` has always been printed, and in hex past it.
fn nat(ls: &[u128]) -> String {
    let top = ls.iter().rposition(|v| *v != 0).unwrap_or(0);
    if top == 0 {
        return format!("{}", ls.first().copied().unwrap_or(0));
    }
    let mut s = format!("0x{:x}", ls[top]);
    for v in ls[..top].iter().rev() {
        s.push_str(&format!("{v:032x}"));
    }
    s
}

/// One edge of a run, for [`lean_replay`], by name. A name is the
/// unit's own, as the model prints it. A value is a `u128`, or for a
/// unit with a value wider than 128 bits, every value is limbs.
pub struct Cycle<V: ReplayValue = u128> {
    /// Each input's value at the edge. A unit that declares `rst` has
    /// it here; a unit the netlist adds the reset to has not.
    pub inputs: Vec<(&'static str, V)>,
    /// Whether the reset was asserted at the edge.
    pub reset: bool,
    /// Each register's value after the edge.
    pub state: Vec<(&'static str, V)>,
    /// Each memory's words after the edge, all of them, in order.
    pub words: Vec<(&'static str, Vec<u128>)>,
    /// Each output's value the edge drove.
    pub outputs: Vec<(&'static str, V)>,
}

/// The replay of a run in Lean (issue 2105). Printed after the unit's
/// model, in its namespace, it lists the registers the run started
/// from and the run's inputs and resets edge by edge, and states two
/// theorems, which Lean proves by `decide`, evaluating the run in its
/// kernel:
///
/// - `replay_init`: the model's `init` is the registers the run started
///   from;
/// - `replay`: on every edge, from `init`, the model's `step` gives the
///   registers and the outputs the run recorded, and its checks and its
///   assumptions hold, as they held in the run, which panics on a check
///   or an assumption that fails.
///
/// It shows that the model agrees with the run on that run's inputs and
/// resets, and nothing about any other input.
///
/// Panics on a unit the gate does not admit; on a run of no edges; on a
/// name the unit has not, a name given twice and a name left out; on a
/// value wider than its port or register; and, for a unit that declares
/// `rst`, on an edge whose `reset` is not its `rst` input.
pub fn lean_replay<V: ReplayValue>(
    unit: &Lowered,
    init: &[(&'static str, V)],
    init_words: &[(&'static str, Vec<u128>)],
    cycles: &[Cycle<V>],
) -> String {
    let (l, ..) = admitted(unit)
        .unwrap_or_else(|why| panic!("lean: unit `{}` has {why}", unit.name));
    assert!(!cycles.is_empty(), "lean: a replay of no edges");
    let reset = crate::comp::RESET_NAME;
    let declared = l
        .ports
        .iter()
        .any(|(n, k, _, _)| n == reset && *k == Kind::In);
    // The registers and memories, by path for a unit of children: the
    // child's name, a dot, and the name inside it.
    let (reg_paths, mem_paths) = state_paths(unit, "");
    let regs: Vec<(&str, usize)> =
        reg_paths.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    let mems: Vec<(&str, usize, usize)> = mem_paths
        .iter()
        .map(|(n, w, d)| (n.as_str(), *w, *d))
        .collect();
    // A name and its value, as a field of a record.
    let fmt = |ps: &[(String, String)]| -> String {
        let fs: Vec<String> = ps
            .iter()
            .map(|(n, v)| format!("{} := {v}", id(n)))
            .collect();
        fs.join(", ")
    };
    // The record of the state: flat, or one inside the other for a unit
    // of children.
    let state = |rs: &[(String, String)], ws: &[(String, String)]| -> String {
        if unit.instances.is_empty() {
            fmt(&[rs, ws].concat())
        } else {
            nest(unit, "", rs, ws)
        }
    };
    // Each memory's words, each memory given once with every word of
    // it, each word inside its width.
    let words = |vs: &[(&str, Vec<u128>)]| -> Vec<(String, String)> {
        for (k, (m, _)) in vs.iter().enumerate() {
            assert!(
                mems.iter().any(|(n, _, _)| n == m),
                "lean: the unit has no memory `{m}`"
            );
            assert!(
                !vs[..k].iter().any(|(n, _)| n == m),
                "lean: the memory `{m}` is given twice"
            );
        }
        let mut parts = Vec::new();
        for (n, w, d) in &mems {
            // A word is a u128, so a memory of wider words is not taken.
            assert!(
                *w <= 128,
                "lean: the memory `{n}` has words of {w} bits, and a \
                 replay takes words of at most 128"
            );
            let ws = vs.iter().find(|(m, _)| m == n).map(|(_, ws)| ws);
            let ws = ws.unwrap_or_else(|| {
                panic!("lean: a cycle has no words for the memory `{n}`")
            });
            assert!(
                ws.len() == *d,
                "lean: {} words for the memory `{n}` of {d}",
                ws.len()
            );
            assert!(
                ws.iter().all(|v| *w >= 128 || v >> *w == 0),
                "lean: a word wider than the memory `{n}` of {w} bits"
            );
            parts.push((n.to_string(), words_lit(ws, *w, *d)));
        }
        parts
    };
    let of = |k: Kind| -> Vec<(&str, usize)> {
        l.ports
            .iter()
            .filter(|(_, pk, _, _)| *pk == k)
            .map(|(n, _, w, _)| (n.as_str(), *w))
            .collect()
    };
    let (ins, outs) = (of(Kind::In), of(Kind::Out));
    // Lean leaves a power of two above 2^256 unevaluated, with a warning,
    // unless told otherwise; a unit wider than that raises the threshold
    // to its widest value for the two theorems, and no other unit does.
    // The option goes before a theorem's doc comment, which must stand
    // right before the theorem.
    let widest = widest_of(unit);
    let opt = if widest > 256 {
        format!("set_option exponentiation.threshold {widest} in\n")
    } else {
        String::new()
    };
    // A record literal of every field, each given once, at its width.
    let lit = |what: &str, fs: &[(&str, usize)], vs: &[(&str, V)]| {
        for (k, (m, _)) in vs.iter().enumerate() {
            assert!(
                fs.iter().any(|(n, _)| n == m),
                "lean: the unit has no {what} `{m}`"
            );
            assert!(
                !vs[..k].iter().any(|(n, _)| n == m),
                "lean: the {what} `{m}` is given twice"
            );
        }
        let mut parts = Vec::new();
        for (n, w) in fs {
            let v = vs.iter().find(|(m, _)| m == n).map(|(_, v)| v.limbs());
            let v = v.unwrap_or_else(|| {
                panic!("lean: a cycle has no value for the {what} `{n}`")
            });
            let shown = nat(&v);
            assert!(
                fits(&v, *w),
                "lean: {shown} is wider than the {what} `{n}` of {w} bits"
            );
            parts.push((n.to_string(), format!("{shown}#{w}")));
        }
        parts
    };
    let ns = camel(&l.name);
    let mut o = String::new();
    let _ = writeln!(
        o,
        "\n-- The run replayed (issue 2105): the registers it started \
         from, its\n-- inputs and resets edge by edge, and the registers \
         after each edge\n-- and the outputs the edge drove, as the run \
         recorded them, {} edges.",
        cycles.len()
    );
    let _ = writeln!(o, "namespace {}\n", id(&ns));
    let _ = writeln!(
        o,
        "{opt}/-- The model starts where the run started. -/\n\
         theorem replay_init : init = {{ {} }} := by\n  decide\n",
        state(&lit("register", &regs, init), &words(init_words))
    );
    let _ = writeln!(o, "def replayInputs : List Inputs := [");
    for (k, c) in cycles.iter().enumerate() {
        let mut parts = lit("input", &ins, &c.inputs);
        if declared {
            let v = c.inputs.iter().find(|(n, _)| *n == reset);
            assert!(
                v.map(|(_, v)| v.limbs().iter().any(|l| *l != 0))
                    == Some(c.reset),
                "lean: edge {k}'s reset is not its `{reset}` input"
            );
        } else {
            parts.push((reset.to_string(), c.reset.to_string()));
        }
        let sep = if k + 1 < cycles.len() { "," } else { "" };
        let _ = writeln!(o, "  {{ {} }}{sep}", fmt(&parts));
    }
    let _ = writeln!(o, "]\n");
    let row = "State \u{d7} Outputs \u{d7} Bool \u{d7} Bool";
    let _ = writeln!(
        o,
        "/-- Each edge's registers and outputs as the run recorded them, \
         and\n    that its checks and its assumptions held. -/\n\
         def replayExpected : List ({row}) := ["
    );
    for (k, c) in cycles.iter().enumerate() {
        let s = state(&lit("register", &regs, &c.state), &words(&c.words));
        let out = fmt(&lit("output", &outs, &c.outputs));
        let sep = if k + 1 < cycles.len() { "," } else { "" };
        let _ = writeln!(o, "  ({{ {s} }}, {{ {out} }}, true, true){sep}");
    }
    let _ = writeln!(o, "]\n");
    let _ = writeln!(
        o,
        "/-- A run's registers after each edge, its outputs at it, and \
         whether\n    its checks and its assumptions held. -/\n\
         def runStates : State -> List Inputs -> List ({row})\n  \
         | _, [] => []\n  \
         | s, i :: is =>\n    \
         let r := step s i\n    \
         (r.state, r.out, r.asserts, r.assumes) :: runStates r.state is\n"
    );
    // A sender's data is compared only where the run recorded its valid
    // high, as the Verilog testbench compares it: under a low valid the
    // run holds its last offer and the Verilog's assign computes the
    // wire anyway. The condition is the run's valid, and the model's
    // valid is compared on every edge, so nothing is assumed of it.
    let senders: Vec<&str> = unit
        .ports
        .iter()
        .filter(|(_, k, _, _)| *k == Kind::Tx)
        .map(|(n, _, _, _)| n.as_str())
        .collect();
    // A sender whose recorded valid is never high has its data compared
    // on no edge, so a replay of it says nothing of its data: refused.
    for s in &senders {
        let v = format!("{s}_valid");
        assert!(
            cycles.iter().any(|c| c
                .outputs
                .iter()
                .any(|(n, x)| *n == v && x.limbs().iter().any(|l| *l != 0))),
            "lean: the sender `{s}` never offers in the run, so its data \
             would be compared on no edge"
        );
    }
    let hidden = chan_units(unit) > 0;
    if senders.is_empty() && !hidden {
        let _ = writeln!(
            o,
            "{opt}/-- The model does what the run did, on every edge of \
             it. -/\ntheorem replay : runStates init replayInputs = \
             replayExpected := by\n  decide\n"
        );
    } else {
        // The registers of every unit are compared, and a channel's
        // buffer between children is not: no run shows it, so the row
        // states it as it starts and the comparison leaves it out.
        let states = if hidden {
            agrees(unit, "m.1", "e.1")
        } else {
            "m.1 == e.1".to_string()
        };
        let mut parts = vec![states, "m.2.2 == e.2.2".to_string()];
        for (n, _) in &outs {
            let f = |x: &str| format!("{x}.2.1.{}", id(n));
            match senders.iter().find(|s| *n == format!("{s}_data")) {
                Some(s) => {
                    let v = |x: &str| {
                        format!("{x}.2.1.{}", id(&format!("{s}_valid")))
                    };
                    parts.push(format!(
                        "({} != 1#1 || {} == {})",
                        v("e"),
                        f("m"),
                        f("e")
                    ));
                }
                None => parts.push(format!("{} == {}", f("m"), f("e"))),
            }
        }
        let _ = writeln!(
            o,
            "/-- An edge of the model agrees with the run's: every \
             register,\n    output, check and assumption equal, except \
             that a sender's data\n    is compared only where the run \
             recorded its valid high. -/\n\
             def rowAgrees (m e : {row}) : Bool :=\n  {}\n",
            parts.join("\n  && ")
        );
        let _ = writeln!(
            o,
            "/-- The model's rows and the run's agree, edge by edge. -/\n\
             def rowsAgree : List ({row}) -> List ({row}) -> Bool\n  \
             | [], [] => true\n  \
             | m :: ms, e :: es => rowAgrees m e && rowsAgree ms es\n  \
             | _, _ => false\n"
        );
        let _ = writeln!(
            o,
            "{opt}/-- The model does what the run did, on every edge of \
             it. -/\ntheorem replay : rowsAgree (runStates init \
             replayInputs) replayExpected = true := by\n  decide\n"
        );
    }
    let _ = writeln!(o, "end {}", id(&ns));
    o
}

/// The unit as the printer sees it, escaped and through the netlist's
/// passes, with the rows of the gate it uses; or why the gate refuses
/// it.
#[allow(clippy::type_complexity)]
pub(super) fn admitted(
    unit: &Lowered,
) -> Result<
    (
        Lowered,
        Vec<Process>,
        Vec<(String, Expr)>,
        Vec<&'static str>,
    ),
    String,
> {
    // A unit of children and nothing else has no process to run through
    // the passes: its model is its children's.
    if !unit.instances.is_empty() {
        let c = wiring(unit)?;
        return Ok((c.l, Vec::new(), Vec::new(), c.rows));
    }
    // A loop of wires sends the netlist's own width of a wire round for
    // ever, so it is found by name before the passes run.
    if wire_loop(&unit.wires) {
        return Err("wires that form a loop".to_string());
    }
    if unit.foreign.is_some() {
        return Err("a foreign module".to_string());
    }
    // Before the netlist's passes too, which rename some names and keep
    // `rst` to themselves.
    if !plain(&unit.name) {
        return Err(format!("a unit or clock name `{}`", unit.name));
    }
    let r = crate::comp::RESET_NAME;
    if unit
        .ports
        .iter()
        .any(|(n, k, w, _)| n == r && (*k != Kind::In || *w != 1))
    {
        return Err(format!("a port `{r}` that is not a one-bit input"));
    }
    // A name of underscores alone, before escaping can rename it: no
    // test shows that Lean takes one, even between guillemets.
    let names = unit.ports.iter().map(|(n, ..)| n.as_str());
    let names = names.chain(unit.fields.iter().map(|(n, ..)| *n));
    if let Some(n) = names
        .chain(unit.wires.iter().map(|(n, _)| n.as_str()))
        .find(|n| !n.is_empty() && n.chars().all(|c| c == '_'))
    {
        return Err(format!("a name `{n}` the Lean model cannot bind"));
    }
    let l = unit.escaped();
    // And again after it, since escaping renames, before the hoisting
    // pass works out widths.
    if wire_loop(&l.wires) {
        return Err("wires that form a loop".to_string());
    }
    let (procs, wires, temps) = l.hoisted();
    // After the passes, which still need to know a channel for one.
    let channels = l
        .ports
        .iter()
        .any(|(_, k, ..)| matches!(k, Kind::Tx | Kind::Rx));
    let l = channel_parts(&l);
    // A part's name is its channel's and a suffix, which another port, or
    // another channel's part, may already have: the model would declare
    // one field twice.
    for (k, (n, ..)) in l.ports.iter().enumerate() {
        if l.ports[..k].iter().any(|(m, ..)| m == n) {
            return Err(format!(
                "a port `{n}` declared twice, a channel's part among them"
            ));
        }
    }
    let mut rows = gate(&l, &procs, &wires, temps.len())?;
    if channels {
        rows.push("channel");
    }
    Ok((l, procs, wires, rows))
}

/// The registers and memories of a unit, each named by its path: a
/// child's name and a dot before its own names, down the children. A
/// register is a name and a width, a memory a name, a word's width and
/// the number of words.
#[allow(clippy::type_complexity)]
fn state_paths(
    unit: &Lowered,
    prefix: &str,
) -> (Vec<(String, usize)>, Vec<(String, usize, usize)>) {
    if unit.instances.is_empty() {
        let (l, ..) = admitted(unit).unwrap_or_else(|why| {
            panic!("lean: unit `{}` has {why}", unit.name)
        });
        let regs = fields(&l, Kind::Reg)
            .into_iter()
            .map(|(n, w)| (format!("{prefix}{n}"), w))
            .collect();
        let mems = memories(&l)
            .into_iter()
            .map(|(n, w, d)| (format!("{prefix}{n}"), w, d))
            .collect();
        return (regs, mems);
    }
    let c = wiring(unit)
        .unwrap_or_else(|why| panic!("lean: unit `{}` has {why}", unit.name));
    let (mut regs, mut mems) = (Vec::new(), Vec::new());
    for k in &c.kids {
        let (r, m) = state_paths(&k.unit, &format!("{prefix}{}.", k.name));
        regs.extend(r);
        mems.extend(m);
    }
    (regs, mems)
}

/// The record of a unit's registers and memories, from values given by
/// path: a unit's own fields in the order its model has them, and a
/// unit of children's as one record inside the other.
fn nest(
    unit: &Lowered,
    prefix: &str,
    regs: &[(String, String)],
    words: &[(String, String)],
) -> String {
    if unit.instances.is_empty() {
        let (l, ..) = admitted(unit).unwrap_or_else(|why| {
            panic!("lean: unit `{}` has {why}", unit.name)
        });
        let names = fields(&l, Kind::Reg)
            .into_iter()
            .map(|(n, _)| (n, regs))
            .chain(memories(&l).into_iter().map(|(n, _, _)| (n, words)));
        let parts: Vec<String> = names
            .map(|(n, vs)| {
                let path = format!("{prefix}{n}");
                let (_, v) = vs
                    .iter()
                    .find(|(m, _)| *m == path)
                    .unwrap_or_else(|| panic!("lean: no value for `{path}`"));
                format!("{} := {v}", id(n))
            })
            .collect();
        return parts.join(", ");
    }
    let c = wiring(unit)
        .unwrap_or_else(|why| panic!("lean: unit `{}` has {why}", unit.name));
    // A channel's buffer is hidden state: no run shows it, so a replay
    // states the channel as it starts, empty, and does not compare it
    // (see `lean_replay`).
    let parts: Vec<String> = c
        .kids
        .iter()
        .map(|k| {
            let inner =
                nest(&k.unit, &format!("{prefix}{}.", k.name), regs, words);
            format!("{} := {{ {inner} }}", id(&k.name))
        })
        .chain(c.chans.iter().map(|ch| {
            format!("{} := {}.init", id(&ch.name), id(&chan_ns(ch.width)))
        }))
        .collect();
    parts.join(", ")
}

/// The comparison of two states of a unit that has channels between its
/// children, `m` the model's and `e` the run's: each child's state equal,
/// and a channel's buffer left out, since no run shows it.
fn agrees(unit: &Lowered, m: &str, e: &str) -> String {
    if chan_units(unit) == 0 {
        return format!("{m} == {e}");
    }
    let c = wiring(unit)
        .unwrap_or_else(|why| panic!("lean: unit `{}` has {why}", unit.name));
    let parts: Vec<String> = c
        .kids
        .iter()
        .map(|k| {
            let f = id(&k.name);
            agrees(&k.unit, &format!("{m}.{f}"), &format!("{e}.{f}"))
        })
        .collect();
    format!("({})", parts.join(" && "))
}

/// The widest port, register, wire or value in a unit and its children.
fn widest_of(unit: &Lowered) -> usize {
    let (l, procs, wires, _) = admitted(unit)
        .unwrap_or_else(|why| panic!("lean: unit `{}` has {why}", unit.name));
    let own = l
        .ports
        .iter()
        .map(|(_, _, w, _)| *w)
        .chain(l.fields.iter().map(|(_, _, w, _)| *w))
        .chain(wires.iter().map(|(_, e)| widest_in(&l, e)))
        .chain(procs.iter().flat_map(|p| &p.body).map(|s| widest_at(&l, s)))
        .max()
        .unwrap_or(0);
    if unit.instances.is_empty() {
        return own;
    }
    let c = wiring(unit).expect("a unit that was admitted");
    c.kids
        .iter()
        .map(|k| widest_of(&k.unit))
        .fold(own, usize::max)
}

/// A unit of children and nothing else (issue 2112). Its model holds
/// each child's model, printed as it prints alone, and its `step` calls
/// each child's `step` with the inputs the Verilog joins to the child's
/// ports, and drives its own outputs from the children's.
struct Comp {
    /// The unit as the printer sees it: escaped, each channel port as its
    /// three parts.
    l: Lowered,
    kids: Vec<Kid>,
    /// The channels between the children, each a buffer of two.
    chans: Vec<Chan>,
    /// The rows of the gate the children use, and `children`.
    rows: Vec<&'static str>,
}

/// Where an input of a child comes from.
enum Src {
    /// An input of the parent, by name.
    Port(String),
    /// An output of a channel, by its index and the output's name.
    Chan(usize, &'static str),
    /// A tie: a constant of the parent's, as the Lean literal the writer's
    /// bits print as.
    Const(String),
}

/// A channel of the parent's between two of its children, a buffer of two
/// that the netlist makes an instance of its own module for. Its three
/// inputs come from the children: the sender's data and valid, and the
/// receiver's ready, each a child's output, by the child's index and the
/// output's name.
struct Chan {
    name: String,
    width: usize,
    tx_data: Option<(usize, String)>,
    tx_valid: Option<(usize, String)>,
    rx_ready: Option<(usize, String)>,
}

/// One child of a [`Comp`].
struct Kid {
    /// The instance's name, a field of the parent's `State`.
    name: String,
    /// The child's own unit, escaped, which prints as a model of its own.
    unit: Lowered,
    /// Whether the child declares `rst` itself, and so has it among `ins`.
    declares_rst: bool,
    /// Each input of the child, and where it comes from.
    ins: Vec<(String, Src)>,
    /// Each output of the parent that the child drives, and the child's
    /// output that does.
    outs: Vec<(String, String)>,
}

/// The Lean literal of the tie `wire`, held by the expression `e`, that is
/// joined to the input `port` of a child, `width` bits wide: `tie(v)` makes
/// a wire of the writer's own bits (`Expr::Bits`, most significant first),
/// as wide as the input. A digit that is not 0 or 1 is refused by name, `x`
/// and `z` included: the Verilog reads them as unknown or open, and the
/// model has no such value. Any other expression is no tie.
fn tie_literal(wire: &str, e: &Expr, width: usize) -> Result<String, String> {
    let Expr::Bits(bw, bits) = e else {
        return Err(format!(
            "a wire `{wire}` that is no literal, joined to a child's input"
        ));
    };
    if let Some(d) = bits.chars().find(|c| !matches!(c, '0' | '1')) {
        return Err(format!(
            "a wire `{wire}` of the literal `{bits}`, whose digit `{d}` is \
             neither 0 nor 1"
        ));
    }
    if *bw == 0 || bits.len() != *bw {
        return Err(format!("a wire `{wire}` of a literal of {bw} bits"));
    }
    if *bw != width {
        return Err(format!(
            "a wire `{wire}` of {bw} bits, joined to an input of {width} bits"
        ));
    }
    Ok(bits_lit(bits, width))
}

/// The names of every unit under `unit` and itself, as Lean's namespaces,
/// and the namespace of the model of a channel once for each width a unit
/// of the tree has channels of.
fn namespaces(unit: &Lowered, out: &mut Vec<String>) {
    out.push(camel(&unit.name));
    let mut widths: Vec<usize> = Vec::new();
    for (n, k, w, _) in &unit.nets {
        if *k == Kind::Tx
            && !unit.unregistered.contains(n)
            && !widths.contains(w)
        {
            widths.push(*w);
            out.push(chan_ns(*w));
        }
    }
    for i in &unit.instances {
        namespaces(&i.unit, out);
    }
}

/// The index of the instance `name` in the array of children `f`, which
/// `Units` names `f_<index>`: a number with no sign and no leading zero.
fn array_index(f: &str, name: &str) -> Option<usize> {
    let k = name.strip_prefix(f)?.strip_prefix('_')?;
    (!k.is_empty()
        && k.chars().all(|c| c.is_ascii_digit())
        && (k == "0" || !k.starts_with('0')))
    .then(|| k.parse().ok())
    .flatten()
}

/// Whether the field `f`, a field of no kind, is an array of children:
/// the instances named `f_<digits>` are exactly `f_0` to `f_{m-1}`, each
/// once, and no field of the parent is named so, which a child's field
/// of that name would be. A constant `f` beside a single child `f_0` is
/// the second case, and is refused.
fn array_of_children(l: &Lowered, f: &str) -> bool {
    let mut at: Vec<usize> = l
        .instances
        .iter()
        .filter_map(|i| array_index(f, &i.name))
        .collect();
    at.sort_unstable();
    !at.is_empty()
        && at.iter().enumerate().all(|(k, a)| k == *a)
        && !l.fields.iter().any(|(n, ..)| {
            array_index(f, n).is_some()
                && l.instances.iter().any(|i| i.name == *n)
        })
}

/// How many units of the tree, itself included, have registered channels
/// between their children; a wire is no channel, and is refused for what
/// it is where it is read.
fn chan_units(unit: &Lowered) -> usize {
    let registered = unit
        .nets
        .iter()
        .any(|(n, k, _, _)| *k == Kind::Tx && !unit.unregistered.contains(n));
    usize::from(registered)
        + unit
            .instances
            .iter()
            .map(|i| chan_units(&i.unit))
            .sum::<usize>()
}

/// `unit` as a unit of children and nothing else, or why not: the child
/// units of issue 2112. The children are joined to the parent's own ports,
/// each child input to a parent input or a channel's output and each
/// parent output driven by one child output, and to each other by the
/// registered channels of the parent's, in one unit of the tree at most,
/// or to a tie, a wire of the parent's that holds a constant of the
/// input's width (issue 498); any other wire, a wire between children and
/// an unregistered channel are refused by name, and so is a unit that has
/// children and logic of its own.
fn wiring(unit: &Lowered) -> Result<Comp, String> {
    if unit.foreign.is_some() {
        return Err("a foreign module".to_string());
    }
    if !plain(&unit.name) {
        return Err(format!("a unit name `{}`", unit.name));
    }
    let l = unit.escaped();
    if !l.unregistered.is_empty()
        || l.nets.iter().any(|(_, k, _, _)| *k != Kind::Tx)
    {
        return Err("children joined by a wire or an unregistered channel \
                    of the parent's, which the model does not hold yet"
            .to_string());
    }
    // The model of a channel is printed once, by the unit that has it:
    // a second unit with channels in the tree would print it again.
    if chan_units(unit) > 1 {
        return Err("channels between children in more than one unit of \
                    the tree"
            .to_string());
    }
    if !l.groups.is_empty() {
        return Err("a port group".to_string());
    }
    if !l.aliases.is_empty() || !l.axi_ports.is_empty() {
        return Err("a port traced or written under another name".to_string());
    }
    if l.procs.iter().any(|p| !p.body.is_empty()) {
        return Err("children and a process of its own".to_string());
    }
    // A field of no kind passes only as the field a child lives in, the
    // one an instance is named for; any other, a constant or a type the
    // model does not know, is refused by name.
    for (n, k, _, _) in &l.fields {
        if k.is_some() {
            return Err(format!(
                "children and a register or a memory `{n}` of its own"
            ));
        }
        // The field a child lives in, or the field of an array of
        // children, `Units<_, N>`, whose instances are `<field>_0` to
        // `<field>_{N-1}`.
        if !l.instances.iter().any(|i| i.name == *n)
            && !array_of_children(&l, n)
        {
            return Err(format!(
                "children and a field `{n}` that is no child, no register \
                 and no memory"
            ));
        }
    }
    // Every instance is held by one field: the field it is named for, or
    // the array of children it is an index of. An instance no field holds
    // is not accounted for, and is refused.
    for i in &l.instances {
        let mut holders: Vec<&str> = l
            .fields
            .iter()
            .filter(|(n, k, _, _)| {
                k.is_none()
                    && (*n == i.name
                        || (array_of_children(&l, n)
                            && array_index(n, &i.name).is_some()))
            })
            .map(|(n, ..)| *n)
            .collect();
        holders.dedup();
        if holders.len() != 1 {
            return Err(format!(
                "an instance `{}` that {} field holds",
                i.name,
                if holders.is_empty() {
                    "no"
                } else {
                    "more than one"
                }
            ));
        }
    }
    // A wire of the parent's is a tie, and a tie is read by a child's
    // input: the parent has no logic of its own to read one (a process,
    // a register and a field of another kind are refused above), and a
    // wire that nothing reads is refused, whatever it holds. Two wires
    // of one name are refused too, since only the first would be found
    // where a join names it.
    for (k, (n, _)) in l.wires.iter().enumerate() {
        if l.wires[..k].iter().any(|(m, _)| m == n) {
            return Err(format!("children and two wires named `{n}`"));
        }
    }
    if let Some((n, _)) = l.wires.iter().find(|(n, _)| {
        !l.instances
            .iter()
            .any(|i| i.conns.iter().any(|(_, a)| a == n))
    }) {
        return Err(format!(
            "children and a wire `{n}` that no child input reads"
        ));
    }
    let ns = camel(&l.name);
    if !plain(&ns) || SHADOWED.contains(&ns.as_str()) {
        return Err(format!("a name that gives the namespace `{ns}`"));
    }
    let mut spaces = Vec::new();
    namespaces(&l, &mut spaces);
    if let Some(k) =
        (1..spaces.len()).find(|k| spaces[..*k].contains(&spaces[*k]))
    {
        return Err(format!(
            "two units, or a unit and a channel, that give the namespace `{}`",
            spaces[k]
        ));
    }
    let pl = channel_parts(&l);
    let r = crate::comp::RESET_NAME;
    let mut clocks: Vec<&str> = Vec::new();
    for (k, (n, pk, w, c)) in pl.ports.iter().enumerate() {
        match pk {
            Kind::In | Kind::Out => {}
            Kind::Pad => return Err(format!("a pad port `{n}`")),
            pk => return Err(format!("a port `{n}` of kind {pk:?}")),
        }
        if *w == 0 || (n == r && (*pk != Kind::In || *w != 1)) {
            return Err(format!(
                "a port `{n}` of no width, or a `{r}` that is not a one-bit \
                 input"
            ));
        }
        if !plain(n) || SHADOWED.contains(&n.as_str()) || *n == ns {
            return Err(format!("a name `{n}` the Lean model cannot bind"));
        }
        if pl.ports[..k].iter().any(|(m, ..)| m == n) {
            return Err(format!("the port `{n}` twice"));
        }
        clocks.push(*c);
    }
    if !pl.ports.iter().any(|(_, k, _, _)| *k == Kind::Out) {
        return Err("no output".to_string());
    }
    let mut rows: Vec<&'static str> = vec!["children"];
    let mut kids: Vec<Kid> = Vec::new();
    let mut chans: Vec<Chan> = l
        .nets
        .iter()
        .map(|(n, _, w, c)| {
            clocks.push(*c);
            Chan {
                name: n.clone(),
                width: *w,
                tx_data: None,
                tx_valid: None,
                rx_ready: None,
            }
        })
        .collect();
    // The strands of each channel joined, once each: (channel, side
    // and strand).
    let mut joined: Vec<(usize, String)> = Vec::new();
    // The wires that some child's input takes as a tie, by name.
    let mut tied: Vec<String> = Vec::new();
    for inst in &l.instances {
        let ki = kids.len();
        let name = inst.name.clone();
        if !plain(&name) || kids.iter().any(|k| k.name == name) {
            return Err(format!("a child named `{name}`"));
        }
        let (cl, _, _, krows) = admitted(&inst.unit).map_err(|why| {
            format!("a child `{name}` that the gate refuses: {why}")
        })?;
        rows.extend(krows);
        clocks.extend(cl.ports.iter().map(|(_, _, _, c)| *c));
        let mut ins: Vec<(String, Src)> = Vec::new();
        let mut outs: Vec<(String, String)> = Vec::new();
        // A port the child does not have is refused here: `joins` panics
        // on it, which `admitted`'s `Result` must not.
        if let Some((cp, _)) = inst
            .conns
            .iter()
            .find(|(cp, _)| !inst.unit.ports.iter().any(|(n, ..)| n == cp))
        {
            return Err(format!(
                "a joined port `{cp}` of `{name}`, which the child does not \
                 have"
            ));
        }
        for (cp, pp) in l.joins(inst) {
            let c =
                cl.ports.iter().find(|(n, ..)| *n == cp).ok_or_else(|| {
                    format!("a joined port `{cp}` of `{name}`")
                })?;
            // A strand of a channel of the parent's: the netlist names
            // them `<channel>_tx_data` and so on, a sender's side and a
            // receiver's, each of data, valid and ready.
            let strand = chans.iter().enumerate().find_map(|(ci, ch)| {
                ["tx", "rx"].into_iter().find_map(|side| {
                    ["data", "valid", "ready"].into_iter().find_map(|st| {
                        (pp == format!("{}_{side}_{st}", ch.name))
                            .then_some((ci, side, st))
                    })
                })
            });
            if let Some((ci, side, st)) = strand {
                // The child's part is an output where the channel takes it,
                // the sender's data and valid and the receiver's ready,
                // and an input where the channel gives it.
                let (kind, field) = match (side, st) {
                    ("tx", "ready") => (Kind::In, "tx_ready"),
                    ("rx", "data") => (Kind::In, "rx_data"),
                    ("rx", "valid") => (Kind::In, "rx_valid"),
                    _ => (Kind::Out, ""),
                };
                let ch = &mut chans[ci];
                if c.1 != kind {
                    return Err(format!(
                        "the port `{cp}` of `{name}` joined to the channel \
                         `{}`, against its direction",
                        ch.name
                    ));
                }
                let width = if st == "data" { ch.width } else { 1 };
                if c.2 != width {
                    return Err(format!(
                        "the port `{cp}` of `{name}` is {} bits wide, joined \
                         to the channel `{}`, which is {width} bits wide \
                         there",
                        c.2, ch.name
                    ));
                }
                let key = (ci, format!("{side}_{st}"));
                if joined.contains(&key) {
                    return Err(format!(
                        "the {side} {st} of the channel `{}` joined twice",
                        ch.name
                    ));
                }
                joined.push(key);
                match (side, st) {
                    ("tx", "data") => ch.tx_data = Some((ki, cp)),
                    ("tx", "valid") => ch.tx_valid = Some((ki, cp)),
                    ("rx", "ready") => ch.rx_ready = Some((ki, cp)),
                    _ => {
                        if ins.iter().any(|(x, _)| *x == cp) {
                            return Err(format!(
                                "the port `{cp}` of `{name}` joined twice"
                            ));
                        }
                        ins.push((cp, Src::Chan(ci, field)));
                    }
                }
                continue;
            }
            // A wire of the parent's own that a child's input is joined
            // to: a tie, the constant `tie(v)` makes (issue 498). It is
            // found by the wire's expression and its place in the join,
            // never by its name.
            if let Some((_, e)) = l.wires.iter().find(|(w, _)| *w == pp) {
                if pl.ports.iter().any(|(n, ..)| *n == pp) {
                    return Err(format!(
                        "a name `{pp}` that is both a wire and a port of \
                         the parent"
                    ));
                }
                if c.1 != Kind::In {
                    return Err(format!(
                        "the output `{cp}` of `{name}` joined to the wire \
                         `{pp}`, which only an input may be joined to"
                    ));
                }
                if ins.iter().any(|(x, _)| *x == cp) {
                    return Err(format!(
                        "the port `{cp}` of `{name}` joined twice"
                    ));
                }
                ins.push((cp.clone(), Src::Const(tie_literal(&pp, e, c.2)?)));
                tied.push(pp);
                continue;
            }
            let p =
                pl.ports.iter().find(|(n, ..)| *n == pp).ok_or_else(|| {
                    format!(
                    "a child `{name}` joined to `{pp}`, which is no port of \
                     the parent: a tie, a wire or another child"
                )
                })?;
            // The direction first: a join against it is refused for that,
            // whatever the widths are.
            if c.1 != p.1 {
                return Err(format!(
                    "the port `{cp}` of `{name}` joined to `{pp}`, against \
                     its direction"
                ));
            }
            if c.2 != p.2 {
                return Err(format!(
                    "the port `{cp}` of `{name}` is {} bits wide, joined to \
                     `{pp}` of the parent, which is {} bits wide",
                    c.2, p.2
                ));
            }
            // Both ports are of one kind. A channel port is already its
            // three plain parts here, on both sides, by `channel_parts`,
            // and `admitted` refuses every other kind of a child's port,
            // as the loop over the parent's ports does for the parent's:
            // the last arm is for a kind that gets here by a change.
            match c.1 {
                Kind::In => {
                    if ins.iter().any(|(x, _)| *x == cp) {
                        return Err(format!(
                            "the port `{cp}` of `{name}` joined twice"
                        ));
                    }
                    ins.push((cp, Src::Port(pp)));
                }
                Kind::Out => outs.push((pp, cp)),
                k => {
                    return Err(format!(
                        "the port `{cp}` of `{name}` is of kind {k:?}, \
                         joined to `{pp}`"
                    ))
                }
            }
        }
        if let Some((n, ..)) = cl.ports.iter().find(|(n, k, ..)| {
            *k == Kind::In && !ins.iter().any(|(x, _)| x == n)
        }) {
            return Err(format!(
                "the input `{n}` of `{name}` joined to nothing"
            ));
        }
        let declares_rst =
            cl.ports.iter().any(|(n, k, _, _)| n == r && *k == Kind::In);
        kids.push(Kid {
            name,
            unit: inst.unit.clone(),
            declares_rst,
            ins,
            outs,
        });
    }
    // Every wire is validated where an input takes it as a tie. A wire
    // that a join names but that no input takes, as a channel's name
    // does, whatever it holds, is refused rather than dropped.
    if let Some((n, _)) = l.wires.iter().find(|(n, _)| !tied.contains(n)) {
        return Err(format!(
            "children and a wire `{n}` that no child input takes as a tie"
        ));
    }
    // A child's name is a field of the parent's state, in scope for the
    // fields after it: it must not be a namespace of the model, or a name
    // the model binds, or a later child's type would resolve to the
    // field.
    if let Some(k) = kids.iter().find(|k| {
        spaces.contains(&k.name) || SHADOWED.contains(&k.name.as_str())
    }) {
        return Err(format!(
            "a child named `{}`, which is a namespace of the model or a name \
             it binds",
            k.name
        ));
    }
    for (k, ch) in chans.iter().enumerate() {
        let n = &ch.name;
        let strand = |p: &str| {
            ["tx", "rx"].iter().any(|side| {
                ["data", "valid", "ready"]
                    .iter()
                    .any(|st| p == format!("{n}_{side}_{st}"))
            })
        };
        if let Some((p, ..)) = pl.ports.iter().find(|(p, ..)| strand(p)) {
            return Err(format!(
                "a channel named `{n}`, one of whose strands is the port \
                 `{p}` of the parent"
            ));
        }
        if !plain(n)
            || SHADOWED.contains(&n.as_str())
            || *n == ns
            || spaces.contains(n)
            || kids.iter().any(|x| x.name == *n)
            || chans[..k].iter().any(|x| x.name == *n)
        {
            return Err(format!(
                "a channel named `{n}`, which is a name the model binds or \
                 another unit's"
            ));
        }
    }
    if clocks.iter().any(|c| *c != clocks[0]) {
        return Err("children on more than one clock".to_string());
    }
    for (n, k, ..) in &pl.ports {
        if *k != Kind::Out {
            continue;
        }
        let drivers = kids
            .iter()
            .flat_map(|k| &k.outs)
            .filter(|(p, _)| p == n)
            .count();
        if drivers != 1 {
            return Err(format!("the output `{n}` driven {drivers} times"));
        }
    }
    if !chans.is_empty() {
        rows.push("channels");
    }
    if kids
        .iter()
        .any(|k| k.ins.iter().any(|(_, s)| matches!(s, Src::Const(_))))
    {
        rows.push("tie");
    }
    rows.sort_unstable();
    rows.dedup();
    // Each channel is joined at both ends, all six strands.
    for (ci, ch) in chans.iter().enumerate() {
        let n = joined.iter().filter(|(c, _)| *c == ci).count();
        if n != 6 {
            return Err(format!(
                "the channel `{}` joined at {n} of its six strands, its \
                 sender's data, valid and ready and its receiver's",
                ch.name
            ));
        }
    }
    Ok(Comp {
        l: pl,
        kids,
        chans,
        rows,
    })
}

/// The namespace of the model of a channel of data of `w` bits.
fn chan_ns(w: usize) -> String {
    format!("Chan{w}")
}

/// The model of the channel between two units, a buffer of two for data
/// of `w` bits, as the netlist's `txhdl_chan` writes it (issue 2112): the
/// two places, `head` and `tail`, and a valid bit for each. What it shows
/// to its two ends is a function of its state alone, and one edge moves
/// what is offered and what is taken into the places, the take first. A
/// reset clears the two valid bits and nothing else.
pub(super) fn chan_lean(w: usize) -> String {
    let ns = id(&chan_ns(w));
    let [head, tail, hv, tv] = ["head", "tail", "head_v", "tail_v"].map(id);
    let [txd, txv, rxr] = ["tx_data", "tx_valid", "rx_ready"].map(id);
    let [rxd, rxv, txr] = ["rx_data", "rx_valid", "tx_ready"].map(id);
    let rst = id(crate::comp::RESET_NAME);
    format!(
        "-- Generated by txhdl::netlist::lean: the channel of the netlist, a \
         buffer of two, for data of {w} bits.\n\
         namespace {ns}\n\n\
         structure State where\n  \
         {head} : BitVec {w}\n  \
         {tail} : BitVec {w}\n  \
         {hv} : BitVec 1\n  \
         {tv} : BitVec 1\n\
         deriving Repr, DecidableEq\n\n\
         def init : State :=\n  \
         {{ {head} := 0#{w}, {tail} := 0#{w}, {hv} := 0#1, \
         {tv} := 0#1 }}\n\n\
         structure Inputs where\n  \
         {txd} : BitVec {w}\n  \
         {txv} : BitVec 1\n  \
         {rxr} : BitVec 1\n  \
         {rst} : Bool\n\
         deriving Repr, DecidableEq\n\n\
         structure Outputs where\n  \
         {rxd} : BitVec {w}\n  \
         {rxv} : BitVec 1\n  \
         {txr} : BitVec 1\n\
         deriving Repr, DecidableEq\n\n\
         /-- What the channel shows its two ends: the head, where it is \
         valid, and the room of the tail. -/\n\
         def out (s : State) : Outputs :=\n  \
         {{ {rxd} := if s.{hv} != 0#1 then s.{head} else 0#{w},\n    \
         {rxv} := s.{hv},\n    \
         {txr} := ~~~s.{tv} }}\n\n\
         /-- One rising edge: a take moves the tail up, and an offer fills \
         the first free place, the take first. A place that holds nothing \
         takes `tx_data`, and its valid bit says whether it holds an \
         offer. -/\n\
         def next (s : State) (i : Inputs) : State :=\n  \
         if i.{rst} then {{ s with {hv} := 0#1, {tv} := 0#1 }} else\n  \
         let push := i.{txv} &&& ~~~s.{tv}\n  \
         let pop := i.{rxr} &&& s.{hv}\n  \
         let hv1 := if pop != 0#1 then s.{tv} else s.{hv}\n  \
         let h1 := if pop != 0#1 then s.{tail} else s.{head}\n  \
         let tv1 := if pop != 0#1 then 0#1 else s.{tv}\n  \
         {{ {hv} := hv1 ||| push,\n    \
         {head} := if hv1 != 0#1 then h1 else i.{txd},\n    \
         {tv} := tv1 ||| (push &&& hv1),\n    \
         {tail} := if tv1 != 0#1 then s.{tail} else i.{txd} }}\n\n\
         end {ns}\n"
    )
}

/// The Lean text of a unit of children: each child's model, then the
/// channels' between them, then the parent's, whose state is its
/// children's and its channels'.
fn comp_lean(c: &Comp) -> String {
    let l = &c.l;
    let mut o = String::new();
    for k in &c.kids {
        o.push_str(&lean(&k.unit));
        o.push('\n');
    }
    let mut widths: Vec<usize> = c.chans.iter().map(|ch| ch.width).collect();
    widths.sort_unstable();
    widths.dedup();
    for w in widths {
        o.push_str(&chan_lean(w));
        o.push('\n');
    }
    let ns = camel(&l.name);
    let reset = crate::comp::RESET_NAME;
    let declared = l
        .ports
        .iter()
        .any(|(n, k, _, _)| n == reset && *k == Kind::In);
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
    let _ = writeln!(o, "structure State where");
    for k in &c.kids {
        let _ = writeln!(
            o,
            "  {} : {}.State",
            id(&k.name),
            id(&camel(&k.unit.name))
        );
    }
    for ch in &c.chans {
        let _ = writeln!(
            o,
            "  {} : {}.State",
            id(&ch.name),
            id(&chan_ns(ch.width))
        );
    }
    let _ = writeln!(o, "deriving Repr, DecidableEq\n");
    let added_rst: &[(&str, &str)] =
        if declared { &[] } else { &[(reset, "Bool")] };
    structure(&mut o, "Inputs", &ins, added_rst);
    structure(&mut o, "Outputs", &outs, &[]);
    let inits: Vec<String> = c
        .kids
        .iter()
        .map(|k| {
            format!("{} := {}.init", id(&k.name), id(&camel(&k.unit.name)))
        })
        .chain(c.chans.iter().map(|ch| {
            format!("{} := {}.init", id(&ch.name), id(&chan_ns(ch.width)))
        }))
        .collect();
    let what = if c.chans.is_empty() {
        "children's"
    } else {
        "children's and the channels'"
    };
    let _ = writeln!(
        o,
        "/-- The {what} states before the first edge. -/\n\
         def init : State := {{ {} }}\n",
        inits.join(", ")
    );
    let _ = writeln!(
        o,
        "/-- One edge: the state after it, the outputs before it, and\n    \
         whether every check and every assumption held, and which cover\n    \
         points were reached, out of reset. -/"
    );
    let _ = writeln!(
        o,
        "structure Result where\n  state : State\n  out : Outputs\n  \
         asserts : Bool\n  assumes : Bool\n  covers : List String\n"
    );
    let sentence = if c.chans.is_empty() {
        "the edge of each child, given what the netlist joins to its ports"
    } else {
        "what each channel shows, the edge of each child, given what the \
         netlist joins to its ports, and the channels' edges, given what \
         the children drove"
    };
    let _ = writeln!(o, "/-- One rising edge of `{}`: {sentence}. -/", l.name);
    let _ = writeln!(o, "def step (s' : State) (i' : Inputs) : Result :=");
    // The parent's reset as a Bool, as the netlist sends it down.
    let rst_bool = if declared {
        format!("(i'.{} != 0#1)", id(reset))
    } else {
        format!("i'.{}", id(reset))
    };
    let cname = |ch: &Chan| id(&format!("c_{}", ch.name));
    for ch in &c.chans {
        let _ = writeln!(
            o,
            "  let {} := {}.out s'.{}",
            cname(ch),
            id(&chan_ns(ch.width)),
            id(&ch.name)
        );
    }
    for k in &c.kids {
        let mut args: Vec<String> = k
            .ins
            .iter()
            .map(|(cp, src)| match src {
                Src::Port(pp) => format!("{} := i'.{}", id(cp), id(pp)),
                Src::Const(v) => format!("{} := {v}", id(cp)),
                Src::Chan(ci, f) => {
                    format!("{} := {}.{}", id(cp), cname(&c.chans[*ci]), id(f))
                }
            })
            .collect();
        if !k.declares_rst {
            // The reset goes down as the netlist sends it: as the Bool the
            // parent has, or the one-bit input it declared.
            let v = if declared {
                rst_bool.clone()
            } else {
                format!("i'.{}", id(reset))
            };
            args.push(format!("{} := {v}", id(reset)));
        }
        // The only local names of `step` are `s'`, `i'` and one `r_<child>`
        // for each child. The parent's own names are never locals: a port
        // is read as `i'.<name>` and driven as a field of the record of
        // outputs, and the parent has no register, wire or temporary, for
        // `wiring` refuses each. So `r_<child>` meets no local name of
        // the parent's: a port named `r_a` beside a child `a` is a field
        // label of a record next to a local of that name, which Lean
        // keeps apart (`{ x := x }`). That is stated here and shown by a
        // test of the printed text only, not elaborated by Lean.
        // `r_<child>` is no namespace, which `camel` writes without an
        // underscore, and no name of `SHADOWED`; two children's differ
        // since their names do.
        let _ = writeln!(
            o,
            "  let {} := {}.step s'.{} {{ {} }}",
            id(&format!("r_{}", k.name)),
            id(&camel(&k.unit.name)),
            id(&k.name),
            args.join(", ")
        );
    }
    let r = |k: &Kid| id(&format!("r_{}", k.name));
    let from = |at: &Option<(usize, String)>| -> String {
        let (ki, cp) = at.as_ref().expect("a channel joined at both ends");
        format!("{}.out.{}", r(&c.kids[*ki]), id(cp))
    };
    let mut state: Vec<String> = c
        .kids
        .iter()
        .map(|k| format!("{} := {}.state", id(&k.name), r(k)))
        .collect();
    for ch in &c.chans {
        state.push(format!(
            "{} := {}.next s'.{} {{ {} := {}, {} := {}, {} := {}, {} := \
             {rst_bool} }}",
            id(&ch.name),
            id(&chan_ns(ch.width)),
            id(&ch.name),
            id("tx_data"),
            from(&ch.tx_data),
            id("tx_valid"),
            from(&ch.tx_valid),
            id("rx_ready"),
            from(&ch.rx_ready),
            id(reset),
        ));
    }
    let out: Vec<String> = outs
        .iter()
        .map(|(n, _)| {
            let (k, cp) = c
                .kids
                .iter()
                .find_map(|k| {
                    k.outs.iter().find(|(p, _)| p == *n).map(|(_, cp)| (k, cp))
                })
                .expect("every output is driven by a child");
            format!("{} := {}.out.{}", id(n), r(k), id(cp))
        })
        .collect();
    let all = |f: &str, sep: &str| -> String {
        c.kids
            .iter()
            .map(|k| format!("{}.{f}", r(k)))
            .collect::<Vec<_>>()
            .join(sep)
    };
    let _ = writeln!(
        o,
        "  {{ state := {{ {} }}, out := {{ {} }},\n    asserts := {}, \
         assumes := {},\n    covers := {} }}\n",
        state.join(", "),
        out.join(", "),
        all("asserts", " && "),
        all("assumes", " && "),
        all("covers", " ++ ")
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

/// The unit with each channel port as the three plain ports the Verilog
/// writer declares for it, `_data`, `_valid` and `_ready`, which are
/// the names the process reads and drives. A sending end drives its
/// data and valid and reads its ready; a receiving end the reverse.
/// The handshake between two units is not modelled: each part is a
/// value per edge, like any port.
fn channel_parts(l: &Lowered) -> Lowered {
    let mut out = l.clone();
    out.ports = Vec::new();
    for (n, k, w, c) in &l.ports {
        let (data, ready) = match k {
            Kind::Tx => (Kind::Out, Kind::In),
            Kind::Rx => (Kind::In, Kind::Out),
            _ => {
                out.ports.push((n.clone(), *k, *w, *c));
                continue;
            }
        };
        out.ports.push((format!("{n}_data"), data, *w, *c));
        out.ports.push((format!("{n}_valid"), data, 1, *c));
        out.ports.push((format!("{n}_ready"), ready, 1, *c));
    }
    out
}

/// Whether the wires, by name, form a loop.
fn wire_loop(wires: &[(String, Expr)]) -> bool {
    let mut done: Vec<&str> = Vec::new();
    while done.len() < wires.len() {
        let before = done.len();
        for (n, e) in wires {
            if done.contains(&n.as_str()) {
                continue;
            }
            let mut names = Vec::new();
            e.names_into(&mut names);
            if names.iter().all(|m| {
                !wires.iter().any(|(w, _)| w == m) || done.contains(&m.as_str())
            }) {
                done.push(n);
            }
        }
        if done.len() == before {
            return true;
        }
    }
    false
}

/// The one gate: what the model admits, as a closed table, on the unit
/// exactly as the printer sees it. It returns the rows a unit uses, and
/// refuses with the kind of the first node that is in no row.
///
/// The unit: one process on one rising edge, no children, no foreign
/// module, no port group, no temporary of the netlist's passes, fields
/// that are registers only, ports `In` and `Out` on the process's clock,
/// every name `plain`, no name bound twice or hiding one the model
/// reads, every width at least one, at least one register or output,
/// and `rst`, if declared, a one-bit input.
///
/// The statements, at the top of the body:
/// - `drive`: a register or an output takes a value; an output exactly
///   once, at the top, and every output so.
/// - `when`: a condition, then at least one register drive, else any.
/// - `case`: at least one arm, each a condition and at least one
///   register drive.
/// - `if`: exactly one arm, whose condition and body, and an else, may
///   hold register drives, checks and `if`s.
/// - `check`: an assertion, an assumption or a cover point on a
///   condition.
///
/// A condition is a name, a comparison, `&&` or `||` of names, or `!` of
/// a comparison. A value, what is driven or what a wire is, is one of:
/// - `name` of a register, an input or a wire; `bits`, a sized literal
///   of 0s and 1s at its width; `num`, a number below 2^31;
/// - `arith` (`+ - * / %`) and `bitwise` (`& | ^`) of two operands, each
///   a name, a number or an extension of a name, not both numbers;
/// - `compare` of a name and a name or a number;
/// - `logic`, `&&` or `||` of two names;
/// - `not_bool`, `!` of a comparison; `not_bits`, `~` of a name;
/// - `shift`, `<<` or `>>` of a name by a name or a number;
/// - `slt` and `sshr`, `<s` of two names of one width driven into any
///   width, and `>>>` of a name by a name driven at the name's width,
///   each only as the whole of what is driven;
/// - `cond`, a choice on a name or a comparison between two of: a name,
///   a number, an `arith`;
/// - `index_const`, a bit of a name below its width at a number;
///   `index_var`, at a name; `index_bit0`, bit nought of `&`, `|` or `^`
///   of two one-bit names;
/// - `slice` of a name, inside its width;
/// - `cat` of two names;
/// - `sext` and `zext` of a name to a wider width.
#[allow(clippy::too_many_lines)]
fn gate(
    l: &Lowered,
    procs: &[Process],
    wires: &[(String, Expr)],
    temps: usize,
) -> Result<Vec<&'static str>, String> {
    let fail =
        |s: &str| -> Result<Vec<&'static str>, String> { Err(s.to_string()) };
    if !l.instances.is_empty()
        || !l.nets.is_empty()
        || !l.unregistered.is_empty()
    {
        return fail("children");
    }
    if !l.groups.is_empty() {
        return fail("a port group");
    }
    if procs.len() != 1 {
        return fail("not exactly one process");
    }
    if procs[0].falling {
        return fail("a falling edge");
    }
    if temps > 0 {
        return fail("a value the netlist hoists into a temporary");
    }
    if !l.async_regs.is_empty() || !l.arrays.is_empty() {
        return fail("a synchroniser's registers or an array of registers");
    }
    if !l.aliases.is_empty() || !l.axi_ports.is_empty() {
        return fail("a port traced or written under another name");
    }
    let clock = procs[0].clock;
    if !plain(clock) || !plain(&l.name) {
        return Err(format!("a unit or clock name `{}`/`{clock}`", l.name));
    }
    let ns = camel(&l.name);
    if !plain(&ns) || SHADOWED.contains(&ns.as_str()) {
        return Err(format!("a name that gives the namespace `{ns}`"));
    }
    let mut g = Gate {
        l,
        rows: Vec::new(),
        outs_driven: Vec::new(),
    };
    let r = crate::comp::RESET_NAME;
    for (m, _) in &l.init {
        if !l
            .fields
            .iter()
            .any(|(f, k, _, _)| f == m && *k == Some(Kind::Mem))
        {
            return Err(format!("first words for `{m}`, which is no memory"));
        }
    }
    let mut names: Vec<&str> = Vec::new();
    for (n, k, w, d) in &l.fields {
        if *k == Some(Kind::Mem) {
            // A memory: words of one width, at least one, each first
            // word inside its width, as `Mem::with` gave them.
            if *w == 0 || *d == 0 || *n == r {
                return Err(format!(
                    "a memory `{n}` of no width or no words, or named `{r}`"
                ));
            }
            // Given once: the netlists apply every entry in turn, and the
            // model prints one.
            if l.init.iter().filter(|(m, _)| m == n).count() > 1 {
                return Err(format!(
                    "a memory `{n}` given its first words twice"
                ));
            }
            for (m, ws) in &l.init {
                let wide = |v: &u128| *w < 128 && v >> *w != 0;
                if m == n && (ws.len() > *d || ws.iter().any(wide)) {
                    return Err(format!(
                        "a memory `{n}` whose first words do not fit it"
                    ));
                }
            }
            names.push(n);
            continue;
        }
        if *k != Some(Kind::Reg) {
            return Err(format!(
                "a field `{n}` that is neither a register nor a memory"
            ));
        }
        if *w == 0 || *n == r {
            return Err(format!("a register `{n}` of no width or named `{r}`"));
        }
        // The start is printed as a literal of its bits, so it must be
        // bits, and no more of them than the register holds.
        let s = l.reg_init(n);
        if s.len() > *w || s.chars().any(|c| c != '0' && c != '1') {
            return Err(format!("a register `{n}` that starts at `{s}`"));
        }
        names.push(n);
    }
    for (n, k, w, c) in &l.ports {
        match k {
            Kind::In | Kind::Out => {}
            Kind::Pad => return Err(format!("a pad port `{n}`")),
            k => return Err(format!("a port `{n}` of kind {k:?}")),
        }
        if *c != clock {
            return Err(format!("a port `{n}` on another clock, `{c}`"));
        }
        if *w == 0 || (n == r && (*k != Kind::In || *w != 1)) {
            return Err(format!(
                "a port `{n}` of no width, or a `{r}` that is not a one-bit \
                 input"
            ));
        }
        names.push(n);
    }
    for (n, _) in wires {
        if n == r {
            return Err(format!("a wire named `{r}`"));
        }
        names.push(n);
    }
    for (k, n) in names.iter().enumerate() {
        if !plain(n) || SHADOWED.contains(n) || **n == *ns {
            return Err(format!("a name `{n}` the Lean model cannot bind"));
        }
        if names[..k].contains(n) {
            return Err(format!("the name `{n}` twice"));
        }
    }
    let outs: Vec<&str> = l
        .ports
        .iter()
        .filter(|(_, k, _, _)| *k == Kind::Out)
        .map(|(n, _, _, _)| n.as_str())
        .collect();
    if l.fields.is_empty() && outs.is_empty() {
        return fail("no register and no output");
    }
    if wire_loop(wires) {
        return fail("wires that form a loop");
    }
    for (n, e) in wires {
        // A wire takes its width from its value, so a value with no width
        // of its own, a bare number or a choice of two, leaves it none.
        if l.ewidth(e) == 0 {
            return Err(format!("a wire `{n}` of no width"));
        }
        g.value(e, l.ewidth(e), false)
            .map_err(|w| format!("{w}, in the wire `{n}`"))?;
    }
    for s in &procs[0].body {
        g.stmt(s, true)?;
    }
    if let Some(o) = outs.iter().find(|o| !g.outs_driven.contains(o)) {
        return Err(format!("an output `{o}` that is never driven"));
    }
    let mut rows = g.rows;
    rows.sort_unstable();
    rows.dedup();
    Ok(rows)
}

/// The gate's walk of a unit's statements and values.
struct Gate<'a> {
    l: &'a Lowered,
    rows: Vec<&'static str>,
    outs_driven: Vec<&'a str>,
}

impl<'a> Gate<'a> {
    fn row(&mut self, r: &'static str) -> Result<(), String> {
        self.rows.push(r);
        Ok(())
    }

    fn is_reg(&self, n: &str) -> bool {
        self.l
            .fields
            .iter()
            .any(|(f, k, _, _)| *f == n && *k == Some(Kind::Reg))
    }

    /// A memory's depth, or `None` for a name that is no memory.
    fn mem(&self, n: &str) -> Option<usize> {
        self.l
            .fields
            .iter()
            .find(|(f, k, _, _)| *f == n && *k == Some(Kind::Mem))
            .map(|(_, _, _, d)| *d)
    }

    /// Whether every value the name `i` can hold is below `n`: the words
    /// of a memory it addresses, or the bits of a name it indexes. Past
    /// either, Verilog reads `x`, which the model does not hold.
    fn all_below(&self, i: &str, n: u128) -> bool {
        self.width(i) < 128 && 1u128 << self.width(i) <= n
    }

    /// An address of the memory `m` that cannot fall outside it: a name
    /// whose every value is below the depth, or a number below it. A
    /// read outside is `x` in Verilog, which the model does not hold.
    fn address(&mut self, m: &str, a: &Expr) -> Result<(), String> {
        let d = self.mem(m).unwrap_or(0) as u128;
        match a {
            Expr::Name(n) if self.all_below(n, d) => self.name(n),
            Expr::Num(k) if *k < d => self.row("num"),
            a => Err(format!(
                "{} as an address of the memory `{m}` of {d} words, which \
                 could fall outside it",
                kind(a)
            )),
        }
    }

    fn is_out(&self, n: &str) -> bool {
        self.l
            .ports
            .iter()
            .any(|(p, k, _, _)| p == n && *k == Kind::Out)
    }

    /// A name the model binds: a register, an input or a wire.
    fn bound(&self, n: &str) -> bool {
        self.is_reg(n)
            || self.l.wires.iter().any(|(w, _)| w == n)
            || self
                .l
                .ports
                .iter()
                .any(|(p, k, _, _)| p == n && *k == Kind::In)
    }

    fn width(&self, n: &str) -> usize {
        self.l.width(n)
    }

    fn stmt(&mut self, s: &'a Stmt, top: bool) -> Result<(), String> {
        match s {
            Stmt::Drive(Target::Name(t), e) if self.is_reg(t) => {
                self.value(e, self.width(t), true)?;
                self.row("drive")
            }
            Stmt::Drive(Target::Word(m, a), e) if self.mem(m).is_some() => {
                self.mem_write(m, a, e)
            }
            Stmt::Drive(Target::Name(t), e) if top && self.is_out(t) => {
                if self.outs_driven.contains(&t.as_str()) {
                    return Err(format!(
                        "an output `{t}` driven more than once"
                    ));
                }
                self.outs_driven.push(t);
                self.value(e, self.width(t), true)?;
                self.row("drive")
            }
            Stmt::When(c, a, b) if top && !a.is_empty() => {
                self.cond(c)?;
                for (t, e) in a.iter().chain(b) {
                    self.reg_drive(t, e)?;
                }
                self.row("when")
            }
            Stmt::Case(arms) if top && !arms.is_empty() => {
                for (c, ds) in arms {
                    if ds.is_empty() {
                        return Err("a case arm that drives nothing".into());
                    }
                    self.cond(c)?;
                    for (t, e) in ds {
                        self.reg_drive(t, e)?;
                    }
                }
                self.row("case")
            }
            // An arm past the first is an `else if` (issue 2112, row
            // `else_if`): its condition counts only where every one before
            // it failed, in the model as in the Verilog. What an arm may
            // drive is what the first may.
            Stmt::If(arms, els) if !arms.is_empty() => {
                for (c, ss) in arms {
                    self.cond(c)?;
                    for s in ss {
                        self.stmt(s, false)?;
                    }
                }
                for s in els {
                    self.stmt(s, false)?;
                }
                if arms.len() > 1 {
                    self.row("else_if")?;
                }
                self.row("if")
            }
            Stmt::Check(_, c, _) => {
                self.cond(c)?;
                self.row("check")
            }
            Stmt::Drive(..) => Err(
                "a drive of a memory, of an output under a condition, or of \
                 a name that is neither a register nor an output"
                    .into(),
            ),
            Stmt::When(..) => Err("a when! under a condition or empty".into()),
            Stmt::Case(..) => Err("a case! under a condition or empty".into()),
            Stmt::If(..) => Err("an if with no condition".into()),
            Stmt::Guard(_) => Err("a guard (several waits)".into()),
        }
    }

    fn mem_write(&mut self, m: &str, a: &Expr, e: &Expr) -> Result<(), String> {
        self.address(m, a)?;
        self.value(e, self.width(m), true)?;
        self.row("mem_write")
    }

    fn reg_drive(&mut self, t: &Target, e: &Expr) -> Result<(), String> {
        match t {
            Target::Name(n) if self.is_reg(n) => {
                self.value(e, self.width(n), true)
            }
            Target::Word(m, a) if self.mem(m).is_some() => {
                self.mem_write(m, a, e)
            }
            _ => {
                Err("a drive under a condition of what is not a register"
                    .into())
            }
        }
    }

    fn name(&mut self, n: &str) -> Result<(), String> {
        if self.bound(n) {
            self.row("name")
        } else {
            Err(format!(
                "a read of `{n}`, which is no register, input or wire"
            ))
        }
    }

    fn named(&mut self, e: &Expr) -> Result<(), String> {
        match e {
            Expr::Name(n) => self.name(n),
            _ => Err(format!("{} where a name is required", kind(e))),
        }
    }

    /// A name, or a slice of a name inside its width, as an operand of a
    /// comparison or of a concatenation (issue 2112, `slice_operands`).
    /// The slice is read as `value` reads one, by the same rule and the
    /// same row: `len` is at least one and `lo + len` is at most the
    /// width of the name, and the name is one the unit has. Anything else
    /// is a name where one is required.
    fn name_or_slice(&mut self, e: &Expr) -> Result<(), String> {
        match e {
            Expr::Slice(a, lo, len) => match &**a {
                Expr::Name(n) => {
                    self.name(n)?;
                    if *len >= 1
                        && lo
                            .checked_add(*len)
                            .is_some_and(|top| top <= self.width(n))
                    {
                        self.row("slice")
                    } else {
                        Err(format!(
                            "a slice of {}, or past the top, as an operand",
                            kind(a)
                        ))
                    }
                }
                // The netlist hoists a computed value into a wire before
                // the gate looks, so what is sliced here is a name; this
                // arm refuses whatever else comes.
                a => Err(format!(
                    "a slice of {}, or past the top, as an operand",
                    kind(a)
                )),
            },
            e => self.named(e),
        }
    }

    fn compare_op(op: &str) -> bool {
        matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=")
    }

    /// A comparison of a name, or a zero extension of one or of a part
    /// of one, and a name, a number, or a `Bits` literal.
    fn compare(&mut self, a: &Expr, b: &Expr) -> Result<(), String> {
        match a {
            Expr::Zext(x, m) => {
                self.widened(x, *m)?;
                self.row("compare_zext")?;
            }
            a => self.name_or_slice(a)?,
        }
        match b {
            Expr::Num(k) => self.num(*k)?,
            Expr::Bits(..) => {
                self.value(b, 0, false)?;
                self.row("compare_bits")?;
            }
            b => self.name_or_slice(b)?,
        }
        self.row("compare")
    }

    /// What a zero extension to `m` bits on the left of a comparison
    /// extends (issue 2112, `compare_zext`): a name, a slice of a name
    /// inside its width, or a bit of a name at a number below its width,
    /// each narrower than `m`. The comparison is evaluated at the wider
    /// of its two sides, as Verilog has it.
    fn widened(&mut self, x: &Expr, m: usize) -> Result<(), String> {
        let (n, w) = match x {
            Expr::Name(n) => (n, self.width(n)),
            Expr::Slice(a, lo, len) => match &**a {
                Expr::Name(n) if *len >= 1 && lo + len <= self.width(n) => {
                    (n, *len)
                }
                a => {
                    return Err(format!(
                        "a slice of {}, or past the top, widened on the \
                         left of a comparison",
                        kind(a)
                    ))
                }
            },
            Expr::Index(a, i) => match (&**a, &**i) {
                (Expr::Name(n), Expr::Num(k))
                    if self.mem(n).is_none() && *k < self.width(n) as u128 =>
                {
                    (n, 1)
                }
                _ => {
                    return Err(format!(
                        "a bit of {} at {}, or past the top, widened on the \
                         left of a comparison",
                        kind(a),
                        kind(i)
                    ))
                }
            },
            x => {
                return Err(format!(
                    "a zero extension of {} on the left of a comparison",
                    kind(x)
                ))
            }
        };
        if m <= w {
            return Err(format!(
                "a zero extension of {w} bits to {m}, which does not widen \
                 it, on the left of a comparison"
            ));
        }
        self.name(n)
    }

    fn num(&mut self, k: u128) -> Result<(), String> {
        if k < 1 << 31 {
            self.row("num")
        } else {
            Err(format!("the number {k}, beyond 31 bits"))
        }
    }

    /// A condition: a name, a comparison, `&&` or `||` of names, `!`
    /// of a comparison, `~` of a one-bit name, or a bitwise operator over
    /// one-bit operands.
    fn cond(&mut self, c: &Expr) -> Result<(), String> {
        match c {
            Expr::Name(n) => self.name(n),
            Expr::Bin(op, a, b) if Self::compare_op(op) => self.compare(a, b),
            Expr::Bin("&&" | "||", a, b) => self.logic(a, b),
            Expr::Bin("&" | "|" | "^", a, b)
                if !matches!((&**a, &**b), (Expr::Num(_), Expr::Num(_))) =>
            {
                self.bit_operand(a)?;
                self.bit_operand(b)?;
                self.row("cond_bitwise")
            }
            Expr::Not(a) => match &**a {
                Expr::Bin(op, x, y) if Self::compare_op(op) => {
                    self.compare(x, y)?;
                    self.row("not_bool")
                }
                a => {
                    self.not_bit(a)?;
                    self.row("cond_not")
                }
            },
            c => Err(format!("{} as a condition", kind(c))),
        }
    }

    /// What `~` stands before in a condition (issue 2112, `cond_not`): a
    /// one-bit name, or `~` of one again. At one bit `~` is `!`; a wider
    /// name's `~` is not nought unless every bit is set, which is seldom
    /// what a condition means, so it stays refused.
    fn not_bit(&mut self, x: &Expr) -> Result<(), String> {
        match x {
            Expr::Name(n) if self.width(n) == 1 => self.name(n),
            Expr::Not(y) if !y.is_bool() => self.not_bit(y),
            x => Err(format!("`!` of {}", kind(x))),
        }
    }

    /// `&&` or `||` of two operands: names, which is the row `logic`, or
    /// conditions themselves, comparisons, `!` of one, `~` of a one-bit
    /// name, or `&&` and `||` again, which is `logic_nested`. The Verilog
    /// writer prints each as Verilog's logical operator, a one-bit value,
    /// and so does the model.
    fn logic(&mut self, a: &Expr, b: &Expr) -> Result<(), String> {
        let named = |x: &Expr| matches!(x, Expr::Name(_));
        if named(a) && named(b) {
            self.named(a)?;
            self.named(b)?;
            return self.row("logic");
        }
        for x in [a, b] {
            match x {
                Expr::Name(n) => self.name(n),
                Expr::Bin(op, p, q) if Self::compare_op(op) => {
                    self.compare(p, q)
                }
                Expr::Bin("&&" | "||", p, q) => self.logic(p, q),
                Expr::Not(y)
                    if matches!(&**y, Expr::Name(_) | Expr::Not(_))
                        || matches!(&**y,
                    Expr::Bin(op, ..) if Self::compare_op(op)) =>
                {
                    self.cond(x)
                }
                x => Err(format!("{} as an operand of `&&` or `||`", kind(x))),
            }?;
        }
        self.row("logic_nested")
    }

    /// An operand of a bitwise operator inside another, `bitwise_nested`:
    /// one bit wide, as the flags of a handshake are. Where the operator
    /// is sized wider, the model widens each operand before it applies
    /// `~` to it, as Verilog does. It is a one-bit name, `~` of a one-bit
    /// name or literal, a comparison, a choice between one-bit names, a bit
    /// of a name that is no memory, at a number below its width, or a
    /// bitwise operator again of such operands, two numbers alone excepted,
    /// as at the top.
    fn bit_operand(&mut self, x: &Expr) -> Result<(), String> {
        let l = self.l;
        let one = |x: &Expr| l.ewidth(x) == 1;
        match x {
            Expr::Name(n) if one(x) => self.name(n),
            // A one-bit literal is admitted (issue 2112, `bitwise_bits`);
            // a wide literal stays refused under the one-bit rule.
            Expr::Bits(1, _) => {
                self.value(x, 1, false)?;
                self.row("bitwise_bits")
            }
            Expr::Bits(..) => {
                Err("a wide literal as an operand of a nested bitwise \
                 operator, which takes one bit"
                    .into())
            }
            Expr::Not(y)
                if one(y)
                    && matches!(&**y, Expr::Name(_) | Expr::Bits(1, _)) =>
            {
                self.value(y, 1, false)
            }
            Expr::Bin(op, p, q) if Self::compare_op(op) => self.compare(p, q),
            // A bit of a name at a number (issue 2112, `bitwise_bit`), as
            // a parity has them.
            Expr::Index(y, i)
                if matches!(**i, Expr::Num(_)) && self.bit_inside(y, i) =>
            {
                self.value(x, 1, false)?;
                self.row("bitwise_bit")
            }
            Expr::Bin("&" | "|" | "^", p, q)
                if !matches!((&**p, &**q), (Expr::Num(_), Expr::Num(_))) =>
            {
                self.bit_operand(p)?;
                self.bit_operand(q)
            }
            Expr::Cond(..) => {
                self.bit_choice(x)?;
                self.row("bitwise_cond")
            }
            x => Err(format!(
                "{} as an operand of a nested bitwise operator, which takes \
                 one bit",
                kind(x)
            )),
        }
    }

    /// A choice as an operand of a bitwise operator (issue 2112,
    /// `bitwise_cond`): on a name or a comparison, between one-bit names
    /// or choices of the same kind.
    fn bit_choice(&mut self, x: &Expr) -> Result<(), String> {
        match x {
            Expr::Cond(c, a, b) => {
                match &**c {
                    Expr::Name(n) => self.name(n),
                    Expr::Bin(op, p, q) if Self::compare_op(op) => {
                        self.compare(p, q)
                    }
                    c => Err(format!(
                        "{} as the condition of a choice that is an operand \
                         of a bitwise operator",
                        kind(c)
                    )),
                }?;
                self.bit_choice(a)?;
                self.bit_choice(b)
            }
            Expr::Name(n) if self.width(n) == 1 => self.name(n),
            x => Err(format!(
                "{} as a branch of a choice that is an operand of a bitwise \
                 operator, which takes a name of one bit",
                kind(x)
            )),
        }
    }

    /// Whether `x` at `i` is a bit of a name, not a word of a memory, and
    /// `i` a number below the name's width or a name that holds no other:
    /// a bit past the top is `x` in Verilog and nought in the model.
    fn bit_inside(&self, x: &Expr, i: &Expr) -> bool {
        let Expr::Name(n) = x else { return false };
        let w = self.width(n) as u128;
        self.mem(n).is_none()
            && match i {
                Expr::Num(k) => *k < w,
                Expr::Name(i) => self.all_below(i, w),
                _ => false,
            }
    }

    /// An operand of `arith` or `bitwise`: a name, a number, or an
    /// extension of a name.
    fn operand(&mut self, x: &Expr) -> Result<(), String> {
        match x {
            Expr::Name(n) => self.name(n),
            Expr::Num(k) => self.num(*k),
            Expr::Sext(..) | Expr::Zext(..) => self.value(x, 0, false),
            x => Err(format!("{} as an operand of arithmetic", kind(x))),
        }
    }

    /// An operand of `+`: what any arithmetic takes, or a sum again
    /// (issue 2112, `arith_nested`), two numbers alone excepted. Verilog
    /// evaluates the inner sum at the width of the outer one's context,
    /// and the model prints it at that width. The Rust run cuts it at its
    /// own, so `value` refuses one that drives more bits than it has.
    fn sum_operand(&mut self, x: &Expr) -> Result<(), String> {
        match x {
            Expr::Bin("+", p, q)
                if !matches!((&**p, &**q), (Expr::Num(_), Expr::Num(_))) =>
            {
                self.sum_operand(p)?;
                self.sum_operand(q)?;
                self.row("arith_nested")
            }
            // Only of a name, and, as `value` checks, one as wide as the
            // sum's context (`arith_not`): in a wider one `~` sets the
            // bits the context adds.
            Expr::Not(y) if matches!(**y, Expr::Name(_)) => {
                self.named(y)?;
                self.row("arith_not")
            }
            x => self.operand(x),
        }
    }

    /// The width of the narrowest sum in `x`, itself included.
    fn least_sum(&self, x: &Expr) -> Option<usize> {
        let Expr::Bin("+", p, q) = x else { return None };
        let inner = [self.least_sum(p), self.least_sum(q)];
        let own = Some(self.l.ewidth(x));
        inner.into_iter().chain([own]).flatten().min()
    }

    /// The width of the narrowest name under a `~` in a sum.
    fn least_not(&self, x: &Expr) -> Option<usize> {
        match x {
            Expr::Bin("+", p, q) => {
                let both = [self.least_not(p), self.least_not(q)];
                both.into_iter().flatten().min()
            }
            Expr::Not(y) => Some(self.l.ewidth(y)),
            _ => None,
        }
    }

    /// A value: what a register or an output is driven with (`whole`),
    /// or what a wire is. `w` is what it is assigned to.
    fn value(&mut self, e: &Expr, w: usize, whole: bool) -> Result<(), String> {
        let num = |x: &Expr| matches!(x, Expr::Num(_));
        match e {
            Expr::Name(n) => self.name(n),
            Expr::Bits(bw, b) => {
                if *bw == 0
                    || b.len() != *bw
                    || !b.chars().all(|c| c == '0' || c == '1')
                {
                    return Err(format!("a literal `{b}` of {bw} bits"));
                }
                self.row("bits")
            }
            Expr::Num(k) => self.num(*k),
            Expr::Bin(
                op @ ("+" | "-" | "*" | "/" | "%" | "&" | "|" | "^"),
                a,
                b,
            ) if !(num(a) && num(b)) => {
                let bitwise = matches!(*op, "&" | "|" | "^");
                let plain = |x: &Expr| {
                    matches!(
                        x,
                        Expr::Name(_)
                            | Expr::Num(_)
                            | Expr::Sext(..)
                            | Expr::Zext(..)
                    )
                };
                if bitwise && !(plain(a) && plain(b)) {
                    self.bit_operand(a)?;
                    self.bit_operand(b)?;
                    return self.row("bitwise_nested");
                }
                if *op == "+" {
                    self.sum_operand(a)?;
                    self.sum_operand(b)?;
                    // The context is the wider of what is driven and what
                    // the writer makes of the sum.
                    let own = Model { l: self.l }.sw(e);
                    if self.least_not(e).is_some_and(|n| w.max(own) > n) {
                        return Err("`~` of a name narrower than the sum it \
                                    is in"
                            .into());
                    }
                    // A carry out of an inner sum must not reach a bit
                    // that is driven. Bits past those are cut, and do not
                    // change the ones below them.
                    let inner = [self.least_sum(a), self.least_sum(b)];
                    if inner.into_iter().flatten().any(|n| w > n) {
                        return Err("a sum inside a sum that drives more \
                                    bits than the inner one has"
                            .into());
                    }
                } else {
                    self.operand(a)?;
                    self.operand(b)?;
                }
                self.row(if bitwise { "bitwise" } else { "arith" })
            }
            Expr::Bin(op, a, b) if Self::compare_op(op) => self.compare(a, b),
            Expr::Bin("&&" | "||", a, b) => self.logic(a, b),
            Expr::Bin("<<" | ">>", a, b) => {
                self.named(a)?;
                match &**b {
                    Expr::Num(k) => self.num(*k),
                    b => self.named(b),
                }?;
                self.row("shift")
            }
            Expr::Bin("<s", a, b)
                if whole
                    && w >= 1
                    && matches!((&**a, &**b), (Expr::Name(x), Expr::Name(y))
                        if self.width(x) == self.width(y)) =>
            {
                self.named(a)?;
                self.named(b)?;
                self.row("slt")
            }
            Expr::Bin(">>>", a, b)
                if whole
                    && matches!(&**a, Expr::Name(x) if self.width(x) == w)
                    && matches!(&**b, Expr::Name(_)) =>
            {
                self.named(a)?;
                self.named(b)?;
                self.row("sshr")
            }
            Expr::Not(a) => match &**a {
                Expr::Bin(op, x, y) if Self::compare_op(op) => {
                    self.compare(x, y)?;
                    self.row("not_bool")
                }
                Expr::Name(n) => {
                    self.name(n)?;
                    self.row("not_bits")
                }
                a => Err(format!("`!` or `~` of {}", kind(a))),
            },
            Expr::Cond(c, a, b) => {
                match &**c {
                    Expr::Name(n) => self.name(n),
                    Expr::Bin(op, x, y) if Self::compare_op(op) => {
                        self.compare(x, y)
                    }
                    // Any other condition the gate admits, `&&` of
                    // comparisons among them.
                    c => self.cond(c).and_then(|_| self.row("cond_logic")),
                }?;
                for x in [a, b] {
                    match &**x {
                        Expr::Name(n) => self.name(n),
                        Expr::Num(k) => self.num(*k),
                        Expr::Bin("+" | "-" | "*" | "/" | "%", ..) => {
                            self.value(x, w, false)
                        }
                        // A literal, or a choice again: the writer's
                        // chain of `?:`, which the model nests as `if`.
                        Expr::Bits(..) | Expr::Cond(..) => self
                            .value(x, w, false)
                            .and_then(|_| self.row("cond_nested")),
                        // A bitwise operator (issue 2112), as it may be
                        // when it is the whole value.
                        Expr::Bin("&" | "|" | "^", ..) => self
                            .value(x, w, false)
                            .and_then(|_| self.row("cond_operator")),
                        // A bit of a name (issue 2112), a memory's word
                        // not among them.
                        Expr::Index(y, i) if self.bit_inside(y, i) => self
                            .value(x, w, false)
                            .and_then(|_| self.row("cond_bit")),
                        x => Err(format!("{} as a choice's branch", kind(x))),
                    }?;
                }
                // Verilog sizes a branch by the choice's context before
                // it evaluates it. `&`, `|` and `^` give the same bits
                // either way; `~` sets every bit the context adds, so
                // under a branch's operator it is refused past one bit.
                // The context is the wider of what is driven and what
                // the writer makes of the choice, a number too wide for
                // the other branch and an inner choice included.
                let own = Model { l: self.l }.sw(e);
                if w.max(own) > 1 && (inverts(a) || inverts(b)) {
                    return Err("`~` under an operator as a branch of a \
                                choice sized wider than one bit"
                        .into());
                }
                self.row("cond")
            }
            Expr::Index(a, i) => match (&**a, &**i) {
                (Expr::Name(m), i) if self.mem(m).is_some() => {
                    self.address(m, i)?;
                    self.row("mem_read")
                }
                (Expr::Name(n), Expr::Num(k)) if *k < self.width(n) as u128 => {
                    self.name(n)?;
                    self.row("index_const")
                }
                // At a name only where it cannot pass the top (#2134).
                (Expr::Name(n), Expr::Name(j))
                    if self.all_below(j, self.width(n) as u128) =>
                {
                    self.name(n)?;
                    self.named(i)?;
                    self.row("index_var")
                }
                (Expr::Bin("&" | "|" | "^", x, y), Expr::Num(0))
                    if matches!((&**x, &**y), (Expr::Name(p), Expr::Name(q))
                        if self.width(p) == 1 && self.width(q) == 1) =>
                {
                    self.named(x)?;
                    self.named(y)?;
                    self.row("index_bit0")
                }
                _ => Err(format!(
                    "a bit of {} at {}, or past the top",
                    kind(a),
                    kind(i)
                )),
            },
            Expr::Slice(a, lo, len) => match &**a {
                Expr::Name(n) if *len >= 1 && lo + len <= self.width(n) => {
                    self.name(n)?;
                    self.row("slice")
                }
                a => Err(format!("a slice of {}, or past the top", kind(a))),
            },
            Expr::Cat(a, b) => {
                self.name_or_slice(a)?;
                self.name_or_slice(b)?;
                self.row("cat")
            }
            // A comparison, one bit, extended by noughts to more (issue
            // 2148, `zext_compare`). Signed, it takes two names of one
            // width, as `slt` does.
            Expr::Zext(a, m)
                if *m > 1
                    && matches!(&**a, Expr::Bin(op, ..)
                        if Self::compare_op(op)) =>
            {
                self.value(a, 1, false)?;
                self.row("zext_compare")
            }
            Expr::Zext(a, m)
                if *m > 1
                    && matches!(&**a, Expr::Bin("<s", x, y)
                        if matches!((&**x, &**y), (Expr::Name(x), Expr::Name(y))
                            if self.width(x) == self.width(y))) =>
            {
                self.value(a, 1, true)?;
                self.row("zext_compare")
            }
            Expr::Sext(a, m) | Expr::Zext(a, m) => match &**a {
                Expr::Name(n) if *m > self.width(n) => {
                    self.name(n)?;
                    self.row(if matches!(e, Expr::Sext(..)) {
                        "sext"
                    } else {
                        "zext"
                    })
                }
                a => Err(format!(
                    "an extension of {} that does not widen it",
                    kind(a)
                )),
            },
            e => Err(format!("{} in a value", kind(e))),
        }
    }
}

/// What kind of node `e` is, for a message.
fn kind(e: &Expr) -> String {
    match e {
        Expr::Name(n) => format!("the name `{n}`"),
        Expr::Num(k) => format!("the number {k}"),
        Expr::Bits(w, _) => format!("a literal of {w} bits"),
        Expr::Bin(op, ..) => format!("`{op}`"),
        Expr::Not(_) => "`!` or `~`".to_string(),
        Expr::Cond(..) => "a choice".to_string(),
        Expr::Index(..) => "a bit".to_string(),
        Expr::Slice(..) => "a slice".to_string(),
        Expr::Cat(..) => "a concatenation".to_string(),
        Expr::Sext(..) => "a sign extension".to_string(),
        Expr::Zext(..) => "a zero extension".to_string(),
        Expr::Cast(..) => "a cast".to_string(),
        Expr::Raw(..) => "a `.raw()` that cuts its value".to_string(),
    }
}

/// Whether a branch of a choice has a `~` or a `!` that Verilog sizes by
/// the choice's context: the branch itself, an operand of its bitwise
/// operator or its sum at any depth, or a branch of a choice in it. What a
/// comparison compares, and what a choice chooses on, has a width of its
/// own and is not looked into. Verilog sizes the operands of the other
/// arithmetic and what a shift shifts by the context too, but no `~` gets
/// here under those: `Gate::operand` refuses it in arithmetic, a shift
/// takes only a name, and `Gate::bit_operand` refuses both inside a
/// bitwise operator. A row that admits one of them has to be looked into
/// here.
fn inverts(branch: &Expr) -> bool {
    match branch {
        Expr::Not(_) => true,
        Expr::Bin("&" | "|" | "^" | "+", p, q) | Expr::Cond(_, p, q) => {
            inverts(p) || inverts(q)
        }
        _ => false,
    }
}

/// Whether `s` is a name made of ASCII letters, digits and `_`, not
/// starting with a digit.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.chars().any(|c| c.is_ascii_alphanumeric())
}

/// Every name the step reads: in a drive's value, a condition, a
/// check, a wire's value, or an address in a drive's target. The name a
/// drive's target drives is not a read.
fn reads(p: &Process, comb: &[(String, usize, Expr)]) -> Vec<String> {
    fn target(out: &mut Vec<String>, t: &Target) {
        match t {
            Target::Name(_) => {}
            Target::Word(_, a) => a.names_into(out),
        }
    }
    fn walk(out: &mut Vec<String>, st: &Stmt) {
        match st {
            Stmt::Drive(t, e) => {
                target(out, t);
                e.names_into(out)
            }
            Stmt::Guard(e) | Stmt::Check(_, e, _) => e.names_into(out),
            Stmt::When(c, a, b) => {
                c.names_into(out);
                for (t, e) in a.iter().chain(b) {
                    target(out, t);
                    e.names_into(out)
                }
            }
            Stmt::Case(arms) => {
                for (c, ds) in arms {
                    c.names_into(out);
                    for (t, e) in ds {
                        target(out, t);
                        e.names_into(out)
                    }
                }
            }
            Stmt::If(arms, els) => {
                for (c, ss) in arms {
                    c.names_into(out);
                    for s in ss {
                        walk(out, s)
                    }
                }
                for s in els {
                    walk(out, s)
                }
            }
        }
    }
    let mut out = Vec::new();
    for st in &p.body {
        walk(&mut out, st);
    }
    for (_, _, e) in comb {
        e.names_into(&mut out);
    }
    out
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

    /// A number no width is known for, which the writer prints as a 32-bit
    /// decimal, and from 2^31 at its own width.
    fn unsized_num(&self, k: u128) {
        assert!(
            k < 1 << 31,
            "lean: unit `{}` has the number {k} where no width is known for \
             it, beyond what a signed 32-bit decimal holds",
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
            Expr::Index(a, _) => match &**a {
                Expr::Name(m) if self.is_mem(m) => l.width(m),
                _ => 1,
            },
            Expr::Slice(_, _, len) => *len,
            Expr::Cat(a, b) => self.sw(a) + self.sw(b),
            Expr::Sext(a, m) | Expr::Zext(a, m) => match l.ewidth(a) {
                n if n >= *m || n == 0 => self.sw(a),
                _ => *m,
            },
            Expr::Cast(..) => self.refuse("a cast the netlist did not resolve"),
            Expr::Raw(..) => self.refuse("a `.raw()` that cuts its value"),
        }
    }

    /// What the gate excludes: no unit it admits reaches here.
    fn refuse(&self, what: &str) -> ! {
        unreachable!("lean: the gate admits no {what} (unit `{}`)", self.name())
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
            // Only where `assign` takes them whole, or an extension of
            // `<s` does.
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
            // A memory's word, before the edge's writes.
            Expr::Index(a, i) if self.mem_of(a).is_some() => {
                let m = self.mem_of(a).unwrap_or_default();
                let ww = l.width(m);
                ext(
                    format!(
                        "({}.toArray.getD {} 0#{ww})",
                        id(m),
                        self.address(i)
                    ),
                    ww,
                    w,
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
                    // A signed comparison is printed only whole, as it is
                    // here: Verilog evaluates it at one bit.
                    let v = match (e, &**a) {
                        (Expr::Zext(..), Expr::Bin("<s", ..)) => {
                            self.assign(a, 1)
                        }
                        (_, a) => self.own(a),
                    };
                    ext(format!("({}.{f} {m})", atom(v)), *m, w)
                }
            },
            Expr::Cast(..) => self.refuse("a cast the netlist did not resolve"),
            Expr::Raw(..) => self.refuse("a `.raw()` that cuts its value"),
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
                w >= 1 && wa == wb && self.l.ewidth(a) == wa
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
                ext(bit(format!("(BitVec.slt {x} {y})")), 1, w)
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
        let regs = fields(l, Kind::Reg);
        let mems = memories(l);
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
        let mem_types: Vec<(&str, String)> = mems
            .iter()
            .map(|(n, w, d)| (*n, format!("Vector (BitVec {w}) {d}")))
            .collect();
        let mem_types: Vec<(&str, &str)> =
            mem_types.iter().map(|(n, t)| (*n, t.as_str())).collect();
        structure(&mut o, "State", &regs, &mem_types);
        structure(&mut o, "Inputs", &ins, added_rst);
        structure(&mut o, "Outputs", &outs, &[]);
        // A memory's words are one vector literal, which Lean elaborates
        // past its default recursion depth when it is long; the depth is
        // raised for `init` alone, before its doc comment, as a memory
        // of more than 64 words needs.
        let deepest = mems.iter().map(|(_, _, d)| *d).max().unwrap_or(0);
        if deepest > 64 {
            let _ = writeln!(
                o,
                "set_option maxRecDepth {} in",
                (8 * deepest).max(512)
            );
        }
        if mems.is_empty() {
            let _ = writeln!(o, "/-- The registers before the first edge. -/");
        } else {
            let _ = writeln!(
                o,
                "/-- The registers and memories before the first edge. -/"
            );
        }
        let mut inits: Vec<String> = regs
            .iter()
            .map(|(n, w)| {
                format!("{} := {}", id(n), bits_lit(l.reg_init(n), *w))
            })
            .collect();
        for (n, w, d) in &mems {
            let first = l.init.iter().rev().find(|(m, _)| m == n);
            let words = first.map(|(_, ws)| ws.as_slice()).unwrap_or(&[]);
            inits.push(format!("{} := {}", id(n), words_lit(words, *w, *d)));
        }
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
        // Only what the step reads is bound, so that Lean's linter finds
        // no variable the model does not use. A declared `rst` is an input
        // the reset below reads, so it is bound whether the body reads it
        // or not. `i'` is read either way: by that binding, or as
        // `i'.rst` where the netlist adds the reset.
        let read = reads(p, comb);
        let is_read = |n: &str| read.iter().any(|r| r == n);
        for (n, _) in regs.iter().filter(|(n, _)| is_read(n)) {
            let _ = writeln!(o, "  let {} := s'.{}", id(n), id(n));
        }
        for (n, _, _) in mems.iter().filter(|(n, _, _)| is_read(n)) {
            let _ = writeln!(o, "  let {} := s'.{}", id(n), id(n));
        }
        for (n, _) in ins
            .iter()
            .filter(|(n, _)| is_read(n) || (declared && *n == reset))
        {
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
        if !declared && mems.is_empty() {
            let _ = writeln!(o, "    n' := {}.init", id(&ns));
        } else if !declared {
            // The registers go back; a memory keeps the words it held
            // before the edge, so a write under the reset is dropped.
            let keep: Vec<String> = mems
                .iter()
                .map(|(n, _, _)| format!("{} := s'.{}", id(n), id(n)))
                .collect();
            let _ = writeln!(
                o,
                "    n' := {{ {}.init with {} }}",
                id(&ns),
                keep.join(", ")
            );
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
            Target::Word(m, a) => {
                let v = self.assign(e, self.l.width(m));
                let name = id(m);
                let _ = writeln!(
                    o,
                    "{ind}n' := {{ n' with {name} := n'.{name}.setIfInBounds \
                     {} {v} }}",
                    self.address(a)
                );
            }
        }
    }

    /// A memory's address as a natural number: a name's value, or a
    /// number. The gate admits no other.
    fn address(&self, a: &Expr) -> String {
        match a {
            Expr::Num(k) => k.to_string(),
            a => format!("{}.toNat", atom(self.own(a))),
        }
    }

    /// The memory an expression names, if it names one.
    fn mem_of<'e>(&self, e: &'e Expr) -> Option<&'e str> {
        match e {
            Expr::Name(m) if self.is_mem(m) => Some(m.as_str()),
            _ => None,
        }
    }

    /// Whether `n` is a memory.
    fn is_mem(&self, n: &str) -> bool {
        self.l
            .fields
            .iter()
            .any(|(f, k, _, _)| *f == n && *k == Some(Kind::Mem))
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

/// The fields of the kind `k`, a register's name and width.
fn fields(l: &Lowered, k: Kind) -> Vec<(&str, usize)> {
    l.fields
        .iter()
        .filter(|(_, fk, _, _)| *fk == Some(k))
        .map(|(n, _, w, _)| (*n, *w))
        .collect()
}

/// The memories: a name, a word's width, and the number of words.
fn memories(l: &Lowered) -> Vec<(&str, usize, usize)> {
    l.fields
        .iter()
        .filter(|(_, k, _, _)| *k == Some(Kind::Mem))
        .map(|(n, _, w, d)| (*n, *w, *d))
        .collect()
}

/// A memory's words as a Lean `Vector` literal: the given first words,
/// then nought, `d` in all.
fn words_lit(words: &[u128], w: usize, d: usize) -> String {
    let all: Vec<String> = (0..d)
        .map(|k| format!("{}#{w}", words.get(k).copied().unwrap_or(0)))
        .collect();
    format!("#v[{}]", all.join(", "))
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
