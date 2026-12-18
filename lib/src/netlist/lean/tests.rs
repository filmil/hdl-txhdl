// SPDX-License-Identifier: Apache-2.0
//! The Lean model's tests: a small unit per construct it covers, held to
//! a model checked in under `lib/lean/`, and a unit per construct it
//! refuses, held to its message.
//!
//! The models under `lib/lean/` were checked by hand with Lean; each test
//! also writes the model it printed into Bazel's undeclared outputs, so
//! a changed model can be read there and checked again.
use super::super::{Checked, Expr, Lowered, Process, Stmt, Target};
use super::lean;
use crate::comp::trace::Kind;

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

/// The model of `u` equals `lib/lean/<name>.lean`.
macro_rules! golden {
    ($name:literal, $u:expr) => {{
        let got = lean(&$u);
        if let Ok(d) = std::env::var("TEST_UNDECLARED_OUTPUTS_DIR") {
            let _ = std::fs::write(format!("{d}/{}.lean", $name), &got);
        }
        let want = include_str!(concat!("../../../lean/", $name, ".lean"));
        assert!(got == want, "the model of {} is now:\n{got}", $name);
    }};
}

/// The panic message of `f`.
fn refusal(f: impl FnOnce() -> String) -> String {
    let f = std::panic::AssertUnwindSafe(f);
    let e = std::panic::catch_unwind(f).expect_err("refused");
    e.downcast_ref::<String>().cloned().unwrap_or_default()
}

fn refuses(u: Lowered, why: &str) {
    let m = refusal(move || lean(&u));
    assert!(m.contains(why), "refused with `{m}`, not for `{why}`");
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

#[test]
fn a_counter() {
    golden!("counter", counter("counter"));
}

#[test]
fn a_when_with_an_else() {
    golden!(
        "when_else",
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
                    vec![pair("r", n("b"))]
                ),
                drive("q", n("r")),
            ],
        )
    );
}

#[test]
fn a_case_of_two_arms() {
    golden!(
        "case_arms",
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
                        vec![pair("r", Expr::Bits(2, "01".into()))]
                    ),
                    (
                        bin("==", n("sel"), num(1)),
                        vec![pair("r", Expr::Bits(2, "10".into()))]
                    ),
                ]),
                drive("q", n("r")),
            ],
        )
    );
}

#[test]
fn an_if_inside_an_if_with_a_check() {
    let inner = Stmt::If(
        vec![(n("b"), vec![drive("r", n("x"))])],
        vec![drive("r", num(0))],
    );
    let check = Stmt::Check(
        Checked::Assert,
        bin("<=", n("r"), num(9)),
        "r is a digit".into(),
    );
    golden!(
        "if_nested",
        unit(
            "if_nested",
            &[("r", 4)],
            &[("a", 1), ("b", 1), ("x", 4)],
            &[("q", 4)],
            Vec::new(),
            vec![
                Stmt::If(
                    vec![(n("a"), vec![inner, check])],
                    vec![drive("r", bin("+", n("r"), num(1)))]
                ),
                drive("q", n("r")),
            ],
        )
    );
}

#[test]
fn a_check_an_assumption_and_a_cover_point() {
    golden!(
        "checks",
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
                    "s is not three".into()
                ),
                Stmt::Check(
                    Checked::Assert,
                    bin("<=", n("c"), num(9)),
                    "c is a digit".into()
                ),
                Stmt::Check(
                    Checked::Cover,
                    bin("==", n("c"), num(9)),
                    "c reaches \"nine\"".into()
                ),
                drive("c", bin("+", n("c"), Expr::Zext(Box::new(n("s")), 4))),
                drive("q", n("c")),
            ],
        )
    );
}

#[test]
fn a_reset_the_unit_declares() {
    golden!(
        "declared_reset",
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
                    vec![pair("r", n("a"))]
                ),
                Stmt::Check(
                    Checked::Assert,
                    bin("<=", n("r"), num(15)),
                    "r fits".into()
                ),
                drive("q", n("r")),
            ],
        )
    );
}

#[test]
fn a_sum_wider_than_its_operands() {
    golden!(
        "wide_target",
        unit(
            "wide_target",
            &[("r", 8)],
            &[("a", 4), ("b", 4)],
            &[("q", 8)],
            Vec::new(),
            vec![drive("r", bin("+", n("a"), n("b"))), drive("q", n("r"))],
        )
    );
}

#[test]
fn a_number_wider_than_what_it_meets() {
    golden!(
        "literal_widen",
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
    );
}

#[test]
fn and_or_and_not_on_wide_values() {
    golden!(
        "logic_ops",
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
    );
}

#[test]
fn a_signed_compare_and_an_arithmetic_shift() {
    golden!(
        "signed_ops",
        unit(
            "signed_ops",
            &[("r", 4)],
            &[("a", 4), ("b", 8), ("s", 3)],
            &[("lt", 1), ("sh", 8)],
            Vec::new(),
            vec![
                drive("r", n("a")),
                drive("lt", bin("<s", n("a"), n("b"))),
                drive("sh", bin(">>>", n("b"), n("s"))),
            ],
        )
    );
}

#[test]
fn shifts_by_a_number_and_by_a_value() {
    golden!(
        "shifts",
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
    );
}

#[test]
fn bits_slices_joins_and_extensions() {
    let b = Box::new;
    golden!(
        "bits",
        unit(
            "bits",
            &[("r", 8)],
            &[("x", 8), ("i", 3), ("f", 1)],
            &[
                ("b3", 1),
                ("bi", 1),
                ("fb0", 1),
                ("fb1", 1),
                ("sl", 4),
                ("cat", 9),
                ("sx", 12),
                ("zx", 12),
                ("zsame", 8),
            ],
            Vec::new(),
            vec![
                drive("r", n("x")),
                drive("b3", Expr::Index(b(n("x")), b(num(3)))),
                drive("bi", Expr::Index(b(n("x")), b(n("i")))),
                drive("fb0", Expr::Index(b(n("f")), b(num(0)))),
                drive("fb1", Expr::Index(b(n("f")), b(num(1)))),
                drive("sl", Expr::Slice(b(n("x")), 2, 4)),
                drive("cat", Expr::Cat(b(n("f")), b(n("x")))),
                drive("sx", Expr::Sext(b(n("x")), 12)),
                drive("zx", Expr::Zext(b(n("x")), 12)),
                drive("zsame", Expr::Zext(b(n("x")), 8)),
            ],
        )
    );
}

#[test]
fn a_choice_with_numbers() {
    let c = |a: Expr, b: Expr| {
        Expr::Cond(Box::new(n("c")), Box::new(a), Box::new(b))
    };
    golden!(
        "cond_num",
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
    );
}

#[test]
fn a_name_lean_keeps_is_quoted() {
    golden!(
        "keyword",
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
    );
}

#[test]
fn what_the_model_does_not_cover_is_refused_by_name() {
    let mut u = counter("x");
    u.fields.push(("words", Some(Kind::Mem), 8, 16));
    refuses(u, "a memory `words`");
    let mut u = counter("x");
    u.fields.push(("look", Some(Kind::Wire), 4, 0));
    refuses(u, "a field `look` that is not a register");
    let mut u = counter("x");
    u.procs.push(u.procs[0].clone());
    refuses(u, "not exactly one process");
    let mut u = counter("x");
    u.procs[0].falling = true;
    refuses(u, "a falling edge");
    let mut u = counter("x");
    u.async_regs.push("count");
    refuses(u, "a synchroniser");
    let mut u = counter("x");
    u.arrays.push(("count".into(), 2));
    refuses(u, "an array of registers");
    let mut u = counter("x");
    u.aliases.push(("value".into(), "val".into()));
    refuses(u, "another name");
    let mut u = counter("x");
    u.axi_ports.push("value");
    refuses(u, "another name");
    let mut u = counter("x");
    u.unregistered.push("link".into());
    refuses(u, "children");
    let mut u = counter("x");
    u.ports.push(("req".to_string(), Kind::Tx, 8, "clk"));
    refuses(u, "a channel or pad port `req`");
    let mut u = counter("x");
    u.ports.push(("slow".to_string(), Kind::In, 1, "clk2"));
    refuses(u, "a port `slow` on another clock");
    let mut u = counter("x");
    u.procs[0].body.push(Stmt::Guard(n("step")));
    refuses(u, "a guard");
    let mut u = counter("x");
    u.procs[0].body.push(Stmt::If(
        vec![(n("step"), vec![Stmt::Guard(n("step"))])],
        Vec::new(),
    ));
    refuses(u, "a guard");
    let mut u = counter("x");
    u.procs[0].body.push(Stmt::When(
        n("step"),
        vec![pair("value", n("count"))],
        Vec::new(),
    ));
    refuses(u, "an output `value` driven under a condition");
    let mut u = counter("x");
    u.procs[0].body.push(drive("value", n("step")));
    refuses(u, "an output `value` driven more than once");
}

#[test]
fn names_and_numbers_the_model_cannot_take_are_refused() {
    let mut u = counter("x");
    // `decide` is no word Verilog or VHDL keeps, so the netlist keeps
    // it as it is, and only the model refuses it.
    u.ports[0].0 = "decide".to_string();
    refuses(u, "a name `decide`");
    refuses(counter("9lives"), "the namespace");
    let mut u = counter("x");
    u.wires.push(("count".into(), n("step")));
    refuses(u, "the name `count` twice");
    let mut u = counter("x");
    u.ports.push(("wide".to_string(), Kind::Out, 36, "clk"));
    u.procs[0].body.push(drive(
        "wide",
        Expr::Cat(Box::new(num(5)), Box::new(n("count"))),
    ));
    refuses(u, "an unsized number in a concatenation");
    let mut u = counter("x");
    u.procs[0].body.push(drive("count", num(1 << 40)));
    refuses(u, "a 32-bit decimal");
    let mut u = counter("x");
    u.procs[0]
        .body
        .push(drive("count", bin("<", num(1), num(2))));
    refuses(u, "two unsized numbers");
}
