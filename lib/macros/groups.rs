// SPDX-License-Identifier: Apache-2.0
//! What a `macro_rules!` puts into an item that `#[lower]` reads.
//!
//! An argument of a macro, `$e:expr`, comes as a group with no delimiters
//! to see, and is one operand: `$e * 2` for `1 + 2` is six. The compiler
//! does not keep such a group in what an attribute gives back, and the
//! lowering writes it as text, so both read `1 + 2 * 2` (issue 2189).
//! [`grouped`] writes the item without them, once, before anything reads
//! it.
//!
//! An argument is put in brackets, unless it is one of three things that
//! need none: one operand as it stands ([`is_operand`]), a type
//! ([`is_type`]), or alone in its place, with no operator beside it
//! ([`stands_alone`]). So a form that is not foreseen here has brackets,
//! which keep its value.
use super::is_ident;
use proc_macro::{Delimiter, Group, Spacing, TokenStream, TokenTree};

/// The item with no group left that has no delimiters. A group with none
/// inside is given back as it came.
pub(crate) fn grouped(item: TokenStream) -> TokenStream {
    if !has_argument(&item) {
        return item;
    }
    let ts: Vec<TokenTree> = item.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(ts.len());
    for (k, t) in ts.iter().enumerate() {
        let TokenTree::Group(g) = t else {
            out.push(t.clone());
            continue;
        };
        if g.delimiter() != Delimiter::None {
            out.push(if has_argument(&g.stream()) {
                group(g.delimiter(), grouped(g.stream()), g)
            } else {
                t.clone()
            });
            continue;
        }
        let held: Vec<TokenTree> = grouped(g.stream()).into_iter().collect();
        if is_operand(&held)
            || is_type(&held)
            || stands_alone(&ts[..k], &held, &ts[k + 1..])
        {
            out.extend(held);
        } else {
            out.push(group(
                Delimiter::Parenthesis,
                held.into_iter().collect(),
                g,
            ));
        }
    }
    out.into_iter().collect()
}

/// Whether a group with no delimiters is anywhere in the tokens.
fn has_argument(ts: &TokenStream) -> bool {
    ts.clone().into_iter().any(|t| match t {
        TokenTree::Group(g) => {
            g.delimiter() == Delimiter::None || has_argument(&g.stream())
        }
        _ => false,
    })
}

fn group(d: Delimiter, inner: TokenStream, of: &Group) -> TokenTree {
    let mut g = Group::new(d, inner);
    g.set_span(of.span());
    TokenTree::Group(g)
}

/// Whether `ts[k]` is the punctuation `c`.
fn is(ts: &[TokenTree], k: usize, c: char) -> bool {
    matches!(ts.get(k), Some(TokenTree::Punct(p)) if p.as_char() == c)
}

/// Whether `ts[k]` and the next are the two characters, joined.
fn pair(ts: &[TokenTree], k: usize, a: char, b: char) -> bool {
    matches!(ts.get(k), Some(TokenTree::Punct(p))
        if p.as_char() == a && p.spacing() == Spacing::Joint)
        && is(ts, k + 1, b)
}

/// Words that begin an expression which reaches as far as it can, and are
/// no operand.
const REACHES: [&str; 14] = [
    "async", "break", "const", "continue", "for", "if", "let", "loop", "match",
    "move", "return", "static", "unsafe", "while",
];

fn is_word(t: Option<&TokenTree>, words: &[&str]) -> bool {
    t.is_some_and(|t| words.iter().any(|w| is_ident(t, w)))
}

/// The end of the angles that open at `ts[k]`, if they close.
fn closed(ts: &[TokenTree], k: usize) -> Option<usize> {
    let mut depth = 0usize;
    for j in k..ts.len() {
        if is(ts, j, '<') {
            depth += 1;
        } else if is(ts, j, '>') && !super::named::after_dash(ts, j) {
            depth -= 1;
            if depth == 0 {
                return Some(j + 1);
            }
        }
    }
    None
}

/// Whether an argument is one operand as it stands: a name, a path, a
/// literal or a bracketed group, and after it any of `.f`, `(..)`, `[..]`,
/// `?`, `::<..>` and `!(..)`. These bind the tightest, so it needs no
/// brackets anywhere.
fn is_operand(ts: &[TokenTree]) -> bool {
    let first = ts.first();
    let mut k = match first {
        Some(TokenTree::Ident(_)) if !is_word(first, &REACHES) => 1,
        Some(TokenTree::Literal(_)) => 1,
        Some(TokenTree::Group(g)) if g.delimiter() != Delimiter::Brace => 1,
        Some(_) if pair(ts, 0, ':', ':') => 0,
        _ => return false,
    };
    while k < ts.len() {
        let named = matches!(
            ts.get(k + 1),
            Some(TokenTree::Ident(_) | TokenTree::Literal(_))
        );
        k = match &ts[k] {
            TokenTree::Group(g) if g.delimiter() != Delimiter::Brace => k + 1,
            TokenTree::Punct(p) if p.as_char() == '?' => k + 1,
            TokenTree::Punct(p) if p.as_char() == '.' && named => k + 2,
            TokenTree::Punct(p)
                if p.as_char() == '!'
                    && matches!(ts.get(k + 1), Some(TokenTree::Group(_))) =>
            {
                k + 2
            }
            _ if pair(ts, k, ':', ':') && is(ts, k + 2, '<') => {
                match closed(ts, k + 2) {
                    Some(end) => end,
                    None => return false,
                }
            }
            _ if pair(ts, k, ':', ':')
                && matches!(ts.get(k + 2), Some(TokenTree::Ident(_))) =>
            {
                k + 3
            }
            _ => return false,
        };
    }
    true
}

/// Whether an argument is a type by its form: a path with angles, `U<8>`,
/// that end the text or go on with `::`, or one that begins with `fn`,
/// `dyn` or `impl`. No comparison has the form, since an operand follows
/// its `>`.
fn is_type(ts: &[TokenTree]) -> bool {
    if is_word(ts.first(), &["dyn", "fn", "impl"]) {
        return true;
    }
    let mut k = if pair(ts, 0, ':', ':') { 2 } else { 0 };
    loop {
        if !matches!(ts.get(k), Some(TokenTree::Ident(_))) {
            return false;
        }
        k += 1;
        if is(ts, k, '<') {
            match closed(ts, k) {
                Some(end) => k = end,
                None => return false,
            }
        }
        if k == ts.len() {
            return true;
        }
        if !pair(ts, k, ':', ':') {
            return false;
        }
        k += 2;
    }
}

/// Whether an argument stands where no operator can reach into it: between
/// commas, after an `=`, as a statement or a condition, beside the dots of a
/// range; or after an `as` or a `->`, where only a type stands.
fn stands_alone(
    before: &[TokenTree],
    held: &[TokenTree],
    after: &[TokenTree],
) -> bool {
    let n = before.len();
    let last = n.checked_sub(1);
    // The character before the last one, if the two are one operator.
    let joined = |c: char| {
        n >= 2
            && matches!(&before[n - 2], TokenTree::Punct(p)
                if p.as_char() == c && p.spacing() == Spacing::Joint)
    };
    let ends = |c: char| last.is_some_and(|k| is(before, k, c));
    if is_word(before.last(), &["as"]) || (ends('>') && joined('-')) {
        return true;
    }
    // An `=` of its own or of `+=`, and not of a comparison: `<=` and `>=`
    // are one unless they are of `<<=` and `>>=`.
    let shifts = n >= 3
        && ['<', '>']
            .iter()
            .any(|c| joined(*c) && is(before, n - 3, *c));
    let assigns = ends('=')
        && (shifts || !['=', '!', '<', '>'].iter().any(|c| joined(*c)));
    let dots_before = ends('.') && joined('.') || ends('=') && joined('.');
    let free_before = last.is_none()
        || ends(',')
        || ends(';')
        || assigns
        || (ends('>') && joined('='))
        || (ends(':') && !joined(':'))
        || is_word(
            before.last(),
            &["else", "if", "in", "match", "return", "while"],
        );
    let dots_after = pair(after, 0, '.', '.');
    let free_after = after.is_empty()
        || is(after, 0, ',')
        || is(after, 0, ';')
        || (is(after, 0, '=') && !pair(after, 0, '=', '='))
        || matches!(&after[0], TokenTree::Group(g)
            if g.delimiter() == Delimiter::Brace);
    let ranges = dots_before || dots_after;
    (free_before || dots_before)
        && (free_after || dots_after)
        && !(ranges && reaches(held))
}

/// Whether an argument would take in what stands beside the dots of a range:
/// a closure, a `return`, an assignment, or a range itself.
fn reaches(held: &[TokenTree]) -> bool {
    is_word(held.first(), &REACHES)
        || is(held, 0, '|')
        || (0..held.len()).any(|k| {
            pair(held, k, '.', '.')
                || is(held, k, '=')
                || is_word(held.get(k), &["return", "break"])
        })
}
