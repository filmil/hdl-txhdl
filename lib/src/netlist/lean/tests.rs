// SPDX-License-Identifier: Apache-2.0
//! The Lean model's tests: a small unit per construct it covers, held to
//! a model checked in under `lib/lean/`, and a unit per construct it
//! refuses, held to its message.
//!
//! The models under `lib/lean/` are the generator's own earlier output;
//! `//lib:lean_models_test` elaborates each with Lean 4.36.0. Each test
//! also writes the model it printed into Bazel's undeclared outputs, so a
//! changed model can be read there.
use super::super::{Checked, Expr, Lowered, Process, Stmt, Target};
use super::{admitted, chan_lean, lean, lean_replay, Cycle};
use crate::comp::trace::Kind;
use std::panic::AssertUnwindSafe;

/// A unit named `name`: registers, inputs and outputs by name and
/// width, its wires, and the one process's body.
fn unit(
    name: &str,
    regs: &[(&'static str, usize)],
    ins: &[(&str, usize)],
    outs: &[(&str, usize)],
    wires: Vec<(&str, Expr)>,
    body: Vec<Stmt>,
) -> Lowered {
    let port =
        |k: Kind| move |(n, w): &(&str, usize)| (n.to_string(), k, *w, "clk");
    Lowered {
        name: name.to_string(),
        fields: regs
            .iter()
            .map(|(n, w)| (*n, Some(Kind::Reg), *w, 0))
            .collect(),
        ports: ins
            .iter()
            .map(port(Kind::In))
            .chain(outs.iter().map(port(Kind::Out)))
            .collect(),
        wires: wires.into_iter().map(|(n, e)| (n.to_string(), e)).collect(),
        wire_names: Vec::new(),
        procs: vec![Process {
            clock: "clk",
            falling: false,
            body,
        }],
        init: Vec::new(),
        init_regs: Vec::new(),
        async_regs: Vec::new(),
        axi_ports: Vec::new(),
        distributed: Vec::new(),
        ram_styles: Vec::new(),
        arrays: Vec::new(),
        use_dsp: Vec::new(),
        aliases: Vec::new(),
        nets: Vec::new(),
        unregistered: Vec::new(),
        instances: Vec::new(),
        foreign: None,
        groups: Vec::new(),
    }
}

/// A child with the field it lives in, as the macro lists it: a field of
/// no kind, named for the instance.
trait Child {
    fn child(&mut self, i: super::super::Instance);
}

impl Child for Lowered {
    fn child(&mut self, i: super::super::Instance) {
        if !self.fields.iter().any(|(n, ..)| *n == i.name) {
            let name: &'static str = Box::leak(i.name.clone().into_boxed_str());
            self.fields.push((name, None, 0, 0));
        }
        self.instances.push(i);
    }
}

fn n(s: &str) -> Expr {
    Expr::name(s)
}

fn num(k: u128) -> Expr {
    Expr::Num(k)
}

fn bin(op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr::Bin(op, Box::new(a), Box::new(b))
}

fn drive(t: &str, e: Expr) -> Stmt {
    Stmt::Drive(Target::Name(t.to_string()), e)
}

fn pair(t: &str, e: Expr) -> (Target, Expr) {
    (Target::Name(t.to_string()), e)
}

/// The panic message of `f`, or `None` when it does not panic.
fn refusal_of(f: impl FnOnce() -> String) -> Option<String> {
    let f = std::panic::AssertUnwindSafe(f);
    std::panic::catch_unwind(f)
        .err()
        .map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())
}

fn refuses(u: Lowered, why: &str) {
    match refusal_of(move || lean(&u)) {
        Some(m) => assert!(m.contains(why), "refused with `{m}`, not `{why}`"),
        None => panic!("admitted, not refused for `{why}`"),
    }
}

/// Refused, for any one of `whys`.
fn refuses_any(u: Lowered, whys: &[&str]) {
    match refusal_of(move || lean(&u)) {
        Some(m) => {
            assert!(whys.iter().any(|w| m.contains(w)), "refused: `{m}`")
        }
        None => panic!("admitted, not refused"),
    }
}

/// The rows the golden units use: every row a test shows the model of.
fn covered_rows() -> Vec<&'static str> {
    let mut rows: Vec<&'static str> = GOLDENS
        .iter()
        .flat_map(|(name, u, _)| {
            admitted(&u()).unwrap_or_else(|w| panic!("{name}: {w}")).3
        })
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// Refused for `why`, or admitted only through rows a golden shows: for
/// a construct the netlist's passes may turn into another.
fn refused_or_covered(u: Lowered, why: &str) {
    match admitted(&u) {
        Err(m) => assert!(m.contains(why), "refused with `{m}`, not `{why}`"),
        Ok((.., rows)) => {
            let covered = covered_rows();
            for r in rows {
                assert!(covered.contains(&r), "admitted through `{r}`");
            }
        }
    }
}

/// A counter: a register, an input zero-extended into a sum, an output.
fn counter(name: &str) -> Lowered {
    unit(
        name,
        &[("count", 4)],
        &[("step", 2)],
        &[("value", 4)],
        Vec::new(),
        vec![
            drive(
                "count",
                bin("+", n("count"), Expr::Zext(Box::new(n("step")), 4)),
            ),
            drive("value", n("count")),
        ],
    )
}

fn g_counter() -> Lowered {
    counter("counter")
}

/// A unit of one child and nothing else: its ports are the child's.
fn g_children() -> Lowered {
    let mut top = unit(
        "top",
        &[],
        &[("step", 2)],
        &[("value", 4)],
        Vec::new(),
        Vec::new(),
    );
    top.child(super::super::Instance {
        name: "c".into(),
        unit: counter("c"),
        conns: vec![
            ("step".into(), "step".into()),
            ("value".into(), "value".into()),
        ],
    });
    top
}

/// A unit of one child whose input is tied to a constant, a wire of
/// the parent's that holds the writer's bits (issue 498).
fn g_ties() -> Lowered {
    let mut top = g_children();
    top.name = "ties".into();
    top.wires
        .push(("c_tie0".into(), Expr::Bits(2, "11".into())));
    top.instances[0].conns[0].1 = "c_tie0".into();
    top
}

/// A unit of two children with a channel between them: the first takes
/// the parent's `inp` and sends on `link`, and the second receives from
/// it and sends the parent's `out`.
fn g_channels() -> Lowered {
    let mut a = g_chan_parts();
    a.name = "ca".into();
    let mut b = g_chan_parts();
    b.name = "cb".into();
    let mut top = unit("pipe", &[], &[], &[], Vec::new(), Vec::new());
    top.ports.push(("inp".into(), Kind::Rx, 8, "clk"));
    top.ports.push(("out".into(), Kind::Tx, 8, "clk"));
    top.nets.push(("link".into(), Kind::Tx, 8, "clk"));
    let conns = |x: &str, y: &str| {
        vec![("inp".into(), x.into()), ("out".into(), y.into())]
    };
    top.child(super::super::Instance {
        name: "a".into(),
        unit: a,
        conns: conns("inp", "link"),
    });
    top.child(super::super::Instance {
        name: "b".into(),
        unit: b,
        conns: conns("link", "out"),
    });
    top
}

fn g_when_else() -> Lowered {
    unit(
        "when_else",
        &[("r", 4)],
        &[("go", 1), ("a", 4), ("b", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![
            Stmt::When(
                n("go"),
                vec![pair("r", n("a"))],
                vec![pair("r", n("b"))],
            ),
            drive("q", n("r")),
        ],
    )
}

fn g_case_arms() -> Lowered {
    unit(
        "case_arms",
        &[("r", 2)],
        &[("sel", 2)],
        &[("q", 2)],
        Vec::new(),
        vec![
            Stmt::Case(vec![
                (
                    bin("==", n("sel"), num(0)),
                    vec![pair("r", Expr::Bits(2, "01".into()))],
                ),
                (
                    bin("==", n("sel"), num(1)),
                    vec![pair("r", Expr::Bits(2, "10".into()))],
                ),
            ]),
            drive("q", n("r")),
        ],
    )
}

fn g_if_nested() -> Lowered {
    let inner = Stmt::If(
        vec![(n("b"), vec![drive("r", n("x"))])],
        vec![drive("r", num(0))],
    );
    let check = Stmt::Check(
        Checked::Assert,
        bin("<=", n("r"), num(9)),
        "r is a digit".into(),
    );
    unit(
        "if_nested",
        &[("r", 4)],
        &[("a", 1), ("b", 1), ("x", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![
            Stmt::If(
                vec![(n("a"), vec![inner, check])],
                vec![drive("r", bin("+", n("r"), num(1)))],
            ),
            drive("q", n("r")),
        ],
    )
}

/// An `if` of three arms and an else (issue 2112, `else_if`): the second
/// arm does nothing, and the third holds an `if` of its own. More than
/// one condition may hold at an edge, and the first that does wins.
fn g_else_if() -> Lowered {
    let inner = Stmt::If(vec![(n("d"), vec![drive("r", num(0))])], Vec::new());
    unit(
        "else_if",
        &[("r", 4)],
        &[("a", 1), ("b", 1), ("d", 2), ("x", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![
            Stmt::If(
                vec![
                    (n("a"), vec![drive("r", n("x"))]),
                    (bin("==", n("d"), num(2)), Vec::new()),
                    (n("b"), vec![inner]),
                ],
                vec![drive("r", bin("+", n("r"), num(1)))],
            ),
            drive("q", n("r")),
        ],
    )
}

/// `~` of a one-bit name where a condition stands (issue 2112,
/// `cond_not`): in an arm, doubled, under `&&` and `||`, as what a choice
/// chooses on, and in a check.
fn g_cond_not() -> Lowered {
    let not = |x: Expr| Expr::Not(Box::new(x));
    unit(
        "cond_not",
        &[("r", 4)],
        &[("a", 1), ("b", 1), ("d", 2), ("x", 4)],
        &[("q", 4), ("both", 1), ("mixed", 1), ("picked", 4)],
        Vec::new(),
        vec![
            Stmt::If(
                vec![
                    (not(n("a")), vec![drive("r", n("x"))]),
                    (not(not(n("b"))), vec![drive("r", num(0))]),
                ],
                Vec::new(),
            ),
            drive("q", n("r")),
            drive("both", bin("&&", not(n("a")), not(not(n("b"))))),
            drive(
                "mixed",
                bin(
                    "&&",
                    bin("||", not(n("b")), bin("==", n("d"), num(1))),
                    n("a"),
                ),
            ),
            drive(
                "picked",
                Expr::Cond(
                    Box::new(not(n("a"))),
                    Box::new(n("x")),
                    Box::new(n("r")),
                ),
            ),
            Stmt::Check(Checked::Assert, not(n("b")), "b is low".into()),
        ],
    )
}

/// A bitwise operator as a choice's branch (issue 2112,
/// `cond_operator`): of names, driven at their width and at a wider one;
/// with a number; nested, at one bit; with `~`, at one bit; and at the
/// end of a chain of choices.
fn g_cond_operator() -> Lowered {
    let not = |x: Expr| Expr::Not(Box::new(x));
    let cond = |c: Expr, a: Expr, b: Expr| {
        Expr::Cond(Box::new(c), Box::new(a), Box::new(b))
    };
    let d = |k: u128| bin("==", n("d"), num(k));
    unit(
        "cond_operator",
        &[("r", 4)],
        &[("f", 1), ("g", 1), ("h", 1), ("a", 4), ("b", 4), ("d", 2)],
        &[
            ("same", 4),
            ("wider", 8),
            ("mask", 4),
            ("deep", 1),
            ("less", 1),
            ("last", 4),
        ],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("same", cond(n("f"), bin("&", n("a"), n("b")), n("a"))),
            drive("wider", cond(n("f"), n("a"), bin("^", n("a"), n("b")))),
            drive("mask", cond(n("f"), n("a"), bin("&", n("a"), num(10)))),
            drive(
                "deep",
                cond(
                    n("f"),
                    Expr::Bits(1, "0".into()),
                    bin("|", n("g"), bin("&", n("h"), d(1))),
                ),
            ),
            drive("less", cond(n("f"), n("g"), bin("&", n("g"), not(n("h"))))),
            drive(
                "last",
                cond(
                    d(0),
                    n("a"),
                    cond(d(1), n("b"), bin("|", n("a"), n("b"))),
                ),
            ),
        ],
    )
}

/// A bit of a name as a choice's branch (issue 2112, `cond_bit`): at a
/// number, at a name whose every value is below the width, and driven
/// into a wider output.
fn g_cond_bit() -> Lowered {
    let bit = |i: Expr| Expr::Index(Box::new(n("v")), Box::new(i));
    let cond = |a: Expr, b: Expr| {
        Expr::Cond(Box::new(n("f")), Box::new(a), Box::new(b))
    };
    unit(
        "cond_bit",
        &[("r", 1)],
        &[("f", 1), ("v", 8), ("i", 3), ("a", 4)],
        &[("fixed", 1), ("chosen", 1), ("wider", 4)],
        Vec::new(),
        vec![
            drive("r", n("f")),
            drive("fixed", cond(bit(num(3)), Expr::Bits(1, "0".into()))),
            drive("chosen", cond(bit(n("i")), bit(num(0)))),
            drive("wider", cond(n("a"), bit(n("i")))),
        ],
    )
}

/// A bit of a name as an operand of a bitwise operator (issue 2112,
/// `bitwise_bit`): a parity, and one driven into a wider output.
fn g_bitwise_bit() -> Lowered {
    let bit = |k| Expr::Index(Box::new(n("v")), Box::new(num(k)));
    unit(
        "bitwise_bit",
        &[("r", 1)],
        &[("f", 1), ("v", 8)],
        &[("odd", 1), ("wider", 4)],
        Vec::new(),
        vec![
            drive("r", n("f")),
            drive("odd", bin("^", bin("^", bit(0), bit(1)), bit(2))),
            drive("wider", bin("&", n("f"), bit(7))),
        ],
    )
}

/// A sum inside a sum (issue 2112, `arith_nested`), of four-bit names: on
/// the left, on the right, driven into less, and with a number wider than
/// the name beside it; one of two-bit names beside a wider name, driven
/// into its own two bits; and one of one-bit names. None drives more bits
/// than an inner sum has.
fn g_arith_nested() -> Lowered {
    let ab = || bin("+", n("a"), n("b"));
    unit(
        "arith_nested",
        &[("r", 4)],
        &[("a", 4), ("b", 4), ("c", 4), ("d", 2), ("f", 1)],
        &[
            ("cut", 4),
            ("right", 4),
            ("less", 2),
            ("number", 4),
            ("inner", 2),
            ("one", 1),
        ],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("cut", bin("+", ab(), n("c"))),
            drive("right", bin("+", n("c"), ab())),
            drive("less", bin("+", ab(), n("c"))),
            drive("number", bin("+", bin("+", n("a"), num(20)), n("b"))),
            // The carry of `d + d` is evaluated, at four bits, and is past
            // the two that are driven.
            drive("inner", bin("+", n("c"), bin("+", n("d"), n("d")))),
            drive("one", bin("+", bin("+", n("f"), n("f")), n("f"))),
        ],
    )
}

/// The Verilog of a nested sum casts nothing, so by its own rule a wider
/// target would keep the carry of the inner one, which the Rust run cuts.
/// That is why the gate refuses it there.
#[test]
fn a_nested_sum_is_written_without_a_width() {
    let e = bin("+", bin("+", n("a"), n("b")), n("c"));
    let v = super::super::vexpr(&e, &g_arith_nested());
    assert_eq!(v, "((a + b) + c)");
}

/// `~` of a name as an operand of a sum (issue 2112, `arith_not`), which
/// is how a value is negated: at the width of the name, and driven into
/// less; and of a one-bit name, alone and as a branch of a one-bit choice.
fn g_arith_not() -> Lowered {
    let neg = |x: &str| bin("+", Expr::Not(Box::new(n(x))), num(1));
    unit(
        "arith_not",
        &[("r", 4)],
        &[("a", 4), ("b", 4), ("f", 1)],
        &[
            ("minus", 4),
            ("less", 4),
            ("low", 2),
            ("one", 1),
            ("pick", 1),
        ],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("minus", neg("a")),
            drive("less", bin("+", n("a"), neg("b"))),
            drive("low", neg("a")),
            drive("one", neg("f")),
            drive(
                "pick",
                Expr::Cond(
                    Box::new(n("f")),
                    Box::new(n("f")),
                    Box::new(neg("f")),
                ),
            ),
        ],
    )
}

fn g_checks() -> Lowered {
    unit(
        "checks",
        &[("c", 4)],
        &[("s", 2)],
        &[("q", 4)],
        Vec::new(),
        vec![
            Stmt::Check(
                Checked::Assume,
                bin("!=", n("s"), num(3)),
                "s is not three".into(),
            ),
            Stmt::Check(
                Checked::Assert,
                bin("<=", n("c"), num(9)),
                "c is a digit".into(),
            ),
            Stmt::Check(
                Checked::Cover,
                bin("==", n("c"), num(9)),
                "c reaches \"nine\"".into(),
            ),
            drive("c", bin("+", n("c"), Expr::Zext(Box::new(n("s")), 4))),
            drive("q", n("c")),
        ],
    )
}

fn g_declared_reset() -> Lowered {
    unit(
        "declared_reset",
        &[("r", 4)],
        &[("rst", 1), ("a", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![
            Stmt::When(
                n("rst"),
                vec![pair("r", num(0))],
                vec![pair("r", n("a"))],
            ),
            Stmt::Check(
                Checked::Assert,
                bin("<=", n("r"), num(15)),
                "r fits".into(),
            ),
            drive("q", n("r")),
        ],
    )
}

/// Each input read on one path only: in an `if`'s arm, a `when!`, a
/// `case!`'s arm and its condition, a check, and a wire; and `h` read
/// nowhere. The step binds every input but `h`, and no register, since
/// none is read.
fn g_read_paths() -> Lowered {
    unit(
        "read_paths",
        &[("r", 4), ("s", 4)],
        &[
            ("a", 4),
            ("b", 4),
            ("c", 4),
            ("d", 2),
            ("e", 4),
            ("f", 1),
            ("g", 4),
            ("h", 4),
        ],
        &[("q", 4)],
        vec![("w", n("e"))],
        vec![
            Stmt::If(vec![(n("f"), vec![drive("r", n("a"))])], Vec::new()),
            Stmt::When(
                n("f"),
                vec![pair("s", n("b"))],
                vec![pair("s", num(0))],
            ),
            Stmt::Case(vec![(
                bin("==", n("d"), num(1)),
                vec![pair("s", n("c"))],
            )]),
            Stmt::Check(
                Checked::Assert,
                bin("<=", n("g"), num(9)),
                "g is a digit".into(),
            ),
            drive("q", n("w")),
        ],
    )
}

/// A unit that reads no input: the step binds none, and `i'` is read only
/// as the reset the netlist adds.
fn g_free_running() -> Lowered {
    unit(
        "free_running",
        &[("c", 4)],
        &[("step", 2)],
        &[("q", 4)],
        Vec::new(),
        vec![drive("c", bin("+", n("c"), num(1))), drive("q", n("c"))],
    )
}

/// A declared `rst` the body never reads: the step binds it, since the
/// reset reads it, and binds no other input.
fn g_declared_rst_unread() -> Lowered {
    unit(
        "declared_rst_unread",
        &[("c", 4)],
        &[("rst", 1), ("a", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![drive("c", bin("+", n("c"), num(1))), drive("q", n("c"))],
    )
}

/// The unit with a memory `m` of `d` words of `w` bits added.
fn with_mem(mut u: Lowered, w: usize, d: usize) -> Lowered {
    u.fields.push(("m", Some(Kind::Mem), w, d));
    u
}

fn word(m: &str, a: Expr) -> Target {
    Target::Word(m.to_string(), a)
}

fn read(m: &str, a: Expr) -> Expr {
    Expr::Index(Box::new(n(m)), Box::new(a))
}

/// A memory of four bytes: a write under an enable, and a read of
/// another address that is an output, as `ex_mem`'s.
fn g_mem_rw() -> Lowered {
    with_mem(
        unit(
            "mem_rw",
            &[],
            &[("we", 1), ("wa", 2), ("wd", 8), ("ra", 2)],
            &[("q", 8)],
            Vec::new(),
            vec![
                Stmt::When(
                    n("we"),
                    vec![(word("m", n("wa")), n("wd"))],
                    Vec::new(),
                ),
                drive("q", read("m", n("ra"))),
            ],
        ),
        8,
        4,
    )
}

/// A memory with first words, read at a number, and read into a
/// register at an address.
fn g_mem_init() -> Lowered {
    let mut u = with_mem(
        unit(
            "mem_init",
            &[("r", 4)],
            &[("ra", 2)],
            &[("q", 4), ("p", 4)],
            Vec::new(),
            vec![
                drive("r", read("m", n("ra"))),
                drive("q", read("m", num(1))),
                drive("p", n("r")),
            ],
        ),
        4,
        4,
    );
    u.init.push(("m".into(), vec![3, 5]));
    u
}

/// A channel at each end, without a guard: a register loaded from the
/// receiving end's data when it is valid, whose ready is driven; and a
/// sending end whose data is the register and whose valid is set,
/// reading its ready. Each part is a plain port of the model.
fn g_chan_parts() -> Lowered {
    let mut u = unit(
        "chan_parts",
        &[("r", 8)],
        &[],
        &[],
        Vec::new(),
        vec![
            Stmt::When(
                bin("&&", n("inp_valid"), n("out_ready")),
                vec![(Target::Name("r".into()), n("inp_data"))],
                Vec::new(),
            ),
            drive("inp_ready", n("out_ready")),
            drive("out_data", n("r")),
            drive("out_valid", Expr::Bits(1, "1".into())),
        ],
    );
    u.ports.push(("inp".to_string(), Kind::Rx, 8, "clk"));
    u.ports.push(("out".to_string(), Kind::Tx, 8, "clk"));
    u
}

/// A replay of a unit with a sending end compares the sender's data only
/// where the run recorded its valid high, and every other output, the
/// valid among them, on every edge.
#[test]
fn a_senders_data_is_compared_under_its_recorded_valid() {
    let e = Cycle {
        inputs: vec![("inp_data", 3), ("inp_valid", 1), ("out_ready", 1)],
        reset: false,
        state: vec![("r", 3)],
        words: vec![],
        outputs: vec![("inp_ready", 1), ("out_data", 0), ("out_valid", 1)],
    };
    let m = lean_replay(&g_chan_parts(), &[("r", 0)], &[], &[e]);
    let (lq, rq) = ("\u{ab}", "\u{bb}");
    let f = |x: &str, n: &str| format!("{x}.2.1.{lq}{n}{rq}");
    assert!(m.contains(&format!(
        "({} != 1#1 || {} == {})",
        f("e", "out_valid"),
        f("m", "out_data"),
        f("e", "out_data")
    )));
    assert!(m.contains(&format!(
        "{} == {}",
        f("m", "out_valid"),
        f("e", "out_valid")
    )));
    assert!(m.contains(&format!(
        "{} == {}",
        f("m", "inp_ready"),
        f("e", "inp_ready")
    )));
    assert!(m.contains(
        "theorem replay : rowsAgree (runStates init replayInputs) \
         replayExpected = true"
    ));
}

/// The forms of a unit of several waits, as `ex_hold`'s lowering prints
/// them, with numbers where its Verilog compares against literals (a
/// literal in a comparison is a later row): a phase register compared
/// inside `&&` and `||`, `!` of a comparison, a chain of choices whose
/// branches are literals, a choice nested in a `then` branch with
/// arithmetic in it, a choice on `||`, and bitwise operators over
/// one-bit names, `~` of a literal, and comparisons.
fn g_forms() -> Lowered {
    let eq = |a: &str, k: u128| bin("==", n(a), num(k));
    let bits = |b: &str| Expr::Bits(b.len(), b.into());
    let cond = |c: Expr, a: Expr, b: Expr| {
        Expr::Cond(Box::new(c), Box::new(a), Box::new(b))
    };
    let not = |x: Expr| Expr::Not(Box::new(x));
    unit(
        "forms",
        &[("at", 2), ("held", 8), ("ph", 2)],
        &[("v", 1), ("go", 1), ("d", 8)],
        &[
            ("p", 2),
            ("b", 1),
            ("q", 1),
            ("o", 1),
            ("k", 1),
            ("m", 1),
            ("cb", 1),
            ("l", 1),
            ("h", 8),
        ],
        vec![("first", bin("&&", eq("at", 0), n("v")))],
        vec![
            Stmt::When(
                n("first"),
                vec![
                    (Target::Name("held".into()), n("d")),
                    (Target::Name("at".into()), num(1)),
                    (Target::Name("ph".into()), bits("01")),
                ],
                Vec::new(),
            ),
            drive(
                "p",
                cond(
                    n("first"),
                    bits("01"),
                    cond(eq("at", 1), bits("10"), n("ph")),
                ),
            ),
            drive(
                "b",
                cond(bin("&&", eq("at", 2), n("go")), bits("0"), bits("1")),
            ),
            drive("q", bin("&", bin("&", n("v"), not(n("go"))), eq("at", 2))),
            drive("o", bin("^", bin("|", n("v"), not(bits("1"))), n("go"))),
            drive("k", bin("|", bits("0"), bin("&", n("v"), n("go")))),
            drive("m", bin("==", n("ph"), bits("01"))),
            drive(
                "cb",
                cond(bin("&", n("v"), not(n("go"))), bits("1"), bits("0")),
            ),
            drive(
                "l",
                cond(
                    bin("||", eq("at", 1), not(eq("at", 2))),
                    bits("1"),
                    bits("0"),
                ),
            ),
            drive(
                "h",
                cond(
                    n("first"),
                    cond(n("go"), bin("+", n("held"), num(1)), n("held")),
                    n("d"),
                ),
            ),
        ],
    )
}

/// A memory in a unit that declares `rst`: a write at a number on
/// every edge, a second under an enable after it, a read at an address,
/// and a read widened into a wider output.
fn g_mem_paths() -> Lowered {
    with_mem(
        unit(
            "mem_paths",
            &[],
            &[("rst", 1), ("we", 1), ("a", 2), ("d", 8)],
            &[("q", 8), ("p", 16)],
            Vec::new(),
            vec![
                Stmt::Drive(word("m", num(3)), n("d")),
                Stmt::When(
                    n("we"),
                    vec![(word("m", n("a")), n("d"))],
                    Vec::new(),
                ),
                drive("q", read("m", n("a"))),
                drive("p", read("m", num(0))),
            ],
        ),
        8,
        4,
    )
}

fn g_wide_target() -> Lowered {
    unit(
        "wide_target",
        &[("r", 8)],
        &[("a", 4), ("b", 4)],
        &[("q", 8)],
        Vec::new(),
        vec![drive("r", bin("+", n("a"), n("b"))), drive("q", n("r"))],
    )
}

fn g_literal_widen() -> Lowered {
    unit(
        "literal_widen",
        &[("c", 4)],
        &[],
        &[("eq", 1), ("q", 4)],
        vec![("big", bin("==", n("c"), num(16)))],
        vec![
            drive("eq", n("big")),
            drive("c", bin("+", n("c"), num(1))),
            drive("q", n("c")),
        ],
    )
}

fn g_logic_ops() -> Lowered {
    unit(
        "logic_ops",
        &[("r", 1)],
        &[("a", 4), ("b", 2), ("c", 1)],
        &[("and_o", 1), ("or_o", 1), ("not_o", 1)],
        Vec::new(),
        vec![
            drive("r", n("c")),
            drive("and_o", bin("&&", n("a"), n("b"))),
            drive("or_o", bin("||", n("a"), n("c"))),
            drive("not_o", Expr::Not(Box::new(bin("==", n("a"), num(0))))),
        ],
    )
}

fn g_signed_ops() -> Lowered {
    unit(
        "signed_ops",
        &[("r", 4)],
        &[("a", 4), ("c", 4), ("b", 8), ("s", 3)],
        &[("lt", 1), ("ltw", 8), ("sh", 8)],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("lt", bin("<s", n("a"), n("c"))),
            drive("ltw", bin("<s", n("a"), n("c"))),
            drive("sh", bin(">>>", n("b"), n("s"))),
        ],
    )
}

fn g_shifts() -> Lowered {
    unit(
        "shifts",
        &[("r", 8)],
        &[("x", 8), ("k", 3)],
        &[("l2", 8), ("rk", 8)],
        Vec::new(),
        vec![
            drive("r", n("x")),
            drive("l2", bin("<<", n("x"), num(2))),
            drive("rk", bin(">>", n("x"), n("k"))),
        ],
    )
}

fn g_bits() -> Lowered {
    let b = Box::new;
    unit(
        "bits",
        &[("r", 8)],
        &[("x", 8), ("i", 3), ("f", 1)],
        &[
            ("b3", 1),
            ("bi", 1),
            ("fb0", 1),
            ("sl", 4),
            ("cat", 9),
            ("sx", 12),
            ("zx", 12),
        ],
        Vec::new(),
        vec![
            drive("r", n("x")),
            drive("b3", Expr::Index(b(n("x")), b(num(3)))),
            drive("bi", Expr::Index(b(n("x")), b(n("i")))),
            drive("fb0", Expr::Index(b(n("f")), b(num(0)))),
            drive("sl", Expr::Slice(b(n("x")), 2, 4)),
            drive("cat", Expr::Cat(b(n("f")), b(n("x")))),
            drive("sx", Expr::Sext(b(n("x")), 12)),
            drive("zx", Expr::Zext(b(n("x")), 12)),
        ],
    )
}

fn g_cond_num() -> Lowered {
    let c = |a: Expr, b: Expr| {
        Expr::Cond(Box::new(n("c")), Box::new(a), Box::new(b))
    };
    unit(
        "cond_num",
        &[("r", 4)],
        &[("c", 1), ("a", 4)],
        &[("q", 4), ("u", 4)],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("q", c(n("a"), num(7))),
            drive("u", c(num(3), num(5))),
        ],
    )
}

fn g_keyword() -> Lowered {
    unit(
        "keyword",
        &[("count", 4)],
        &[("from", 2)],
        &[("value", 4)],
        Vec::new(),
        vec![
            drive("count", Expr::Zext(Box::new(n("from")), 4)),
            drive("value", n("count")),
        ],
    )
}

fn g_not_bitwise() -> Lowered {
    unit(
        "not_bitwise",
        &[("r", 4)],
        &[("a", 4)],
        &[("q", 4)],
        Vec::new(),
        vec![drive("r", n("a")), drive("q", Expr::Not(Box::new(n("a"))))],
    )
}

fn g_mul_div_mod() -> Lowered {
    unit(
        "mul_div_mod",
        &[("r", 4)],
        &[("a", 4), ("b", 4)],
        &[("p", 4), ("d", 4), ("m", 4)],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("p", bin("*", n("a"), n("b"))),
            drive("d", bin("/", n("a"), n("b"))),
            drive("m", bin("%", n("a"), n("b"))),
        ],
    )
}

fn g_bitwise_ops() -> Lowered {
    unit(
        "bitwise_ops",
        &[("r", 4)],
        &[("a", 4), ("b", 4)],
        &[("x_and", 4), ("x_or", 4), ("x_xor", 4)],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("x_and", bin("&", n("a"), n("b"))),
            drive("x_or", bin("|", n("a"), n("b"))),
            drive("x_xor", bin("^", n("a"), n("b"))),
        ],
    )
}

fn g_compares() -> Lowered {
    unit(
        "compares",
        &[("r", 4)],
        &[("a", 4), ("b", 4)],
        &[("lt", 1), ("ge", 1)],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("lt", bin("<", n("a"), n("b"))),
            drive("ge", bin(">=", n("a"), n("b"))),
        ],
    )
}

/// Comparisons whose left side is zero-extended (issue 2112,
/// `compare_zext`): a name, a slice and a bit, against a right side of
/// the extension's width, a wider one, a narrower one, a number, a
/// number past the extension's width, which widens both sides as the
/// Verilog writer has it, and a literal.
fn g_compare_zext() -> Lowered {
    let zext = |x: Expr, m: usize| Expr::Zext(Box::new(x), m);
    let slice = |x: &str, lo, len| Expr::Slice(Box::new(n(x)), lo, len);
    let bit = |x: &str, k| Expr::Index(Box::new(n(x)), Box::new(num(k)));
    unit(
        "compare_zext",
        &[("r", 8)],
        &[("s", 2), ("d", 8), ("c", 8), ("f", 1)],
        &[
            ("name", 1),
            ("part", 1),
            ("one", 1),
            ("wider", 1),
            ("narrower", 1),
            ("number", 1),
            ("past", 1),
            ("lit", 1),
        ],
        Vec::new(),
        vec![
            drive("r", n("c")),
            drive("name", bin(">", zext(n("s"), 8), n("c"))),
            drive("part", bin("<", zext(slice("d", 6, 2), 8), n("c"))),
            drive("one", bin("==", zext(bit("d", 5), 8), n("c"))),
            drive("wider", bin("<", zext(n("s"), 4), n("c"))),
            drive("narrower", bin(">", zext(n("s"), 8), n("f"))),
            drive("number", bin("==", zext(n("s"), 8), num(3))),
            drive("past", bin("==", zext(n("s"), 8), num(256))),
            drive(
                "lit",
                bin("==", zext(n("s"), 8), Expr::Bits(8, "00000101".into())),
            ),
        ],
    )
}

/// The Verilog gives a number past the extension's width its own width,
/// nine bits here, as the model of `compare_zext` does: neither cuts it.
#[test]
fn a_number_past_an_extension_keeps_its_bits_in_the_verilog() {
    let e = bin("==", Expr::Zext(Box::new(n("s")), 8), num(256));
    let v = super::super::vexpr(&e, &g_compare_zext());
    assert_eq!(v, "({{6{1'b0}}, s} == 9'h100)");
}

/// A slice of a name as an operand (issue 2112, `slice_operands`): a join
/// of two slices of one name, the low half first, so that the order shows;
/// a join of a name and a slice; and a slice on either side of a
/// comparison: at the top of its name, in the middle of it, against a name
/// of its own width and against a narrower one, and against a literal.
fn g_slice_operands() -> Lowered {
    let slice = |x: &str, lo, len| Expr::Slice(Box::new(n(x)), lo, len);
    let cat = |a: Expr, b: Expr| Expr::Cat(Box::new(a), Box::new(b));
    unit(
        "slice_operands",
        &[("r", 8)],
        &[("p", 16), ("px", 24), ("b", 8), ("c", 4)],
        &[
            ("swapped", 16),
            ("mixed", 12),
            ("top", 1),
            ("narrow", 1),
            ("lit", 1),
            ("middle", 1),
            ("less_b", 1),
            ("eq_b", 1),
            ("num", 1),
            ("two", 1),
        ],
        Vec::new(),
        vec![
            drive("r", n("b")),
            drive("swapped", cat(slice("p", 0, 8), slice("p", 8, 8))),
            drive("mixed", cat(n("c"), slice("b", 0, 8))),
            drive("top", bin(">", slice("px", 16, 8), n("b"))),
            drive("narrow", bin("<", slice("px", 8, 8), n("c"))),
            drive(
                "lit",
                bin("==", slice("p", 0, 1), Expr::Bits(1, "1".into())),
            ),
            drive("middle", bin("==", n("b"), slice("px", 4, 8))),
            // Narrower than the other side: on the left and on the right.
            drive("less_b", bin("<", slice("p", 0, 4), n("b"))),
            drive("eq_b", bin("==", n("b"), slice("p", 0, 4))),
            // Against a number, which takes the width of the slice.
            drive("num", bin("==", slice("p", 4, 8), num(0x5a))),
            // Against a slice of another width.
            drive("two", bin("<", slice("p", 0, 4), slice("px", 8, 8))),
        ],
    )
}

/// The model of `slice_operands` with a run replayed in it, for edges
/// whose expected outputs are computed here, from the inputs, in Rust
/// integers: each slice is shifted and masked, and each comparison is of
/// numbers. Lean states that the model gives these outputs, so a slice
/// the model takes from another place, a join in the other order or a
/// comparison at the wrong width makes a statement false (issue 2112).
fn slice_operands_replay() -> String {
    let net = g_slice_operands();
    let bits = |v: u128, lo: u32, len: u32| (v >> lo) & ((1u128 << len) - 1);
    let edge = |p: u128, px: u128, b: u128, c: u128| Cycle {
        inputs: vec![("p", p), ("px", px), ("b", b), ("c", c)],
        reset: false,
        state: vec![("r", b)],
        words: vec![],
        outputs: vec![
            ("swapped", bits(p, 0, 8) << 8 | bits(p, 8, 8)),
            ("mixed", c << 8 | bits(b, 0, 8)),
            ("top", u128::from(bits(px, 16, 8) > b)),
            ("narrow", u128::from(bits(px, 8, 8) < c)),
            ("lit", bits(p, 0, 1)),
            ("middle", u128::from(b == bits(px, 4, 8))),
            ("less_b", u128::from(bits(p, 0, 4) < b)),
            ("eq_b", u128::from(b == bits(p, 0, 4))),
            ("num", u128::from(bits(p, 4, 8) == 0x5a)),
            ("two", u128::from(bits(p, 0, 4) < bits(px, 8, 8))),
        ],
    };
    let cycles = [
        edge(0xa5c3, 0x5ab34f, 0x34, 0x9),
        edge(0x05a5, 0x00_03_40, 0xf0, 0x2),
        edge(0x0007, 0x07_07_07, 0x07, 0x0),
        edge(0xffff, 0x12_ff_ff, 0x0f, 0xf),
        edge(0x1234, 0x01_02_03, 0x23, 0x4),
    ];
    let init = [("r", 0)];
    format!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles))
}

/// The replay is the one checked in under `lib/lean/`, which
/// `//lib:lean_models_test` elaborates, and which Lean's `decide` proves
/// for these edges; `//lib:slice_operands_replay_test` also holds that
/// two planted copies of it are rejected.
#[test]
fn the_slice_operands_replay_is_the_one_checked_in() {
    let got = slice_operands_replay();
    if let Ok(d) = std::env::var("TEST_UNDECLARED_OUTPUTS_DIR") {
        let _ = std::fs::write(format!("{d}/slice_operands_replay.lean"), &got);
    }
    assert!(
        got == include_str!("../../../lean/slice_operands_replay.lean"),
        "the replay of the slice operands is now other"
    );
}

/// A choice as an operand of a bitwise operator (issue 2112,
/// `bitwise_cond`): on comparisons, one inside another; on a name, as
/// the left operand; and driven into a wider output.
fn g_bitwise_cond() -> Lowered {
    let cond = |c: Expr, a: Expr, b: Expr| {
        Expr::Cond(Box::new(c), Box::new(a), Box::new(b))
    };
    let eq = |k: u128| bin("==", n("d"), num(k));
    unit(
        "bitwise_cond",
        &[("r", 1)],
        &[("v", 1), ("a", 1), ("b", 1), ("c", 1), ("d", 2)],
        &[("deep", 1), ("left", 1), ("wide", 4)],
        Vec::new(),
        vec![
            drive("r", n("v")),
            drive(
                "deep",
                bin(
                    "&",
                    n("v"),
                    cond(eq(2), n("a"), cond(eq(1), n("b"), n("c"))),
                ),
            ),
            drive("left", bin("|", cond(n("d"), n("b"), n("c")), n("v"))),
            drive("wide", bin("^", n("v"), cond(n("a"), n("b"), n("c")))),
        ],
    )
}

/// A comparison extended to a stated width (issue 2148, `zext_compare`):
/// unsigned and signed, into the width stated and into more, and each as
/// an operand of a sum.
fn g_zext_compare() -> Lowered {
    let to = |op, w| Expr::Zext(Box::new(bin(op, n("a"), n("b"))), w);
    unit(
        "zext_compare",
        &[("r", 4)],
        &[("a", 4), ("b", 4)],
        &[
            ("below", 8),
            ("sbelow", 8),
            ("more", 8),
            ("sum", 4),
            ("ssum", 4),
        ],
        Vec::new(),
        vec![
            drive("r", n("a")),
            drive("below", to("<", 8)),
            drive("sbelow", to("<s", 8)),
            drive("more", to("==", 2)),
            drive("sum", bin("+", n("a"), to("<", 4))),
            drive("ssum", bin("+", n("a"), to("<s", 4))),
        ],
    )
}

fn g_shift_wide() -> Lowered {
    unit(
        "shift_wide",
        &[("r", 16)],
        &[("x", 8)],
        &[("q", 16)],
        Vec::new(),
        vec![drive("r", bin("<<", n("x"), num(2))), drive("q", n("r"))],
    )
}

fn g_wires_out_of_order() -> Lowered {
    unit(
        "wires_out_of_order",
        &[("r", 4)],
        &[("a", 2)],
        &[("q", 4)],
        vec![
            ("w2", bin("+", n("w1"), num(1))),
            ("w1", Expr::Zext(Box::new(n("a")), 4)),
        ],
        vec![drive("r", n("w2")), drive("q", n("r"))],
    )
}

fn g_reset_values() -> Lowered {
    let mut u = counter("reset_values");
    u.fields.push(("flag", Some(Kind::Reg), 1, 0));
    u.init_regs = vec![
        ("count".to_string(), "0101".to_string()),
        ("flag".to_string(), "1".to_string()),
    ];
    u.procs[0]
        .body
        .push(drive("flag", Expr::Not(Box::new(n("flag")))));
    u
}

fn g_index_compound() -> Lowered {
    let b = Box::new;
    unit(
        "index_compound",
        &[("r", 1)],
        &[("f", 1), ("g", 1)],
        &[("q", 1)],
        Vec::new(),
        vec![
            drive("r", n("f")),
            drive("q", Expr::Index(b(bin("&", n("f"), n("g"))), b(num(0)))),
        ],
    )
}

/// Every golden: its name, its unit, and its model under `lib/lean/`.
#[allow(clippy::type_complexity)]
const GOLDENS: &[(&str, fn() -> Lowered, &str)] = &[
    (
        "children",
        g_children,
        include_str!("../../../lean/children.lean"),
    ),
    (
        "channels",
        g_channels,
        include_str!("../../../lean/channels.lean"),
    ),
    ("ties", g_ties, include_str!("../../../lean/ties.lean")),
    (
        "counter",
        g_counter,
        include_str!("../../../lean/counter.lean"),
    ),
    (
        "when_else",
        g_when_else,
        include_str!("../../../lean/when_else.lean"),
    ),
    (
        "case_arms",
        g_case_arms,
        include_str!("../../../lean/case_arms.lean"),
    ),
    (
        "if_nested",
        g_if_nested,
        include_str!("../../../lean/if_nested.lean"),
    ),
    (
        "else_if",
        g_else_if,
        include_str!("../../../lean/else_if.lean"),
    ),
    (
        "cond_not",
        g_cond_not,
        include_str!("../../../lean/cond_not.lean"),
    ),
    (
        "cond_operator",
        g_cond_operator,
        include_str!("../../../lean/cond_operator.lean"),
    ),
    (
        "cond_bit",
        g_cond_bit,
        include_str!("../../../lean/cond_bit.lean"),
    ),
    (
        "bitwise_bit",
        g_bitwise_bit,
        include_str!("../../../lean/bitwise_bit.lean"),
    ),
    (
        "arith_nested",
        g_arith_nested,
        include_str!("../../../lean/arith_nested.lean"),
    ),
    (
        "arith_not",
        g_arith_not,
        include_str!("../../../lean/arith_not.lean"),
    ),
    (
        "checks",
        g_checks,
        include_str!("../../../lean/checks.lean"),
    ),
    (
        "declared_reset",
        g_declared_reset,
        include_str!("../../../lean/declared_reset.lean"),
    ),
    (
        "wide_target",
        g_wide_target,
        include_str!("../../../lean/wide_target.lean"),
    ),
    (
        "literal_widen",
        g_literal_widen,
        include_str!("../../../lean/literal_widen.lean"),
    ),
    (
        "logic_ops",
        g_logic_ops,
        include_str!("../../../lean/logic_ops.lean"),
    ),
    (
        "signed_ops",
        g_signed_ops,
        include_str!("../../../lean/signed_ops.lean"),
    ),
    (
        "shifts",
        g_shifts,
        include_str!("../../../lean/shifts.lean"),
    ),
    ("bits", g_bits, include_str!("../../../lean/bits.lean")),
    (
        "cond_num",
        g_cond_num,
        include_str!("../../../lean/cond_num.lean"),
    ),
    (
        "keyword",
        g_keyword,
        include_str!("../../../lean/keyword.lean"),
    ),
    (
        "not_bitwise",
        g_not_bitwise,
        include_str!("../../../lean/not_bitwise.lean"),
    ),
    (
        "mul_div_mod",
        g_mul_div_mod,
        include_str!("../../../lean/mul_div_mod.lean"),
    ),
    (
        "bitwise_ops",
        g_bitwise_ops,
        include_str!("../../../lean/bitwise_ops.lean"),
    ),
    (
        "compares",
        g_compares,
        include_str!("../../../lean/compares.lean"),
    ),
    (
        "shift_wide",
        g_shift_wide,
        include_str!("../../../lean/shift_wide.lean"),
    ),
    (
        "wires_out_of_order",
        g_wires_out_of_order,
        include_str!("../../../lean/wires_out_of_order.lean"),
    ),
    (
        "reset_values",
        g_reset_values,
        include_str!("../../../lean/reset_values.lean"),
    ),
    (
        "index_compound",
        g_index_compound,
        include_str!("../../../lean/index_compound.lean"),
    ),
    (
        "read_paths",
        g_read_paths,
        include_str!("../../../lean/read_paths.lean"),
    ),
    (
        "free_running",
        g_free_running,
        include_str!("../../../lean/free_running.lean"),
    ),
    (
        "declared_rst_unread",
        g_declared_rst_unread,
        include_str!("../../../lean/declared_rst_unread.lean"),
    ),
    (
        "mem_rw",
        g_mem_rw,
        include_str!("../../../lean/mem_rw.lean"),
    ),
    (
        "mem_init",
        g_mem_init,
        include_str!("../../../lean/mem_init.lean"),
    ),
    (
        "mem_paths",
        g_mem_paths,
        include_str!("../../../lean/mem_paths.lean"),
    ),
    (
        "chan_parts",
        g_chan_parts,
        include_str!("../../../lean/chan_parts.lean"),
    ),
    ("forms", g_forms, include_str!("../../../lean/forms.lean")),
    (
        "compare_zext",
        g_compare_zext,
        include_str!("../../../lean/compare_zext.lean"),
    ),
    (
        "zext_compare",
        g_zext_compare,
        include_str!("../../../lean/zext_compare.lean"),
    ),
    (
        "bitwise_cond",
        g_bitwise_cond,
        include_str!("../../../lean/bitwise_cond.lean"),
    ),
    (
        "slice_operands",
        g_slice_operands,
        include_str!("../../../lean/slice_operands.lean"),
    ),
];

/// Each golden unit prints the model checked in for it, and is admitted.
#[test]
fn every_golden_unit_prints_its_model() {
    let dir = std::env::var("TEST_UNDECLARED_OUTPUTS_DIR").ok();
    let mut wrong = Vec::new();
    for (name, u, want) in GOLDENS {
        let got = lean(&u());
        if let Some(d) = &dir {
            let _ = std::fs::write(format!("{d}/{name}.lean"), &got);
        }
        if got != *want {
            wrong.push(*name);
        }
    }
    assert!(wrong.is_empty(), "these models are now other: {wrong:?}");
}

/// The model of the channel, for the two widths its proof is of, is the
/// one checked in: `//tools/netlist_lean` holds these very files to the
/// netlist's own channel module, so a model that changed must change the
/// file and its proof with it.
#[test]
fn the_channel_model_is_the_one_the_proof_reads() {
    assert_eq!(chan_lean(1), include_str!("../../../lean/chan1.lean"));
    assert_eq!(chan_lean(2), include_str!("../../../lean/chan2.lean"));
}

/// The rows of the gate that have a golden: every row but none.
#[test]
fn every_row_of_the_gate_has_a_golden() {
    let rows = covered_rows();
    for r in [
        "drive",
        "when",
        "case",
        "if",
        "else_if",
        "cond_not",
        "cond_operator",
        "cond_bit",
        "bitwise_bit",
        "arith_nested",
        "arith_not",
        "check",
        "name",
        "bits",
        "num",
        "arith",
        "bitwise",
        "compare",
        "logic",
        "not_bool",
        "not_bits",
        "shift",
        "slt",
        "sshr",
        "cond",
        "index_const",
        "index_var",
        "index_bit0",
        "slice",
        "cat",
        "sext",
        "zext",
        "mem_read",
        "mem_write",
        "channel",
        "logic_nested",
        "cond_logic",
        "cond_nested",
        "bitwise_nested",
        "bitwise_bits",
        "compare_bits",
        "cond_bitwise",
        "children",
        "compare_zext",
        "zext_compare",
        "bitwise_cond",
        "channels",
        "tie",
    ] {
        assert!(rows.contains(&r), "no golden shows the row `{r}`");
    }
}

/// Every expression kind over every operand kind, two deep, driven at
/// one bit and at four: each is refused, or admitted only through rows a
/// golden shows. This is the test of "nothing is admitted that no test
/// covers".
#[test]
fn nothing_is_admitted_that_no_golden_covers() {
    let b = Box::new;
    let leaves = vec![
        n("r"),
        n("a"),
        n("f"),
        n("q"),
        n("nowhere"),
        num(3),
        num(1 << 40),
        Expr::Bits(4, "1010".into()),
        Expr::Bits(4, "10x0".into()),
        bin("+", n("a"), n("r")),
        bin("<s", n("a"), n("r")),
        Expr::Not(b(n("a"))),
        Expr::Not(b(n("f"))),
        Expr::Not(b(Expr::Not(b(n("f"))))),
        Expr::Zext(b(n("f")), 4),
        Expr::Sext(b(n("a")), 2),
        Expr::Index(b(n("a")), b(num(1))),
        Expr::Slice(b(n("a")), 0, 2),
        Expr::Cat(b(n("f")), b(n("f"))),
        Expr::Cond(b(n("f")), b(n("a")), b(n("r"))),
        Expr::Cast(b(n("a")), 2),
        Expr::Zext(b(Expr::Slice(b(n("a")), 1, 2)), 4),
        Expr::Zext(b(Expr::Index(b(n("a")), b(num(3)))), 4),
        Expr::Cond(b(n("a")), b(n("f")), b(n("f"))),
    ];
    let ops = [
        "+", "-", "*", "/", "%", "&", "|", "^", "==", "!=", "<", ">", "<=",
        ">=", "&&", "||", "<<", ">>", ">>>", "<s",
    ];
    let mut exprs: Vec<Expr> = leaves.clone();
    for x in &leaves {
        for y in &leaves {
            for op in ops {
                exprs.push(bin(op, x.clone(), y.clone()));
            }
            exprs.push(Expr::Cat(b(x.clone()), b(y.clone())));
            exprs.push(Expr::Index(b(x.clone()), b(y.clone())));
            exprs.push(Expr::Cond(b(n("f")), b(x.clone()), b(y.clone())));
            exprs.push(Expr::Cond(b(x.clone()), b(y.clone()), b(num(0))));
        }
        exprs.push(Expr::Not(b(x.clone())));
        exprs.push(Expr::Slice(b(x.clone()), 1, 2));
        exprs.push(Expr::Sext(b(x.clone()), 8));
        exprs.push(Expr::Zext(b(x.clone()), 8));
        exprs.push(Expr::Cast(b(x.clone()), 2));
        exprs.push(Expr::Index(b(x.clone()), b(num(0))));
    }
    let covered = covered_rows();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut bad = Vec::new();
    for e in &exprs {
        for w in [1, 4] {
            for in_wire in [false, true] {
                let mut u = unit(
                    "probe",
                    &[("r", 4)],
                    &[("a", 4), ("f", 1)],
                    &[("q", w)],
                    Vec::new(),
                    vec![drive("r", n("a"))],
                );
                if in_wire {
                    u.wires.push(("pw".into(), e.clone()));
                    u.procs[0].body.push(drive("q", n("pw")));
                } else {
                    u.procs[0].body.push(drive("q", e.clone()));
                }
                let got =
                    std::panic::catch_unwind(AssertUnwindSafe(|| admitted(&u)));
                if let Ok(Ok((.., rows))) = got {
                    if let Some(r) = rows.iter().find(|r| !covered.contains(r))
                    {
                        bad.push(r.to_string());
                    }
                    // What is admitted also prints.
                    if let Err(p) =
                        std::panic::catch_unwind(AssertUnwindSafe(|| lean(&u)))
                    {
                        let why = p
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| {
                                p.downcast_ref::<&str>().map(|s| s.to_string())
                            })
                            .unwrap_or_default();
                        bad.push(format!(
                            "admitted but not printed (width {w}, wire \
                             {in_wire}): {e:?}: {why}"
                        ));
                    }
                }
            }
        }
    }
    std::panic::set_hook(hook);
    assert!(bad.is_empty(), "admitted outside the goldens: {bad:?}");
}

/// The step binds exactly the registers and inputs it reads, a declared
/// `rst` besides, and reads `i'` either way.
#[test]
fn the_step_binds_only_what_it_reads() {
    let bound =
        |m: &str, x: &str| m.contains(&format!("let «{x}» := i'.«{x}»"));
    let m = lean(&g_read_paths());
    for x in ["a", "b", "c", "d", "e", "f", "g"] {
        assert!(bound(&m, x), "read_paths: `{x}` is read and must be bound");
    }
    assert!(!bound(&m, "h"), "read_paths: `h` is never read");
    assert!(!m.contains(":= s'."), "read_paths: no register is read");
    let m = lean(&g_free_running());
    assert!(!bound(&m, "step"), "free_running: `step` is never read");
    assert!(
        m.contains("if i'.«rst» then"),
        "free_running: i' is the reset"
    );
    let m = lean(&g_declared_rst_unread());
    assert!(
        bound(&m, "rst"),
        "declared_rst_unread: the reset reads `rst`"
    );
    assert!(!bound(&m, "a"), "declared_rst_unread: `a` is never read");
}

/// One edge of the counter: its step, the reset, the count after it
/// and the value it drove.
fn counter_edge(step: u128, reset: bool, count: u128, value: u128) -> Cycle {
    Cycle {
        inputs: vec![("step", step)],
        reset,
        state: vec![("count", count)],
        words: vec![],
        outputs: vec![("value", value)],
    }
}

/// A replay states where the run started, gives each edge's reset as
/// the `rst` the netlist adds, and compares the checks and the
/// assumptions as well as the registers and the outputs.
#[test]
fn a_replay_states_the_start_the_resets_and_the_checks() {
    let m = lean_replay(
        &counter("x"),
        &[("count", 0)],
        &[],
        &[counter_edge(1, false, 1, 0), counter_edge(2, true, 0, 1)],
    );
    assert!(m.contains("theorem replay_init : init = { «count» := 0#4 }"));
    assert!(m.contains("{ «step» := 1#2, «rst» := false }"));
    assert!(m.contains("{ «step» := 2#2, «rst» := true }"));
    assert!(m.contains("({ «count» := 1#4 }, { «value» := 0#4 }, true, true)"));
    assert!(m.contains("(r.state, r.out, r.asserts, r.assumes)"));
}

/// A unit that declares `rst` takes it as an input, and an edge's reset
/// must be that input.
#[test]
fn a_replay_of_a_declared_rst() {
    let edge = |rst: u128, reset: bool| Cycle {
        inputs: vec![("rst", rst), ("a", 0)],
        reset,
        state: vec![("c", 0)],
        words: vec![],
        outputs: vec![("q", 0)],
    };
    let m = lean_replay(
        &g_declared_rst_unread(),
        &[("c", 0)],
        &[],
        &[edge(1, true)],
    );
    assert!(m.contains("{ «rst» := 1#1, «a» := 0#4 }"));
    assert!(!m.contains("«rst» := true"));
}

#[test]
#[should_panic(expected = "reset is not its `rst` input")]
fn a_replay_whose_reset_is_not_its_rst() {
    let edge = Cycle {
        inputs: vec![("rst", 0), ("a", 0)],
        reset: true,
        state: vec![("c", 0)],
        words: vec![],
        outputs: vec![("q", 0)],
    };
    lean_replay(&g_declared_rst_unread(), &[("c", 0)], &[], &[edge]);
}

#[test]
#[should_panic(expected = "a replay of no edges")]
fn a_replay_of_no_edges() {
    lean_replay(&counter("x"), &[("count", 0)], &[], &[]);
}

#[test]
#[should_panic(expected = "has a foreign module")]
fn a_replay_of_a_unit_the_gate_refuses() {
    let u = with(|u| {
        u.foreign = Some(super::super::Foreign {
            module: "ip".into(),
            params: Vec::new(),
            clocks: Vec::new(),
        })
    });
    lean_replay(&u, &[("count", 0)], &[], &[counter_edge(0, false, 0, 0)]);
}

#[test]
#[should_panic(expected = "the unit has no input `nope`")]
fn a_replay_with_an_unknown_name() {
    let mut e = counter_edge(0, false, 0, 0);
    e.inputs.push(("nope", 0));
    lean_replay(&counter("x"), &[("count", 0)], &[], &[e]);
}

#[test]
#[should_panic(expected = "the output `value` is given twice")]
fn a_replay_with_a_name_twice() {
    let mut e = counter_edge(0, false, 0, 0);
    e.outputs.push(("value", 9));
    lean_replay(&counter("x"), &[("count", 0)], &[], &[e]);
}

#[test]
#[should_panic(expected = "no value for the register `count`")]
fn a_replay_with_a_name_left_out() {
    let mut e = counter_edge(0, false, 0, 0);
    e.state.clear();
    lean_replay(&counter("x"), &[("count", 0)], &[], &[e]);
}

#[test]
#[should_panic(expected = "no value for the register `count`")]
fn a_replay_with_no_start() {
    lean_replay(&counter("x"), &[], &[], &[counter_edge(0, false, 0, 0)]);
}

#[test]
#[should_panic(expected = "16 is wider than the output `value` of 4 bits")]
fn a_replay_with_a_value_too_wide() {
    lean_replay(
        &counter("x"),
        &[("count", 0)],
        &[],
        &[counter_edge(0, false, 0, 16)],
    );
}

/// A register of 200 bits, loaded from an input and driven out.
fn wide_unit() -> Lowered {
    wide_unit_of(200)
}

/// A register of `w` bits, loaded from an input and driven out.
fn wide_unit_of(w: usize) -> Lowered {
    unit(
        "wide",
        &[("r", w)],
        &[("a", w)],
        &[("q", w)],
        Vec::new(),
        vec![drive("r", n("a")), drive("q", n("r"))],
    )
}

/// One edge of `wide_unit_of`, every value given as the one limb `v`.
fn one_limb_edge(v: u128) -> Cycle<Vec<u128>> {
    wide_edge(vec![v], vec![v], vec![v])
}

/// One edge of `wide_unit`, every value as limbs, low first.
fn wide_edge(a: Vec<u128>, r: Vec<u128>, q: Vec<u128>) -> Cycle<Vec<u128>> {
    Cycle {
        inputs: vec![("a", a)],
        reset: false,
        state: vec![("r", r)],
        words: vec![],
        outputs: vec![("q", q)],
    }
}

/// A value wider than 128 bits is given as limbs and printed in hex,
/// every limb of it; one that fits one limb is printed as a `u128` is.
#[test]
fn a_replay_of_a_wide_value() {
    let m = lean_replay(
        &wide_unit(),
        &[("r", vec![7, 1])],
        &[],
        &[wide_edge(vec![3], vec![3], vec![7, 1])],
    );
    assert!(m.contains(
        "theorem replay_init : init = \
         { \u{ab}r\u{bb} := 0x100000000000000000000000000000007#200 }"
    ));
    assert!(m.contains("\u{ab}a\u{bb} := 3#200"));
    // Not past 256 bits, so Lean's threshold is left as it is.
    assert!(!m.contains("exponentiation.threshold"));
}

/// A unit wider than 256 bits raises Lean's threshold for powers of two
/// to its widest value, for both theorems.
#[test]
fn a_replay_wider_than_256_bits_raises_the_threshold() {
    let u = unit(
        "wider",
        &[("r", 300)],
        &[("a", 300)],
        &[("q", 300)],
        Vec::new(),
        vec![drive("r", n("a")), drive("q", n("r"))],
    );
    let e = Cycle {
        inputs: vec![("a", vec![1])],
        reset: false,
        state: vec![("r", vec![1])],
        words: vec![],
        outputs: vec![("q", vec![0])],
    };
    let m = lean_replay(&u, &[("r", vec![0])], &[], &[e]);
    let opt = "set_option exponentiation.threshold 300 in\n/-- The model";
    assert_eq!(m.matches(opt).count(), 2);
}

#[test]
#[should_panic(expected = "is wider than the register `r` of 200 bits")]
fn a_replay_with_a_wide_value_too_wide() {
    lean_replay(
        &wide_unit(),
        &[("r", vec![0, 1 << 72])],
        &[],
        &[wide_edge(vec![0], vec![0], vec![0])],
    );
}

/// A value with a set bit in a limb wholly past the width is too wide,
/// and so is one at the first bit past a width of whole limbs.
#[test]
#[should_panic(expected = "is wider than the register `r` of 200 bits")]
fn a_replay_with_a_limb_past_the_width() {
    lean_replay(
        &wide_unit(),
        &[("r", vec![0, 0, 1])],
        &[],
        &[one_limb_edge(0)],
    );
}

#[test]
#[should_panic(expected = "is wider than the register `r` of 128 bits")]
fn a_replay_with_a_bit_past_a_whole_limb() {
    lean_replay(
        &wide_unit_of(128),
        &[("r", vec![0, 1])],
        &[],
        &[one_limb_edge(0)],
    );
}

/// High limbs of nought are dropped, and a limb of nought between two
/// others keeps its 32 hex digits.
#[test]
fn a_replay_prints_limbs_whole() {
    let m = lean_replay(
        &wide_unit_of(300),
        &[("r", vec![5, 0, 0])],
        &[],
        &[wide_edge(vec![1, 0, 1], vec![1, 0, 1], vec![0])],
    );
    assert!(m.contains("\u{ab}r\u{bb} := 5#300"));
    let both = format!("0x1{}{}1#300", "0".repeat(32), "0".repeat(31));
    assert!(m.contains(&format!("\u{ab}a\u{bb} := {both}")));
}

/// The threshold is raised past 256 bits and not at 256.
#[test]
fn the_threshold_starts_past_256_bits() {
    let at = |w| {
        lean_replay(
            &wide_unit_of(w),
            &[("r", vec![0])],
            &[],
            &[one_limb_edge(0)],
        )
    };
    assert!(!at(256).contains("exponentiation.threshold"));
    assert!(at(257).contains("exponentiation.threshold 257 in"));
}

/// A wire wider than every port and register raises the threshold to
/// its own width.
#[test]
fn a_wide_wire_raises_the_threshold() {
    let u = unit(
        "cat",
        &[("r", 200)],
        &[("a", 200)],
        &[("q", 1)],
        vec![("c", Expr::Cat(Box::new(n("a")), Box::new(n("r"))))],
        vec![drive("r", n("a")), drive("q", bin("==", n("c"), n("c")))],
    );
    let e = Cycle {
        inputs: vec![("a", vec![0])],
        reset: false,
        state: vec![("r", vec![0])],
        words: vec![],
        outputs: vec![("q", vec![1])],
    };
    let m = lean_replay(&u, &[("r", vec![0])], &[], &[e]);
    assert!(m.contains("exponentiation.threshold 400 in"));
}

/// A unit that declares `rst` gives it as limbs too, and a replay reads
/// its reset from them.
#[test]
fn a_declared_reset_given_as_limbs() {
    let u = unit(
        "wrst",
        &[("r", 200)],
        &[("rst", 1), ("a", 200)],
        &[("q", 200)],
        Vec::new(),
        vec![drive("r", n("a")), drive("q", n("r"))],
    );
    let e = Cycle {
        inputs: vec![("rst", vec![1]), ("a", vec![0])],
        reset: true,
        state: vec![("r", vec![0])],
        words: vec![],
        outputs: vec![("q", vec![0])],
    };
    let m = lean_replay(&u, &[("r", vec![0])], &[], &[e]);
    assert!(m.contains("\u{ab}rst\u{bb} := 1#1"));
}

/// A memory of words wider than 128 bits is refused by a replay, whose
/// words are each a u128.
#[test]
#[should_panic(expected = "has words of 200 bits")]
fn a_replay_of_a_memory_of_wide_words() {
    let u = with_mem(
        unit(
            "wmem",
            &[],
            &[("ra", 2)],
            &[("q", 200)],
            Vec::new(),
            vec![drive("q", read("m", n("ra")))],
        ),
        200,
        4,
    );
    let e = Cycle {
        inputs: vec![("ra", 0)],
        reset: false,
        state: vec![],
        words: vec![("m", vec![0; 4])],
        outputs: vec![("q", 0)],
    };
    lean_replay(&u, &[], &[("m", vec![0; 4])], &[e]);
}

/// One edge of `mem_rw`, its memory's words after it given.
fn mem_edge(words: Vec<(&'static str, Vec<u128>)>) -> Cycle {
    Cycle {
        inputs: vec![("we", 1), ("wa", 1), ("wd", 5), ("ra", 0)],
        reset: false,
        state: vec![],
        words,
        outputs: vec![("q", 0)],
    }
}

/// A replay states each memory's words, at the start and after every
/// edge, as a vector of every word.
#[test]
fn a_replay_states_every_word() {
    let m = lean_replay(
        &g_mem_rw(),
        &[],
        &[("m", vec![0; 4])],
        &[mem_edge(vec![("m", vec![0, 5, 0, 0])])],
    );
    assert!(m.contains(
        "theorem replay_init : init = { «m» := #v[0#8, 0#8, 0#8, 0#8] }"
    ));
    assert!(m.contains("«m» := #v[0#8, 5#8, 0#8, 0#8]"));
}

#[test]
#[should_panic(expected = "the unit has no memory `n`")]
fn a_replay_with_an_unknown_memory() {
    let w = vec![("m", vec![0; 4]), ("n", vec![0; 4])];
    lean_replay(&g_mem_rw(), &[], &[("m", vec![0; 4])], &[mem_edge(w)]);
}

#[test]
#[should_panic(expected = "the memory `m` is given twice")]
fn a_replay_with_a_memory_twice() {
    let w = vec![("m", vec![0; 4]), ("m", vec![0; 4])];
    lean_replay(&g_mem_rw(), &[], &[("m", vec![0; 4])], &[mem_edge(w)]);
}

#[test]
#[should_panic(expected = "a cycle has no words for the memory `m`")]
fn a_replay_with_a_memory_left_out() {
    lean_replay(&g_mem_rw(), &[], &[("m", vec![0; 4])], &[mem_edge(vec![])]);
}

#[test]
#[should_panic(expected = "a cycle has no words for the memory `m`")]
fn a_replay_with_no_start_words() {
    let w = vec![("m", vec![0; 4])];
    lean_replay(&g_mem_rw(), &[], &[], &[mem_edge(w)]);
}

#[test]
#[should_panic(expected = "3 words for the memory `m` of 4")]
fn a_replay_with_too_few_words() {
    let w = vec![("m", vec![0; 3])];
    lean_replay(&g_mem_rw(), &[], &[("m", vec![0; 4])], &[mem_edge(w)]);
}

#[test]
#[should_panic(expected = "a word wider than the memory `m` of 8 bits")]
fn a_replay_with_a_word_too_wide() {
    let w = vec![("m", vec![0, 256, 0, 0])];
    lean_replay(&g_mem_rw(), &[], &[("m", vec![0; 4])], &[mem_edge(w)]);
}

/// A test that a unit is refused, and for what.
macro_rules! refused {
    ($name:ident, $why:literal, $u:expr) => {
        #[test]
        fn $name() {
            refuses($u, $why);
        }
    };
}

refused!(
    a_wide_operand_of_a_nested_bitwise,
    "takes one bit",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 4, "clk"));
        push(
            u,
            drive("q", bin("&", n("count"), bin("==", n("count"), num(2)))),
        )
    })
);
refused!(
    a_wide_literal_in_a_nested_bitwise,
    "a wide literal as an operand of a nested bitwise operator",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 4, "clk"));
        push(
            u,
            drive(
                "q",
                bin(
                    "&",
                    Expr::Bits(4, "0011".into()),
                    bin("==", n("count"), num(2)),
                ),
            ),
        )
    })
);
refused!(
    logic_inside_a_nested_bitwise,
    "takes one bit",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        push(
            u,
            drive(
                "q",
                bin(
                    "&",
                    bin("&&", n("step"), n("step")),
                    bin("==", n("count"), num(2)),
                ),
            ),
        )
    })
);

/// A counter with a one-bit flag `f` and an output that is `f` and the
/// choice `c ? a : b`.
fn flag_and_choice(c: Expr, a: Expr, b: Expr) -> Lowered {
    with(|u| {
        u.ports.push(("f".to_string(), Kind::In, 1, "clk"));
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        let choice = Expr::Cond(Box::new(c), Box::new(a), Box::new(b));
        push(u, drive("q", bin("&", n("f"), choice)));
    })
}
refused!(
    a_choice_with_a_wide_branch_in_a_bitwise,
    "the name `count` as a branch of a choice that is an operand",
    flag_and_choice(n("f"), n("f"), n("count"))
);
refused!(
    a_choice_with_a_literal_branch_in_a_bitwise,
    "a literal of 1 bits as a branch of a choice that is an operand",
    flag_and_choice(n("f"), Expr::Bits(1, "1".into()), n("f"))
);
refused!(
    a_choice_on_a_bitwise_condition_in_a_bitwise,
    "`&` as the condition of a choice that is an operand",
    flag_and_choice(bin("&", n("f"), n("f")), n("f"), n("f"))
);
refused!(
    a_choice_on_a_not_in_a_bitwise,
    "`!` or `~` as the condition of a choice that is an operand",
    flag_and_choice(Expr::Not(Box::new(n("f"))), n("f"), n("f"))
);
refused!(
    an_inner_choice_on_a_logic_condition_in_a_bitwise,
    "`&&` as the condition of a choice that is an operand",
    flag_and_choice(
        n("f"),
        n("f"),
        Expr::Cond(
            Box::new(bin("&&", n("f"), n("f"))),
            Box::new(n("f")),
            Box::new(n("f")),
        )
    )
);

/// A unit with a receiving end alone: a register loaded from its data,
/// its ready driven.
fn rx_only() -> Lowered {
    let mut u = unit(
        "rx_only",
        &[("r", 8)],
        &[],
        &[],
        Vec::new(),
        vec![
            drive("r", n("inp_data")),
            drive("inp_ready", Expr::Bits(1, "1".into())),
        ],
    );
    u.ports.push(("inp".to_string(), Kind::Rx, 8, "clk"));
    u
}

/// With no sending end, a replay keeps its plain equality of rows.
#[test]
fn a_receiver_alone_keeps_the_plain_replay() {
    let e = Cycle {
        inputs: vec![("inp_data", 3), ("inp_valid", 1)],
        reset: false,
        state: vec![("r", 3)],
        words: vec![],
        outputs: vec![("inp_ready", 1)],
    };
    let m = lean_replay(&rx_only(), &[("r", 0)], &[], &[e]);
    assert!(m.contains(
        "theorem replay : runStates init replayInputs = replayExpected"
    ));
    assert!(!m.contains("rowsAgree"));
}

/// A replay in which a sender never offers would compare its data on no
/// edge, and is refused.
#[test]
#[should_panic(expected = "the sender `out` never offers")]
fn a_sender_that_never_offers_is_refused() {
    let e = Cycle {
        inputs: vec![("inp_data", 3), ("inp_valid", 1), ("out_ready", 1)],
        reset: false,
        state: vec![("r", 3)],
        words: vec![],
        outputs: vec![("inp_ready", 1), ("out_data", 0), ("out_valid", 0)],
    };
    lean_replay(&g_chan_parts(), &[("r", 0)], &[], &[e]);
}

refused!(
    a_sender_whose_valid_is_not_driven,
    "an output `out_valid` that is never driven",
    with(|u| {
        u.ports.push(("out".to_string(), Kind::Tx, 4, "clk"));
        push(u, drive("out_data", n("count")))
    })
);
refused!(
    a_channel_part_named_as_another_port,
    "a port `req_data` declared twice",
    with(|u| {
        u.ports.push(("req".to_string(), Kind::Tx, 8, "clk"));
        u.ports.push(("req_data".to_string(), Kind::Out, 8, "clk"));
    })
);
refused!(
    arithmetic_as_an_operand_of_logic,
    "as an operand of `&&` or `||`",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        push(
            u,
            drive("q", bin("&&", bin("+", n("count"), num(1)), n("step"))),
        )
    })
);
refused!(
    arithmetic_as_an_operand_of_a_nested_bitwise,
    "as an operand of a nested bitwise operator",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 4, "clk"));
        push(
            u,
            drive(
                "q",
                bin(
                    "&",
                    bin("+", n("count"), num(1)),
                    bin("==", n("count"), num(2)),
                ),
            ),
        )
    })
);

/// A memory of more than 64 words raises Lean's recursion depth for its
/// starting words, before their doc comment; a small one does not.
#[test]
fn a_deep_memory_raises_the_recursion_depth() {
    let deep = |d: usize| {
        lean(&with_mem(
            unit(
                "deep",
                &[],
                &[("ra", d.trailing_zeros() as usize)],
                &[("q", 8)],
                Vec::new(),
                vec![drive("q", read("m", n("ra")))],
            ),
            8,
            d,
        ))
    };
    assert!(deep(128).contains(
        "set_option maxRecDepth 1024 in\n/-- The registers and memories"
    ));
    assert!(!deep(4).contains("maxRecDepth"));
}

/// A memory of four bytes, its unit given the drive `s`.
fn mem_unit(s: Stmt) -> Lowered {
    with_mem(
        unit(
            "x",
            &[],
            &[("a2", 2), ("a3", 3), ("d", 8)],
            &[("q", 8)],
            Vec::new(),
            vec![s, drive("q", read("m", n("a2")))],
        ),
        8,
        4,
    )
}

refused!(
    a_memory_address_too_wide,
    "could fall outside it",
    mem_unit(drive("q", read("m", n("a3"))))
);
refused!(
    a_memory_address_past_the_end,
    "could fall outside it",
    mem_unit(Stmt::Drive(word("m", num(4)), n("d")))
);
refused!(
    a_memory_write_at_a_computed_address,
    "could fall outside it",
    mem_unit(Stmt::Drive(word("m", bin("+", n("a2"), num(1))), n("d")))
);
refused!(
    a_memory_read_whole,
    "a read of `m`",
    mem_unit(drive("q", n("m")))
);
refused!(
    a_memory_read_in_a_sum,
    "as an operand of arithmetic",
    mem_unit(drive("q", bin("+", read("m", n("a2")), num(1))))
);
refused!(
    a_memory_written_whole,
    "a drive of a memory",
    mem_unit(drive("m", n("d")))
);
refused!(
    a_word_of_what_is_not_a_memory,
    "a drive of a memory",
    mem_unit(Stmt::Drive(word("q", n("a2")), n("d")))
);
refused!(
    a_memory_of_no_words,
    "of no width or no words",
    with(|u| u.fields.push(("m", Some(Kind::Mem), 8, 0)))
);
refused!(
    a_memory_of_no_width,
    "of no width or no words",
    with(|u| u.fields.push(("m", Some(Kind::Mem), 0, 4)))
);
refused!(
    a_memory_named_rst,
    "or named `rst`",
    with(|u| u.fields.push(("rst", Some(Kind::Mem), 8, 4)))
);
refused!(
    a_memory_with_more_first_words_than_words,
    "whose first words do not fit it",
    with(|u| {
        u.fields.push(("m", Some(Kind::Mem), 4, 2));
        u.init.push(("m".into(), vec![1, 2, 3]));
    })
);
refused!(
    a_memory_with_a_first_word_too_wide,
    "whose first words do not fit it",
    with(|u| {
        u.fields.push(("m", Some(Kind::Mem), 4, 2));
        u.init.push(("m".into(), vec![16]));
    })
);
refused!(
    a_memory_given_first_words_twice,
    "given its first words twice",
    with(|u| {
        u.fields.push(("m", Some(Kind::Mem), 4, 2));
        u.init.push(("m".into(), vec![1]));
        u.init.push(("m".into(), vec![2]));
    })
);
refused!(
    first_words_for_a_register,
    "which is no memory",
    with(|u| u.init.push(("count".into(), vec![1])))
);

/// The counter with `f` applied to it.
fn with(f: impl FnOnce(&mut Lowered)) -> Lowered {
    let mut u = counter("x");
    f(&mut u);
    u
}

fn push(u: &mut Lowered, s: Stmt) {
    u.procs[0].body.push(s);
}

// The unit.
refused!(
    a_foreign_module,
    "a foreign module",
    with(|u| {
        u.foreign = Some(super::super::Foreign {
            module: "ip".into(),
            params: Vec::new(),
            clocks: Vec::new(),
        })
    })
);
refused!(
    an_instance,
    "children",
    with(|u| {
        u.child(super::super::Instance {
            name: "c".into(),
            unit: counter("c"),
            conns: Vec::new(),
        })
    })
);
/// The golden unit of one child, with `f` applied to it.
fn parent(f: impl FnOnce(&mut Lowered)) -> Lowered {
    let mut u = g_children();
    f(&mut u);
    u
}

refused!(
    a_parent_that_has_a_wire_nothing_reads,
    "a wire `w` that no child input reads",
    parent(|u| u.wires.push(("w".into(), num(1))))
);
/// The golden unit of one child with its input `step` tied to the
/// constant `bits`, a wire of the parent's that `tie(v)` makes, joined
/// to that input (issue 498). The parent keeps its own `step` input,
/// which nothing reads.
fn tied(bits: &str) -> Lowered {
    parent(|u| {
        u.wires
            .push(("c_tie0".into(), Expr::Bits(bits.len(), bits.into())));
        u.instances[0].conns[0].1 = "c_tie0".into();
    })
}

/// A tie is a constant passed to a child's input: the call of the child
/// has the literal where it had the parent's input, and the parent has
/// no state, input or output for it.
#[test]
fn a_tie_is_a_literal_passed_to_the_child() {
    let m = lean(&tied("11"));
    assert!(m.contains("{ «step» := 0b11#2, "), "{m}");
    assert!(!m.contains("c_tie0"), "{m}");
    let m = lean(&tied("00"));
    assert!(m.contains("{ «step» := 0#2, "), "{m}");
}

/// A wire joined to two inputs is read twice, each time as its literal.
#[test]
fn a_tie_joined_to_two_inputs_is_read_twice() {
    let m = lean(&tied_pair(2));
    assert_eq!(m.matches("«step» := 0b11#2").count(), 2, "{m}");
}

/// The golden unit with a second child `d` beside `c`, both with `step`
/// joined to the one tie `c_tie0`, `d`'s input `width` bits wide.
fn tied_pair(width: usize) -> Lowered {
    let mut u = tied("11");
    u.ports.push(("value_d".into(), Kind::Out, 4, "clk"));
    let mut d = counter("d");
    d.ports
        .iter_mut()
        .find(|(n, ..)| n == "step")
        .expect("the counter's input")
        .2 = width;
    u.child(super::super::Instance {
        name: "d".into(),
        unit: d,
        conns: vec![
            ("step".into(), "c_tie0".into()),
            ("value".into(), "value_d".into()),
        ],
    });
    u
}

refused!(
    a_tie_joined_to_inputs_of_two_widths,
    "a wire `c_tie0` of 2 bits, joined to an input of 3 bits",
    tied_pair(3)
);
refused!(
    a_tie_of_another_width_than_its_input,
    "a wire `c_tie0` of 3 bits, joined to an input of 2 bits",
    tied("101")
);
refused!(
    a_tie_with_an_x_digit,
    "a wire `c_tie0` of the literal `1x`, whose digit `x` is neither 0 nor 1",
    tied("1x")
);
refused!(
    a_tie_with_a_z_digit,
    "a wire `c_tie0` of the literal `z0`, whose digit `z` is neither 0 nor 1",
    tied("z0")
);
refused!(
    a_tie_with_an_upper_case_x_digit,
    "whose digit `X` is neither 0 nor 1",
    tied("X1")
);
refused!(
    a_tie_of_a_literal_that_is_not_as_long_as_its_width,
    "a wire `c_tie0` of a literal of 3 bits",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(3, "11".into())));
        u.instances[0].conns[0].1 = "c_tie0".into();
    })
);
refused!(
    a_tie_that_is_no_literal,
    "a wire `c_tie0` that is no literal, joined to a child's input",
    parent(|u| {
        u.wires.push(("c_tie0".into(), num(3)));
        u.instances[0].conns[0].1 = "c_tie0".into();
    })
);
refused!(
    a_wire_that_reads_the_tie_and_is_joined_to_a_child,
    "a wire `c_use` that is no literal, joined to a child's input",
    {
        let mut u = tied_pair(2);
        u.wires.push(("c_use".into(), n("c_tie0")));
        u.instances[0].conns[0].1 = "c_use".into();
        u
    }
);
refused!(
    a_wire_that_reads_the_tie_and_nothing_reads,
    "a wire `c_use` that no child input reads",
    {
        let mut u = tied("11");
        u.wires.push(("c_use".into(), n("c_tie0")));
        u
    }
);
refused!(
    a_tie_that_the_parents_own_logic_reads,
    "a process of its own",
    {
        let mut u = tied("11");
        push(&mut u, drive("value", n("c_tie0")));
        u
    }
);
refused!(
    a_tie_joined_to_an_output_of_a_child,
    "the output `value` of `c` joined to the wire `c_tie0`, which only an \
     input may be joined to",
    parent(|u| {
        u.wires
            .push(("c_tie0".into(), Expr::Bits(4, "0011".into())));
        u.instances[0].conns[1].1 = "c_tie0".into();
    })
);
refused!(
    a_wire_named_like_a_port_of_the_parent,
    "a name `step` that is both a wire and a port of the parent",
    parent(|u| u.wires.push(("step".into(), Expr::Bits(2, "11".into()))))
);
refused!(
    a_tie_joined_to_an_input_twice,
    "the port `step` of `c` joined twice",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(2, "11".into())));
        u.instances[0].conns[0].1 = "c_tie0".into();
        u.instances[0].conns.push(("step".into(), "c_tie0".into()));
    })
);

/// A child with two inputs, `step` of 2 bits and `en` of 1, both read.
fn counter_en(name: &str) -> Lowered {
    unit(
        name,
        &[("count", 4)],
        &[("step", 2), ("en", 1)],
        &[("value", 4), ("flag", 1)],
        Vec::new(),
        vec![
            drive(
                "count",
                bin("+", n("count"), Expr::Zext(Box::new(n("step")), 4)),
            ),
            drive("value", n("count")),
            drive("flag", n("en")),
        ],
    )
}

/// A parent of that child with both its inputs tied, to wires `up` and
/// `hold`: no name of a tie by habit, and one of them one bit wide.
/// `en` is tied to `en_bit`.
fn two_ties(en_bit: &str) -> Lowered {
    let mut top = unit(
        "two",
        &[],
        &[("x", 1)],
        &[("value", 4), ("flag", 1)],
        vec![
            ("up", Expr::Bits(2, "10".into())),
            ("hold", Expr::Bits(1, en_bit.into())),
        ],
        Vec::new(),
    );
    top.child(super::super::Instance {
        name: "c".into(),
        unit: counter_en("c"),
        conns: vec![
            ("step".into(), "up".into()),
            ("en".into(), "hold".into()),
            ("value".into(), "value".into()),
            ("flag".into(), "flag".into()),
        ],
    });
    top
}

/// Two distinct ties on one child are two literals, found by their
/// expressions and not by a name with `tie` in it, and a tie of one bit
/// is a literal of one bit.
#[test]
fn two_ties_on_one_child_are_two_literals() {
    let m = lean(&two_ties("1"));
    assert!(m.contains("«step» := 0b10#2, «en» := 0b1#1"), "{m}");
    assert!(!m.contains("«up»") && !m.contains("«hold»"), "{m}");
    let m = lean(&two_ties("0"));
    assert!(m.contains("«step» := 0b10#2, «en» := 0#1"), "{m}");
}

/// The model never prints a tie's name, so a tie named like the binding
/// of a child's step, `r_c` beside the child `c`, cannot shadow it: the
/// text is the one of any other name, which the golden `ties` holds to
/// Lean.
#[test]
fn a_tie_named_like_a_childs_binding_has_the_model_of_any_other() {
    let named = parent(|u| {
        u.wires.push(("r_c".into(), Expr::Bits(2, "11".into())));
        u.instances[0].conns[0].1 = "r_c".into();
    });
    assert_eq!(lean(&named), lean(&tied("11")));
}

refused!(
    a_tie_of_a_literal_of_no_bits,
    "a wire `c_tie0` of a literal of 0 bits",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(0, "".into())));
        u.instances[0].conns[0].1 = "c_tie0".into();
    })
);
refused!(
    a_wire_joined_to_an_output_and_an_input,
    "the output `value` of `c` joined to the wire `c_tie0`",
    parent(|u| {
        u.wires
            .push(("c_tie0".into(), Expr::Bits(4, "0011".into())));
        u.instances[0].conns = vec![
            ("value".into(), "c_tie0".into()),
            ("step".into(), "c_tie0".into()),
        ];
    })
);
refused!(
    an_input_joined_to_a_tie_and_then_to_a_port,
    "the port `step` of `c` joined twice",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(2, "11".into())));
        u.instances[0].conns = vec![
            ("step".into(), "c_tie0".into()),
            ("step".into(), "step".into()),
            ("value".into(), "value".into()),
        ];
    })
);
refused!(
    an_input_joined_to_a_port_and_then_to_a_tie,
    "the port `step` of `c` joined twice",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(2, "11".into())));
        u.instances[0].conns = vec![
            ("step".into(), "step".into()),
            ("step".into(), "c_tie0".into()),
            ("value".into(), "value".into()),
        ];
    })
);
refused!(
    two_wires_of_one_name,
    "two wires named `c_tie0`",
    parent(|u| {
        u.wires.push(("c_tie0".into(), Expr::Bits(2, "11".into())));
        u.wires.push(("c_tie0".into(), Expr::Bits(2, "10".into())));
        u.instances[0].conns[0].1 = "c_tie0".into();
    })
);
// A join that names a wire only as a channel's name, which the strands
// are made from, takes the wire as no tie: the wire is refused, and not
// dropped from the model, whatever it holds.
refused!(
    a_wire_named_like_a_channel_that_holds_a_bad_literal,
    "a wire `link` that no child input takes as a tie",
    {
        let mut u = g_channels();
        u.wires.push(("link".into(), num(1)));
        u
    }
);
refused!(
    a_wire_named_like_a_channel_that_holds_a_good_literal,
    "a wire `link` that no child input takes as a tie",
    {
        let mut u = g_channels();
        u.wires
            .push(("link".into(), Expr::Bits(8, "00000011".into())));
        u
    }
);

refused!(
    a_parent_that_has_a_register_of_its_own,
    "a register or a memory `r` of its own",
    parent(|u| u.fields.push(("r", Some(Kind::Reg), 1, 0)))
);
refused!(
    a_parent_with_a_constant_beside_its_child,
    "a field `k` that is no child, no register and no memory",
    parent(|u| u.fields.push(("k", None, 8, 0)))
);
/// The field a child lives in has no kind, and is no refusal: the
/// model of the parent is the same with it as without.
#[test]
fn the_field_a_child_lives_in_is_no_refusal() {
    let with_field = parent(|u| u.fields.push(("c", None, 0, 0)));
    assert_eq!(lean(&with_field), lean(&g_children()));
}
refused!(
    a_child_port_of_another_width_than_the_parent_port_it_is_joined_to,
    "is 4 bits wide, joined to `value` of the parent, which is 5 bits wide",
    parent(|u| u.ports[1].2 = 5)
);
refused!(
    a_child_input_joined_twice,
    "the port `step` of `c` joined twice",
    parent(|u| u.instances[0].conns.push(("step".into(), "step".into())))
);
refused!(
    a_child_named_as_a_namespace_of_the_model,
    "a child named `C`, which is a namespace",
    parent(|u| {
        u.instances[0].name = "C".into();
        u.fields[0].0 = "C";
    })
);
refused!(
    a_child_with_a_name_lean_cannot_bind,
    "a child named `a b`",
    parent(|u| {
        u.instances[0].name = "a b".into();
        u.fields[0].0 = "a b";
    })
);
refused!(
    a_parent_that_has_a_process_of_its_own,
    "a process of its own",
    parent(|u| push(u, drive("value", num(1))))
);
refused!(
    a_parent_with_a_wire_between_children,
    "children joined by a wire or an unregistered channel",
    parent(|u| u.nets.push(("link".into(), Kind::Out, 1, "clk")))
);
refused!(
    a_field_beside_children_that_is_no_array_of_them,
    "a field `c` that is no child, no register and no memory",
    parent(|u| {
        u.fields.push(("c", None, 0, 0));
        u.instances[0].name = "c_x".into();
    })
);
/// An array of children is one field of the parent's, `Units<T, N>`,
/// with no kind, and its children are instances `<field>_<index>`.
#[test]
fn the_field_of_an_array_of_children_is_no_refusal() {
    let mut u = parent(|u| {
        u.fields.push(("c", None, 0, 0));
        u.instances[0].name = "c_0".into();
    });
    let m = lean(&u);
    assert!(m.contains("«c_0» : «C».State"), "{m}");
    // Another field beside it is still refused, by its name.
    u.fields.push(("k", None, 8, 0));
    refuses(u, "a field `k` that is no child, no register and no memory");
}

// A constant `c` beside a child that lives in a field named `c_0` would
// pass by names alone: the instance is called `c_0`. The child's own
// field is in the list, which is what tells the two apart.
refused!(
    a_constant_named_as_the_array_of_a_child_beside_it,
    "a field `c` that is no child, no register and no memory",
    parent(|u| {
        u.fields.push(("c", None, 8, 0));
        u.fields.push(("c_0", None, 0, 0));
        u.instances[0].name = "c_0".into();
    })
);
// The instances of an array are `f_0` to `f_{N-1}`, with no gap.
refused!(
    an_array_of_children_with_a_gap,
    "a field `c` that is no child, no register and no memory",
    parent(|u| {
        u.fields.push(("c", None, 0, 0));
        u.instances[0].name = "c_1".into();
    })
);
refused!(
    a_child_the_gate_refuses,
    "a child `c` that the gate refuses: a falling edge",
    parent(|u| u.instances[0].unit.procs[0].falling = true)
);
refused!(
    a_child_joined_to_a_name_that_is_no_port,
    "which is no port of the parent",
    parent(|u| u.instances[0].conns[0].1 = "five".into())
);
refused!(
    a_child_input_joined_to_a_parent_output,
    "against its direction",
    parent(|u| u.instances[0].conns[0].1 = "value".into())
);
refused!(
    a_child_input_joined_to_nothing,
    "joined to nothing",
    parent(|u| {
        u.instances[0].conns.remove(0);
    })
);
refused!(
    an_output_driven_by_no_child,
    "driven 0 times",
    parent(|u| u.ports.push(("z".into(), Kind::Out, 1, "clk")))
);
refused!(
    an_output_driven_by_two_children,
    "driven 2 times",
    parent(|u| {
        let mut again = u.instances[0].clone();
        again.name = "d".into();
        again.unit.name = "d".into();
        u.child(again);
    })
);
refused!(
    children_on_two_clocks,
    "more than one clock",
    parent(|u| u.ports[0].3 = "other")
);
refused!(
    two_children_of_one_module_name,
    "give the namespace",
    parent(|u| {
        let mut again = u.instances[0].clone();
        again.name = "d".into();
        u.child(again);
    })
);
refused!(
    a_net,
    "children",
    with(|u| u.nets.push(("link".into(), Kind::Out, 1, "clk")))
);
refused!(
    an_unregistered_channel,
    "children",
    with(|u| u.unregistered.push("link".into()))
);
refused!(
    a_port_group,
    "a port group",
    with(|u| {
        u.groups.push(super::super::PortGroup {
            port: "value".into(),
            fields: Vec::new(),
            parts: Vec::new(),
            split: false,
        })
    })
);
refused!(
    two_processes,
    "not exactly one process",
    with(|u| u.procs.push(u.procs[0].clone()))
);
refused!(
    a_falling_edge,
    "a falling edge",
    with(|u| u.procs[0].falling = true)
);
refused!(
    a_field_not_a_register,
    "a field `look`",
    with(|u| u.fields.push(("look", Some(Kind::Wire), 4, 0)))
);
refused!(
    a_synchroniser,
    "a synchroniser",
    with(|u| u.async_regs.push("count"))
);
refused!(
    an_array,
    "an array of registers",
    with(|u| u.arrays.push(("count".into(), 2)))
);
refused!(
    an_alias,
    "another name",
    with(|u| u.aliases.push(("value".into(), "val".into())))
);
refused!(
    an_axi_port,
    "another name",
    with(|u| u.axi_ports.push("value"))
);
refused!(
    a_channel_part_never_driven,
    "an output `req_data` that is never driven",
    with(|u| u.ports.push(("req".to_string(), Kind::Tx, 8, "clk")))
);
refused!(
    a_pad_port,
    "a pad port `pin`",
    with(|u| u.ports.push(("pin".to_string(), Kind::Pad, 1, "clk")))
);
refused!(
    a_port_on_another_clock,
    "on another clock",
    with(|u| u.ports.push(("slow".to_string(), Kind::In, 1, "clk2")))
);
refused!(
    a_port_of_no_width,
    "of no width",
    with(|u| u.ports.push(("z".to_string(), Kind::In, 0, "clk")))
);
refused!(
    a_clock_name_lean_cannot_take,
    "a unit or clock name",
    with(|u| u.procs[0].clock = "clk-a/b")
);
refused!(
    a_namespace_lean_cannot_take,
    "a unit or clock name",
    counter("9lives")
);
refused!(
    no_register_and_no_output,
    "no register and no output",
    unit("empty", &[], &[("a", 1)], &[], Vec::new(), Vec::new())
);
refused!(
    an_output_never_driven,
    "never driven",
    with(|u| u.ports.push(("idle".to_string(), Kind::Out, 1, "clk")))
);
refused!(
    an_output_driven_twice,
    "driven more than once",
    with(|u| push(u, drive("value", n("step"))))
);
refused!(
    a_reset_wider_than_a_bit,
    "not a one-bit",
    with(|u| u.ports.push(("rst".to_string(), Kind::In, 2, "clk")))
);
refused!(
    a_reset_as_an_output,
    "not a one-bit",
    with(|u| {
        u.ports.push(("rst".to_string(), Kind::Out, 1, "clk"));
        push(u, drive("rst", num(0)))
    })
);
refused!(
    a_register_named_rst,
    "named `rst`",
    with(|u| u.fields.push(("rst", Some(Kind::Reg), 1, 0)))
);
refused!(
    a_name_the_model_reads,
    "a name `decide`",
    with(|u| {
        // `decide` is no word Verilog or VHDL keeps, so the netlist keeps it
        // as it is, and only the model refuses it.
        u.ports[0].0 = "decide".to_string();
    })
);
refused!(
    a_port_named_underscore,
    "a name `_`",
    with(|u| u.ports[0].0 = "_".to_string())
);
refused!(
    a_wire_of_underscores,
    "a name `__`",
    with(|u| {
        u.wires.push(("__".into(), n("count")));
        push(u, drive("count", n("__")));
    })
);
refused!(
    wires_in_a_loop,
    "a loop",
    with(|u| {
        u.wires.push(("w1".into(), bin("+", n("w2"), num(1))));
        u.wires.push(("w2".into(), bin("+", n("w1"), num(1))));
    })
);

refused!(
    a_start_that_is_not_bits,
    "starts at",
    with(|u| u.init_regs.push(("count".into(), "1x".into())))
);
refused!(
    a_start_wider_than_its_register,
    "starts at",
    with(|u| u.init_regs.push(("count".into(), "10000".into())))
);
/// A unit whose output is the input `x`, of `w` bits, at the input `i`,
/// of `iw`.
fn x_at_i(w: usize, iw: usize) -> Lowered {
    unit(
        "u",
        &[("r", iw)],
        &[("x", w), ("i", iw)],
        &[("q", 1)],
        Vec::new(),
        vec![
            drive("r", n("i")),
            drive("q", Expr::Index(Box::new(n("x")), Box::new(n("i")))),
        ],
    )
}
// The golden `bits` has the index that just fits, three bits into eight
// (#2134). One that can pass the top is chosen from the value extended by
// noughts, a wire that the hoisting pass makes (#2162), which the gate
// refuses as it does any value hoisted.
refused!(
    a_bit_at_a_name_that_can_pass_the_top,
    "a value the netlist hoists into a temporary",
    x_at_i(8, 4)
);
refused!(
    a_bit_at_a_name_that_can_pass_the_top_by_one,
    "a value the netlist hoists into a temporary",
    x_at_i(7, 3)
);
refused!(
    a_bit_of_one_bit_at_a_name,
    "a value the netlist hoists into a temporary",
    x_at_i(1, 1)
);
/// A bit at a place known to be past the end of its value is the nought
/// before the gate looks (issue 2162): `Lowered::hoisted` folds it, so no
/// index past the top reaches the gate, whatever the unit around it is.
/// The gate's own checks of a bit past the top, and of a bit as a
/// choice's branch or an operand, are behind that fold now and are
/// reached by no unit; they stay as a second guard.
fn the_nought_replaces(u: Lowered, gone: &str) {
    let (procs, _wires, temps) = u.hoisted();
    let mut seen = String::new();
    for st in &procs[0].body {
        if let Stmt::Drive(_, e) = st {
            seen.push_str(&format!("{e:?}\n"));
        }
    }
    assert!(!seen.contains(gone), "`{gone}` is still in\n{seen}");
    assert!(seen.contains("Bits(1, \"0\")"), "no nought in\n{seen}");
    assert!(temps.is_empty(), "a wire was made for it");
}
#[test]
fn a_place_past_the_top_is_the_nought_before_the_gate_looks() {
    the_nought_replaces(
        drives_count(Expr::Index(Box::new(n("step")), Box::new(num(2)))),
        "Num(2)",
    );
    the_nought_replaces(
        below_count(Expr::Zext(
            Box::new(Expr::Index(Box::new(n("count")), Box::new(num(4)))),
            4,
        )),
        "Num(4)",
    );
    the_nought_replaces(chosen(1, n("f"), count_at(num(4))), "Num(4)");
    the_nought_replaces(
        drives_count(bin("^", count_at(num(0)), count_at(num(4)))),
        "Num(4)",
    );
    the_nought_replaces(
        drives_count(Expr::Index(
            Box::new(n("count")),
            Box::new(Expr::Num((1u128 << 64) + 1)),
        )),
        "Num(18446744073709551617)",
    );
}
/// A value and its width, as the netlist the emitters read gives it.
type Val = (u128, usize);

/// What `e` is, in that netlist, at `x` of `w` bits and `i` of `iw`: every
/// wire has the width it is declared at, an extension is not narrower than
/// what it extends, and a bit is chosen only from a value of more than one
/// bit and at a place inside it, which no emitter writes otherwise.
fn evaluate(e: &Expr, x: Val, i: Val, t: &[(String, usize, Expr)]) -> Val {
    match e {
        Expr::Name(n) if n == "x" => x,
        Expr::Name(n) if n == "i" => i,
        Expr::Name(n) => {
            let (_, w, e) = t.iter().find(|(m, ..)| m == n).expect(n);
            let (v, got) = evaluate(e, x, i, t);
            assert_eq!(got, *w, "the wire `{n}` is declared at {w} bits");
            (v, *w)
        }
        Expr::Bits(w, b) => (u128::from_str_radix(b, 2).unwrap(), *w),
        Expr::Zext(a, m) => {
            let (v, w) = evaluate(a, x, i, t);
            assert!(*m >= w, "an extension to {m} bits of {w}");
            (v, *m)
        }
        Expr::Index(a, k) => {
            let ((v, w), (k, _)) = (evaluate(a, x, i, t), evaluate(k, x, i, t));
            assert!(w > 1, "a bit of a value of {w} bits");
            assert!(k < w as u128, "place {k} of {w} bits");
            ((v >> k) & 1, 1)
        }
        e => panic!("{e:?} is not read here"),
    }
}

/// The netlist the emitters read, `hoisted`, for a bit of `x`, of `w`
/// bits, at `i`, of `iw`, evaluated at every value of both and held to
/// `rust`, the Rust run's `U::bit` of the same widths: the bit inside,
/// nought past the end (issue 2162). It says whether a wire was made, the
/// value extended by noughts, and of how many bits.
fn bit_past_the_end_is_nought(
    w: usize,
    iw: usize,
    rust: &dyn Fn(u128, u128) -> bool,
) -> Option<usize> {
    let u = x_at_i(w, iw);
    let (procs, _wires, temps) = u.hoisted();
    let q = procs[0]
        .body
        .iter()
        .find_map(|s| match s {
            Stmt::Drive(Target::Name(n), e) if n == "q" => Some(e.clone()),
            _ => None,
        })
        .expect("q is driven");
    for x in 0..1u128 << w {
        for i in 0..1u128 << iw {
            let (got, width) = evaluate(&q, (x, w), (i, iw), &temps);
            assert_eq!(width, 1);
            assert_eq!(
                got == 1,
                rust(x, i),
                "x = {x:#b} of {w} bits at i = {i} of {iw}: {q:?}"
            );
        }
    }
    assert!(temps.len() <= 1, "{temps:?}");
    temps.first().map(|(_, wire, _)| *wire)
}
#[test]
fn a_bit_past_the_end_is_nought_in_the_netlist_the_emitters_read() {
    use crate::types::U;
    macro_rules! at {
        ($w:literal, $iw:literal, $wired:expr) => {
            assert_eq!(
                bit_past_the_end_is_nought($w, $iw, &|x, i| {
                    U::<$w>::from(x as u16).bit(i as usize).to_bool()
                }),
                $wired,
                "{} bits at {}",
                $w,
                $iw
            );
        };
    }
    // The wire has as many bits as the index has places.
    at!(8, 4, Some(16));
    at!(7, 3, Some(8));
    at!(10, 4, Some(16));
    at!(1, 1, Some(2));
    at!(1, 2, Some(4));
    at!(3, 2, Some(4));
    // The index cannot pass the end: no wire.
    at!(9, 3, None);
    at!(8, 3, None);
    at!(4, 2, None);
}
/// The widest index that may pass the end: twelve bits, a wire of 4096. An
/// index of thirteen bits is refused by name, with the unit's name, unless
/// the value has as many bits as it has places (issue 2162).
#[test]
fn an_index_of_twelve_bits_is_extended_and_one_of_thirteen_refused() {
    let (_, _, temps) = x_at_i(8, 12).hoisted();
    assert_eq!(temps.len(), 1);
    assert_eq!(temps[0].1, 4096);
    // Eight thousand places for as many bits: the index cannot pass.
    assert!(x_at_i(8192, 13).hoisted().2.is_empty());
    let why = refusal_of(|| {
        x_at_i(9, 13).hoisted();
        String::new()
    })
    .expect("refused");
    assert!(
        why.contains("an index of 13 bits in `u`")
            && why.contains("at most 12 bits"),
        "{why}"
    );
    // A value of 8192 bits is not a reason: one place past it is.
    let why = refusal_of(|| {
        x_at_i(8191, 13).hoisted();
        String::new()
    })
    .expect("refused");
    assert!(why.contains("an index of 13 bits"), "{why}");
}

/// A memory's word is read as it was, and a bit of a word is a bit of any
/// value (issue 2162): an address of more places than the memory has words
/// is the memory's own matter, and a place that can pass the word's end is
/// chosen from the word extended by noughts.
#[test]
fn a_memory_is_no_value_a_bit_is_chosen_from() {
    let read_at = |aw: usize| {
        with_mem(
            unit(
                "u",
                &[],
                &[("ra", aw)],
                &[("q", 8)],
                Vec::new(),
                vec![drive("q", read("m", n("ra")))],
            ),
            8,
            5,
        )
    };
    let (procs, _, temps) = read_at(3).hoisted();
    assert!(temps.is_empty(), "{temps:?}");
    let Stmt::Drive(_, e) = &procs[0].body[0] else {
        panic!("a drive")
    };
    assert_eq!(format!("{e:?}"), "Index(Name(\"m\"), Name(\"ra\"))");
    let bit_of_word = |iw: usize| {
        with_mem(
            unit(
                "u",
                &[],
                &[("ra", 2), ("i", iw)],
                &[("q", 1)],
                Vec::new(),
                vec![drive(
                    "q",
                    Expr::Index(Box::new(read("m", n("ra"))), Box::new(n("i"))),
                )],
            ),
            8,
            4,
        )
    };
    // Four bits of index into a word of eight: extended to sixteen.
    let (_, _, temps) = bit_of_word(4).hoisted();
    assert_eq!(temps.len(), 1);
    assert_eq!(temps[0].1, 16);
    assert!(format!("{:?}", temps[0].2).starts_with("Zext(Index(Name(\"m\")"));
    // Three bits into eight: it cannot pass the end.
    assert!(bit_of_word(3).hoisted().2.is_empty());
}

/// One value chosen from at two widths of index has a wire for each, and
/// at one width the same wire (issue 2162).
#[test]
fn one_value_at_two_widths_of_index_has_a_wire_for_each() {
    let u = unit(
        "u",
        &[],
        &[("x", 10), ("i", 4), ("j", 5), ("k", 4)],
        &[("q", 1), ("r", 1), ("s", 1)],
        Vec::new(),
        vec![
            drive("q", Expr::Index(Box::new(n("x")), Box::new(n("i")))),
            drive("r", Expr::Index(Box::new(n("x")), Box::new(n("j")))),
            drive("s", Expr::Index(Box::new(n("x")), Box::new(n("k")))),
        ],
    );
    let (_, _, temps) = u.hoisted();
    let widths: Vec<usize> = temps.iter().map(|t| t.1).collect();
    assert_eq!(widths, [16, 32], "{temps:?}");
}

#[test]
fn a_bit_at_a_name_well_inside_is_admitted() {
    let (.., rows) = admitted(&x_at_i(9, 3)).expect("three bits into nine");
    assert!(rows.contains(&"index_var"), "through {rows:?}");
}
refused!(
    a_wire_of_no_width,
    "of no width",
    with(|u| {
        u.wires.push(("pw".into(), num(3)));
        push(u, drive("count", n("pw")));
    })
);

// The statements: the default arm of each.
refused!(
    a_guard,
    "a guard",
    with(|u| push(u, Stmt::Guard(n("step"))))
);
refused!(
    a_guard_inside_an_if,
    "a guard",
    with(|u| {
        push(
            u,
            Stmt::If(
                vec![(n("step"), vec![Stmt::Guard(n("step"))])],
                Vec::new(),
            ),
        )
    })
);
refused!(
    an_output_under_a_condition,
    "under a condition",
    with(|u| {
        push(
            u,
            Stmt::When(n("step"), vec![pair("value", n("count"))], Vec::new()),
        )
    })
);
refused!(
    a_memory_write,
    "",
    with(|u| {
        push(u, Stmt::Drive(Target::Word("m".into(), num(0)), num(1)))
    })
);
refused!(
    a_when_under_an_if,
    "a when! under a condition",
    with(|u| {
        let w =
            Stmt::When(n("step"), vec![pair("count", n("count"))], Vec::new());
        push(u, Stmt::If(vec![(n("step"), vec![w])], Vec::new()))
    })
);
refused!(
    an_empty_case,
    "a case! under a condition or empty",
    with(|u| push(u, Stmt::Case(Vec::new())))
);
refused!(
    an_else_if_on_arithmetic,
    "`+` as a condition",
    with(|u| {
        let sum = bin("+", n("count"), num(1));
        push(
            u,
            Stmt::If(vec![(n("step"), vec![]), (sum, vec![])], Vec::new()),
        )
    })
);
/// A counter with an `if` on `~x`.
fn if_not(x: Expr) -> Lowered {
    let arm = (Expr::Not(Box::new(x)), vec![drive("count", num(0))]);
    with(|u| push(u, Stmt::If(vec![arm], Vec::new())))
}
refused!(
    a_condition_that_is_not_of_a_wide_name,
    "`!` of the name `count`",
    if_not(n("count"))
);
refused!(
    a_condition_that_is_not_not_of_a_wide_name,
    "`!` of the name `count`",
    if_not(Expr::Not(Box::new(n("count"))))
);
refused!(
    a_condition_that_is_not_of_a_bitwise,
    "`!` of `&`",
    if_not(bin("&", n("count"), n("step")))
);
refused!(
    a_condition_that_is_not_not_of_a_comparison,
    "`!` of `!` or `~`",
    if_not(Expr::Not(Box::new(bin("==", n("count"), num(1)))))
);
refused!(
    an_operand_of_logic_that_is_not_not_of_a_comparison,
    "`!` of `!` or `~`",
    drives_count(bin(
        "&&",
        Expr::Not(Box::new(Expr::Not(Box::new(bin("==", n("count"), num(1)))))),
        bin("==", n("count"), num(1))
    ))
);
refused!(
    a_condition_that_is_not_of_an_output,
    "a read of `flag`, which is no register, input or wire",
    with(|u| {
        u.ports.push(("flag".to_string(), Kind::Out, 1, "clk"));
        let arm =
            (Expr::Not(Box::new(n("flag"))), vec![drive("count", num(0))]);
        push(u, Stmt::If(vec![arm], Vec::new()));
    })
);
refused!(
    an_operand_of_logic_that_is_not_of_a_wide_name,
    "`!` of the name `count`",
    drives_count(bin(
        "&&",
        Expr::Not(Box::new(n("count"))),
        bin("==", n("count"), num(1))
    ))
);
refused!(
    an_output_driven_in_an_else_if,
    "of an output under a condition",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 4, "clk"));
        let second = vec![drive("q", n("count"))];
        push(
            u,
            Stmt::If(
                vec![(n("step"), vec![]), (n("count"), second)],
                Vec::new(),
            ),
        )
    })
);

// The values and conditions: the default arm of each node kind.
fn drives_count(e: Expr) -> Lowered {
    with(|u| push(u, drive("count", e)))
}
refused!(
    a_read_of_an_output,
    "which is no register, input or wire",
    drives_count(n("value"))
);
refused!(
    a_read_of_an_unknown_name,
    "which is no register, input or wire",
    drives_count(n("nowhere"))
);
refused!(
    a_literal_not_of_bits,
    "a literal",
    drives_count(Expr::Bits(4, "10x1".into()))
);
refused!(
    a_number_beyond_31_bits,
    "beyond 31 bits",
    drives_count(num(1 << 40))
);
refused!(
    a_literal_on_the_left_of_a_comparison,
    "where a name is required",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        push(
            u,
            drive("q", bin("==", Expr::Bits(4, "0001".into()), n("count"))),
        )
    })
);

/// A counter with a one-bit output that is `x < count`.
fn below_count(x: Expr) -> Lowered {
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        push(u, drive("q", bin("<", x, n("count"))));
    })
}
refused!(
    an_extension_of_a_sum,
    "an extension of `+`",
    drives_count(Expr::Zext(Box::new(bin("+", n("step"), n("step"))), 4))
);
refused!(
    an_extension_of_a_bitwise_operator,
    "an extension of `&`",
    drives_count(Expr::Zext(Box::new(bin("&", n("step"), n("step"))), 4))
);
refused!(
    an_extension_of_a_comparison_that_does_not_widen,
    "an extension of `<` that does not widen it",
    drives_count(Expr::Zext(Box::new(bin("<", n("count"), n("step"))), 1))
);
refused!(
    a_sign_extension_of_a_comparison,
    "an extension of `<`",
    drives_count(Expr::Sext(Box::new(bin("<", n("count"), n("step"))), 4))
);
refused!(
    an_extension_of_a_signed_comparison_that_does_not_widen,
    "an extension of `<s` that does not widen it",
    drives_count(Expr::Zext(Box::new(bin("<s", n("count"), n("count"))), 1))
);
refused!(
    a_sign_extension_of_a_signed_comparison,
    "an extension of `<s`",
    drives_count(Expr::Sext(Box::new(bin("<s", n("count"), n("count"))), 4))
);
refused!(
    an_extension_of_a_signed_comparison_with_a_literal,
    "an extension of `<s`",
    drives_count(Expr::Zext(
        Box::new(bin("<s", n("count"), Expr::Bits(4, "0101".into()))),
        4
    ))
);
refused!(
    an_extension_of_a_signed_comparison_of_two_widths,
    "an extension of `<s`",
    drives_count(Expr::Zext(Box::new(bin("<s", n("count"), n("step"))), 4))
);
refused!(
    a_compared_extension_that_does_not_widen,
    "which does not widen it, on the left of a comparison",
    below_count(Expr::Zext(Box::new(n("count")), 4))
);
refused!(
    a_compared_extension_of_a_slice_past_the_top,
    "or past the top, widened on the left of a comparison",
    below_count(Expr::Zext(
        Box::new(Expr::Slice(Box::new(n("count")), 3, 2)),
        4
    ))
);
refused!(
    a_compared_extension_of_a_bit_at_a_name,
    "a bit of the name `count` at the name `step`",
    below_count(Expr::Zext(
        Box::new(Expr::Index(Box::new(n("count")), Box::new(n("step")))),
        4
    ))
);
refused!(
    a_compared_extension_of_a_memorys_word,
    "widened on the left of a comparison",
    with_mem(
        below_count(Expr::Zext(Box::new(read("m", num(1))), 4)),
        2,
        4
    )
);
refused!(
    a_compared_extension_of_a_computed_value,
    "a zero extension of `+` on the left of a comparison",
    below_count(Expr::Zext(Box::new(bin("+", n("step"), num(1))), 4))
);
refused!(
    a_compared_sign_extension,
    "a sign extension where a name is required",
    below_count(Expr::Sext(Box::new(n("step")), 4))
);
refused!(
    an_operator_between_two_numbers,
    "where a name is required",
    drives_count(bin("<", num(1), num(2)))
);
/// `(count - step) + count` and its like, for each operator that is not
/// admitted inside a sum.
#[test]
fn no_operator_but_a_sum_is_inside_a_sum() {
    for op in ["-", "*", "/", "%", "&", "|", "^", "<<", ">>"] {
        refuses(
            drives_count(bin("+", bin(op, n("count"), n("step")), n("count"))),
            &format!("`{op}` as an operand of arithmetic"),
        );
    }
}
/// `count * (count + step)` and its like, for each operator that takes no
/// sum.
#[test]
fn a_sum_is_inside_no_operator_but_a_sum() {
    let sum = || bin("+", n("count"), n("step"));
    for op in ["-", "*", "/", "%"] {
        refuses(
            drives_count(bin(op, n("count"), sum())),
            "`+` as an operand of arithmetic",
        );
    }
    // At one bit, where a bitwise operator takes nested operands: the sum
    // is what is refused, and not a width.
    let one = || bin("+", n("f"), num(1));
    let driven = |e: Expr| {
        with(|u| {
            u.ports.push(("f".to_string(), Kind::In, 1, "clk"));
            u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
            push(u, drive("q", e));
        })
    };
    for op in ["&", "|", "^"] {
        for e in [bin(op, n("f"), one()), bin(op, one(), n("f"))] {
            refuses(
                driven(e),
                "`+` as an operand of a nested bitwise operator",
            );
        }
    }
    for op in ["<<", ">>"] {
        for e in [bin(op, sum(), n("step")), bin(op, n("count"), sum())] {
            refuses(drives_count(e), "`+` where a name is required");
        }
    }
}
refused!(
    a_sum_of_a_choice,
    "a choice as an operand of arithmetic",
    drives_count(bin(
        "+",
        Expr::Cond(
            Box::new(n("step")),
            Box::new(n("count")),
            Box::new(n("step"))
        ),
        n("count")
    ))
);
refused!(
    an_inner_sum_of_two_numbers,
    "`+` as an operand of arithmetic",
    drives_count(bin("+", bin("+", num(1), num(2)), n("count")))
);
refused!(
    an_operand_of_arithmetic,
    "as an operand of arithmetic",
    drives_count(bin("-", Expr::Not(Box::new(n("count"))), n("count")))
);
/// `~step + b`, where `step` has two bits.
fn not_step_and(b: Expr) -> Expr {
    bin("+", Expr::Not(Box::new(n("step"))), b)
}
/// `(count + step) + count`, whose sums are four bits wide.
fn nested_count() -> Expr {
    bin("+", bin("+", n("count"), n("step")), n("count"))
}
refused!(
    a_nested_sum_driven_wider,
    "a sum inside a sum that drives more bits",
    output_of(5, nested_count())
);
refused!(
    a_narrow_sum_on_the_right_of_a_wider_name,
    "a sum inside a sum that drives more bits",
    drives_count(bin("+", n("count"), bin("+", n("step"), n("step"))))
);
refused!(
    a_narrow_sum_two_deep,
    "a sum inside a sum that drives more bits",
    drives_count(bin(
        "+",
        bin("+", bin("+", n("step"), n("step")), n("count")),
        n("count")
    ))
);
refused!(
    a_nested_sum_as_a_branch_driven_wider,
    "a sum inside a sum that drives more bits",
    chosen(5, n("count"), nested_count())
);
refused!(
    a_not_in_a_sum_driven_wider,
    "`~` of a name narrower than the sum it is in",
    drives_count(not_step_and(num(1)))
);
refused!(
    a_not_in_a_sum_beside_a_wider_name,
    "`~` of a name narrower than the sum it is in",
    output_of(2, not_step_and(n("count")))
);
refused!(
    a_not_in_a_sum_beside_a_wider_number,
    "`~` of a name narrower than the sum it is in",
    output_of(2, not_step_and(num(5)))
);
refused!(
    a_not_in_an_inner_sum_of_a_wider_one,
    "`~` of a name narrower than the sum it is in",
    output_of(2, bin("+", n("count"), not_step_and(num(1))))
);
refused!(
    a_not_in_a_sum_as_a_branch,
    "`~` under an operator as a branch",
    chosen(2, n("step"), not_step_and(num(1)))
);
refused!(
    a_not_of_a_sum_in_a_sum,
    "`!` or `~` as an operand of arithmetic",
    drives_count(bin(
        "+",
        Expr::Not(Box::new(bin("+", n("count"), num(1)))),
        n("count")
    ))
);
refused!(
    a_wide_bitwise_condition,
    "takes one bit",
    with(|u| {
        push(
            u,
            Stmt::When(
                bin("&", n("count"), n("count")),
                vec![pair("count", num(0))],
                Vec::new(),
            ),
        )
    })
);
refused!(
    a_condition_of_arithmetic,
    "as a condition",
    with(|u| {
        push(
            u,
            Stmt::When(
                bin("+", n("count"), num(1)),
                vec![pair("count", num(0))],
                Vec::new(),
            ),
        )
    })
);
refused!(
    a_not_of_arithmetic,
    "of `+`",
    drives_count(Expr::Not(Box::new(bin("+", n("count"), num(1)))))
);
refused!(
    a_choice_on_arithmetic,
    "`+` as a condition",
    drives_count(Expr::Cond(
        Box::new(bin("+", n("count"), num(1))),
        Box::new(n("count")),
        Box::new(n("count"))
    ))
);
/// The counter with an input `f` and an output `q` of `w` bits that is
/// `count == 1 ? a : b`.
fn chosen(w: usize, a: Expr, b: Expr) -> Lowered {
    with(|u| {
        u.ports.push(("f".to_string(), Kind::In, 1, "clk"));
        u.ports.push(("q".to_string(), Kind::Out, w, "clk"));
        let c = Box::new(bin("==", n("count"), num(1)));
        push(u, drive("q", Expr::Cond(c, Box::new(a), Box::new(b))));
    })
}
/// The counter with an output `q` of `w` bits that is `e`.
fn output_of(w: usize, e: Expr) -> Lowered {
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, w, "clk"));
        push(u, drive("q", e));
    })
}
/// `f & ~f`, of one bit.
fn f_and_not_f() -> Expr {
    bin("&", n("f"), Expr::Not(Box::new(n("f"))))
}
refused!(
    a_branch_with_a_not_driven_wider,
    "`~` under an operator as a branch",
    chosen(4, n("f"), f_and_not_f())
);
refused!(
    a_branch_with_a_not_nested_deeper,
    "`~` under an operator as a branch",
    chosen(4, n("f"), bin("|", n("f"), f_and_not_f()))
);
refused!(
    a_branch_with_a_not_under_an_exclusive_or,
    "`~` under an operator as a branch",
    chosen(4, n("f"), bin("^", n("f"), Expr::Not(Box::new(n("f")))))
);
refused!(
    a_branch_with_a_not_beside_a_wider_one,
    "`~` under an operator as a branch",
    chosen(1, f_and_not_f(), n("count"))
);
refused!(
    a_branch_with_a_not_beside_a_wider_number,
    "`~` under an operator as a branch",
    chosen(1, f_and_not_f(), num(5))
);
refused!(
    an_inner_branch_with_a_not_in_a_wider_choice,
    "`~` under an operator as a branch",
    chosen(
        1,
        n("count"),
        Expr::Cond(Box::new(n("f")), Box::new(n("f")), Box::new(f_and_not_f()))
    )
);
// Refused by `bit_operand`, before the choice's own check for a `~` under
// a branch: the reason is `bit_operand`'s, and changes if that ever takes
// a negated comparison.
refused!(
    a_branch_with_a_not_of_a_comparison,
    "`!` or `~` as an operand of a nested bitwise operator",
    chosen(
        4,
        n("f"),
        bin(
            "&",
            n("f"),
            Expr::Not(Box::new(bin("==", n("count"), num(2))))
        )
    )
);
// Verilog sizes a `~` under a sum or a shift by the choice's context too.
// Inside a bitwise operator the rule for its operands refuses both before
// `inverts` looks. The sum is the first operand, so that the reason is the
// sum's. A sum that is the branch itself is refused in any choice wider than
// one bit, as `a_not_in_a_sum_as_a_branch` has it at the width of the name.
// Where the choice is wider than the name, the sum's own rule refuses it
// first, with the reason here.
/// `count + ~count`.
fn count_plus_not_count() -> Expr {
    bin("+", n("count"), Expr::Not(Box::new(n("count"))))
}
refused!(
    a_branch_with_a_not_in_a_sum_under_an_and,
    "`+` as an operand of a nested bitwise operator",
    chosen(8, bin("&", count_plus_not_count(), n("count")), n("count"))
);
refused!(
    a_branch_with_a_not_in_a_shift_under_an_and,
    "`<<` as an operand of a nested bitwise operator",
    chosen(
        8,
        bin(
            "&",
            bin("<<", Expr::Not(Box::new(n("count"))), num(1)),
            n("count")
        ),
        n("count")
    )
);
refused!(
    a_branch_that_is_a_sum_with_a_not,
    "`~` of a name narrower than the sum it is in",
    chosen(8, count_plus_not_count(), n("count"))
);
refused!(
    a_branch_that_nests_a_wide_operand,
    "the name `count` as an operand of a nested bitwise operator",
    chosen(
        4,
        n("count"),
        bin("&", n("count"), bin("|", n("count"), n("f")))
    )
);
refused!(
    a_branch_that_is_a_shift,
    "`<<` as a choice's branch",
    chosen(4, n("count"), bin("<<", n("count"), num(1)))
);
refused!(
    a_branch_that_is_a_signed_compare,
    "`<s` as a choice's branch",
    chosen(1, n("f"), bin("<s", n("count"), n("count")))
);
// Refused by `value`'s list of what a choice's branch may be, at any
// width, before the check of what the choice is sized to. That check
// counts a `~` alone too, should the list ever take one.
refused!(
    a_branch_that_is_a_not,
    "`!` or `~` as a choice's branch",
    chosen(4, n("count"), Expr::Not(Box::new(n("count"))))
);
/// `count` at `i`.
fn count_at(i: Expr) -> Expr {
    Expr::Index(Box::new(n("count")), Box::new(i))
}
refused!(
    a_branch_that_is_a_bit_at_a_name_that_can_pass_the_top,
    "a value the netlist hoists into a temporary",
    chosen(1, n("f"), count_at(n("count")))
);
refused!(
    a_branch_that_is_a_bit_at_a_sum,
    "a bit as a choice's branch",
    chosen(1, n("f"), count_at(bin("+", n("step"), num(1))))
);
refused!(
    a_branch_that_is_a_memorys_word,
    "a bit as a choice's branch",
    with_mem(chosen(4, n("count"), read("m", num(1))), 4, 4)
);
/// `~` in a whole value wider than its operands: Verilog widens the name
/// before it inverts it, which sets the bits above, and so must the model.
#[test]
fn a_not_in_a_wide_bitwise_operator_is_of_the_widened_name() {
    let not_f = Expr::Not(Box::new(n("f")));
    let u = unit(
        "u",
        &[("r", 1)],
        &[("f", 1), ("v", 8)],
        &[("q", 4)],
        Vec::new(),
        vec![
            drive("r", n("f")),
            drive(
                "q",
                bin(
                    "|",
                    not_f,
                    Expr::Index(Box::new(n("v")), Box::new(num(7))),
                ),
            ),
        ],
    );
    let (.., rows) = admitted(&u).expect("`~` of a one-bit name");
    assert!(rows.contains(&"bitwise_bit"), "through {rows:?}");
    let text = lean(&u);
    let want = "«q» := ((~~~(«f».setWidth 4)) ||| \
                ((BitVec.ofBool («v».getLsbD 7)).setWidth 4))";
    assert!(text.contains(want), "{text}");
}
refused!(
    a_bitwise_operand_that_is_a_bit_at_a_name,
    "a bit as an operand of a nested bitwise operator",
    drives_count(bin("^", count_at(n("step")), count_at(num(0))))
);
// Word 0, so that only the check for a memory refuses it: the words are
// one bit wide, and a number past that is refused by the width.
refused!(
    a_bitwise_operand_that_is_a_memorys_word,
    "a bit as an operand of a nested bitwise operator",
    with_mem(
        drives_count(bin("^", count_at(num(0)), read("m", num(0)))),
        1,
        4
    )
);
refused!(
    a_choice_of_a_join,
    "a choice's branch",
    drives_count(Expr::Cond(
        Box::new(n("step")),
        Box::new(Expr::Cat(Box::new(n("step")), Box::new(n("step")))),
        Box::new(n("count"))
    ))
);
refused!(
    a_signed_compare_inside_an_or,
    "`<s`",
    with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        push(
            u,
            drive("b", bin("||", bin("<s", n("count"), n("count")), n("step"))),
        )
    })
);
refused!(
    a_signed_compare_of_two_widths,
    "`<s`",
    with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        push(u, drive("b", bin("<s", n("count"), n("step"))))
    })
);
refused!(
    an_arithmetic_shift_widened,
    "`>>>`",
    with(|u| {
        u.fields.push(("w", Some(Kind::Reg), 8, 0));
        push(u, drive("w", bin(">>>", n("count"), n("step"))))
    })
);
refused!(
    an_arithmetic_shift_by_a_number,
    "`>>>`",
    drives_count(bin(">>>", n("count"), num(1)))
);
#[test]
fn a_bit_of_a_computed_value() {
    refuses_any(
        with(|u| {
            u.fields.push(("b", Some(Kind::Reg), 1, 0));
            let sum = bin("+", n("count"), num(1));
            push(u, drive("b", Expr::Index(Box::new(sum), Box::new(num(2)))))
        }),
        &["a bit of", "temporary"],
    );
}
/// A computed bit of a slice of more than one bit (issue 2153) is a bit of
/// a wire that the hoisting pass makes, before the gate looks. A unit with
/// such a wire is refused, as any with a value hoisted is, so the model
/// never prints a bit of a slice.
#[test]
fn a_computed_bit_of_a_slice() {
    refuses(
        with(|u| {
            u.fields.push(("b", Some(Kind::Reg), 1, 0));
            let part = Expr::slice(n("count"), 1, 3);
            push(u, drive("b", Expr::index(part, n("step"))));
        }),
        "temporary",
    );
}
/// Of a slice of one bit it is that bit, where the index is nought, with
/// no wire: the gate admits it as `&` of a bit and a comparison.
#[test]
fn a_computed_bit_of_a_slice_of_one_bit_is_admitted() {
    let u = with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        let part = Expr::slice(n("count"), 2, 1);
        push(u, drive("b", Expr::index(part, n("step"))));
    });
    let (.., rows) = admitted(&u).expect("a bit of a one-bit slice");
    assert!(rows.contains(&"bitwise_bit"), "through {rows:?}");
    let model = lean(&u);
    let want = "((BitVec.ofBool («count».getLsbD 2)) &&& \
                (BitVec.ofBool («step» == 0#2)))";
    assert!(model.contains(want), "no `{want}` in\n{model}");
}
/// Named by a `let` the slice is a wire of the unit's own, and its bit is
/// a bit of a name, which the gate admits.
#[test]
fn a_computed_bit_of_a_named_slice_is_admitted() {
    let u = unit(
        "u",
        &[("r", 2)],
        &[("x", 8), ("i", 2)],
        &[("q", 1)],
        vec![("mid", Expr::slice(n("x"), 2, 4))],
        vec![
            drive("r", n("i")),
            drive("q", Expr::index(n("mid"), n("i"))),
        ],
    );
    let (.., rows) = admitted(&u).expect("a bit of a named slice");
    assert!(rows.contains(&"index_var"), "through {rows:?}");
    let model = lean(&u);
    assert!(model.contains("(«mid».getLsbD «i».toNat)"), "in\n{model}");
}
refused!(
    a_slice_past_the_top,
    "a slice of",
    drives_count(Expr::Slice(Box::new(n("step")), 1, 2))
);
/// A slice as an operand of a comparison or of a join is read by the rule
/// of a slice read: inside its name, of at least one bit, and of a name.
fn slice_driving_q(x: Expr, wide: bool) -> Lowered {
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 8, "clk"));
        let e = if wide {
            Expr::Cat(Box::new(x), Box::new(n("count")))
        } else {
            bin("<", x, n("count"))
        };
        push(u, drive("q", e))
    })
}
refused!(
    a_slice_past_the_top_in_a_comparison,
    "or past the top, as an operand",
    slice_driving_q(Expr::Slice(Box::new(n("step")), 1, 2), false)
);
refused!(
    a_slice_past_the_top_in_a_join,
    "or past the top, as an operand",
    slice_driving_q(Expr::Slice(Box::new(n("count")), 6, 3), true)
);
refused!(
    a_slice_of_no_bits_in_a_join,
    "or past the top, as an operand",
    slice_driving_q(Expr::Slice(Box::new(n("count")), 0, 0), true)
);
// The netlist hoists a computed value into a wire before the gate looks
// at what is sliced, so a slice of one is refused for the wire.
refused!(
    a_slice_of_a_computed_value_in_a_comparison,
    "hoists into a temporary",
    slice_driving_q(
        Expr::Slice(Box::new(bin("+", n("count"), num(1))), 0, 4),
        false
    )
);
refused!(
    a_slice_past_the_top_on_the_right_of_a_comparison,
    "or past the top, as an operand",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 1, "clk"));
        let e = bin("<", n("count"), Expr::Slice(Box::new(n("step")), 1, 2));
        push(u, drive("q", e))
    })
);
refused!(
    a_slice_past_the_top_as_the_second_of_a_join,
    "or past the top, as an operand",
    with(|u| {
        u.ports.push(("q".to_string(), Kind::Out, 8, "clk"));
        let e = Expr::Cat(
            Box::new(n("count")),
            Box::new(Expr::Slice(Box::new(n("count")), 2, 3)),
        );
        push(u, drive("q", e))
    })
);
refused!(
    a_slice_of_no_bits_in_a_comparison,
    "or past the top, as an operand",
    slice_driving_q(Expr::Slice(Box::new(n("count")), 0, 0), false)
);
refused!(
    a_slice_of_a_name_the_unit_does_not_have,
    "which is no register, input or wire",
    slice_driving_q(Expr::Slice(Box::new(n("nowhere")), 0, 1), false)
);
refused!(
    a_slice_whose_end_overflows,
    "or past the top, as an operand",
    slice_driving_q(Expr::Slice(Box::new(n("count")), usize::MAX, 1), false)
);
/// A join of two slices has the order of the Verilog: the first operand
/// is the upper part, in the Verilog's braces and in Lean's `++`, so a
/// model that swapped the halves would not print the Verilog's text.
#[test]
fn a_join_of_slices_has_the_order_of_the_verilog() {
    let slice = |lo, len| Expr::Slice(Box::new(n("p")), lo, len);
    let e = Expr::Cat(Box::new(slice(0, 8)), Box::new(slice(8, 8)));
    let u = g_slice_operands();
    assert_eq!(super::super::vexpr(&e, &u), "{p[7:0], p[15:8]}");
    let m = lean(&u);
    assert!(
        m.contains("((«p».extractLsb' 0 8) ++ («p».extractLsb' 8 8))"),
        "the low half is not first in\n{m}"
    );
}
refused!(
    an_extension_that_narrows,
    "does not widen",
    drives_count(Expr::Zext(Box::new(n("count")), 4))
);
refused!(
    a_number_in_a_join,
    "where a name is required",
    with(|u| {
        u.ports.push(("wide".to_string(), Kind::Out, 36, "clk"));
        push(
            u,
            drive("wide", Expr::Cat(Box::new(num(5)), Box::new(n("count")))),
        )
    })
);
refused!(
    a_computed_value_in_a_join,
    "where a name is required",
    with(|u| {
        u.ports.push(("wide".to_string(), Kind::Out, 8, "clk"));
        push(
            u,
            drive(
                "wide",
                Expr::Cat(
                    Box::new(bin("+", n("count"), num(1))),
                    Box::new(n("count")),
                ),
            ),
        )
    })
);

// What the netlist's passes may turn into another construct: refused,
// or admitted only through rows a golden shows.
#[test]
fn a_cast() {
    refused_or_covered(
        drives_count(Expr::Cast(Box::new(n("count")), 4)),
        "a cast",
    );
}

#[test]
fn a_signed_product() {
    refused_or_covered(
        with(|u| {
            u.fields.push(("p", Some(Kind::Reg), 8, 0));
            let s = Expr::Sext(Box::new(n("count")), 8);
            push(u, drive("p", bin("*", s.clone(), s)))
        }),
        "temporary",
    );
}

#[test]
fn an_if_with_no_condition() {
    // The netlist's pass writes it as its else, so the printer never sees
    // the empty if.
    refused_or_covered(
        with(|u| push(u, Stmt::If(Vec::new(), vec![drive("count", num(0))]))),
        "an if",
    );
}

#[test]
fn a_name_bound_twice() {
    refused_or_covered(
        with(|u| u.wires.push(("count".into(), n("step")))),
        "twice",
    );
}

/// Two children of one parent, each with its own namespace, and a parent
/// output from each.
fn two_children() -> Lowered {
    let mut top = unit(
        "pair",
        &[],
        &[("step", 2)],
        &[("value_a", 4), ("value_b", 4)],
        Vec::new(),
        Vec::new(),
    );
    for (field, unit, out) in [("a", "ca", "value_a"), ("b", "cb", "value_b")] {
        top.child(super::super::Instance {
            name: field.into(),
            unit: counter(unit),
            conns: vec![
                ("step".into(), "step".into()),
                ("value".into(), out.into()),
            ],
        });
    }
    top
}

#[test]
fn two_children_are_each_stepped_and_their_checks_joined() {
    let m = lean(&two_children());
    for part in [
        "namespace «Ca»",
        "namespace «Cb»",
        "  «a» : «Ca».State\n  «b» : «Cb».State\n",
        "def init : State := { «a» := «Ca».init, «b» := «Cb».init }",
        "let «r_a» := «Ca».step s'.«a» {",
        "let «r_b» := «Cb».step s'.«b» {",
        "«value_a» := «r_a».out.«value»",
        "«value_b» := «r_b».out.«value»",
        "asserts := «r_a».asserts && «r_b».asserts",
        "assumes := «r_a».assumes && «r_b».assumes",
        "covers := «r_a».covers ++ «r_b».covers",
    ] {
        assert!(m.contains(part), "missing `{part}` in\n{m}");
    }
}

#[test]
fn a_child_that_is_a_parent_is_modelled_inside_its_parent() {
    let mut outer = unit(
        "outer",
        &[],
        &[("step", 2)],
        &[("value", 4)],
        Vec::new(),
        Vec::new(),
    );
    outer.child(super::super::Instance {
        name: "mid".into(),
        unit: g_children(),
        conns: vec![
            ("step".into(), "step".into()),
            ("value".into(), "value".into()),
        ],
    });
    let m = lean(&outer);
    for part in [
        "namespace «C»",
        "namespace «Top»",
        "namespace «Outer»",
        "  «mid» : «Top».State\n",
        "let «r_mid» := «Top».step s'.«mid» {",
    ] {
        assert!(m.contains(part), "missing `{part}` in\n{m}");
    }
}

#[test]
fn the_parents_reset_goes_down_as_the_netlist_sends_it() {
    // The parent declares no `rst`: the child is given the parent's Bool.
    let m = lean(&g_children());
    assert!(m.contains("«rst» := i'.«rst» }"), "{m}");
    assert!(!m.contains("!= 0#1"), "{m}");
    // The parent declares it, one bit: the child is given its test.
    let m = lean(&parent(|u| {
        u.ports.push(("rst".into(), Kind::In, 1, "clk"))
    }));
    assert!(m.contains("«rst» := (i'.«rst» != 0#1) }"), "{m}");
}

#[test]
fn a_child_that_declares_rst_is_joined_to_the_parents_input() {
    let m = lean(&parent(|u| {
        u.ports.push(("rst".into(), Kind::In, 1, "clk"));
        u.instances[0]
            .unit
            .ports
            .push(("rst".into(), Kind::In, 1, "clk"));
        u.instances[0].conns.push(("rst".into(), "rst".into()));
    }));
    // The line of the parent's step, not the child's own test of its reset.
    let call = "let «r_c» := «C».step s'.«c» \
                { «step» := i'.«step», «rst» := i'.«rst» }";
    assert!(m.contains(call), "{m}");
}

/// A port the child does not have is a refusal that `admitted`'s result
/// holds, not a panic of the netlist's `joins` (the critic's finding on
/// #2136).
#[test]
fn a_join_of_a_port_the_child_lacks_is_an_err() {
    let u =
        parent(|u| u.instances[0].conns.push(("nope".into(), "step".into())));
    let why = super::wiring(&u).err().expect("a refusal, not a panic");
    assert!(
        why.contains("a joined port `nope` of `c`, which the child does not"),
        "{why}"
    );
    let why = admitted(&u).err().expect("a refusal, not a panic");
    assert!(why.contains("a joined port `nope` of `c`"), "{why}");
}

/// A parent of two levels of children: `outer` holds `mid`, which is
/// `g_children`, which holds the counter `c`.
fn three_levels() -> Lowered {
    let mut outer = unit(
        "outer",
        &[],
        &[("step", 2)],
        &[("value", 4)],
        Vec::new(),
        Vec::new(),
    );
    outer.child(super::super::Instance {
        name: "mid".into(),
        unit: g_children(),
        conns: vec![
            ("step".into(), "step".into()),
            ("value".into(), "value".into()),
        ],
    });
    outer
}

/// The replay of a parent of two children has each child's registers by
/// its path, one record inside the other.
#[test]
fn a_replay_of_two_children_gives_each_its_registers() {
    let e = Cycle {
        inputs: vec![("step", 1)],
        reset: false,
        state: vec![("a.count", 1), ("b.count", 1)],
        words: vec![],
        outputs: vec![("value_a", 0), ("value_b", 0)],
    };
    let m = lean_replay(
        &two_children(),
        &[("a.count", 0), ("b.count", 0)],
        &[],
        &[e],
    );
    assert!(
        m.contains(
            "init = { «a» := { «count» := 0#4 }, \
             «b» := { «count» := 0#4 } }"
        ),
        "{m}"
    );
    assert!(
        m.contains("«a» := { «count» := 1#4 }, «b» := { «count» := 1#4 }"),
        "{m}"
    );
}

/// A register three levels down is by its whole path, `mid.c.count`.
#[test]
fn a_replay_three_levels_down_names_the_register_by_its_path() {
    let e = Cycle {
        inputs: vec![("step", 1)],
        reset: false,
        state: vec![("mid.c.count", 1)],
        words: vec![],
        outputs: vec![("value", 0)],
    };
    let m = lean_replay(&three_levels(), &[("mid.c.count", 0)], &[], &[e]);
    assert!(
        m.contains("init = { «mid» := { «c» := { «count» := 0#4 } } }"),
        "{m}"
    );
}

/// A replay of a path the unit has not is refused by name.
#[test]
#[should_panic(expected = "the unit has no register `mid.count`")]
fn a_replay_of_a_register_at_the_wrong_depth() {
    let e = Cycle {
        inputs: vec![("step", 1)],
        reset: false,
        state: vec![("mid.count", 1)],
        words: vec![],
        outputs: vec![("value", 0)],
    };
    lean_replay(&three_levels(), &[("mid.count", 0)], &[], &[e]);
}

/// A child with a memory: the memory's words are given by its path, and
/// the first words it starts with are in the record of the child.
#[test]
fn a_replay_of_a_child_with_a_memory_gives_its_words_by_path() {
    let mut top = unit(
        "memtop",
        &[],
        &[("ra", 2)],
        &[("q", 4), ("p", 4)],
        Vec::new(),
        Vec::new(),
    );
    top.child(super::super::Instance {
        name: "k".into(),
        unit: g_mem_init(),
        conns: vec![
            ("ra".into(), "ra".into()),
            ("q".into(), "q".into()),
            ("p".into(), "p".into()),
        ],
    });
    let e = Cycle {
        inputs: vec![("ra", 1)],
        reset: false,
        state: vec![("k.r", 5)],
        words: vec![("k.m", vec![3, 5, 0, 0])],
        outputs: vec![("q", 5), ("p", 0)],
    };
    let m =
        lean_replay(&top, &[("k.r", 0)], &[("k.m", vec![3, 5, 0, 0])], &[e]);
    assert!(m.contains("«k» := { «r» := 0#4, «m» := "), "{m}");
    assert!(m.contains("«k» := { «r» := 5#4, «m» := "), "{m}");
}

/// A child that is wider than 256 bits makes the parent's replay raise
/// Lean's threshold, though no port of the parent is: the widest value
/// is looked for down the children.
#[test]
fn the_widest_value_is_looked_for_down_the_children() {
    let wide = unit(
        "wide",
        &[("big", 300)],
        &[("a", 8)],
        &[("q", 8)],
        Vec::new(),
        vec![
            drive("big", Expr::Zext(Box::new(n("a")), 300)),
            drive("q", n("a")),
        ],
    );
    let mut top = unit(
        "widetop",
        &[],
        &[("a", 8)],
        &[("q", 8)],
        Vec::new(),
        Vec::new(),
    );
    top.child(super::super::Instance {
        name: "w".into(),
        unit: wide,
        conns: vec![("a".into(), "a".into()), ("q".into(), "q".into())],
    });
    assert_eq!(super::widest_of(&top), 300);
}

/// The channel unit of the tests below: a pass-through with the channel
/// ports of `g_chan_parts`, a receiving end `inp` and a sending end
/// `out` of 8 bits, joined to the child as they are.
fn chan_parent() -> Lowered {
    let mut top = unit("chtop", &[], &[], &[], Vec::new(), Vec::new());
    top.ports.push(("inp".to_string(), Kind::Rx, 8, "clk"));
    top.ports.push(("out".to_string(), Kind::Tx, 8, "clk"));
    top.child(super::super::Instance {
        name: "k".into(),
        unit: g_chan_parts(),
        conns: vec![("inp".into(), "inp".into()), ("out".into(), "out".into())],
    });
    top
}

/// A channel port joined to the parent's is the three plain parts of it,
/// on both sides.
#[test]
fn a_channel_port_is_joined_part_by_part() {
    let m = lean(&chan_parent());
    let call = "let «r_k» := «ChanParts».step s'.«k» { \
                «inp_data» := i'.«inp_data», \
                «inp_valid» := i'.«inp_valid», \
                «out_ready» := i'.«out_ready», \
                «rst» := i'.«rst» }";
    assert!(m.contains(call), "{m}");
    for out in ["inp_ready", "out_data", "out_valid"] {
        let part = format!("«{out}» := «r_k».out.«{out}»");
        assert!(m.contains(&part), "missing `{part}` in\n{m}");
    }
}

refused!(
    a_sending_end_joined_to_a_receiving_one,
    "against its direction",
    {
        let mut u = chan_parent();
        u.ports[0].1 = Kind::Tx;
        u
    }
);
refused!(
    a_channel_port_of_another_width_than_the_parents,
    "the port `inp_data` of `k` is 8 bits wide, joined to `inp_data` of the \
     parent, which is 4 bits wide",
    {
        let mut u = chan_parent();
        u.ports[0].2 = 4;
        u
    }
);
refused!(
    a_channel_port_joined_twice,
    "the port `inp_data` of `k` joined twice",
    {
        let mut u = chan_parent();
        u.instances[0].conns.push(("inp".into(), "inp".into()));
        u
    }
);

/// A channel through three levels is joined part by part at each, and
/// the gate admits it.
#[test]
fn a_channel_through_three_levels_is_admitted() {
    let mut outer = unit("chouter", &[], &[], &[], Vec::new(), Vec::new());
    outer.ports.push(("inp".to_string(), Kind::Rx, 8, "clk"));
    outer.ports.push(("out".to_string(), Kind::Tx, 8, "clk"));
    outer.child(super::super::Instance {
        name: "mid".into(),
        unit: chan_parent(),
        conns: vec![("inp".into(), "inp".into()), ("out".into(), "out".into())],
    });
    let m = lean(&outer);
    let call = "let «r_mid» := «Chtop».step s'.«mid» { \
                «inp_data» := i'.«inp_data», \
                «inp_valid» := i'.«inp_valid», \
                «out_ready» := i'.«out_ready», \
                «rst» := i'.«rst» }";
    assert!(m.contains(call), "{m}");
    assert!(m.contains("namespace «Chouter»"), "{m}");
}

/// A child that declares `rst` under a parent that does not takes it
/// from another one-bit input of the parent, a join like any other.
#[test]
fn a_child_rst_is_joined_to_another_input_of_a_parent_without_one() {
    let m = lean(&parent(|u| {
        u.ports.push(("go".into(), Kind::In, 1, "clk"));
        u.instances[0]
            .unit
            .ports
            .push(("rst".into(), Kind::In, 1, "clk"));
        u.instances[0].conns.push(("rst".into(), "go".into()));
    }));
    let call = "let «r_c» := «C».step s'.«c» \
                { «step» := i'.«step», «rst» := i'.«go» }";
    assert!(m.contains(call), "{m}");
}

refused!(
    a_child_rst_joined_to_nothing,
    "the input `rst` of `c` joined to nothing",
    parent(|u| {
        u.ports.push(("go".into(), Kind::In, 1, "clk"));
        u.instances[0]
            .unit
            .ports
            .push(("rst".into(), Kind::In, 1, "clk"));
    })
);

/// The parent's reset goes down every level as the netlist sends it: the
/// level that declares `rst` takes the one-bit input, and the children
/// below it the Bool the test of it gives.
#[test]
fn the_reset_goes_down_three_levels() {
    let mut outer = three_levels();
    outer.ports.push(("rst".into(), Kind::In, 1, "clk"));
    let m = lean(&outer);
    let top = "let «r_mid» := «Top».step s'.«mid» \
               { «step» := i'.«step», «rst» := (i'.«rst» != 0#1) }";
    let leaf = "let «r_c» := «C».step s'.«c» \
                { «step» := i'.«step», «rst» := i'.«rst» }";
    assert!(m.contains(top), "{m}");
    assert!(m.contains(leaf), "{m}");
}

/// A child named like the binding of another child's step, `r_` and
/// the name, is no collision: the binding is of the model's step, the
/// name a field of its state, and `camel` writes no namespace with an
/// underscore.
#[test]
fn a_child_named_like_anothers_binding_is_no_collision() {
    let mut top = unit(
        "pair",
        &[],
        &[("step", 2)],
        &[("value_a", 4), ("value_b", 4)],
        Vec::new(),
        Vec::new(),
    );
    for (field, unit, out) in
        [("a", "ca", "value_a"), ("r_a", "cra", "value_b")]
    {
        top.child(super::super::Instance {
            name: field.into(),
            unit: counter(unit),
            conns: vec![
                ("step".into(), "step".into()),
                ("value".into(), out.into()),
            ],
        });
    }
    let m = lean(&top);
    assert!(m.contains("let «r_a» := «Ca».step s'.«a» {"), "{m}");
    assert!(m.contains("let «r_r_a» := «Cra».step s'.«r_a» {"), "{m}");
    assert!(m.contains("«value_a» := «r_a».out.«value»"), "{m}");
    assert!(m.contains("«value_b» := «r_r_a».out.«value»"), "{m}");
}

/// A port of the parent named like the binding of a child's step, `r_c`
/// beside the child `c`, is no collision: the input is read as
/// `i'.«r_c»` and the output is a field of the record of outputs, and
/// neither is a local name.
#[test]
fn a_port_named_like_a_childs_binding_is_no_collision() {
    let m = lean(&parent(|u| {
        u.ports.push(("r_c".into(), Kind::In, 1, "clk"));
        u.ports[1].0 = "r_c_out".into();
        u.instances[0].conns[1].1 = "r_c_out".into();
    }));
    assert!(m.contains("let «r_c» := «C».step s'.«c» {"), "{m}");
    assert!(m.contains("«r_c» : BitVec 1"), "{m}");
    assert!(m.contains("«r_c_out» := «r_c».out.«value»"), "{m}");
    let m = lean(&parent(|u| {
        u.ports[1].0 = "r_c".into();
        u.instances[0].conns[1].1 = "r_c".into();
    }));
    assert!(m.contains("let «r_c» := «C».step s'.«c» {"), "{m}");
    assert!(m.contains("«r_c» := «r_c».out.«value»"), "{m}");
}

refused!(
    a_field_named_like_a_childs_binding,
    "a field `r_c` that is no child, no register and no memory",
    parent(|u| u.fields.push(("r_c", None, 4, 0)))
);
refused!(
    a_register_named_like_a_childs_binding,
    "a register or a memory `r_c` of its own",
    parent(|u| u.fields.push(("r_c", Some(Kind::Reg), 4, 0)))
);
refused!(
    a_wire_named_like_a_childs_binding,
    "a wire `r_c` that no child input reads",
    parent(|u| u.wires.push(("r_c".into(), num(1))))
);

refused!(
    a_wire_between_children,
    "a wire or an unregistered channel",
    {
        let mut u = g_channels();
        u.nets.push(("w".into(), Kind::Out, 1, "clk"));
        u
    }
);
refused!(
    an_unregistered_channel_between_children,
    "a wire or an unregistered channel",
    {
        let mut u = g_channels();
        u.unregistered.push("link".into());
        u
    }
);
refused!(
    a_channel_joined_to_no_child,
    "the channel `spare` joined at 0 of its six strands",
    {
        let mut u = g_channels();
        u.nets.push(("spare".into(), Kind::Tx, 8, "clk"));
        u
    }
);
refused!(
    a_channel_of_another_width_than_its_ports,
    "is 8 bits wide, joined to the channel `link`, which is 4 bits wide there",
    {
        let mut u = g_channels();
        u.nets[0].2 = 4;
        u
    }
);

/// The channel's model is printed once for its width, between the
/// children's and the parent's, and the parent's step shows what the
/// channel gives before it steps the children and steps the channel
/// after.
#[test]
fn a_channel_between_children_is_stepped_after_them() {
    let m = lean(&g_channels());
    let at = |s: &str| m.find(s).unwrap_or_else(|| panic!("`{s}` in\n{m}"));
    assert!(at("namespace «Ca»") < at("namespace «Chan8»"));
    assert!(at("namespace «Chan8»") < at("namespace «Pipe»"));
    assert_eq!(m.matches("namespace «Chan8»").count(), 1);
    let out = at("let «c_link» := «Chan8».out s'.«link»");
    assert!(out < at("let «r_a» := «Ca».step"));
    assert!(at("let «r_b» := «Cb».step") < at("«Chan8».next s'.«link»"));
}

#[test]
fn the_parents_reset_goes_down_to_the_channel_as_to_the_children() {
    let mut u = g_channels();
    u.ports.push(("rst".into(), Kind::In, 1, "clk"));
    let m = lean(&u);
    assert!(
        m.contains(
            "«rx_ready» := «r_b».out.«inp_ready», «rst» := (i'.«rst» != 0#1) }"
        ),
        "{m}"
    );
}

/// A channel's buffer is no register of a run: the replay states it as
/// it starts, empty, and compares the states of the children only.
#[test]
fn a_replay_leaves_the_buffers_of_the_channels_out() {
    let e = Cycle {
        inputs: vec![("inp_data", 3), ("inp_valid", 1), ("out_ready", 1)],
        reset: false,
        state: vec![("a.r", 3), ("b.r", 0)],
        words: vec![],
        outputs: vec![("inp_ready", 1), ("out_data", 0), ("out_valid", 1)],
    };
    let m = lean_replay(&g_channels(), &[("a.r", 0), ("b.r", 0)], &[], &[e]);
    assert!(
        m.contains("«link» := «Chan8».init }"),
        "the buffer starts empty in the replay:\n{m}"
    );
    assert!(
        m.contains("(m.1.«a» == e.1.«a» && m.1.«b» == e.1.«b»)"),
        "only the children's states are compared:\n{m}"
    );
}

/// The channel end of `g_chan_parts` for data of `w` bits: a receiving
/// end `inp` and a sending end `out`, a register between them.
fn chan_child(name: &str, w: usize) -> Lowered {
    let mut u = unit(
        name,
        &[("r", w)],
        &[],
        &[],
        Vec::new(),
        vec![
            Stmt::When(
                bin("&&", n("inp_valid"), n("out_ready")),
                vec![(Target::Name("r".into()), n("inp_data"))],
                Vec::new(),
            ),
            drive("inp_ready", n("out_ready")),
            drive("out_data", n("r")),
            drive("out_valid", Expr::Bits(1, "1".into())),
        ],
    );
    u.ports.push(("inp".to_string(), Kind::Rx, w, "clk"));
    u.ports.push(("out".to_string(), Kind::Tx, w, "clk"));
    u
}

/// Two channels in one parent, each between two children: `a` sends on
/// `link`, of `w1` bits, and `b` receives from it, `c` sends on `link2`,
/// of `w2` bits, and `d` receives from that.
fn g_two_channels(w1: usize, w2: usize) -> Lowered {
    let mut top = unit("line", &[], &[], &[], Vec::new(), Vec::new());
    top.ports.push(("inp".into(), Kind::Rx, w1, "clk"));
    top.ports.push(("out".into(), Kind::Tx, w1, "clk"));
    top.ports.push(("inp2".into(), Kind::Rx, w2, "clk"));
    top.ports.push(("out2".into(), Kind::Tx, w2, "clk"));
    top.nets.push(("link".into(), Kind::Tx, w1, "clk"));
    top.nets.push(("link2".into(), Kind::Tx, w2, "clk"));
    let mut kid = |name: &str, unit: Lowered, x: &str, y: &str| {
        top.child(super::super::Instance {
            name: name.into(),
            unit,
            conns: vec![("inp".into(), x.into()), ("out".into(), y.into())],
        })
    };
    kid("a", chan_child("ca", w1), "inp", "link");
    kid("b", chan_child("cb", w1), "link", "out");
    kid("c", chan_child("cc", w2), "inp2", "link2");
    kid("d", chan_child("cd", w2), "link2", "out2");
    top
}

refused!(
    a_child_input_joined_to_a_port_and_then_a_strand,
    "the port `inp_data` of `b` joined twice",
    {
        let mut u = g_channels();
        u.instances[1].conns.insert(0, ("inp".into(), "inp".into()));
        u
    }
);
refused!(
    a_unit_named_like_the_channels_namespace,
    "give the namespace `Chan8`",
    {
        let mut u = g_channels();
        u.name = "chan8".into();
        u
    }
);
refused!(
    a_unit_of_the_tree_named_like_a_childs_channels_namespace,
    "give the namespace `Chan8`",
    {
        let mut outer = unit(
            "outer",
            &[],
            &[("step", 2)],
            &[("value", 4)],
            Vec::new(),
            Vec::new(),
        );
        outer.ports.push(("inp".into(), Kind::Rx, 8, "clk"));
        outer.ports.push(("out".into(), Kind::Tx, 8, "clk"));
        let mut pipe = g_channels();
        pipe.name = "pipe".into();
        outer.child(super::super::Instance {
            name: "p".into(),
            unit: pipe,
            conns: vec![
                ("inp".into(), "inp".into()),
                ("out".into(), "out".into()),
            ],
        });
        outer.child(super::super::Instance {
            name: "q".into(),
            unit: counter("chan8"),
            conns: vec![
                ("step".into(), "step".into()),
                ("value".into(), "value".into()),
            ],
        });
        outer
    }
);
refused!(
    a_wire_in_a_child_is_refused_for_what_it_is,
    "a child `a` that the gate refuses",
    {
        let mut u = g_channels();
        u.instances[0]
            .unit
            .nets
            .push(("w".into(), Kind::Out, 1, "clk"));
        u
    }
);
refused!(
    a_wire_in_a_child_of_a_parent_without_channels,
    "a child `c` that the gate refuses",
    parent(|u| u.instances[0].unit.nets.push((
        "w".into(),
        Kind::Out,
        1,
        "clk"
    )))
);
refused!(
    a_port_of_the_parent_named_like_a_strand_of_a_channel,
    "one of whose strands is the port `link_tx_data` of the parent",
    {
        let mut u = g_channels();
        u.ports.push(("link_tx_data".into(), Kind::In, 1, "clk"));
        u
    }
);
refused!(
    channels_in_more_than_one_unit_of_the_tree,
    "channels between children in more than one unit of the tree",
    {
        let mut u = g_channels();
        u.instances[0].unit = g_channels();
        u
    }
);
refused!(
    a_plain_port_joined_to_a_strand_against_its_direction,
    "joined to the channel `link`, against its direction",
    {
        let mut u = g_channels();
        u.instances[0]
            .unit
            .ports
            .push(("extra".into(), Kind::In, 8, "clk"));
        u.instances[0]
            .conns
            .push(("extra".into(), "link_tx_data".into()));
        u
    }
);
refused!(a_strand_joined_twice, "joined twice", {
    let mut u = g_channels();
    u.instances[1].conns.push(("inp".into(), "link".into()));
    u
});
refused!(
    a_channel_joined_at_three_of_its_six_strands,
    "the channel `link` joined at 3 of its six strands",
    {
        // The receiver takes from another port, so that nothing else is
        // left unjoined: the channel has its sender's three strands.
        let mut u = g_channels();
        u.ports.push(("inp2".into(), Kind::Rx, 8, "clk"));
        u.instances[1].conns[0].1 = "inp2".into();
        u
    }
);

/// Two channels of one width have the model of the channel once; two of
/// two widths, once each.
#[test]
fn a_model_of_a_channel_is_printed_once_for_each_width() {
    let m = lean(&g_two_channels(8, 8));
    assert_eq!(m.matches("namespace «Chan8»").count(), 1, "{m}");
    assert!(m.contains("«Chan8».next s'.«link2»"), "{m}");
    let m = lean(&g_two_channels(8, 4));
    assert_eq!(m.matches("namespace «Chan8»").count(), 1, "{m}");
    assert_eq!(m.matches("namespace «Chan4»").count(), 1, "{m}");
}

/// A parent over a parent with a channel: its model holds the channel's
/// once, and its replay states the buffer as it starts and compares the
/// children's states, one level down.
#[test]
fn a_grandparent_of_a_unit_with_a_channel_is_modelled_and_replayed() {
    let mut outer = unit("outer", &[], &[], &[], Vec::new(), Vec::new());
    outer.ports.push(("inp".into(), Kind::Rx, 8, "clk"));
    outer.ports.push(("out".into(), Kind::Tx, 8, "clk"));
    outer.child(super::super::Instance {
        name: "p".into(),
        unit: g_channels(),
        conns: vec![("inp".into(), "inp".into()), ("out".into(), "out".into())],
    });
    let m = lean(&outer);
    assert_eq!(m.matches("namespace «Chan8»").count(), 1, "{m}");
    assert!(m.contains("let «r_p» := «Pipe».step s'.«p»"), "{m}");
    let e = Cycle {
        inputs: vec![("inp_data", 3), ("inp_valid", 1), ("out_ready", 1)],
        reset: false,
        state: vec![("p.a.r", 3), ("p.b.r", 0)],
        words: vec![],
        outputs: vec![("inp_ready", 1), ("out_data", 0), ("out_valid", 1)],
    };
    let m = lean_replay(&outer, &[("p.a.r", 0), ("p.b.r", 0)], &[], &[e]);
    assert!(m.contains("«link» := «Chan8».init"), "{m}");
    assert!(
        m.contains("m.1.«p».«a» == e.1.«p».«a» && m.1.«p».«b» == e.1.«p».«b»"),
        "{m}"
    );
}

/// The children of an array are `<field>_0` and on, as `Units` names
/// them: an index with a leading zero is no index of it.
#[test]
fn an_array_of_children_has_no_index_with_a_leading_zero() {
    let two = |a: &str, b: &str| {
        let mut top = unit(
            "arr",
            &[],
            &[("step", 2)],
            &[("v0", 4), ("v1", 4)],
            Vec::new(),
            Vec::new(),
        );
        top.fields.push(("c", None, 0, 0));
        for (name, out) in [(a, "v0"), (b, "v1")] {
            top.instances.push(super::super::Instance {
                name: name.into(),
                unit: counter(&format!("u{name}")),
                conns: vec![
                    ("step".into(), "step".into()),
                    ("value".into(), out.into()),
                ],
            });
        }
        top
    };
    let m = lean(&two("c_0", "c_1"));
    assert!(m.contains("«c_1» : «Uc1».State"), "{m}");
    for (a, b) in [("c_00", "c_1"), ("c_00", "c_01")] {
        let why = super::admitted(&two(a, b)).err().expect("refused");
        assert!(
            why.contains("a field `c` that is no child"),
            "{a} {b}: {why}"
        );
    }
    // An instance that is no index of the array, and that no field holds,
    // is refused by name: it would be a child the model has no field for.
    let why = super::admitted(&two("c_0", "c_01")).err().expect("refused");
    assert!(
        why.contains("an instance `c_01` that no field holds"),
        "{why}"
    );
}
