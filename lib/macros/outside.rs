// SPDX-License-Identifier: Apache-2.0
//! What a `run` with loops holds outside of them.
//!
//! The lowering takes the body of each `loop` for a process and reads
//! nothing else of such a `run`. So a child's `run` beside a loop, or a
//! register set before one, was in the Rust run and not in the netlist, and
//! nothing said so (issue 2197). [`check`] takes what the lowering can leave
//! out: the joins that hold the loops, and a name for `self`. It refuses all
//! else where it stands, so that a form not foreseen is loud.
use super::{err, is_ident, punct_at, split_commas, text_of};
use proc_macro::{Delimiter, TokenStream, TokenTree};

/// Refuses the first thing in a block that is outside of its loops and
/// would be lost. `ts` are the block's tokens: `run`'s body, or that of an
/// `async` block in a join.
///
/// `lower` looks for a `loop` in every group of `run`, so one inside an
/// `if`, a block or an `unsafe` is found there and comes here, where what
/// holds it is refused.
pub(crate) fn check(ts: &[TokenTree]) -> Result<(), TokenStream> {
    let mut k = 0;
    // Whether a loop or a join of loops has been passed: in a netlist
    // neither ends, though a `break` ends one in the Rust run.
    let mut past = false;
    while k < ts.len() {
        if punct_at(ts, k, ';') {
            k += 1;
            continue;
        }
        let end = (k..ts.len())
            .find(|&j| punct_at(ts, j, ';'))
            .unwrap_or(ts.len());
        if past && starts_a_loop(ts, k) {
            return Err(refused(
                &ts[k..end],
                "stands after a loop, which does not end: a process is one \
                 loop, so join the two, `join2(async { loop { .. } }, async \
                 { loop { .. } }).await`",
            ));
        }
        if past {
            return Err(refused(
                &ts[k..end],
                "stands after a loop, and a loop of a netlist does not end, \
                 so it would be lost: put it inside the loop",
            ));
        }
        // A lint's attribute before a loop, and a loop's label. Another,
        // `#[cfg(..)]`, may take the loop out of the Rust run alone.
        if is_lint(ts, k) {
            k += 2;
            continue;
        }
        if punct_at(ts, k, '\'') && punct_at(ts, k + 2, ':') {
            k += 3;
            continue;
        }
        if word(ts, k, "loop") && is_group(ts, k + 1, Delimiter::Brace) {
            past = true;
            k += 2;
            continue;
        }
        if let Some(next) = joined(ts, k)? {
            if !(punct_at(ts, next, '.') && word(ts, next + 1, "await")) {
                return Err(refused(
                    &ts[k..end],
                    "has no `.await`, so the Rust run would not run it",
                ));
            }
            past = true;
            k = next + 2;
            continue;
        }
        if !names_self(&ts[k..end]) {
            return Err(refused(
                &ts[k..end],
                "stands outside of the loops of `run`, and no hardware does \
                 it: a register's first value is its `Reg::new(..)`, and what \
                 happens once goes after a first wait inside the loop",
            ));
        }
        k = end;
    }
    Ok(())
}

/// Whether an attribute that only tells a lint something is at `ts[k]`.
fn is_lint(ts: &[TokenTree], k: usize) -> bool {
    let Some(TokenTree::Group(g)) = ts.get(k + 1) else {
        return false;
    };
    let of = g.stream().into_iter().next();
    punct_at(ts, k, '#')
        && g.delimiter() == Delimiter::Bracket
        && ["allow", "expect", "warn", "deny"]
            .iter()
            .any(|w| of.as_ref().is_some_and(|t| is_ident(t, w)))
}

/// Whether a loop, or a join, is what comes at `ts[k]`.
fn starts_a_loop(ts: &[TokenTree], k: usize) -> bool {
    let mut at = k;
    while punct_at(ts, at, '#') {
        at += 2;
    }
    if punct_at(ts, at, '\'') {
        at += 3;
    }
    word(ts, at, "loop") || word(ts, after_path(ts, at), "join2")
}

/// The place of the last name of a path at `ts[k]`, `txhdl::comp::join2`,
/// with or without a `::` before it.
fn after_path(ts: &[TokenTree], k: usize) -> usize {
    let colons = |at| punct_at(ts, at, ':') && punct_at(ts, at + 1, ':');
    let mut at = if colons(k) { k + 2 } else { k };
    while matches!(ts.get(at), Some(TokenTree::Ident(_))) && colons(at + 1) {
        at += 3;
    }
    at
}

/// A join of loops at `ts[k]`, `join2(async { loop { .. } }, ..)`, by any
/// path, with each of its blocks checked; and the place behind it. A join
/// may hold another.
fn joined(ts: &[TokenTree], k: usize) -> Result<Option<usize>, TokenStream> {
    let at = after_path(ts, k);
    let Some(TokenTree::Group(g)) = ts.get(at + 1) else {
        return Ok(None);
    };
    if !word(ts, at, "join2") || g.delimiter() != Delimiter::Parenthesis {
        return Ok(None);
    }
    for arg in split_commas(g) {
        block(&arg)?;
    }
    Ok(Some(at + 2))
}

/// One argument of a join: an `async` block with a loop, or a join.
fn block(arg: &[TokenTree]) -> Result<(), TokenStream> {
    let body = match arg {
        [a, TokenTree::Group(g)] if is_ident(a, "async") => Some(g),
        [a, m, TokenTree::Group(g)]
            if is_ident(a, "async") && is_ident(m, "move") =>
        {
            Some(g)
        }
        _ => None,
    };
    if let Some(g) = body {
        let ts: Vec<TokenTree> = g.stream().into_iter().collect();
        return check(&ts);
    }
    match joined(arg, 0)? {
        Some(end) if end == arg.len() => Ok(()),
        _ => Err(refused(
            arg,
            "stands beside a loop in a join, and is no `async` block with a \
             loop of its own",
        )),
    }
}

/// `let this = &*self;` or `let this = &self;`, which only names `self`.
fn names_self(st: &[TokenTree]) -> bool {
    let (Some(TokenTree::Ident(_)), true, true, true) = (
        st.get(1),
        word(st, 0, "let"),
        punct_at(st, 2, '='),
        punct_at(st, 3, '&'),
    ) else {
        return false;
    };
    match &st[4..] {
        [s] => is_ident(s, "self"),
        [_, s] => punct_at(st, 4, '*') && is_ident(s, "self"),
        _ => false,
    }
}

/// The message for a statement or an argument that would be lost: the `run`
/// of a child, `self.kid.run(..)`, by its own words, and any other by `why`.
fn refused(st: &[TokenTree], why: &str) -> TokenStream {
    let child = (0..st.len()).find(|&k| {
        (word(st, k, "self") || word(st, k, "this"))
            && punct_at(st, k + 1, '.')
            && punct_at(st, k + 3, '.')
            && word(st, k + 4, "run")
            && is_group(st, k + 5, Delimiter::Parenthesis)
    });
    let text = shown(child.map_or(st, |k| &st[k..k + 3]));
    let message = match child {
        Some(_) => format!(
            "`{text}.run(..)` stands beside a loop: a unit joins children or \
             has loops of its own, not both. Put the loop in a unit of its \
             own and join the two (issue 2197)"
        ),
        None => format!("`{text}` {why} (issue 2197)"),
    };
    // The message becomes a string literal, and a quoted statement may hold
    // a string of its own with an escape.
    err(st[0].span(), &message.replace('\\', "\\\\"))
}

/// A statement as a message quotes it: a space only where two words meet,
/// and cut if it is long.
fn shown(st: &[TokenTree]) -> String {
    let words =
        |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let text = text_of(st);
    let text: Vec<&str> = text.split_whitespace().collect();
    let text: Vec<char> = text.join(" ").chars().collect();
    let tight: String = (0..text.len())
        .filter(|&k| {
            let apart =
                k > 0 && words(text.get(k - 1)) && words(text.get(k + 1));
            !text[k].is_whitespace() || apart
        })
        .map(|k| text[k])
        .collect();
    if tight.chars().count() > 60 {
        return tight.chars().take(57).collect::<String>() + "...";
    }
    tight
}

fn word(ts: &[TokenTree], k: usize, w: &str) -> bool {
    ts.get(k).is_some_and(|t| is_ident(t, w))
}

fn is_group(ts: &[TokenTree], k: usize, d: Delimiter) -> bool {
    matches!(ts.get(k), Some(TokenTree::Group(g)) if g.delimiter() == d)
}
