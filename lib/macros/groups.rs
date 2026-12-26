// SPDX-License-Identifier: Apache-2.0
//! What a `macro_rules!` puts into what a macro of this crate reads.
//!
//! An argument of a macro, `$e:expr`, comes as a group with no delimiters
//! to see, and is one operand: `$e * 2` for `1 + 2` is six. The compiler
//! does not keep such a group in what an attribute gives back, and the
//! lowering writes it as text, so both read `1 + 2 * 2` (issue 2189).
//! `when!`, `with!` and `case!` write their parts as text too, in a
//! testbench as well (issue 2191). [`grouped`] writes the input without
//! such groups, once, before anything reads it.
//!
//! The separators of those three are not Rust's: `r <= e`, `c => t { .. }`,
//! and `c ? r: e` in an entry. An argument beside `<=` or before the `?` has
//! brackets, as beside an operator; one after the `:` or before the `=>`
//! stands alone, since all up to the next separator is one expression there;
//! and one with a `?` of its own has brackets anywhere, so that it is not
//! read as the entry's.
//!
//! An argument is put in brackets, unless it is one of three things that
//! need none: one operand as it stands ([`is_operand`]), a type among the
//! angles of another ([`is_type`]), or alone in its place, with no operator
//! beside it ([`stands_alone`], [`is_block`]). So a form that is not
//! foreseen here has brackets, which keep its value.
use super::is_ident;
use proc_macro::{Delimiter, Group, Spacing, TokenStream, TokenTree};

/// The tokens with no group left that has no delimiters. A group with none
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
        let (before, after) = (&ts[..k], &ts[k + 1..]);
        let bare = is_operand(&held)
            || (in_angles(before, after) && is_type(&held))
            || stands_alone(before, &held, after)
            || is_block(before, &held, after);
        let asks = (0..held.len()).any(|k| is(&held, k, '?'));
        // Nothing at all is a visibility that was left out.
        if held.is_empty() || (bare && !asks) {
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
        // A number with its sign in one token is a sign and an operand.
        Some(TokenTree::Literal(l)) if !l.to_string().starts_with('-') => 1,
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

/// Whether an argument stands where a type among angles does, `Reg<$t>` or
/// `Regs<$t, 2>`. An expression between a `<` and a `>` would be a chain of
/// comparisons, which Rust refuses.
fn in_angles(before: &[TokenTree], after: &[TokenTree]) -> bool {
    let n = before.len();
    let opens = n > 0 && (is(before, n - 1, '<') || is(before, n - 1, ','));
    opens && (is(after, 0, '>') || is(after, 0, ','))
}

/// Whether an argument has the form of a type: a path with angles, `U<8>`,
/// or one that begins with `fn`, `dyn` or `impl`. An expression may have the
/// form too, `a < b || c > ::LIMIT`, so this is asked only [`in_angles`].
fn is_type(ts: &[TokenTree]) -> bool {
    if is_word(ts.first(), &["dyn", "fn", "impl"]) {
        return true;
    }
    let mut angles = false;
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
            angles = true;
        }
        if k == ts.len() {
            return angles;
        }
        if !pair(ts, k, ':', ':') {
            return false;
        }
        k += 2;
    }
}

/// Whether `before` ends with the character `c`.
fn ends(before: &[TokenTree], c: char) -> bool {
    !before.is_empty() && is(before, before.len() - 1, c)
}

/// Whether it ends with the two characters, joined.
fn ends_pair(before: &[TokenTree], with: char, c: char) -> bool {
    before.len() >= 2 && pair(before, before.len() - 2, with, c)
}

/// Whether an argument stands where no operator can reach into it: between
/// commas, after an `=`, as a statement or a condition, at an end of a
/// range; or after an `as` or a `->`, where only a type stands.
fn stands_alone(
    before: &[TokenTree],
    held: &[TokenTree],
    after: &[TokenTree],
) -> bool {
    if is_word(before.last(), &["as"]) || ends_pair(before, '-', '>') {
        return true;
    }
    // An `=` of its own, or of `+=` and `<<=`, and not of a comparison.
    let n = before.len();
    let shifts = n >= 3
        && (pair(before, n - 3, '<', '<') || pair(before, n - 3, '>', '>'))
        && (ends_pair(before, '<', '=') || ends_pair(before, '>', '='));
    let compares = ['=', '!', '<', '>']
        .iter()
        .any(|c| ends_pair(before, *c, '='));
    let dots_before =
        ends_pair(before, '.', '.') || ends_pair(before, '.', '=');
    let colon = ends(before, ':') && !ends_pair(before, ':', ':');
    let free_before = before.is_empty()
        || ends(before, ',')
        || ends(before, ';')
        || (ends(before, '=') && !dots_before && (shifts || !compares))
        || ends_pair(before, '=', '>')
        || colon
        || is_word(
            before.last(),
            &["else", "if", "in", "match", "return", "while"],
        );
    let dots_after = pair(after, 0, '.', '.');
    // Before a block an argument with a block of its own, `S { x: 1 }`,
    // keeps its brackets, as Rust asks for there.
    let block = matches!(after.first(), Some(TokenTree::Group(g))
        if g.delimiter() == Delimiter::Brace)
        && !held.iter().any(is_braces);
    // An `=` follows only a type, `let x: $t = v`: after an expression it
    // would assign to the end of it.
    let typed = colon && is(after, 0, '=') && !pair(after, 0, '=', '=');
    let free_after = after.is_empty()
        || is(after, 0, ',')
        || is(after, 0, ';')
        || pair(after, 0, '=', '>')
        || typed
        || block;
    let ranges = dots_before || dots_after;
    (free_before || dots_before)
        && (free_after || dots_after)
        && !(ranges && reaches(held))
}

fn is_braces(t: &TokenTree) -> bool {
    matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
}

/// Whether an argument would take in what stands beside the dots of a range:
/// a closure, a `return`, an assignment, or a range itself. An or, `a | b`,
/// is not told from a closure, and has brackets there as well.
fn reaches(held: &[TokenTree]) -> bool {
    (0..held.len()).any(|k| {
        pair(held, k, '.', '.')
            || is(held, k, '=')
            || is(held, k, '|')
            || is_word(held.get(k), &REACHES)
    })
}

/// Whether an argument is a block, or an `if` and the like, that stands as a
/// statement or an arm and is followed by the next one with nothing between.
/// It ends itself, and brackets would ask for a `;` or a `,`.
fn is_block(
    before: &[TokenTree],
    held: &[TokenTree],
    after: &[TokenTree],
) -> bool {
    let begins = before.is_empty()
        || ends(before, ';')
        || ends(before, ',')
        || ends_pair(before, '=', '>')
        || before.last().is_some_and(is_braces);
    let blocks = ["for", "if", "loop", "match", "unsafe", "while"];
    let next = match after.first() {
        Some(TokenTree::Ident(_)) => !is_word(after.first(), &["as"]),
        Some(TokenTree::Literal(_)) => true,
        _ => false,
    };
    begins
        && next
        && (is_word(held.first(), &blocks)
            || held.first().is_some_and(is_braces) && held.len() == 1)
        && held.last().is_some_and(is_braces)
}
