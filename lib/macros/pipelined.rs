// SPDX-License-Identifier: Apache-2.0
//! `#[pipelined(mul = 3)]` on an `async fn` that takes one input per call and
//! gives one result (issue 2252). The function stays, its operations those of
//! `txhdl::pipeline::ops`, and beside it is written the unit that takes a
//! call at every clock: `Mac` for `mac`, and `MacIn` for its arguments.
//!
//! `pipelined` is a working name: this takes the place of `#[pipeline]` when
//! it can do what `ex_lower` shows.
//!
//! For now a function has one operation and one wait, and what it takes and
//! gives is an expression of a few kinds of tokens, which [`expression`]
//! names. All else is refused, with a message at the token. So nothing comes
//! into the written unit that means something else there, or that does not
//! run in every call: the unit always waits for its operation, and a function
//! that waited on one way through and not on another would not.
use crate::{err, is_ident, split_commas, stmts_of, text_of};
use proc_macro::{Delimiter, Group, Span, TokenStream, TokenTree};

type Refused = (Span, String);

/// The names the written `run` has, beside those made of the operation's. An
/// operation cannot take one, and what is written of the function goes in
/// among them, so a constant or a function called so would be the unit's.
const TAKEN: &[&str] = &[
    "busy", "call", "comes", "filled", "free", "given", "has", "head", "held",
    "inp", "last", "none", "out", "result", "send", "tag", "take", "taken",
];

/// An operation of two values: its name, the type of its value, and the
/// method that is its hardware.
struct Op {
    name: &'static str,
    ty: &'static str,
    method: &'static str,
}
const OPS: &[Op] = &[Op {
    name: "mul",
    ty: "U<64>",
    method: "mul::<64>",
}];

/// The function, as far as it is read.
struct Func {
    vis: String,
    name: String,
    args: Vec<(String, String)>,
    ret: String,
    /// The one operation: the `let`'s name, which it is, its operands and the
    /// clocks it takes.
    value: String,
    op: &'static Op,
    operands: Vec<Vec<TokenTree>>,
    clocks: u64,
    /// What the function gives.
    tail: Vec<TokenTree>,
}

fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

fn refuse<T>(span: Span, msg: impl Into<String>) -> Result<T, Refused> {
    Err((span, msg.into()))
}

/// The clocks each operation takes: `mul = 3`.
fn clocks_of(attr: TokenStream) -> Result<Vec<(String, u64)>, Refused> {
    let g = Group::new(Delimiter::None, attr);
    let mut out: Vec<(String, u64)> = Vec::new();
    for e in split_commas(&g) {
        let (TokenTree::Ident(op), true, Some(TokenTree::Literal(n)), 3) =
            (&e[0], is_punct(e.get(1), '='), e.get(2), e.len())
        else {
            return refuse(
                e[0].span(),
                "`pipelined` takes how many clocks an operation has: \
                 `mul = 3`",
            );
        };
        let name = op.to_string();
        if !OPS.iter().any(|o| o.name == name) {
            return refuse(op.span(), no_operation(&name));
        }
        if out.iter().any(|(o, _)| *o == name) {
            return refuse(op.span(), format!("`{name}` is given twice"));
        }
        match n.to_string().parse() {
            Ok(k @ 1..=62) => out.push((name, k)),
            _ => {
                return refuse(
                    n.span(),
                    format!(
                        "an operation takes a whole number of clocks, one at \
                         least and 62 at most, not `{n}`"
                    ),
                )
            }
        }
    }
    Ok(out)
}

fn no_operation(name: &str) -> String {
    let all: Vec<String> =
        OPS.iter().map(|o| format!("`{}`", o.name)).collect();
    format!("`{name}` is no operation of a pipeline: {}", all.join(", "))
}

/// A name that the unit's names can be made of.
fn plain(id: &proc_macro::Ident) -> Result<String, Refused> {
    let n = id.to_string();
    let letter = n.trim_start_matches('_').chars().next();
    if n.is_ascii() && letter.is_some_and(|c| c.is_ascii_alphabetic()) {
        // A raw name has a `#`.
        if !n.contains('#') {
            return Ok(n);
        }
    }
    refuse(
        id.span(),
        "the unit takes its names from this one, so it is of ASCII letters, \
         digits and `_`, begins with a letter and is no keyword",
    )
}

/// `name: Type`.
fn argument(ts: &[TokenTree]) -> Result<(String, String), Refused> {
    match ts {
        [TokenTree::Ident(n), TokenTree::Punct(c), ty @ ..]
            if c.as_char() == ':' && !ty.is_empty() && n.to_string() != "_" =>
        {
            Ok((plain(n)?, text_of(ty)))
        }
        _ => refuse(
            ts[0].span(),
            "an argument of a pipeline is `name: Type`, a value that a \
             channel takes",
        ),
    }
}

fn read(attr: TokenStream, item: &TokenStream) -> Result<Func, Refused> {
    let clocks = clocks_of(attr)?;
    let toks: Vec<TokenTree> = item.clone().into_iter().collect();
    let here = Span::call_site();
    let only = "`pipelined` goes on an `async fn` of its own, with no type \
                parameters: `async fn mac(a: U<32>, b: U<32>) -> U<64>`";
    let Some(f) = toks.iter().position(|t| is_ident(t, "fn")) else {
        return refuse(here, only);
    };
    if f == 0 || !is_ident(&toks[f - 1], "async") {
        return refuse(toks[f].span(), only);
    }
    // `#[..]` and `pub(..)`, before `async`.
    let mut a = 0;
    while is_punct(toks.get(a), '#') {
        a += 2;
    }
    let vis = text_of(&toks[a..f - 1]);
    let (
        Some(TokenTree::Ident(name)),
        Some(TokenTree::Group(ps)),
        Some(TokenTree::Group(body)),
    ) = (toks.get(f + 1), toks.get(f + 2), toks.last())
    else {
        return refuse(toks[f].span(), only);
    };
    if ps.delimiter() != Delimiter::Parenthesis
        || body.delimiter() != Delimiter::Brace
        || toks.len() < f + 4
    {
        return refuse(ps.span(), only);
    }
    let fn_name = plain(name)?;
    let args = split_commas(ps)
        .iter()
        .map(|p| argument(p))
        .collect::<Result<Vec<_>, _>>()?;
    if args.is_empty() {
        return refuse(ps.span(), "a pipeline takes one argument at least");
    }
    let ret = &toks[f + 3..toks.len() - 1];
    if ret.iter().any(|t| is_ident(t, "where")) {
        return refuse(toks[f].span(), only);
    }
    if !is_punct(ret.first(), '-') || ret.len() < 3 {
        return refuse(name.span(), "a pipeline gives a value: `-> Type`");
    }
    // The body: the operation, and what the function gives.
    let bt: Vec<TokenTree> = body.stream().into_iter().collect();
    let ends = is_punct(bt.last(), ';');
    let mut parts = stmts_of(&bt);
    let tail = match parts.pop() {
        Some(t) if !ends && !is_ident(&t[0], "let") => t,
        _ => {
            return refuse(
                body.span(),
                "a pipeline ends with the value it gives, without a `;`",
            )
        }
    };
    let one = "a pipeline has one operation and one wait for now: \
               `let p = mul(a, b);`, and then what the function gives (issue \
               2252)";
    let [st] = parts.as_slice() else {
        let at = parts.get(1).map_or(body.span(), |s| s[0].span());
        return refuse(at, one);
    };
    type T = TokenTree;
    let [T::Ident(l), T::Ident(value), eq, T::Ident(op), T::Group(ops)] =
        st.as_slice()
    else {
        return refuse(st[0].span(), one);
    };
    if l.to_string() != "let"
        || !is_punct(Some(eq), '=')
        || ops.delimiter() != Delimiter::Parenthesis
    {
        return refuse(st[0].span(), one);
    }
    let (value_name, op_name) = (plain(value)?, op.to_string());
    let Some(op_is) = OPS.iter().find(|o| o.name == op_name) else {
        return refuse(op.span(), no_operation(&op_name));
    };
    if args.iter().any(|(a, _)| *a == value_name) {
        return refuse(
            value.span(),
            format!(
                "`{value_name}` is an argument too, and after this it would \
                 be the operation: give the operation another name"
            ),
        );
    }
    if TAKEN.contains(&value_name.as_str()) {
        return refuse(
            value.span(),
            format!(
                "the unit needs a name for this operation, and `{value_name}` \
                 is not free in it: choose another"
            ),
        );
    }
    let Some((_, n)) = clocks.iter().find(|(o, _)| *o == op_name) else {
        return refuse(
            op.span(),
            format!(
                "say how many clocks `{op_name}` takes: \
                 `#[pipelined({op_name} = 3)]`"
            ),
        );
    };
    let operands = split_commas(ops);
    if operands.len() != 2 {
        return refuse(ops.span(), format!("`{op_name}` takes two values"));
    }
    for o in &operands {
        expression(o, &args, &value_name, None)?;
    }
    let mut waits = Vec::new();
    expression(&tail, &args, &value_name, Some(&mut waits))?;
    if waits.is_empty() {
        return refuse(
            value.span(),
            format!(
                "`{value_name}` is never awaited, and an operation that \
                 nobody awaits is hardware for nothing"
            ),
        );
    }
    if let Some(again) = waits.get(1) {
        return refuse(
            *again,
            format!(
                "`{value_name}` is awaited more than once: give what it gave \
                 a use of its own"
            ),
        );
    }
    let f = Func {
        vis,
        name: fn_name,
        args,
        ret: text_of(&ret[2..]),
        value: value_name,
        op: op_is,
        operands,
        clocks: *n,
        tail,
    };
    // Each part of the unit has a name of its own.
    let parts = parts_of(&f);
    let twice = |(k, p): (usize, &String)| parts[..k].contains(p);
    if let Some((_, p)) = parts.iter().enumerate().find(|x| twice(*x)) {
        return refuse(
            value.span(),
            format!(
                "two parts of the unit would be called `{p}`, one for the \
                 operation and one for an argument it keeps: give one of \
                 them another name"
            ),
        );
    }
    Ok(f)
}

/// The names of the unit's registers and memories.
fn parts_of(f: &Func) -> Vec<String> {
    let v = &f.value;
    let mut out = vec![
        "tag".to_string(),
        "head".into(),
        "wait0_busy".into(),
        format!("wait0_has_{v}"),
        format!("wait0_{v}"),
    ];
    for k in 0..f.clocks {
        out.extend(["", "_v", "_tag"].map(|end| format!("{v}{k}{end}")));
    }
    out.extend(kept(f).iter().map(|(a, _)| format!("wait0_{a}")));
    out
}

/// The arguments that the result uses, in their order.
fn kept(f: &Func) -> Vec<&(String, String)> {
    let mut used = Vec::new();
    rewritten(&f.tail, f, &|a: &str| a.to_string(), &mut used);
    f.args.iter().filter(|(a, _)| used.contains(a)).collect()
}

/// Whether a path's `::` ends just before `ts[i]`, or begins at `ts[i]`.
fn path_at(ts: &[TokenTree], i: usize) -> bool {
    is_punct(ts.get(i), ':') && is_punct(ts.get(i + 1), ':')
}
fn after_path(ts: &[TokenTree], i: usize) -> bool {
    i > 1 && path_at(ts, i - 2)
}
/// Whether `ts[i]` is the name of a method or a field, `x.name`.
fn after_dot(ts: &[TokenTree], i: usize) -> bool {
    i > 0 && is_punct(ts.get(i - 1), '.')
}

/// The words of Rust, none of which stands in an expression here.
const WORDS: &[&str] = &[
    "as", "async", "break", "const", "continue", "crate", "dyn", "else",
    "enum", "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match",
    "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static",
    "struct", "super", "trait", "type", "union", "unsafe", "use", "where",
    "while", "yield",
];

/// Hold `ts` to what an expression may be here: arguments, numbers, paths,
/// calls and methods, parentheses, and the operators but `&&` and `||`, which
/// do not always come to their right side. What has a brace, a bracket, a
/// closure, a reference, a macro or a word of Rust in it is refused.
///
/// The value of the operation stands in it only as `value.await`, each of
/// which goes into `waits`; an operand has none, as it is there when the call
/// starts. A name that is neither is one of the file's, and not one that the
/// unit has as well.
fn expression(
    ts: &[TokenTree],
    args: &[(String, String)],
    value: &str,
    mut waits: Option<&mut Vec<Span>>,
) -> Result<(), Refused> {
    let not_here = |span: Span, what: &str| {
        refuse(
            span,
            format!(
                "for now what a pipeline takes and gives is an expression of \
                 arguments, numbers, paths, calls, methods and operators, \
                 with no `{what}` in it (issue 2252)"
            ),
        )
    };
    let mut i = 0;
    while i < ts.len() {
        // Where a value begins: no operand of an operator stands before.
        let begins = i == 0
            || matches!(&ts[i - 1], TokenTree::Punct(p) if p.as_char() != '>');
        match &ts[i] {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                expression(&inner, args, value, waits.as_deref_mut())?;
            }
            TokenTree::Group(g) => {
                let what = match g.delimiter() {
                    Delimiter::Brace => "{",
                    Delimiter::Bracket => "[",
                    _ => "$",
                };
                return not_here(g.span(), what);
            }
            TokenTree::Literal(_) => {}
            TokenTree::Punct(p) => {
                let c = p.as_char();
                let pair = is_punct(ts.get(i + 1), c)
                    && p.spacing() == proc_macro::Spacing::Joint;
                // Of `==`, `!=`, `<=` or `>=`, and not an assignment.
                let before = i.checked_sub(1).and_then(|k| ts.get(k));
                let compares = is_punct(ts.get(i + 1), '=')
                    || ['=', '!', '<', '>']
                        .iter()
                        .any(|c| is_punct(before, *c));
                match c {
                    ':' if pair => i += 1,
                    '&' | '|' if pair => {
                        return not_here(p.span(), &format!("{c}{c}"))
                    }
                    // A reference, a closure, a place behind a pointer.
                    '&' | '|' | '*' if begins => {
                        return not_here(p.span(), &c.to_string())
                    }
                    '!' if !begins && !is_punct(ts.get(i + 1), '=') => {
                        return not_here(p.span(), "!")
                    }
                    '=' if !compares => return not_here(p.span(), "="),
                    '.' if pair => return not_here(p.span(), ".."),
                    '+' | '-' | '*' | '/' | '%' | '^' | '&' | '|' | '!'
                    | '<' | '>' | '=' | '.' | ',' => {}
                    c => return not_here(p.span(), &c.to_string()),
                }
            }
            TokenTree::Ident(id) => {
                let name = id.to_string();
                if after_dot(ts, i) {
                    if name == "await" {
                        // `value.await`, and `value` by itself.
                        let own = i > 1
                            && is_ident(&ts[i - 2], value)
                            && !after_dot(ts, i - 2)
                            && !after_path(ts, i - 2);
                        let Some(waits) = waits.as_deref_mut() else {
                            return refuse(
                                id.span(),
                                "an operation starts when the call does, so \
                                 its operands wait for nothing for now \
                                 (issue 2252)",
                            );
                        };
                        if !own {
                            return refuse(
                                id.span(),
                                format!(
                                    "only the value of an operation of this \
                                     call is awaited, by its name: \
                                     `{value}.await`"
                                ),
                            );
                        }
                        waits.push(id.span());
                    }
                } else if WORDS.contains(&name.as_str())
                    || name.starts_with("r#")
                {
                    return not_here(id.span(), &name);
                } else if !after_path(ts, i) && !path_at(ts, i + 1) {
                    alone(id, ts, i, args, value, waits.is_some())?;
                }
            }
        }
        i += 1;
    }
    Ok(())
}

/// A name that stands by itself.
fn alone(
    id: &proc_macro::Ident,
    ts: &[TokenTree],
    i: usize,
    args: &[(String, String)],
    value: &str,
    result: bool,
) -> Result<(), Refused> {
    let name = id.to_string();
    if name == value {
        let next = is_punct(ts.get(i + 1), '.')
            && ts.get(i + 2).is_some_and(|t| is_ident(t, "await"));
        return match (result, next) {
            (true, true) => Ok(()),
            (true, false) => refuse(
                id.span(),
                format!(
                    "`{value}` is still to come here: `{value}.await` waits \
                     for it"
                ),
            ),
            (false, _) => refuse(
                id.span(),
                format!(
                    "`{value}` is this operation itself, so it is no operand \
                     of it"
                ),
            ),
        };
    }
    if args.iter().any(|(a, _)| *a == name) {
        return Ok(());
    }
    let stage = name
        .strip_prefix(value)
        .and_then(|n| n.split_once('_'))
        .is_some_and(|(n, end)| {
            n.parse::<u64>().is_ok() && ["v", "tag"].contains(&end)
        });
    if TAKEN.contains(&name.as_str()) || name == format!("has_{value}") || stage
    {
        return refuse(
            id.span(),
            format!(
                "the unit has a name `{name}` of its own, which this would \
                 mean: give what is meant another name"
            ),
        );
    }
    Ok(())
}

/// `ts` as text, each argument as `with` writes it, and `value.await` as the
/// name alone. The arguments that are there go into `used`.
fn rewritten(
    ts: &[TokenTree],
    f: &Func,
    with: &dyn Fn(&str) -> String,
    used: &mut Vec<String>,
) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < ts.len() {
        // Part of a path, or a method or a field.
        let after = after_dot(ts, i) || after_path(ts, i) || path_at(ts, i + 1);
        match &ts[i] {
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                let text = rewritten(&inner, f, with, used);
                out.push_str(&format!("({text}) "));
            }
            TokenTree::Ident(id) if !after && id.to_string() == f.value => {
                out.push_str(&format!("{} ", f.value));
                // The `.await` goes.
                if is_punct(ts.get(i + 1), '.') {
                    i += 2;
                }
            }
            TokenTree::Ident(id)
                if !after
                    && f.args.iter().any(|(n, _)| *n == id.to_string()) =>
            {
                let n = id.to_string();
                out.push_str(&format!("{} ", with(&n)));
                if !used.contains(&n) {
                    used.push(n);
                }
            }
            t => out.push_str(&text_of(std::slice::from_ref(t))),
        }
        i += 1;
    }
    out.trim_end().to_string()
}

/// `mac_two` as a type's name, `MacTwo`.
fn camel(name: &str) -> String {
    name.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| p[..1].to_ascii_uppercase() + &p[1..])
        .collect()
}

/// The unit, its arguments' struct and the module around them.
///
/// A call takes a line of the station at its one wait and keeps it until its
/// result leaves. The line's number is the call's hidden tag. An operation of
/// `n` clocks needs `n + 1` lines for a call at every clock: a call is on its
/// way for `n` clocks and leaves in the next.
fn unit(f: &Func) -> String {
    let (value, n) = (&f.value, f.clocks as usize);
    let lines = n + 1;
    // The bits that name the last line.
    let tb = (usize::BITS - n.leading_zeros()) as usize;
    let last = n;
    let unit = camel(&f.name);
    let single = f.args.len() == 1;
    let call_ty = if single {
        f.args[0].1.clone()
    } else {
        format!("{unit}In")
    };
    let of_call = |a: &str| {
        if single {
            "call".to_string()
        } else {
            format!("call.{a}")
        }
    };
    let mut at_call = Vec::new();
    let operands: Vec<String> = f
        .operands
        .iter()
        .map(|o| rewritten(o, f, &of_call, &mut at_call))
        .collect();
    let first = if f.operands[0].len() == 1 {
        operands[0].clone()
    } else {
        format!("({})", operands[0])
    };
    let of_line = |a: &str| format!("self.wait0_{a}.read(head)");
    let result = rewritten(&f.tail, f, &of_line, &mut Vec::new());
    let kept = kept(f);
    let (ret, op_ty, method) = (&f.ret, f.op.ty, f.op.method);
    let z = n - 1;

    let stages: String = (0..n)
        .map(|k| {
            format!(
                "pub {value}{k}_v: Reg<Bit>,\n\
                 pub {value}{k}_tag: Reg<U<{tb}>>,\n\
                 pub {value}{k}: Reg<{op_ty}>,\n"
            )
        })
        .collect();
    let cells: String = kept
        .iter()
        .map(|(a, ty)| format!("pub wait0_{a}: Mem<{ty}, {lines}>,\n"))
        .collect();
    let keeps: String = kept
        .iter()
        .map(|(a, _)| format!("wait0_{a}.at(tag): {},\n", of_call(a)))
        .collect();
    let moves: String = (1..n)
        .map(|k| {
            let j = k - 1;
            format!(
                "{value}{k}_v: self.{value}{j}_v.get(),\n\
                 {value}{k}_tag: self.{value}{j}_tag.get(),\n\
                 {value}{k}: self.{value}{j}.get(),\n"
            )
        })
        .collect();
    let arguments = if single {
        String::new()
    } else {
        let fields: String = f
            .args
            .iter()
            .map(|(a, ty)| format!("pub {a}: {ty},\n"))
            .collect();
        format!(
            "/// The arguments of a call of `{name}`, which its input channel\n\
             /// takes as one value.\n\
             #[derive(::txhdl::Transaction, ::txhdl::Value, Clone, Copy, \
             Default, Debug)]\n\
             pub struct {unit}In {{\n{fields}}}\n",
            name = f.name
        )
    };
    let exports = if single {
        unit.clone()
    } else {
        format!("{{{unit}, {unit}In}}")
    };
    format!(
        "/// What `#[pipelined]` wrote for `{name}` (issue 2252).\n\
         #[allow(dead_code, unused_imports, unused_variables)]\n\
         mod {name}_pipelined {{\n\
         /// By a glob, as the file's own names: where the file has another\n\
         /// thing of one of these names, rustc says that it is ambiguous,\n\
         /// and does not take one of the two in silence.\n\
         mod of_txhdl {{\n\
         pub use ::txhdl::comp::{{mux, Clock, DefaultClock, Mem, Reg, Rx, \
         Tx, Unit}};\n\
         pub use ::txhdl::types::{{Bit, U}};\n\
         }}\n\
         use of_txhdl::*;\n\
         use super::*;\n\
         use ::txhdl::with;\n\
         {arguments}\
         /// `{name}` as a unit, which takes a call at every clock and gives\n\
         /// the results in the order of the calls. The operation `{value}`\n\
         /// takes {n} clocks, and the station at the wait has {lines} lines.\n\
         ///\n\
         /// Whether a call is taken depends on registers alone, and not on\n\
         /// the output's room in the same clock.\n\
         #[derive(::txhdl::Trace, Default)]\n\
         pub struct {unit} {{\n\
         pub tag: Reg<U<{tb}>>,\n\
         pub head: Reg<U<{tb}>>,\n\
         {stages}\
         pub wait0_busy: Reg<U<{lines}>>,\n\
         pub wait0_has_{value}: Reg<U<{lines}>>,\n\
         {cells}\
         pub wait0_{value}: Mem<{op_ty}, {lines}>,\n\
         }}\n\
         #[::txhdl::lower]\n\
         impl Unit for {unit} {{\n\
         async fn run(&mut self, inp: Rx<{call_ty}>, out: Tx<{ret}>) {{\n\
         loop {{\n\
         DefaultClock::rising().await;\n\
         let (tag, head) = (self.tag.get(), self.head.get());\n\
         let busy = self.wait0_busy.get();\n\
         let has_{value} = self.wait0_has_{value}.get();\n\
         let last = U::<{tb}>::from({last}u8);\n\
         let none = U::<{lines}>::from(0u8);\n\
         let free = !busy.bit(tag.raw() as usize);\n\
         let call = inp.head();\n\
         let take = inp.peek().is_some() & free;\n\
         let _ = inp.recv_if(free);\n\
         let {value}{z}_v = self.{value}{z}_v.get();\n\
         let {value}{z}_tag = self.{value}{z}_tag.get();\n\
         let held = has_{value}.bit(head.raw() as usize);\n\
         let comes = {value}{z}_v & ({value}{z}_tag == head);\n\
         let send = (held | comes) & out.ready();\n\
         let {value} = mux(held, self.wait0_{value}.read(head), \
         self.{value}{z}.get());\n\
         let result = {result};\n\
         let taken = mux(take, U::<{lines}>::from(1u8) << (tag.raw() as \
         usize), none);\n\
         let filled = mux({value}{z}_v, U::<{lines}>::from(1u8) << \
         ({value}{z}_tag.raw() as usize), none);\n\
         let given = mux(send, U::<{lines}>::from(1u8) << (head.raw() as \
         usize), none);\n\
         with!(self <= {{\n\
         take ? {{\n\
         {keeps}\
         tag: mux(tag == last, U::<{tb}>::from(0u8), tag + 1)\n\
         }},\n\
         {value}0_v: take,\n\
         {value}0_tag: tag,\n\
         {value}0: {first}.{method}({second}),\n\
         {moves}\
         {value}{z}_v ? wait0_{value}.at({value}{z}_tag): \
         self.{value}{z}.get(),\n\
         wait0_busy: (busy | taken) & !given,\n\
         wait0_has_{value}: (has_{value} | filled) & !given,\n\
         send ? head: mux(head == last, U::<{tb}>::from(0u8), head + 1),\n\
         }});\n\
         if send.to_bool() {{ out.send(result); }}\n\
         }}\n}}\n}}\n}}\n\
         #[allow(unused_imports)]\n\
         {vis}use {name}_pipelined::{exports};\n",
        name = f.name,
        second = operands[1],
        vis = f.vis,
    )
}

/// The function with its operation from `txhdl::pipeline::ops`, at its clocks.
/// `drive` may be all that uses it, or the unit alone.
fn function(f: &Func, item: TokenStream) -> TokenStream {
    let mut toks: Vec<TokenTree> = item.into_iter().collect();
    let Some(TokenTree::Group(body)) = toks.pop() else {
        unreachable!("`read` has seen the body")
    };
    let mut bt = Vec::new();
    // The operation stands after the first `=`, that of the `let`, and
    // nothing after it is touched.
    let mut before = None;
    for t in body.stream() {
        match &t {
            TokenTree::Ident(id) if before == Some(true) => {
                let path = format!(
                    "::txhdl::pipeline::ops::{}::<{}>",
                    f.op.name, f.clocks
                );
                let path: TokenStream = path.parse().unwrap();
                bt.extend(path.into_iter().map(|mut p| {
                    p.set_span(id.span());
                    p
                }));
                before = Some(false);
                continue;
            }
            t if before.is_none() && is_punct(Some(t), '=') => {
                before = Some(true)
            }
            _ => {}
        }
        bt.push(t);
    }
    let mut g = Group::new(Delimiter::Brace, bt.into_iter().collect());
    g.set_span(body.span());
    toks.push(TokenTree::Group(g));
    let mut out: TokenStream = "#[allow(dead_code)]".parse().unwrap();
    out.extend(toks);
    out
}

/// The function and its unit, or the message.
pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    let f = match read(attr, &item) {
        Ok(f) => f,
        Err((span, msg)) => return err(span, &msg),
    };
    let text = unit(&f);
    if let Ok(dir) = std::env::var("TXHDL_MACRO_DUMP") {
        let _ = std::fs::write(format!("{dir}/pipelined_{}.rs", f.name), &text);
    }
    let mut out = function(&f, item);
    match text.parse::<TokenStream>() {
        Ok(ts) => out.extend(ts),
        Err(e) => {
            return err(
                Span::call_site(),
                &format!("`pipelined` wrote what does not parse: {e}"),
            )
        }
    }
    out
}
