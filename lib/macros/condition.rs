// SPDX-License-Identifier: Apache-2.0
//! `if` on a `Bit` in a body under `#[lower]` (issue 2212).
//!
//! Rust's `if` takes a `bool`. The attribute gives back the code it stands
//! on, and here the condition of each `if` in it is put in a call,
//! `if ::txhdl::types::holds(&(a & b)) { .. }`, which takes a `Bit`, a
//! `bool`, or a register, a wire or an input of a `Bit`. Only what Rust
//! compiles is changed: the netlist is read from the code as it was
//! written, where a condition may be a `Bit` already.
//!
//! A guard, `p if c => ..`, and a condition with a `let` or with braces in
//! it are left as they are, and so is what stands in the arguments of a
//! macro that is not known here, whose tokens need not be Rust.
use super::outside::word;
use super::{is_ident, ours, punct_at};
use proc_macro::{Delimiter, Group, Spacing, Span, TokenStream, TokenTree};

/// The macros of the runtime whose arguments are Rust as it is written.
const OURS: [&str; 7] =
    ["with", "when", "case", "select", "cat", "join", "parallel"];

/// The tokens of a function's body with each condition in its call.
pub(crate) fn wrapped(body: TokenStream) -> TokenStream {
    let ts: Vec<TokenTree> = body.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(ts.len());
    let mut k = 0;
    while k < ts.len() {
        if let Some(end) = kept(&ts, k) {
            out.extend_from_slice(&ts[k..end]);
            k = end;
            continue;
        }
        if let Some(b) = condition(&ts, k) {
            out.push(ts[k].clone());
            let cond = ts[k + 1..b].iter().cloned().collect();
            out.extend(call(wrapped(cond), ts[k + 1].span()));
            k = b;
            continue;
        }
        out.push(match &ts[k] {
            TokenTree::Group(g) => {
                let mut ng = Group::new(g.delimiter(), wrapped(g.stream()));
                ng.set_span(g.span());
                TokenTree::Group(ng)
            }
            t => t.clone(),
        });
        k += 1;
    }
    out.into_iter().collect()
}

/// Where the tokens at `ts[k]` that are left as they are end, if any are:
/// an attribute, a macro that is not ours or the rules of one, or a
/// constant, whose value cannot call a trait's function. A constant in a
/// type or in the length of an array is not told apart, and an `if` in it is
/// refused by the compiler.
pub(crate) fn kept(ts: &[TokenTree], k: usize) -> Option<usize> {
    let group = |at: usize| matches!(ts.get(at), Some(TokenTree::Group(_)));
    if punct_at(ts, k, '#') && group(k + 1) {
        return Some(k + 2);
    }
    let Some(TokenTree::Ident(id)) = ts.get(k) else {
        return None;
    };
    let name = id.to_string();
    // `name!(..)`, and not `a != b`, whose `!` is joined to the `=`, nor
    // `if !(a & b)`, where the name is a word of Rust's.
    let bang = matches!(ts.get(k + 1), Some(TokenTree::Punct(p))
        if p.as_char() == '!' && p.spacing() == Spacing::Alone)
        && !RUST.contains(&name.as_str());
    if bang && name == "macro_rules" && group(k + 3) {
        return Some(k + 4);
    }
    if bang && group(k + 2) && !OURS.contains(&name.as_str()) {
        return Some(k + 3);
    }
    // `*const T` is a type.
    let constant = name == "static"
        || name == "const" && !(k > 0 && punct_at(ts, k - 1, '*'));
    if !constant {
        return None;
    }
    if group(k + 1) {
        return Some(k + 2);
    }
    // `const fn`, with what may stand between the two, to its braces; and
    // `const X: T = ..`, to its `;`.
    let of_fn = ["fn", "unsafe", "async", "extern"]
        .iter()
        .any(|w| word(ts, k + 1, w));
    if of_fn {
        return (k..ts.len()).find(|&j| braces_at(ts, j)).map(|j| j + 1);
    }
    (k..ts.len()).find(|&j| punct_at(ts, j, ';'))
}

/// Words of Rust's that an expression may follow.
const RUST: [&str; 9] = [
    "if", "else", "while", "match", "return", "in", "break", "move", "yield",
];

/// Whether an expression may follow the name `t`, a word of Rust's.
pub(crate) fn is_word(t: &TokenTree) -> bool {
    matches!(t, TokenTree::Ident(id) if RUST.contains(&id.to_string().as_str()))
}

fn braces_at(ts: &[TokenTree], k: usize) -> bool {
    matches!(ts.get(k), Some(TokenTree::Group(g))
        if g.delimiter() == Delimiter::Brace)
}

/// The place of the braces behind the condition of an `if` at `ts[k]`, if
/// its condition is one to wrap.
fn condition(ts: &[TokenTree], k: usize) -> Option<usize> {
    if !word(ts, k, "if") {
        return None;
    }
    // Behind a pattern it is a guard: a name, a number, or brackets.
    let pattern = k > 0
        && match &ts[k - 1] {
            TokenTree::Ident(id) => !RUST.contains(&id.to_string().as_str()),
            TokenTree::Literal(_) => true,
            // The brackets of an attribute, `#[allow(..)] if a { .. }`, are
            // no pattern's.
            TokenTree::Group(g) => {
                let attribute = k > 1 && punct_at(ts, k - 2, '#');
                g.delimiter() != Delimiter::Brace && !attribute
            }
            TokenTree::Punct(_) => false,
        };
    let b = (k + 1..ts.len()).find(|&j| braces_at(ts, j))?;
    let cond = &ts[k + 1..b];
    // Behind the braces of a pattern, too, its arm's `=>` tells it.
    let arm = (0..cond.len())
        .any(|j| punct_at(cond, j, '=') && punct_at(cond, j + 1, '>'));
    let bound = cond.iter().any(|t| is_ident(t, "let"));
    // The first braces behind one of these words are its own and not those
    // of the `if`, wherever in the condition it stands: `if ok && unsafe {
    // .. }`. So are those behind an operator, `if !{ .. }`.
    let words = [
        "match", "if", "unsafe", "loop", "while", "for", "async", "const",
    ];
    let braced = cond.iter().any(|t| words.iter().any(|w| is_ident(t, w)))
        || matches!(cond.last(), None | Some(TokenTree::Punct(_)))
            && !punct_at(cond, cond.len().wrapping_sub(1), '?');
    (!(pattern || arm || bound || braced)).then_some(b)
}

/// `::txhdl::types::holds(&(cond))`, told at the condition: a value that is
/// none is refused there and not at the attribute.
fn call(cond: TokenStream, at: Span) -> Vec<TokenTree> {
    let span = Span::call_site().located_at(at);
    let placed = |text: &str| {
        let ts: TokenStream = text.parse().unwrap();
        ts.into_iter().map(move |mut t| {
            t.set_span(span);
            t
        })
    };
    let round = |ts: TokenStream| {
        let mut g = Group::new(Delimiter::Parenthesis, ts);
        g.set_span(span);
        TokenTree::Group(g)
    };
    // The `&` too: the compiler points at the whole argument.
    let mut arg: Vec<TokenTree> = placed("&").collect();
    arg.push(round(cond));
    let mut out: Vec<TokenTree> = placed("::txhdl::types::holds").collect();
    out.push(round(arg.into_iter().collect()));
    out
}

/// `#[lower]` on a function: its body, but a `const fn` keeps its `if`s, as
/// it cannot call a trait's function.
pub(crate) fn in_fn(item: TokenStream) -> TokenStream {
    let mut ts: Vec<TokenTree> = item.into_iter().collect();
    let at = ts.iter().position(|t| is_ident(t, "fn")).unwrap_or(0);
    let of_const = ts[..at].iter().any(|t| is_ident(t, "const"));
    if let Some(TokenTree::Group(g)) = ts.last().cloned() {
        if g.delimiter() == Delimiter::Brace {
            let mut body = g.stream();
            if !of_const {
                body = wrapped(body);
            }
            // The lowering that other files use reads the three names as
            // TxHDL's, also if the file has a lowered one (issue 2341).
            let mut ng = Group::new(g.delimiter(), ours::held(body, &[]));
            ng.set_span(g.span());
            ts.pop();
            ts.push(TokenTree::Group(ng));
        }
    }
    ts.into_iter().collect()
}
