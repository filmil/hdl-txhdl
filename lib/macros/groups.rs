// SPDX-License-Identifier: Apache-2.0
//! What a `macro_rules!` puts into an item that `#[lower]` reads.
//!
//! An argument of a macro, `$e:expr`, comes as a group with no delimiters
//! to see, and is one operand: `$e * 2` for `1 + 2` is six. The compiler
//! does not keep such a group in what an attribute gives back, and the
//! lowering writes it as text, so both read `1 + 2 * 2` (issue 2189).
//! [`grouped`] writes the item without them, once, before anything reads
//! it: in brackets where the argument is an operand that would come apart,
//! and as the tokens it holds where it is not, as a type is.
use super::is_ident;
use proc_macro::{Delimiter, Group, Spacing, TokenStream, TokenTree};

/// How tightly what stands beside an argument, or in it, holds its
/// operands.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Holds {
    /// `&&` and `||`.
    Logic,
    /// `==`, `!=`, `<` and the like.
    Compares,
    /// Arithmetic, bits and shifts.
    Computes,
    /// `as`, a sign or a `!` before, a `.` or a `?` after.
    Tightest,
}

/// The item with no group left that has no delimiters.
pub(crate) fn grouped(item: TokenStream) -> TokenStream {
    let ts: Vec<TokenTree> = item.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(ts.len());
    for (k, t) in ts.iter().enumerate() {
        let TokenTree::Group(g) = t else {
            out.push(t.clone());
            continue;
        };
        let inner = grouped(g.stream());
        if g.delimiter() != Delimiter::None {
            out.push(group(g.delimiter(), inner, g));
            continue;
        }
        let held: Vec<TokenTree> = inner.clone().into_iter().collect();
        let beside = before(&ts[..k]).max(after(&ts[k + 1..]));
        let apart = match (loosest(&held), beside) {
            (Some(inside), Some(beside)) => inside <= beside,
            _ => false,
        };
        if apart {
            out.push(group(Delimiter::Parenthesis, inner, g));
        } else {
            out.extend(held);
        }
    }
    out.into_iter().collect()
}

fn group(d: Delimiter, inner: TokenStream, of: &Group) -> TokenTree {
    let mut g = Group::new(d, inner);
    g.set_span(of.span());
    TokenTree::Group(g)
}

fn punct(t: Option<&TokenTree>) -> Option<(char, bool)> {
    match t {
        Some(TokenTree::Punct(p)) => {
            Some((p.as_char(), p.spacing() == Spacing::Joint))
        }
        _ => None,
    }
}

/// Whether a token can end an operand, so that an operator after it stands
/// between two and not before one.
fn ends_operand(t: &TokenTree) -> bool {
    match t {
        TokenTree::Ident(i) => {
            !["return", "in", "if", "while", "match", "else", "as", "mut"]
                .contains(&i.to_string().as_str())
        }
        TokenTree::Literal(_) | TokenTree::Group(_) => true,
        TokenTree::Punct(p) => p.as_char() == '?',
    }
}

/// What starts at `ts[k]`: how it holds, if it is an operator, and how many
/// tokens it takes. `between` is whether an operand ends just before.
fn operator(
    ts: &[TokenTree],
    k: usize,
    between: bool,
) -> (Option<Holds>, usize) {
    if ts.get(k).is_some_and(|t| is_ident(t, "as")) {
        return (Some(Holds::Tightest), 1);
    }
    let Some((c, joint)) = punct(ts.get(k)) else {
        return (None, 1);
    };
    let next = if joint { punct(ts.get(k + 1)) } else { None };
    match (c, next.map(|(n, _)| n)) {
        ('&', Some('&')) | ('|', Some('|')) if between => {
            (Some(Holds::Logic), 2)
        }
        ('=' | '!' | '<' | '>', Some('=')) => (Some(Holds::Compares), 2),
        ('<', Some('<')) | ('>', Some('>')) if between => {
            (Some(Holds::Computes), 2)
        }
        // An arrow, an assignment with an operator, and a range.
        ('-' | '=', Some('>')) | ('.', Some('.')) => (None, 2),
        ('+' | '-' | '*' | '/' | '%' | '^' | '&' | '|', Some('=')) => (None, 2),
        ('<' | '>', _) => (Some(Holds::Compares), 1),
        ('+' | '/' | '%' | '^' | '|', _) => (Some(Holds::Computes), 1),
        ('-' | '*' | '&', _) if between => (Some(Holds::Computes), 1),
        ('-' | '*' | '&' | '!', _) => (Some(Holds::Tightest), 1),
        _ => (None, 1),
    }
}

/// The end of the angles that open at `ts[k]`, `U<8>` or `size::<T>`, if
/// they close: a type's or a path's, and no comparison.
fn angles(ts: &[TokenTree], k: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (j, t) in ts.iter().enumerate().skip(k) {
        match punct(Some(t)) {
            Some(('<', _)) => depth += 1,
            Some(('>', _)) if !super::named::after_dash(ts, j) => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// How loosely the loosest operator of an argument holds, if it has one. An
/// `if`, a closure and a range hold as loosely as any.
fn loosest(ts: &[TokenTree]) -> Option<Holds> {
    let open = ["if", "match", "return", "move"];
    let first = ts.first()?;
    if open.iter().any(|w| is_ident(first, w))
        || matches!(punct(Some(first)), Some(('|', _)))
    {
        return Some(Holds::Logic);
    }
    let mut found: Option<Holds> = None;
    let mut k = 0;
    while k < ts.len() {
        if matches!(punct(ts.get(k)), Some(('<', _))) {
            if let Some(end) = angles(ts, k) {
                k = end;
                continue;
            }
        }
        let between = k > 0 && ends_operand(&ts[k - 1]);
        let (mut holds, took) = operator(ts, k, between);
        if took == 2 && matches!(punct(ts.get(k)), Some(('.', _))) {
            holds = Some(Holds::Logic);
        }
        found = match (found, holds) {
            (Some(f), Some(h)) => Some(f.min(h)),
            (f, h) => f.or(h),
        };
        k += took;
    }
    found
}

/// How what stands before an argument holds it: the operator that ends
/// there, of two tokens or of one.
fn before(ts: &[TokenTree]) -> Option<Holds> {
    for n in [2, 1] {
        let Some(k) = ts.len().checked_sub(n) else {
            continue;
        };
        let between = k > 0 && ends_operand(&ts[k - 1]);
        let (holds, took) = operator(ts, k, between);
        if took == n {
            return holds;
        }
    }
    None
}

/// How what stands after an argument holds it.
fn after(ts: &[TokenTree]) -> Option<Holds> {
    match (punct(ts.first()), operator(ts, 0, true)) {
        // One dot is a field or a method; a range's two hold nothing.
        (Some(('.' | '?', _)), (None, 1)) => Some(Holds::Tightest),
        (_, (holds, _)) => holds,
    }
}
