// SPDX-License-Identifier: Apache-2.0
//! What a `run` with loops holds outside of them.
//!
//! The lowering takes the body of each `loop` for a process and reads
//! nothing else of such a `run`. So a child's `run` beside a loop, or a
//! register set before one, was in the Rust run and not in the netlist, and
//! nothing said so (issue 2197). [`check`] takes what the lowering can leave
//! out: the joins that hold the loops, and a name for `self`. It refuses all
//! else where it stands, so that a form not foreseen is loud.
use super::{array_run, err, is_ident, punct_at, split_commas, text_of};
use proc_macro::{Delimiter, Group, TokenStream, TokenTree};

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
                 loop, so join the two, `join!(async { loop { .. } }, async \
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
                return Err(refused(&ts[k..end], NOT_AWAITED));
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
pub(crate) fn is_lint(ts: &[TokenTree], k: usize) -> bool {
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
    word(ts, at, "loop") || join_at(ts, at).is_some()
}

/// A join at `ts[k]`, by any path: `join2(..)`, or `join!(..)` with any of
/// the three brackets that a macro takes (issue 2236). Its arguments, and
/// the place behind it.
pub(crate) fn join_at(ts: &[TokenTree], k: usize) -> Option<(&Group, usize)> {
    let at = after_path(ts, k);
    let of_macro = word(ts, at, "join") && punct_at(ts, at + 1, '!');
    let args = if of_macro { at + 2 } else { at + 1 };
    match ts.get(args) {
        Some(TokenTree::Group(g))
            if of_macro
                || word(ts, at, "join2")
                    && g.delimiter() == Delimiter::Parenthesis =>
        {
            Some((g, args + 1))
        }
        _ => None,
    }
}

/// Refuses a `join!` in a statement of a unit of units that joins nothing,
/// that nothing awaits, or that holds something else than children: the
/// netlist takes the children wherever they stand and leaves out all else,
/// so the two would differ with no word (issue 2236). A `join2` is let by
/// with what it holds itself still (issue 2238).
pub(crate) fn join_of_children(st: &[TokenTree]) -> Result<(), TokenStream> {
    let mut k = 0;
    while is_lint(st, k) {
        k += 2;
    }
    let st = &st[k..];
    let Some((g, next)) = join_at(st, 0) else {
        return no_join_within(st);
    };
    if !is_join_macro(st, 0) {
        return joins_in_join2(g);
    }
    if g.stream().is_empty() {
        return Err(err(st[0].span(), NOTHING));
    }
    if !(punct_at(st, next, '.') && word(st, next + 1, "await")) {
        return Err(quoted(st, NOT_AWAITED));
    }
    if next + 2 != st.len() {
        return Err(quoted(
            &st[next + 2..],
            "stands behind the `.await` of a `join!`, and the netlist would \
             not have it",
        ));
    }
    children(g)
}

/// Checks each `join!` among the arguments of a `join2`, and refuses one
/// that stands anywhere else in them.
fn joins_in_join2(args: &Group) -> Result<(), TokenStream> {
    for arg in split_commas(args) {
        let arg = bare(arg);
        match join_at(&arg, 0) {
            Some((g, next)) if next == arg.len() => {
                if is_join_macro(&arg, 0) {
                    children(g)?;
                } else {
                    joins_in_join2(g)?;
                }
            }
            _ => no_join_within(&arg)?,
        }
    }
    Ok(())
}

/// Refuses a `join!` anywhere in some tokens, in a block or a condition
/// say, where neither its `.await` nor what it holds is looked at.
fn no_join_within(ts: &[TokenTree]) -> Result<(), TokenStream> {
    for (k, t) in ts.iter().enumerate() {
        if is_join_macro(ts, k) {
            return Err(err(
                t.span(),
                "`join!` stands inside something else: in a unit of units it \
                 is a statement of `run`, `join!(self.a.run(..), \
                 self.b.run(..)).await`, or an argument of another join \
                 (issue 2236)",
            ));
        }
        if let TokenTree::Group(g) = t {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            no_join_within(&inner)?;
        }
    }
    Ok(())
}

/// Whether a `join!(..)`, by any path, is at `ts[k]`.
fn is_join_macro(ts: &[TokenTree], k: usize) -> bool {
    join_at(ts, k).is_some() && word(ts, after_path(ts, k), "join")
}

/// An argument without the parentheses around the whole of it, which a
/// `macro_rules!` that passes it on gives it.
pub(crate) fn bare(mut arg: Vec<TokenTree>) -> Vec<TokenTree> {
    while let [TokenTree::Group(g)] = arg.as_slice() {
        let round =
            matches!(g.delimiter(), Delimiter::Parenthesis | Delimiter::None);
        if !round || g.stream().is_empty() {
            break;
        }
        arg = g.stream().into_iter().collect();
    }
    arg
}

/// The message that quotes a statement or an argument and says `why`.
fn quoted(st: &[TokenTree], why: &str) -> TokenStream {
    let message = format!("`{}` {why} (issue 2236)", shown(st));
    // The message becomes a string literal, as in `refused`.
    err(st[0].span(), &message.replace('\\', "\\\\"))
}

/// Refuses the first argument of a join of children that is none of what
/// the netlist reads: a child's `run`, `self.kid.run(..)`; a `join_all`
/// over an array of children; or a join of such.
fn children(args: &Group) -> Result<(), TokenStream> {
    for arg in split_commas(args) {
        let arg = bare(arg);
        if let Some((g, next)) = join_at(&arg, 0) {
            if g.stream().is_empty() && is_join_macro(&arg, 0) {
                return Err(err(arg[0].span(), NOTHING));
            }
            if next == arg.len() {
                children(g)?;
                continue;
            }
        }
        let kid = arg.len() == 6
            && word(&arg, 0, "self")
            && punct_at(&arg, 1, '.')
            && punct_at(&arg, 3, '.')
            && word(&arg, 4, "run")
            && is_group(&arg, 5, Delimiter::Parenthesis);
        let at = after_path(&arg, 0);
        let array = match (word(&arg, at, "join_all"), &arg[at..]) {
            (true, [_, TokenTree::Group(g)]) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                array_run(&inner).is_some()
            }
            _ => false,
        };
        if !(kid || array) {
            return Err(quoted(
                &arg,
                "stands in a join of children and is none: the netlist would \
                 not have it. A join there takes `self.kid.run(..)`, a \
                 `join_all` over an array of children, or a join of them",
            ));
        }
    }
    Ok(())
}

/// Whether a statement begins with the call of a macro: `name!`, and what the
/// macro takes behind it. `match !flag { .. }` is none.
pub(crate) fn is_call(ts: &[TokenTree]) -> bool {
    let word = ["if", "match", "return", "while", "break"];
    matches!(ts, [TokenTree::Ident(n), TokenTree::Punct(p), third, ..]
        if p.as_char() == '!'
            && matches!(third, TokenTree::Group(_))
            && !word.contains(&n.to_string().as_str()))
}

/// Whether the statement `ts`, a call of a macro that does not lower, is left
/// out of the netlist: one that prints, asserts or panics is, as it is of the
/// Rust run alone. Any other may write what the run then does, a drive, a
/// wait or a function, and is refused (issue 2353); so is `todo!`, which says
/// that hardware is missing.
pub(crate) fn passed_over(ts: &[TokenTree]) -> Result<(), String> {
    const OVER: [&str; 13] = [
        "print",
        "println",
        "eprint",
        "eprintln",
        "dbg",
        "assert",
        "assert_eq",
        "assert_ne",
        "debug_assert",
        "debug_assert_eq",
        "debug_assert_ne",
        "panic",
        "unreachable",
    ];
    let name = ts[0].to_string();
    if !OVER.contains(&name.as_str()) {
        return Err(format!(
            "cannot lower `{}`: the lowering does not see what `{name}!` \
             writes, so the Rust run would have it and the netlist would \
             not. Write it out here. If it only prints, let a function give \
             the text, and print that with `println!` (issue 2353)",
            shown(ts)
        ));
    }
    if ts.len() > 3 {
        return Err(format!(
            "cannot lower `{}`: `{name}!` is a statement by itself, with a \
             `;` behind it (issue 2353)",
            shown(ts)
        ));
    }
    Ok(())
}

/// Refuses a `join!` in the body of a loop. A loop is one process of the
/// netlist and starts no other, and the message says where it belongs
/// (issue 2236).
pub(crate) fn no_join_in(ts: &[TokenTree]) -> Result<(), TokenStream> {
    for (k, t) in ts.iter().enumerate() {
        if is_join_macro(ts, k) {
            return Err(err(
                t.span(),
                "`join!` stands in a loop, and a loop is one process of the \
                 netlist: join the processes outside of it, `join!(async { \
                 loop { .. } }, ..).await` (issue 2236)",
            ));
        }
        if let TokenTree::Group(g) = t {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            no_join_in(&inner)?;
        }
    }
    Ok(())
}

const NOTHING: &str =
    "`join!` joins nothing: give it one process or more (issue 2236)";
const NOT_AWAITED: &str = "has no `.await`, so the Rust run would not run it";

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

/// A join of loops at `ts[k]`, `join!(async { loop { .. } }, ..)` or
/// `join2(..)`, by any path, with each of its blocks checked; and the place
/// behind it. A join may hold another.
fn joined(ts: &[TokenTree], k: usize) -> Result<Option<usize>, TokenStream> {
    let Some((g, next)) = join_at(ts, k) else {
        return Ok(None);
    };
    if g.stream().is_empty() && is_join_macro(ts, k) {
        return Err(err(ts[k].span(), NOTHING));
    }
    for arg in split_commas(g) {
        block(&arg)?;
    }
    Ok(Some(next))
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
pub(crate) fn names_self(st: &[TokenTree]) -> bool {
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
pub(crate) fn shown(st: &[TokenTree]) -> String {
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

pub(crate) fn word(ts: &[TokenTree], k: usize, w: &str) -> bool {
    ts.get(k).is_some_and(|t| is_ident(t, w))
}

pub(crate) fn is_group(ts: &[TokenTree], k: usize, d: Delimiter) -> bool {
    matches!(ts.get(k), Some(TokenTree::Group(g)) if g.delimiter() == d)
}
