// SPDX-License-Identifier: Apache-2.0
//! `mux`, `sra` and `lt_signed` called by those names alone are TxHDL's to
//! the lowering, which reads tokens and cannot see what a name means where it
//! stands. Rust can. So in what Rust compiles each such call names both,
//! `::txhdl::netlist::same(::txhdl::comp::mux, mux)(..)`, whose two arguments
//! are of one type: each function of Rust has a type of its own, and no
//! other one fits, however its name came to stand there (issue 2341). The
//! call is the one that was written, and the netlist is read from the code
//! before this.
//!
//! And `x.raw()` is `x.raw_of_unsigned()` there, which is the same for a `U<N>`
//! and which an `I<N>` refuses: the netlist takes the bits as a value without
//! a sign, and the `i128` that an `I<N>` gives in Rust has one (issue 2390).
use crate::condition::kept;
use crate::{is_ident, punct_at, short};
use proc_macro::{Delimiter, Group, Ident, Span, TokenStream, TokenTree};

/// Each name with the path of TxHDL's function and with its arguments.
const OURS: [(&str, &str, usize); 3] = [
    ("mux", "::txhdl::comp::mux", 3),
    ("sra", "::txhdl::funcs::sra", 2),
    ("lt_signed", "::txhdl::funcs::lt_signed", 2),
];

/// Hold a call of `name` to the arguments that TxHDL's function takes.
pub(crate) fn takes(name: &str, given: usize) -> Result<(), String> {
    match OURS.iter().find(|(n, _, _)| *n == name) {
        Some((_, path, n)) if *n != given => Err(format!(
            "`{name}` is read as TxHDL's `{}`, which takes {n} arguments, \
             and this call has {given}; a function of your own needs \
             another name (issue 2341)",
            path.trim_start_matches(':')
        )),
        _ => Ok(()),
    }
}

/// `body`, the statements of a function that is lowered, with each call that
/// the lowering takes for one of TxHDL's held to be that. A name in `inlined`
/// is a function under `#[lower]` at the top of the file, whose body the
/// lowering takes. It finds that by the name alone, also for a unit in a
/// module further in, so the call is held to have a lowered function of the
/// name in scope.
pub(crate) fn held(body: TokenStream, inlined: &[String]) -> TokenStream {
    calls(body, inlined, &mut Vec::new())
}

/// `closures` are the names of [`OURS`] that a closure has here. The lowering
/// reads those as the closures, from the `let` to the end of the block, as
/// Rust does (issue 1838).
fn calls(
    ts: TokenStream,
    inlined: &[String],
    closures: &mut Vec<String>,
) -> TokenStream {
    let ts: Vec<TokenTree> = ts.into_iter().collect();
    let outside = closures.len();
    // A closure's own body does not see its name yet.
    let mut coming = None;
    let mut out = TokenStream::new();
    let mut k = 0;
    while k < ts.len() {
        // What is left as it is: an attribute, the arguments of a macro that
        // is not known, a constant. The lowering reads a call in none.
        if let Some(end) = kept(&ts, k).filter(|_| !checks(&ts, k)) {
            out.extend(ts[k..end].iter().cloned());
            k = end;
            continue;
        }
        match &ts[k] {
            TokenTree::Group(g) => {
                let inner = calls(g.stream(), inlined, closures);
                let mut ng = Group::new(g.delimiter(), inner);
                ng.set_span(g.span());
                out.extend([TokenTree::Group(ng)]);
            }
            // A number that takes its width from a value (issue 2392).
            TokenTree::Ident(id) if short::constant(id).is_some() => {
                let name = short::constant(id).unwrap_or_default();
                out.extend(short::typed_constant(id, &name));
            }
            TokenTree::Ident(id) => {
                let name = id.to_string();
                match OURS.iter().find(|(n, _, _)| *n == name) {
                    Some(_) if binds_closure(&ts, k) => {
                        coming = Some(name);
                        out.extend([ts[k].clone()]);
                    }
                    Some((_, path, _))
                        if called(&ts, k) && !closures.contains(&name) =>
                    {
                        let own = inlined.contains(&name);
                        out.extend(same(&ts[k], (!own).then_some(path)));
                    }
                    None if name == "raw" && read(&ts, k) => {
                        let id = Ident::new("raw_of_unsigned", id.span());
                        out.extend([TokenTree::Ident(id)]);
                    }
                    _ => out.extend([ts[k].clone()]),
                }
            }
            TokenTree::Literal(l) => match short::number(l) {
                Some(n) => out.extend(short::typed(l, &n)),
                None => out.extend([ts[k].clone()]),
            },
            t => {
                if punct_at(&ts, k, ';') {
                    closures.extend(coming.take());
                }
                out.extend([t.clone()]);
            }
        }
        k += 1;
    }
    closures.truncate(outside);
    out
}

/// Whether one of the runtime's checks stands at `ts[k]`, whose condition the
/// lowering reads.
pub(crate) fn checks(ts: &[TokenTree], k: usize) -> bool {
    let named = ["check", "assume", "cover"];
    named.iter().any(|n| is_ident(&ts[k], n)) && punct_at(ts, k + 1, '!')
}

/// `let NAME = |..| ..`, with the name at `ts[k]`: the one form of a closure
/// that the lowering reads.
fn binds_closure(ts: &[TokenTree], k: usize) -> bool {
    k > 0
        && is_ident(&ts[k - 1], "let")
        && punct_at(ts, k + 1, '=')
        && punct_at(ts, k + 2, '|')
}

/// Whether the name at `ts[k]` is called by itself, `mux(..)`, and is not a
/// method, `x.mux(..)`, the end of a path, `other::mux(..)`, or a function
/// being written, `fn mux(..)`. A field's value, `f: mux(..)`, and the end
/// of a range, `0..mux(..)`, are calls.
pub(crate) fn called(ts: &[TokenTree], k: usize) -> bool {
    let twice = |c| k > 1 && punct_at(ts, k - 1, c) && punct_at(ts, k - 2, c);
    let method = k > 0 && punct_at(ts, k - 1, '.') && !twice('.');
    let written = k > 0 && is_ident(&ts[k - 1], "fn");
    let args = matches!(ts.get(k + 1), Some(TokenTree::Group(g))
        if g.delimiter() == Delimiter::Parenthesis);
    args && !(method || twice(':') || written)
}

/// Whether `x.raw()` is read here, with `raw` at `ts[k]`, and not the end of a
/// range, `0..raw()`, or the rest of a struct, `S { ..raw() }`.
fn read(ts: &[TokenTree], k: usize) -> bool {
    k > 0
        && punct_at(ts, k - 1, '.')
        && !(k > 1 && punct_at(ts, k - 2, '.'))
        && matches!(ts.get(k + 1), Some(TokenTree::Group(g))
            if g.delimiter() == Delimiter::Parenthesis
                && g.stream().is_empty())
}

/// The function that the call at `name` goes to: `name`, held to be the one
/// at `path`, or a lowered function if there is no path. The error is placed
/// at the name, and `::txhdl` is found from where the attribute stands.
fn same(name: &TokenTree, path: Option<&&str>) -> TokenStream {
    let at = Span::call_site().located_at(name.span());
    let placed = |text: &str| -> Vec<TokenTree> {
        let ts: TokenStream = text.parse().unwrap();
        ts.into_iter()
            .map(|mut t| {
                t.set_span(at);
                t
            })
            .collect()
    };
    let mut args = Vec::new();
    let mut out = placed("::txhdl::netlist::");
    match path {
        Some(path) => {
            out.extend(placed("same"));
            args.extend(placed(path));
            args.extend(placed(","));
        }
        // The type of the name is what `#[lower]` writes beside a function.
        None => {
            out.extend(placed("lowered::<"));
            out.push(name.clone());
            out.extend(placed(", _>"));
        }
    }
    args.push(name.clone());
    let mut g = Group::new(Delimiter::Parenthesis, args.into_iter().collect());
    g.set_span(at);
    out.push(TokenTree::Group(g));
    out.into_iter().collect()
}
