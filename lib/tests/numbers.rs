// SPDX-License-Identifier: Apache-2.0
//! A choice of plain numbers, `mux(c, 2, 3)`, has no width of its own, and
//! Verilog would give it 32 bits. Each number takes the width of the value
//! beside it. What is computed from such a choice is refused, since Rust does
//! it in a type that the lowering does not see (issue 2310). `//lib/numbers`
//! runs such netlists beside Rust.
use txhdl::comp::{mux, Clock, DefaultClock, In, Mem, Out, Reg, Unit};
use txhdl::netlist::{Expr, Lowered, Stmt, Target};
use txhdl::types::{Bit, U};
use txhdl::{check, lower, with, Trace};

#[derive(Trace, Default)]
pub struct Two {}
#[lower]
impl Unit for Two {
    async fn run(&mut self, (x, c): (In<U<2>>, In<Bit>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            q.set(c.get() ^ Bit::from(x.get() == 0u8));
        }
    }
}

/// What the Verilog of `Two` has for `q` when `e` drives it.
fn written(e: Expr) -> String {
    let mut l: Lowered = Two::lowered("two");
    l.procs[0].body = vec![Stmt::Drive(Target::Name("q".into()), e)];
    let v = l.checked().verilog();
    let line = v.lines().find_map(|l| l.trim().strip_prefix("assign q = "));
    let line = line.unwrap_or_else(|| panic!("no drive of q in {v}"));
    line.trim_end_matches(';').to_string()
}

fn bin(op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr::Bin(op, Box::new(a), Box::new(b))
}

fn choice(a: Expr, b: Expr) -> Expr {
    Expr::Cond(Box::new(Expr::name("c")), Box::new(a), Box::new(b))
}

/// What has to become of a form: the Verilog, or a refusal by its words.
type Way = Result<&'static str, &'static str>;

#[test]
fn each_form_goes_its_way() {
    const NONE: Way = Err("depends on the width of the numbers");
    const FOUR: Way =
        Err("needs 4 bits, and the integer beside it is one of 2");
    const INTEGER: Way = Err("Rust computes this on an integer");
    const NOT: Way = Err("for 8 bits `x & !U::<8>::from(1u8)`");
    let n = Expr::Num;
    let x = || Expr::name("x");
    let raw = || Expr::Raw(Box::new(x()));
    let not = |e| Expr::Not(Box::new(e));
    let two = || choice(n(2), n(3));
    let ten = || choice(n(10), n(3));
    let cast = |e| Expr::Cast(Box::new(e), 8);
    let cat = |a, b| Expr::Cat(Box::new(a), Box::new(b));
    let bit = |i| Expr::Index(Box::new(x()), Box::new(i));
    let above = |e| bin(">", e, n(2));
    let sum = |e| above(bin("+", x(), e));
    let all: Vec<(Expr, Way)> = vec![
        // Beside a value with a type.
        (sum(two()), Ok("((x + (c ? 2'b10 : 2'b11)) > 2'h2)")),
        (
            above(bin("-", two(), x())),
            Ok("(((c ? 2'b10 : 2'b11) - x) > 2'h2)"),
        ),
        (bin("==", two(), x()), Ok("((c ? 2'b10 : 2'b11) == x)")),
        (
            above(bin("+", choice(two(), x()), x())),
            Ok("(((c ? (c ? 2'b10 : 2'b11) : x) + x) > 2'h2)"),
        ),
        (
            sum(choice(n(2), two())),
            Ok("((x + (c ? 2'b10 : (c ? 2'b10 : 2'b11))) > 2'h2)"),
        ),
        (
            bin("<s", two(), x()),
            Ok("($signed((c ? 2'b10 : 2'b11)) < $signed(x))"),
        ),
        // Rust cuts a number that is too wide, `U::<2>::from(10u8)` is 2.
        (sum(ten()), Ok("((x + (c ? 2'b10 : 2'b11)) > 2'h2)")),
        // Beside an integer, which has all bits of a number, but under `&`.
        (
            above(bin("|", raw(), two())),
            Ok("((x | (c ? 2'b10 : 2'b11)) > 2'h2)"),
        ),
        (above(bin("|", raw(), ten())), FOUR),
        (bin("==", raw(), ten()), FOUR),
        (above(choice(raw(), ten())), FOUR),
        (
            above(bin("&", raw(), ten())),
            Ok("((x & (c ? 2'b10 : 2'b11)) > 2'h2)"),
        ),
        (above(bin("+", raw(), two())), INTEGER),
        // A cast takes the low bits of each number.
        (
            bin("==", raw(), cast(choice(n(259), n(1)))),
            Ok("(x == (c ? 2'b11 : 2'b01))"),
        ),
        // With no value beside it, each number has the bits it needs.
        (bin("==", two(), n(2)), Ok("((c ? 2'b10 : 2'b11) == 2'h2)")),
        (
            bin("<", two(), ten()),
            Ok("((c ? 4'b0010 : 4'b0011) < (c ? 4'b1010 : 4'b0011))"),
        ),
        (
            bin("==", two(), n(10)),
            Ok("((c ? 4'b0010 : 4'b0011) == 4'ha)"),
        ),
        (
            above(bin("<<", x(), two())),
            Ok("((x << (c ? 2'b10 : 2'b11)) > 2'h2)"),
        ),
        (two(), Ok("(c ? 2 : 3)")),
        (bin("<s", two(), n(3)), NONE),
        (cat(x(), two()), NONE),
        (Expr::Sext(Box::new(two()), 8), NONE),
        (Expr::Zext(Box::new(two()), 8), NONE),
        // What is computed from one is refused wherever it stands.
        (sum(bin("+", two(), n(1))), NONE),
        (sum(bin("-", two(), n(1))), NONE),
        (sum(bin("*", two(), two())), NONE),
        (sum(bin("/", n(3), choice(n(5), n(6)))), NONE),
        (sum(bin("%", n(3), choice(n(5), n(6)))), NONE),
        (
            sum(bin("&", bin(">>", choice(n(4), n(5)), n(1)), n(3))),
            NONE,
        ),
        (sum(bin("|", two(), n(1))), NONE),
        (sum(bin("<<", two(), n(1))), NONE),
        (sum(bin(">>", two(), n(1))), NONE),
        (sum(not(two())), NONE),
        (sum(not(n(1))), NOT),
        (above(bin("&", x(), not(n(1)))), NOT),
        (above(bin("&", raw(), not(n(1)))), NOT),
        (sum(cast(not(two()))), NONE),
        (above(bin("|", raw(), not(two()))), NONE),
        (bin("==", bin("+", two(), n(1)), n(0)), NONE),
        (not(choice(n(0), n(1))), NONE),
        (above(bin(">>", x(), not(two()))), NONE),
        (bit(not(two())), NONE),
        (cat(x(), not(two())), NONE),
    ];
    let mut wrong = Vec::new();
    for (e, way) in all {
        let form = format!("{e:?}");
        let run = std::panic::AssertUnwindSafe(|| written(e));
        let (is, got) = match std::panic::catch_unwind(run) {
            Ok(text) => (way == Ok(text.as_str()), text),
            Err(why) => {
                let why = why.downcast_ref::<String>().cloned();
                let why = why.unwrap_or_default();
                (way.is_err_and(|w| why.contains(w)), why)
            }
        };
        if !is {
            wrong.push(format!("WRONG: {form}\n  is {got}\n  not {way:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

const TWO: u8 = 2;

/// Choices of numbers as a unit has them, by a name, computed and in the
/// places other than beside a value.
#[derive(Trace, Default)]
pub struct Written {
    pub words: Mem<U<16>, 4>,
    pub kept: Reg<U<16>>,
}
#[lower]
impl Unit for Written {
    async fn run(
        &mut self,
        (x, y, c): (In<U<2>>, In<U<16>>, In<Bit>),
        (named, bound, plain, mask, either, clear, even, place, word): (
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<U<16>>,
            Out<Bit>,
            Out<Bit>,
            Out<U<16>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            named.set(Bit::from(x.get() + mux(c.get(), TWO, 3u8) > 2u8));
            let k = 2u8;
            bound.set(Bit::from(x.get() + mux(c.get(), k, 3u8) > 2u8));
            plain.set(Bit::from(x.get() + (1u8 + 2u8) > 2u8));
            mask.set(Bit::from((y.get().raw() & (1u128 << 3)) == 0));
            either.set(Bit::from((y.get() | (0x10u8 | 0x01u8)) > 20u8));
            // What the refusal of `y & !1u8` says to write.
            clear.set(y.get() & !U::<16>::from(1u8));
            even.set(Bit::from((y.get() & !U::<16>::from(2u8)).raw() == 0));
            place.set(y.get().bit(mux(c.get(), 4usize, 5usize)));
            word.set(self.words.read(mux(c.get(), 1u8, 2u8)));
            check!(mux(c.get(), 2u8, 3u8) > 1, "both are above one");
            with!(self <= {
                words.at(mux(c.get(), 1u8, 2u8)): y.get(),
                Bit::from(mux(c.get(), 6u8, 7u8) == 6) ? kept: y.get(),
            });
            if mux(c.get(), 8u8, 9u8) == 9 {
                self.kept.set(mux(c.get(), 10u8, 11u8));
            }
        }
    }
}

#[test]
fn a_choice_is_sized_as_a_unit_has_it() {
    let l = Written::lowered("written");
    let v = l.verilog();
    for want in [
        "assign named = ((x + (c ? 2'b10 : 2'b11)) > 2'h2);",
        "assign bound = ((x + (c ? 2'b10 : 2'b11)) > 2'h2);",
        "assign plain = ((x + 2'h3) > 2'h2);",
        "assign mask = ((y & 16'h8) == 16'h0);",
        "assign either = ((y | 16'h11) > 16'h14);",
        "assign clear = (y & (~16'b0000000000000001));",
        "(y & (~16'b0000000000000010))",
        "y[(c ? 3'b100 : 3'b101)]",
        "assign word = words[(c ? 2'b01 : 2'b10)];",
        "words[(c ? 2'b01 : 2'b10)] <= y;",
        "((c ? 2'b10 : 2'b11) > 2'h1)",
        "((c ? 3'b110 : 3'b111) == 3'h6)",
        "((c ? 4'b1000 : 4'b1001) == 4'h9)",
        "kept <= (c ? 10 : 11);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    let _ = l.vhdl();
}

/// The wire of a `let` of plain numbers has no width.
#[derive(Trace, Default)]
pub struct Named {}
#[lower]
impl Unit for Named {
    async fn run(&mut self, (x, c): (In<U<2>>, In<Bit>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let m = mux(c.get(), 2u8, 3u8);
            q.set(Bit::from(x.get() + m > 2u8));
        }
    }
}

#[test]
#[should_panic(expected = "wire `m` has no width: size its literals")]
fn a_let_of_a_choice_is_refused() {
    let _ = Named::lowered("named").verilog();
}

#[test]
#[should_panic(expected = "wire `m` has no width: size its literals")]
fn in_vhdl_too() {
    let _ = Named::lowered("named").vhdl();
}
