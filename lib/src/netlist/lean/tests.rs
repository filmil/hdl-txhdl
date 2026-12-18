// SPDX-License-Identifier: Apache-2.0
//! The Lean model's tests: a small unit per construct it covers, held to
//! a model checked in under `lib/lean/`, and a unit per construct it
//! refuses, held to its message.
//!
//! The models under `lib/lean/` are the generator's own earlier output,
//! not checked by Lean. Each test also writes the model it printed into
//! Bazel's undeclared outputs, so a changed model can be read there.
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
            &[("a", 4), ("c", 4), ("b", 8), ("s", 3)],
            &[("lt", 1), ("sh", 8)],
            Vec::new(),
            vec![
                drive("r", n("a")),
                drive("lt", bin("<s", n("a"), n("c"))),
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
fn a_bitwise_not() {
    golden!(
        "not_bitwise",
        unit(
            "not_bitwise",
            &[("r", 4)],
            &[("a", 4)],
            &[("q", 4)],
            Vec::new(),
            vec![drive("r", n("a")), drive("q", Expr::Not(Box::new(n("a"))))],
        )
    );
}

#[test]
fn a_product_a_quotient_and_a_remainder() {
    golden!(
        "mul_div_mod",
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
    );
}

#[test]
fn and_or_and_exclusive_or() {
    golden!(
        "bitwise_ops",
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
    );
}

#[test]
fn less_than_and_at_least() {
    golden!(
        "compares",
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
    );
}

#[test]
fn a_shift_in_a_wider_context() {
    golden!(
        "shift_wide",
        unit(
            "shift_wide",
            &[("r", 16)],
            &[("x", 8)],
            &[("q", 16)],
            Vec::new(),
            vec![drive("r", bin("<<", n("x"), num(2))), drive("q", n("r"))],
        )
    );
}

#[test]
fn wires_given_out_of_order() {
    golden!(
        "wires_out_of_order",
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
    );
}

#[test]
fn registers_that_start_at_other_values() {
    let mut u = counter("reset_values");
    u.fields.push(("flag", Some(Kind::Reg), 1, 0));
    u.init_regs = vec![
        ("count".to_string(), "0101".to_string()),
        ("flag".to_string(), "1".to_string()),
    ];
    u.procs[0]
        .body
        .push(drive("flag", Expr::Not(Box::new(n("flag")))));
    golden!("reset_values", u);
}

#[test]
fn a_bit_of_a_computed_one_bit_value() {
    let b = Box::new;
    golden!(
        "index_compound",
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
    );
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

/// The counter with `f` applied to it.
fn with(f: impl FnOnce(&mut Lowered)) -> Lowered {
    let mut u = counter("x");
    f(&mut u);
    u
}

fn push(u: &mut Lowered, s: Stmt) {
    u.procs[0].body.push(s);
}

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
        u.instances.push(super::super::Instance {
            name: "c".into(),
            unit: counter("c"),
            conns: Vec::new(),
        })
    })
);
refused!(
    a_net,
    "children",
    with(|u| { u.nets.push(("link".into(), Kind::Out, 1, "clk")) })
);
refused!(
    an_unregistered_channel,
    "children",
    with(|u| { u.unregistered.push("link".into()) })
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
    with(|u| { u.procs.push(u.procs[0].clone()) })
);
refused!(
    a_falling_edge,
    "a falling edge",
    with(|u| u.procs[0].falling = true)
);
refused!(
    a_memory,
    "a memory `words`",
    with(|u| { u.fields.push(("words", Some(Kind::Mem), 8, 16)) })
);
refused!(
    a_field_not_a_register,
    "a field `look`",
    with(|u| { u.fields.push(("look", Some(Kind::Wire), 4, 0)) })
);
refused!(
    a_synchroniser,
    "a synchroniser",
    with(|u| u.async_regs.push("count"))
);
refused!(
    an_array,
    "an array of registers",
    with(|u| { u.arrays.push(("count".into(), 2)) })
);
refused!(
    an_alias,
    "another name",
    with(|u| { u.aliases.push(("value".into(), "val".into())) })
);
refused!(
    an_axi_port,
    "another name",
    with(|u| u.axi_ports.push("value"))
);
refused!(
    a_channel_port,
    "a channel or pad port `req`",
    with(|u| { u.ports.push(("req".to_string(), Kind::Tx, 8, "clk")) })
);
refused!(
    a_port_on_another_clock,
    "on another clock",
    with(|u| { u.ports.push(("slow".to_string(), Kind::In, 1, "clk2")) })
);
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
    "driven under a condition",
    with(|u| {
        push(
            u,
            Stmt::When(n("step"), vec![pair("value", n("count"))], Vec::new()),
        )
    })
);
refused!(
    an_output_driven_twice,
    "driven more than once",
    with(|u| { push(u, drive("value", n("step"))) })
);
refused!(
    an_output_never_driven,
    "never driven",
    with(|u| { u.ports.push(("idle".to_string(), Kind::Out, 1, "clk")) })
);
refused!(
    an_if_with_no_condition,
    "an if with no condition",
    with(|u| { push(u, Stmt::If(Vec::new(), vec![drive("count", num(0))])) })
);
refused!(
    a_memory_write,
    "",
    with(|u| {
        push(u, Stmt::Drive(Target::Word("m".into(), num(0)), num(1)))
    })
);
refused!(
    a_cast,
    "a cast",
    with(|u| { push(u, drive("count", Expr::Cast(Box::new(n("count")), 4))) })
);
refused!(
    a_signed_product,
    "a signed product",
    with(|u| {
        u.fields.push(("p", Some(Kind::Reg), 8, 0));
        let s = Expr::Sext(Box::new(n("count")), 8);
        push(u, drive("p", bin("*", s.clone(), s)))
    })
);
refused!(
    a_slice_of_a_computed_value,
    "a computed value",
    with(|u| {
        let sum = bin("+", n("count"), num(1));
        push(u, drive("count", Expr::Slice(Box::new(sum), 0, 4)))
    })
);
refused!(
    an_extension_of_a_computed_value,
    "a computed value",
    with(|u| {
        u.fields.push(("w", Some(Kind::Reg), 8, 0));
        let sum = bin("+", n("count"), num(1));
        push(u, drive("w", Expr::Sext(Box::new(sum), 8)))
    })
);
refused!(
    a_wide_bit_of_a_computed_value,
    "a bit of a computed value",
    with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        let sum = bin("+", n("count"), num(1));
        push(u, drive("b", Expr::Index(Box::new(sum), Box::new(num(2)))))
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
    a_signed_compare_inside_an_or,
    "a signed operator",
    with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        let lt = bin("<s", n("count"), n("count"));
        push(u, drive("b", bin("||", lt, n("step"))))
    })
);
refused!(
    a_signed_compare_of_two_widths,
    "between two widths",
    with(|u| {
        u.fields.push(("b", Some(Kind::Reg), 1, 0));
        push(u, drive("b", bin("<s", n("count"), n("step"))))
    })
);
refused!(
    an_arithmetic_shift_widened,
    "assigned to another width",
    with(|u| {
        u.fields.push(("w", Some(Kind::Reg), 8, 0));
        push(u, drive("w", bin(">>>", n("count"), n("step"))))
    })
);
refused!(
    an_arithmetic_shift_by_a_number,
    "beside a number",
    with(|u| { push(u, drive("count", bin(">>>", n("count"), num(1)))) })
);
refused!(
    a_number_in_a_join,
    "an unsized number",
    with(|u| {
        u.ports.push(("wide".to_string(), Kind::Out, 36, "clk"));
        push(
            u,
            drive("wide", Expr::Cat(Box::new(num(5)), Box::new(n("count")))),
        )
    })
);
refused!(
    a_number_deep_in_a_join,
    "an unsized number",
    with(|u| {
        u.ports.push(("wide".to_string(), Kind::Out, 8, "clk"));
        let sum = bin("+", n("count"), num(1));
        push(
            u,
            drive("wide", Expr::Cat(Box::new(sum), Box::new(n("count")))),
        )
    })
);
refused!(
    a_reset_wider_than_a_bit,
    "not a one-bit input",
    with(|u| { u.ports.push(("rst".to_string(), Kind::In, 2, "clk")) })
);
refused!(
    a_reset_as_an_output,
    "not a one-bit input",
    with(|u| {
        u.ports.push(("rst".to_string(), Kind::Out, 1, "clk"));
        push(u, drive("rst", num(0)))
    })
);
refused!(
    a_register_named_rst,
    "named `rst`",
    with(|u| { u.fields.push(("rst", Some(Kind::Reg), 1, 0)) })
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
    a_namespace_lean_cannot_take,
    "the namespace",
    counter("9lives")
);
refused!(
    a_name_bound_twice,
    "the name `count` twice",
    with(|u| { u.wires.push(("count".into(), n("step"))) })
);
refused!(
    a_number_beyond_32_bits,
    "a 32-bit decimal",
    with(|u| { push(u, drive("count", num(1 << 40))) })
);
refused!(
    an_operator_between_two_numbers,
    "two unsized numbers",
    with(|u| { push(u, drive("count", bin("<", num(1), num(2)))) })
);
