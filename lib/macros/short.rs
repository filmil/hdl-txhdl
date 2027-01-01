// SPDX-License-Identifier: Apache-2.0
//! Numbers that take the width of the value they meet: the 1 of `x & !1`, and
//! the 2 and the 3 of `x + (mux(c, 2, 3) + 1)` (issue 2392). To Rust each is
//! an `i32`, and what is computed from it is one before it meets the value.
//! In a unit they are of a type of ours, which computes with the exact number
//! and leaves the cut to the value's type, as the netlist does.
//!
//! So that the netlist and Rust take the same literals for such numbers, they
//! are marked once, by a suffix, before the lowering reads the code:
//! [`marked`]. In what Rust compiles, [`typed`] turns each into a value of
//! that type. What is left marked then was read by neither, and [`bare`]
//! takes the suffix off again.
use crate::condition::kept;
use crate::{is_ident, lit_value, punct_at};
use proc_macro::{
    Delimiter, Group, Ident, Literal, Spacing, Span, TokenStream, TokenTree,
};

/// The suffix of a marked literal, which no literal of Rust's has.
pub(crate) const SUFFIX: &str = "_nlwidth";

/// The number of a marked literal, as it was written.
pub(crate) fn number(l: &Literal) -> Option<String> {
    l.to_string().strip_suffix(SUFFIX).map(str::to_string)
}

/// The name of a marked constant, as it was written.
pub(crate) fn constant(id: &Ident) -> Option<String> {
    id.to_string().strip_suffix(SUFFIX).map(str::to_string)
}

/// `ts` with the numbers marked that take their width from a value.
pub(crate) fn marked(ts: TokenStream) -> TokenStream {
    let toks: Vec<TokenTree> = ts.clone().into_iter().collect();
    let choices = !own_mux(&toks);
    let out = mark(&toks, At::Elsewhere, choices).into_iter().collect();
    if has_mark(&out) {
        out
    } else {
        ts
    }
}

/// Whether a literal in `ts` is marked. Tokens without one are left as they
/// are: put together again they are the same code, but `stringify!` writes
/// `r[j - 1]` as `r [j - 1]`.
fn has_mark(ts: &TokenStream) -> bool {
    ts.clone().into_iter().any(|t| match t {
        TokenTree::Group(g) => has_mark(&g.stream()),
        TokenTree::Literal(l) => l.to_string().contains(SUFFIX),
        TokenTree::Ident(id) => constant(&id).is_some(),
        _ => false,
    })
}

/// Whether a closure in `ts` is called `mux`. What it takes is its own
/// matter, so no call of a `mux` is marked beside one.
fn own_mux(ts: &[TokenTree]) -> bool {
    (0..ts.len()).any(|k| match &ts[k] {
        TokenTree::Group(g) => {
            own_mux(&g.stream().into_iter().collect::<Vec<_>>())
        }
        t => is_ident(t, "let") && ts.get(k + 1).is_some_and(is_mux),
    })
}

fn is_mux(t: &TokenTree) -> bool {
    is_ident(t, "mux")
}

/// Where the tokens stand that are marked.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// In parentheses with an operator beside them.
    Beside,
    /// In the braces of `with!(self <= { all: !0 })`.
    Driven,
    Elsewhere,
}

/// `choices` says that a `mux` is TxHDL's.
fn mark(ts: &[TokenTree], at: At, choices: bool) -> Vec<TokenTree> {
    let mut out: Vec<TokenTree> = Vec::with_capacity(ts.len());
    let mut k = 0;
    while k < ts.len() {
        // As in [`crate::ours`]: what the lowering does not read.
        if let Some(end) = kept(ts, k).filter(|_| !crate::ours::checks(ts, k)) {
            out.extend(ts[k..end].iter().cloned());
            k = end;
            continue;
        }
        // What is computed from literals alone is exact in an `i32` too.
        let own = matches!(&ts[k], TokenTree::Punct(_) | TokenTree::Ident(_));
        let number = own.then(|| number_at(ts, k, is_bare, choices)).flatten();
        if let Some(end) = number.filter(|&end| meets(ts, k, end, at)) {
            out.extend(suffixed(&ts[k..end]));
            k = end;
            continue;
        }
        match &ts[k] {
            // `U::<8>::from(!1)` is worked out by Rust.
            TokenTree::Ident(_) if from_of_u(ts, k) => {
                out.push(ts[k].clone());
                if let Some(TokenTree::Group(g)) = ts.get(k + 1) {
                    let of: Vec<TokenTree> = g.stream().into_iter().collect();
                    out.push(if numbers(&of, is_bare, choices) {
                        ts[k + 1].clone()
                    } else {
                        inside(g, At::Elsewhere, choices)
                    });
                    k += 1;
                }
            }
            TokenTree::Group(g) => {
                let of_call = k > 0
                    && !matches!(&ts[k - 1], TokenTree::Punct(p)
                        if p.as_char() != '>' || p.spacing() == Spacing::Joint)
                    && !crate::condition::is_word(&ts[k - 1]);
                let driven = g.delimiter() == Delimiter::Brace
                    && k > 1
                    && punct_at(ts, k - 2, '<')
                    && punct_at(ts, k - 1, '=');
                let near = g.delimiter() == Delimiter::Parenthesis
                    && !of_call
                    && meets(ts, k, k + 1, at);
                out.push(match (driven, near) {
                    (true, _) => inside(g, At::Driven, choices),
                    (_, true) => inside(g, At::Beside, choices),
                    _ => inside(g, At::Elsewhere, choices),
                });
            }
            t => out.push(t.clone()),
        }
        k += 1;
    }
    joined(out, choices)
}

/// Whether `ts[from..to]` meets a value, by an operator beside it or beside
/// the parentheses that hold nothing else, or as what a register takes.
fn meets(ts: &[TokenTree], from: usize, to: usize, at: At) -> bool {
    let whole = match at {
        At::Beside => from == 0 && to == ts.len(),
        At::Driven => {
            from > 1
                && negates(ts, from)
                && punct_at(ts, from - 1, ':')
                && !punct_at(ts, from - 2, ':')
                && (to == ts.len() || punct_at(ts, to, ','))
        }
        At::Elsewhere => false,
    };
    !leaves_it(ts, to) && (whole || operator(ts, from, to))
}

/// Where the operand at `ts[k]` ends, if it is computed from numbers alone,
/// each of them one of `of`: a literal, a `!`, a choice, or parentheses.
fn number_at(
    ts: &[TokenTree],
    k: usize,
    of: fn(&TokenTree) -> bool,
    choices: bool,
) -> Option<usize> {
    match ts.get(k)? {
        TokenTree::Punct(_) if negates(ts, k) => {
            number_at(ts, k + 1, of, choices)
        }
        TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            numbers(&inner, of, choices).then_some(k + 1)
        }
        m if is_mux(m) && choices && crate::ours::called(ts, k) => {
            let arms = arms(&ts[k + 1])?;
            let all = arms.iter().all(|a| numbers(a, of, choices));
            all.then_some(k + 2)
        }
        t => of(t).then_some(k + 1),
    }
}

/// Whether all of `ts` is computed from such numbers, by operators whose low
/// bits come from low bits alone.
fn numbers(
    ts: &[TokenTree],
    of: fn(&TokenTree) -> bool,
    choices: bool,
) -> bool {
    let mut k = 0;
    loop {
        let Some(end) = number_at(ts, k, of, choices) else {
            return false;
        };
        if end == ts.len() {
            return true;
        }
        let Some(n) = operator_at(ts, end) else {
            return false;
        };
        k = end + n;
        // The amount of a `<<` is an integer of any type.
        if n == 2 && matches!(ts.get(k), Some(TokenTree::Literal(_))) {
            k += 1;
            if k == ts.len() {
                return true;
            }
            let Some(n) = operator_at(ts, k) else {
                return false;
            };
            k += n;
        }
    }
}

/// How long the operator at `ts[k]` is, if it is one of those.
fn operator_at(ts: &[TokenTree], k: usize) -> Option<usize> {
    let TokenTree::Punct(p) = ts.get(k)? else {
        return None;
    };
    let joint = p.spacing() == Spacing::Joint;
    match p.as_char() {
        // Not `&&`, `+=` or `->`. A `!` may follow without a space.
        '+' | '-' | '*' | '&' | '|' | '^' => {
            let longer = matches!(ts.get(k + 1), Some(TokenTree::Punct(n))
                if n.as_char() != '!');
            (!joint || !longer).then_some(1)
        }
        '<' => {
            let second = matches!(ts.get(k + 1), Some(TokenTree::Punct(n))
                if n.as_char() == '<' && !punct_at(ts, k + 2, '='));
            (joint && second).then_some(2)
        }
        _ => None,
    }
}

/// `ts`, in which some numbers are marked, with the literals beside those
/// marked too: the 1 of `1 + mux(c, 2, 3)` is an `i32` to Rust otherwise. An
/// amount, behind a `<<`, stays an integer. So is a constant beside them, the
/// `K` of `mux(c, 2, 3) + K`: it is its number, whatever type it has.
fn joined(mut ts: Vec<TokenTree>, choices: bool) -> Vec<TokenTree> {
    // Not the arguments of a call, nor the 0 of `pair.0`.
    let plain = |ts: &[TokenTree], k: usize| {
        let of_other = k > 0
            && (matches!(&ts[k - 1], TokenTree::Ident(_))
                || punct_at(ts, k - 1, '.')
                || !is_bare(&ts[k]) && punct_at(ts, k - 1, '>'));
        let number =
            matches!(&ts[k], TokenTree::Group(_) | TokenTree::Literal(_))
                && number_at(ts, k, is_bare, choices).is_some();
        (number || constant_at(ts, k)) && !of_other
    };
    let marked =
        |ts: &[TokenTree], k: usize| number_at(ts, k, is_marked, choices);
    loop {
        let found = (0..ts.len()).find(|&k| {
            if !plain(&ts, k) || leaves_it(&ts, k + 1) {
                return false;
            }
            let behind = operator_at(&ts, k + 1)
                .is_some_and(|n| n == 1 && marked(&ts, k + 2).is_some());
            // What is marked has a few tokens, `!mux(..) << 3`.
            let before = k > 1
                && operator_at(&ts, k - 1) == Some(1)
                && (k.saturating_sub(8)..k - 1)
                    .any(|j| numbers(&ts[j..k - 1], is_marked, choices));
            behind || before
        });
        let Some(k) = found else {
            return ts;
        };
        let new = match &ts[k] {
            TokenTree::Ident(id) => {
                let name = format!("{id}{SUFFIX}");
                vec![TokenTree::Ident(Ident::new(&name, id.span()))]
            }
            _ => suffixed(&ts[k..k + 1]),
        };
        ts.splice(k..k + 1, new);
    }
}

/// Whether a constant's name stands alone at `ts[k]`: no part of a path, no
/// call, and not behind a `!`, which Rust works out in the constant's type.
fn constant_at(ts: &[TokenTree], k: usize) -> bool {
    let TokenTree::Ident(id) = &ts[k] else {
        return false;
    };
    let name = id.to_string();
    let upper = name.starts_with(|c: char| c.is_ascii_uppercase())
        && !name.contains(|c: char| c.is_ascii_lowercase());
    let part = k > 0 && (punct_at(ts, k - 1, ':') || punct_at(ts, k - 1, '!'));
    let goes_on = punct_at(ts, k + 1, ':')
        || punct_at(ts, k + 1, '!')
        || matches!(ts.get(k + 1), Some(TokenTree::Group(_)));
    upper && !part && !goes_on
}

/// Whether `U::from` or `U::<8>::from` ends at `ts[k]`.
fn from_of_u(ts: &[TokenTree], k: usize) -> bool {
    is_ident(&ts[k], "from")
        && k > 2
        && punct_at(ts, k - 1, ':')
        && punct_at(ts, k - 2, ':')
        && (is_ident(&ts[k - 3], "U") || punct_at(ts, k - 3, '>'))
}

/// `g` with what is in it marked.
fn inside(g: &Group, at: At, choices: bool) -> TokenTree {
    let ts: Vec<TokenTree> = g.stream().into_iter().collect();
    let out = mark(&ts, at, choices).into_iter().collect();
    if has_mark(&out) {
        regrouped(g, out)
    } else {
        TokenTree::Group(g.clone())
    }
}

fn regrouped(g: &Group, inner: TokenStream) -> TokenTree {
    let mut ng = Group::new(g.delimiter(), inner);
    ng.set_span(g.span());
    TokenTree::Group(ng)
}

/// Whether the `!` of an expression stands at `ts[k]`, and not that of
/// `a != b` or of a macro's call.
fn negates(ts: &[TokenTree], k: usize) -> bool {
    let bang = matches!(&ts[k], TokenTree::Punct(p) if p.as_char() == '!');
    let unequal = punct_at(ts, k + 1, '=');
    let of_macro = k > 0
        && matches!(&ts[k - 1], TokenTree::Ident(_))
        && !crate::condition::is_word(&ts[k - 1]);
    bang && !unequal && !of_macro
}

/// Whether what ends before `ts[k]` is given a type of Rust's there, by an
/// `as`, or a method of one.
fn leaves_it(ts: &[TokenTree], k: usize) -> bool {
    ts.get(k).is_some_and(|t| is_ident(t, "as")) || punct_at(ts, k, '.')
}

/// Whether an operator whose low bits come from low bits alone stands on
/// either side of `ts[from..to]`, with a value on its other side: in `-x` and
/// `&x` there is none, nor before what a closure gives, `|x| !x`. Behind a
/// `<<` stands an amount, which is an integer.
fn operator(ts: &[TokenTree], from: usize, to: usize) -> bool {
    if operator_at(ts, to).is_some() {
        return true;
    }
    if from < 2 || operator_at(ts, from - 1) != Some(1) {
        return false;
    }
    let value = !matches!(&ts[from - 2], TokenTree::Punct(_))
        && !crate::condition::is_word(&ts[from - 2]);
    let closure = punct_at(ts, from - 1, '|') && closes(ts, from - 1);
    value && !closure
}

/// Whether the `|` at `ts[k]` ends the parameters of a closure: the one before
/// it has no value on its left.
fn closes(ts: &[TokenTree], k: usize) -> bool {
    let open = (0..k).rev().find(|&j| punct_at(ts, j, '|'));
    open.is_some_and(|j| {
        j == 0
            || matches!(&ts[j - 1], TokenTree::Punct(_))
            || crate::condition::is_word(&ts[j - 1])
    })
}

/// The arms of the choice whose arguments are `t`.
fn arms(t: &TokenTree) -> Option<[Vec<TokenTree>; 2]> {
    let TokenTree::Group(g) = t else {
        return None;
    };
    let mut parts = crate::split_commas(g);
    if parts.len() != 3 {
        return None;
    }
    let b = parts.pop()?;
    Some([parts.pop()?, b])
}

/// Whether `t` is a whole number without a suffix.
fn is_bare(t: &TokenTree) -> bool {
    let TokenTree::Literal(l) = t else {
        return false;
    };
    let text = l.to_string();
    // The last digit of a hexadecimal number may be a letter.
    let hex = text.starts_with("0x");
    let ends = |c: char| c == '_' || c.is_digit(if hex { 16 } else { 10 });
    let digits = text.trim_start_matches("0x").trim_start_matches("0b");
    let digits = digits.trim_start_matches("0o");
    lit_value(&text).is_some() && digits.chars().all(ends)
}

fn is_marked(t: &TokenTree) -> bool {
    match t {
        TokenTree::Literal(l) => number(l).is_some(),
        TokenTree::Ident(id) => constant(id).is_some(),
        _ => false,
    }
}

/// The numbers `ts` with each literal marked, but for the condition of a
/// choice, which is no number.
fn suffixed(ts: &[TokenTree]) -> Vec<TokenTree> {
    let mut out: Vec<TokenTree> = Vec::with_capacity(ts.len());
    for (k, t) in ts.iter().enumerate() {
        out.push(match t {
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                // Not a comma of the condition's, `x.slice::<4, 2>() == 1`.
                let types = crate::turbofish(&inner);
                let comma = |&j: &usize| punct_at(&inner, j, ',') && !types[j];
                let of_mux = k > 0 && is_mux(&ts[k - 1]);
                let from = (0..inner.len()).find(comma).filter(|_| of_mux);
                let from = from.unwrap_or(0);
                let mut new = mark(&inner[..from], At::Elsewhere, true);
                new.extend(suffixed(&inner[from..]));
                regrouped(g, new.into_iter().collect())
            }
            TokenTree::Literal(l) if is_bare(t) => {
                relit(l, &format!("{l}{SUFFIX}"))
            }
            t => t.clone(),
        });
    }
    out
}

fn relit(l: &Literal, text: &str) -> TokenTree {
    let mut new: Literal = text.parse().expect("a literal");
    new.set_span(l.span());
    TokenTree::Literal(new)
}

/// The value that a marked literal is in what Rust compiles.
pub(crate) fn typed(l: &Literal, n: &str) -> TokenStream {
    value("::txhdl::types::NumberWithoutWidth", relit(l, n))
}

/// The value that a marked constant is there.
pub(crate) fn typed_constant(id: &Ident, n: &str) -> TokenStream {
    let of = TokenTree::Ident(Ident::new(n, id.span()));
    value("::txhdl::types::NumberWithoutWidth::from", of)
}

fn value(path: &str, of: TokenTree) -> TokenStream {
    let at = Span::call_site().located_at(of.span());
    let path: TokenStream = path.parse().expect("a path");
    let of = TokenStream::from(of);
    let of = TokenTree::Group(Group::new(Delimiter::Parenthesis, of));
    path.into_iter()
        .chain([of])
        .map(|mut t| {
            t.set_span(at);
            t
        })
        .collect()
}

/// `ts` without any suffix of ours, also in the texts of errors.
pub(crate) fn bare(ts: TokenStream) -> TokenStream {
    if !has_mark(&ts) {
        return ts;
    }
    ts.into_iter()
        .map(|t| match &t {
            TokenTree::Group(g) if has_mark(&g.stream()) => {
                regrouped(g, bare(g.stream()))
            }
            TokenTree::Literal(l) if l.to_string().contains(SUFFIX) => {
                relit(l, &l.to_string().replace(SUFFIX, ""))
            }
            TokenTree::Ident(id) => match constant(id) {
                Some(n) => TokenTree::Ident(Ident::new(&n, id.span())),
                None => t,
            },
            _ => t,
        })
        .collect()
}
