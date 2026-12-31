// SPDX-License-Identifier: Apache-2.0
//! Where a lowered unit or function stands in its file, and what a function's
//! name means there (issue 2344).
//!
//! The lowering reads tokens. It has a function's body from the top of the
//! file, and any other function's by the hidden type that `#[lower]` writes
//! beside it, `foo::lowered(..)`, which Rust finds by the name. Neither says
//! that the call in the Rust run goes to that function: a module or a block
//! may have a `foo` of its own, and a `use other::*;` may bring the type in
//! while the function is another. Two things stand against that.
//!
//! The unit is looked for in its file, and a name is taken as the level where
//! the unit stands gives it. That sees tokens alone, not what a macro writes
//! or what a path leads to, but what it refuses it refuses early.
//!
//! And each function of Rust has a type of its own. The hidden type knows the
//! one of its function, `foo::same(foo)`, and `lowered` asks it about the
//! callee of every call for which it takes a lowering, before there is a
//! netlist.
use super::named::after_dash;
use super::outside::word;
use super::{angle_args, is_ident, punct_at, regmap, split_commas, text_of};
use proc_macro::{Delimiter, Group, TokenStream, TokenTree};
use std::cell::RefCell;

/// What a bare name means to a lowered item.
#[derive(Clone, Default)]
pub(crate) struct Scope {
    /// The levels whose names the item sees, the innermost first: the blocks
    /// that it stands in, up to the module's or the file's own.
    levels: Vec<Vec<TokenTree>>,
    /// The bodies of the item's functions, which come before the levels.
    bodies: Vec<TokenTree>,
    /// Whether the item stands in anything, and not at the top of the file.
    within: bool,
}

/// What a name at one level is.
#[derive(Clone, PartialEq)]
enum Meaning {
    /// A function under `#[lower]`.
    Lowered,
    /// A function without it.
    Plain,
    /// What a `use` names, by its path.
    Used(String),
}

/// All that a name is at one level.
#[derive(Default)]
struct Given {
    /// Each meaning, one for each item that gives it.
    by: Vec<Meaning>,
    /// Whether one of the items is under a `#[cfg(..)]`, so that it may not
    /// be there.
    maybe: bool,
}

thread_local! {
    /// The scope of the item being lowered, if it was found in its file. Its
    /// tokens may not outlive the macro's call, so [`Leave`] takes it away.
    static HERE: RefCell<Option<Scope>> = const { RefCell::new(None) };
    /// A function whose scope nobody has asked for yet. Most call no other,
    /// and to find one takes reading its whole file.
    static LATER: RefCell<Option<TokenStream>> = const { RefCell::new(None) };
    /// What the names asked for so far in the item mean.
    static KNOWN: RefCell<Vec<(String, Result<String, String>)>> =
        const { RefCell::new(Vec::new()) };
    /// The paths by which the item takes a function's lowering.
    static CALLED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The item takes the lowering of the function at `path`, for a call of
/// `callee`, with the arguments `turbo`, `::<..>`, if the call has them: some
/// const parameters nothing else tells. What is asked is whether the callee
/// is that function, by the callee as the call has it, since the path may
/// come from a `use` further out than what the name means.
pub(crate) fn called(path: &str, callee: &str, turbo: &[TokenTree]) {
    let of = match turbo {
        [_, _, _, args @ .., _] => {
            let args = text_of(args);
            let args = args.trim().trim_end_matches(',');
            format!("{path}::same_with::<{args}, _>({callee}::<{args}>)")
        }
        _ => format!("{path}::same({callee})"),
    };
    let check = format!("::txhdl::netlist::same_function({of}, {callee:?});\n");
    CALLED.with(|c| {
        let mut c = c.borrow_mut();
        if !c.contains(&check) {
            c.push(check);
        }
    });
}

/// The function `name` that holds each path of the item to the function
/// whose lowering it gives, or nothing if the item takes none. `consts` are
/// the const parameters of the item, in `<..>`, if it is a function. It has
/// no parameters, whose names could stand before the functions'.
pub(crate) fn checks(name: &str, consts: &str) -> Option<String> {
    let each = CALLED
        .with(|c| std::mem::take(&mut *c.borrow_mut()))
        .concat();
    (!each.is_empty())
        .then(|| format!("#[doc(hidden)] fn {name}{consts}() {{\n{each}}}\n"))
}

/// The hidden type beside the function `item`, an item from its attributes to
/// its body: `name::same(f)` says whether `f` is the function itself, or, for
/// one with const parameters, `name::same_with::<1, 2, _>(f::<1, 2>)`. A
/// function with a parameter that is a type, by `impl Trait` too, or that
/// gives nothing, has neither.
pub(crate) fn beside(item: &[TokenTree]) -> Option<String> {
    let at = item.iter().position(|t| is_ident(t, "fn"))?;
    let name = item.get(at + 1)?.to_string();
    // `pub`, or `pub(..)`, without the `const` of a `pub const fn`.
    let vis = item[..at].iter().position(|t| is_ident(t, "pub"));
    let vis = vis.map_or(String::new(), |p| {
        let within = matches!(&item[p + 1], TokenTree::Group(_));
        text_of(&item[p..=p + usize::from(within)])
    });
    let cfg = cfgs(item, at);
    let mut out = format!(
        "{cfg}#[doc(hidden)]\n#[allow(non_camel_case_types, dead_code)]\n\
         {vis} struct {name} {{}}\n"
    );
    if let Some(same) = same(item, at, &name) {
        out.push_str(&format!(
            "{cfg}#[allow(clippy::all, dead_code)]\nimpl {name} {{\n{same}}}\n"
        ));
    }
    Some(out)
}

/// The attributes that say whether the function whose `fn` is at `item[at]`
/// is there, to stand on what is written beside it.
pub(crate) fn cfgs(item: &[TokenTree], at: usize) -> String {
    attributes(item, at)
        .iter()
        .filter(|a| is_ident(&a[0], "cfg") || of_cfg(a) && has_word(a, "cfg"))
        .map(|a| format!("#[{}]\n", text_of(a)))
        .collect()
}

/// The hidden type beside the function `name` at the top of `ts`.
pub(crate) fn beside_in(ts: &[TokenTree], name: &str) -> Option<String> {
    let at =
        (0..ts.len()).find(|&k| word(ts, k, "fn") && word(ts, k + 1, name))?;
    let begins = ts[..at].iter().rposition(|t| braces(t).is_some());
    beside(&ts[begins.map_or(0, |b| b + 1)..])
}

/// Where the body of the function whose `fn` is at `ts[at]` stands: the first
/// braces behind its whole type, which may have some in it, `U<{ W + 1 }>`.
pub(crate) fn body_at(ts: &[TokenTree], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    (at..ts.len()).find(|&k| {
        if punct_at(ts, k, '<') {
            depth += 1;
        } else if punct_at(ts, k, '>') && !after_dash(ts, k) {
            depth = depth.saturating_sub(1);
        }
        depth == 0 && braces(&ts[k]).is_some()
    })
}

fn same(item: &[TokenTree], at: usize, name: &str) -> Option<String> {
    // All its parameters in `<..>`, the lifetimes among them, and the names
    // of the const ones.
    let (mut all, mut lives, mut names) = (Vec::new(), Vec::new(), Vec::new());
    let mut k = at + 2;
    if punct_at(item, k, '<') {
        let (args, end) = angle_args(item, k);
        k = end;
        for a in &args {
            all.push(text_of(a));
            if punct_at(a, 0, '\'') {
                lives.push(text_of(a));
                continue;
            }
            match a.as_slice() {
                [c, TokenTree::Ident(n), ..] if is_ident(c, "const") => {
                    names.push(n.to_string())
                }
                _ => return None,
            }
        }
    }
    let TokenTree::Group(params) = item.get(k)? else {
        return None;
    };
    let body = body_at(item, at)?;
    if !punct_at(item, k + 1, '-') || has_word(&item[k..body], "impl") {
        return None;
    }
    let end = (k..body).find(|&j| is_ident(&item[j], "where"));
    let end = end.unwrap_or(body);
    // A call from elsewhere has to say the const parameters, as nothing
    // tells them to the lowering, so it says them here too.
    if !names.is_empty() {
        return Some(format!(
            "pub fn same_with<{all}, __F: 'static>(given: __F) -> bool \
             {bounds} {{\n\
             ::txhdl::netlist::one_function(&given, &{name}::<{names}>)\n\
             }}\n",
            all = all.join(", "),
            bounds = text_of(&item[end..body]),
            names = names.join(", ")
        ));
    }
    let types: Option<Vec<String>> = split_commas(params)
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| {
            let colon = (0..p.len()).find(|&j| punct_at(p, j, ':'))?;
            Some(text_of(&p[colon + 1..]))
        })
        .collect();
    let (types, given) = (types?.join(", "), text_of(&item[k + 1..end]));
    let lives = match lives.as_slice() {
        [] => String::new(),
        lives => format!("for<{}> ", lives.join(", ")),
    };
    Some(format!(
        "pub fn same<__F>(given: __F) -> bool\n\
         where __F: {lives}Fn({types}) {given} + Copy + 'static {{\n\
         ::txhdl::netlist::one_function(&given, &{name})\n}}\n"
    ))
}

/// Whether the word `what` stands anywhere in `ts`.
fn has_word(ts: &[TokenTree], what: &str) -> bool {
    ts.iter().any(|t| match t {
        TokenTree::Group(g) => {
            has_word(&g.stream().into_iter().collect::<Vec<_>>(), what)
        }
        t => is_ident(t, what),
    })
}

/// Whether what stands in the brackets of an attribute is `cfg(..)`, or
/// `cfg_attr(..)`, which may be one.
fn of_cfg(attribute: &[TokenTree]) -> bool {
    attribute
        .first()
        .is_some_and(|t| is_ident(t, "cfg") || is_ident(t, "cfg_attr"))
}

/// Takes the scope away when the macro's call ends, whichever way. Tokens are
/// the compiler's, and dropped with the thread, after the call, they panic
/// without end.
pub(crate) struct Leave;

impl Drop for Leave {
    fn drop(&mut self) {
        HERE.with(|h| *h.borrow_mut() = None);
        LATER.with(|l| *l.borrow_mut() = None);
    }
}

/// The item being lowered stands in `scope`.
pub(crate) fn enter(scope: Option<Scope>) {
    HERE.with(|h| *h.borrow_mut() = scope);
    LATER.with(|l| *l.borrow_mut() = None);
    KNOWN.with(|k| k.borrow_mut().clear());
    CALLED.with(|c| c.borrow_mut().clear());
}

/// The item being lowered is the function `item`, which is looked for in its
/// file when it calls another.
pub(crate) fn enter_function(item: &TokenStream) {
    enter(None);
    LATER.with(|l| *l.borrow_mut() = Some(item.clone()));
}

/// The path by which a call of `name` in the item being lowered finds the
/// function's lowering, or why it cannot be told.
pub(crate) fn path_of(name: &str) -> Result<String, String> {
    let known = KNOWN.with(|k| {
        let k = k.borrow();
        k.iter().find(|(n, _)| n == name).map(|(_, p)| p.clone())
    });
    known.unwrap_or_else(|| {
        if let Some(item) = LATER.with(|l| l.borrow_mut().take()) {
            let scope = of(&super::file_tokens(), &item, "fn");
            HERE.with(|h| *h.borrow_mut() = scope);
        }
        let path = HERE.with(|h| match &*h.borrow() {
            Some(scope) => scope.path_of(name),
            None => Ok(name.to_string()),
        });
        KNOWN.with(|k| k.borrow_mut().push((name.to_string(), path.clone())));
        path
    })
}

/// Why a name further out may not be the one that is meant.
const STAR: &str = "a `use` with a `*` further in may bring in another";

impl Scope {
    /// Whether the lowering may take the body of the function `name` from
    /// the top of the file for a call in this item: the item stands there,
    /// and the function is there once and in any case, with no item in its
    /// body that could give a name in it another meaning.
    pub(crate) fn takes(&self, name: &str) -> bool {
        let [top] = self.levels.as_slice() else {
            return false;
        };
        let given = given_at(top, name);
        !self.within
            && !given.maybe
            && given.by == [Meaning::Lowered]
            && !body_has_items(top, name)
    }

    /// The path by which the hidden type of the function `name` is found, or
    /// why there is none. A name that no level gives comes by a glob, or is
    /// not there; Rust says which.
    fn path_of(&self, name: &str) -> Result<String, String> {
        let unclear = |what: &str| {
            Err(format!(
                "`{name}` may not be the function that it looks like here: \
                 {what}. Name it in a `use` of its own beside the unit, or \
                 call it by its path (issue 2344)"
            ))
        };
        if given_within(&self.bodies, name) {
            return unclear(
                "the body of the unit or function has a `fn` or a `use` that \
                 may give the name another meaning",
            );
        }
        // Why a level further in may have another function of the name. Rust
        // takes the innermost, and the hidden type may come from another.
        let mut hidden = None;
        for (k, level) in self.levels.iter().enumerate() {
            let glob = has_glob(level);
            let given = given_at(level, name);
            if given.by.is_empty() {
                if let (Some(why), true) = (hidden, glob) {
                    return unclear(why);
                }
                if glob {
                    hidden = Some(STAR);
                }
                continue;
            }
            if let Some(why) = hidden {
                return unclear(why);
            }
            if given.by.contains(&Meaning::Plain) {
                if given.by.iter().any(|m| *m != Meaning::Plain) {
                    return unclear("it is there more than once");
                }
                return Err(format!(
                    "`{name}` is a function without `#[lower]` here, so the \
                     netlist has nothing for it: put `#[lower]` on it (issue \
                     2344)"
                ));
            }
            if given.maybe {
                // By the name itself Rust finds the one there is, if there
                // is one: no other may come in its place.
                let beyond = &self.levels[k + 1..];
                let other = |l: &Vec<TokenTree>| {
                    has_glob(l) || !given_at(l, name).by.is_empty()
                };
                if glob || beyond.iter().any(other) {
                    return unclear(
                        "it stands under a `#[cfg(..)]`, and another may \
                         come in its place",
                    );
                }
                return Ok(name.to_string());
            }
            return Ok(match given.by.as_slice() {
                [Meaning::Used(path)] => path.clone(),
                _ => name.to_string(),
            });
        }
        Ok(name.to_string())
    }
}

/// The scope of `item` in the tokens of its file, an `impl` or a function by
/// the keyword `key`. If it is not there, as one that a macro writes, or is
/// there twice, so that nothing tells which is meant, it has no levels: then
/// Rust alone finds the functions by their names, and [`checks`] holds them.
pub(crate) fn of(
    file: &[TokenTree],
    item: &TokenStream,
    key: &str,
) -> Option<Scope> {
    let item: Vec<TokenTree> = item.clone().into_iter().collect();
    let at = item.iter().position(|t| is_ident(t, key))?;
    // The bodies of its functions: the braces in those of an `impl`, or the
    // function's own.
    let own = item.last().and_then(braces)?;
    let bodies: Vec<TokenTree> = if key == "impl" {
        let inner = own.stream().into_iter();
        inner.filter(|t| braces(t).is_some()).collect()
    } else {
        vec![TokenTree::Group(own.clone())]
    };
    let mut found = Vec::new();
    let want = (item.len() - at, squeezed(&item[at..]));
    find(file, key, &want, &mut found);
    let mut scope = match (found.len(), found.pop()) {
        (1, Some((mut scope, closed))) if closed != Some(Closed::Macro) => {
            if closed.is_none() {
                scope.levels.push(file.to_vec());
            }
            scope
        }
        _ => Scope::default(),
    };
    scope.bodies = bodies;
    Some(scope)
}

/// What ends the levels that an item sees.
#[derive(Clone, Copy, PartialEq)]
enum Closed {
    /// A module's braces: nothing outside of them is in scope.
    Module,
    /// The arguments of a macro, or its rules, which may put the item
    /// anywhere.
    Macro,
}

/// Every place of the item that has so many tokens and that text, `want`, in
/// `ts`, at any depth, each with the levels inside of `ts` that it sees.
fn find(
    ts: &[TokenTree],
    key: &str,
    want: &(usize, String),
    found: &mut Vec<(Scope, Option<Closed>)>,
) {
    for (k, t) in ts.iter().enumerate() {
        if is_ident(t, key) {
            // As many tokens as the item has.
            let here = ts.get(k..k + want.0);
            if here.is_some_and(|h| squeezed(h) == want.1) {
                found.push((Scope::default(), None));
            }
        }
        let TokenTree::Group(g) = t else { continue };
        let inner: Vec<TokenTree> = g.stream().into_iter().collect();
        let before = found.len();
        find(&inner, key, want, found);
        if found.len() == before {
            continue;
        }
        let of_macro = of_macro(ts, k);
        let of_module = k > 1 && word(ts, k - 2, "mod");
        // No bare name means what stands in these.
        let of_impl = of_methods(ts, k);
        for (scope, closed) in &mut found[before..] {
            scope.within = true;
            if of_macro {
                *closed = Some(Closed::Macro);
            } else if closed.is_none() && !of_impl {
                scope.levels.push(inner.clone());
                *closed = of_module.then_some(Closed::Module);
            }
        }
    }
}

fn braces(t: &TokenTree) -> Option<&Group> {
    match t {
        TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => Some(g),
        _ => None,
    }
}

/// Tokens as text with no spaces, however they were laid out.
fn squeezed(ts: &[TokenTree]) -> String {
    text_of(ts).split_whitespace().collect()
}

/// Whether the group at `ts[k]` is a macro's: `name!{ .. }`, or the rules of
/// `macro_rules! name { .. }`. In `if !{ .. }` it is not.
fn of_macro(ts: &[TokenTree], k: usize) -> bool {
    let words = [
        "if", "while", "match", "return", "in", "else", "break", "yield",
    ];
    let named = |at: usize| {
        matches!(&ts[at], TokenTree::Ident(id)
            if !words.contains(&id.to_string().as_str()))
    };
    k > 1 && punct_at(ts, k - 1, '!') && named(k - 2)
        || k > 2 && punct_at(ts, k - 2, '!') && word(ts, k - 3, "macro_rules")
}

/// Whether the braces at `ts[k]` are those of an `impl` or a trait: one of
/// the words stands in their head, which begins behind a `;` or other braces,
/// and the head is not that of a function, whose type may be `impl Trait`.
fn of_methods(ts: &[TokenTree], k: usize) -> bool {
    let begins = ts[..k]
        .iter()
        .rposition(|t| {
            braces(t).is_some()
                || matches!(t, TokenTree::Punct(p) if p.as_char() == ';')
        })
        .map_or(0, |at| at + 1);
    let head = &ts[begins..k];
    let of_fn = (0..head.len()).any(|j| {
        word(head, j, "fn")
            && matches!(head.get(j + 1), Some(TokenTree::Ident(_)))
    });
    braces(&ts[k]).is_some()
        && !of_fn
        && head
            .iter()
            .any(|t| is_ident(t, "impl") || is_ident(t, "trait"))
}

/// All that `name` is at a level, by the items that stand there.
fn given_at(level: &[TokenTree], name: &str) -> Given {
    let mut given = Given::default();
    for (k, t) in level.iter().enumerate() {
        let here = if is_ident(t, "fn") && word(level, k + 1, name) {
            Some(if lowered(level, k) {
                Meaning::Lowered
            } else {
                Meaning::Plain
            })
        } else if of_use(level, k) {
            used(tree_at(level, k), "", name).map(Meaning::Used)
        } else if is_ident(t, "regmap") && punct_at(level, k + 1, '!') {
            // The functions of a register map, which are lowered.
            let map = &level[k..level.len().min(k + 3)];
            let made = regmap::helpers_in(map);
            made.iter()
                .any(|h| h.name == name)
                .then_some(Meaning::Lowered)
        } else {
            None
        };
        if let Some(here) = here {
            given.by.push(here);
            given.maybe |= attributes(level, k).iter().any(|a| of_cfg(a));
        }
    }
    given
}

/// Whether an import begins at `ts[k]`: a `use` where an item may stand, and
/// not the one of a type, `impl Trait + use<'a>`.
fn of_use(ts: &[TokenTree], k: usize) -> bool {
    let begins = k == 0
        || match &ts[k - 1] {
            TokenTree::Punct(p) => p.as_char() == ';',
            TokenTree::Group(_) => true,
            t => is_ident(t, "pub"),
        };
    is_ident(&ts[k], "use") && begins && !punct_at(ts, k + 1, '<')
}

/// The name of the `const NAME` or the `static NAME` that begins at `ts[k]`,
/// if one does; `*const T` is a type, and `const fn` a function.
fn of_const(ts: &[TokenTree], k: usize) -> Option<String> {
    let of_static = is_ident(&ts[k], "static");
    let of = is_ident(&ts[k], "const") && !(k > 0 && punct_at(ts, k - 1, '*'));
    if !of && !of_static {
        return None;
    }
    // `static mut NAME`.
    let at = k + 1 + usize::from(of_static && word(ts, k + 1, "mut"));
    let TokenTree::Ident(n) = ts.get(at)? else {
        return None;
    };
    let n = n.to_string();
    let other = ["fn", "unsafe", "async", "extern", "mut"];
    (!other.contains(&n.as_str())).then_some(n)
}

/// Whether the function `name` at a level has an item in its body, at any
/// depth.
fn body_has_items(level: &[TokenTree], name: &str) -> bool {
    fn items(ts: &[TokenTree]) -> bool {
        (0..ts.len()).any(|k| match &ts[k] {
            TokenTree::Group(g) => {
                items(&g.stream().into_iter().collect::<Vec<_>>())
            }
            _ => {
                of_use(ts, k)
                    || of_const(ts, k).is_some()
                    || word(ts, k, "fn")
                        && matches!(ts.get(k + 1), Some(TokenTree::Ident(_)))
            }
        })
    }
    let at = (0..level.len())
        .find(|&k| word(level, k, "fn") && word(level, k + 1, name));
    at.and_then(|k| body_at(level, k))
        .is_some_and(|b| items(&level[b..=b]))
}

/// The tree of the `use` at `ts[k]`.
fn tree_at(ts: &[TokenTree], k: usize) -> &[TokenTree] {
    let end = (k..ts.len()).find(|&j| punct_at(ts, j, ';'));
    &ts[k + 1..end.unwrap_or(ts.len())]
}

/// Whether a `use` at this level brings in all that a path has.
fn has_glob(level: &[TokenTree]) -> bool {
    fn star(tree: &[TokenTree]) -> bool {
        tree.iter().any(|t| match t {
            TokenTree::Punct(p) => p.as_char() == '*',
            TokenTree::Group(g) => {
                star(&g.stream().into_iter().collect::<Vec<_>>())
            }
            _ => false,
        })
    }
    (0..level.len()).any(|k| of_use(level, k) && star(tree_at(level, k)))
}

/// Whether anything at any depth in `ts` gives `name` a meaning, or may, by
/// a glob.
fn given_within(ts: &[TokenTree], name: &str) -> bool {
    ts.iter().any(|t| {
        let TokenTree::Group(g) = t else { return false };
        let inner: Vec<TokenTree> = g.stream().into_iter().collect();
        !given_at(&inner, name).by.is_empty()
            || (0..inner.len())
                .any(|k| of_const(&inner, k).is_some_and(|n| n == name))
            || has_glob(&inner)
            || given_within(&inner, name)
    })
}

/// Whether the function whose `fn` is at `ts[k]` is under `#[lower]`, by any
/// path.
fn lowered(ts: &[TokenTree], k: usize) -> bool {
    let of = attributes(ts, k);
    of.iter()
        .any(|a| a.last().is_some_and(|t| is_ident(t, "lower")))
}

/// What stands in the brackets of each attribute of the item whose keyword,
/// `fn` or `use`, is at `ts[k]`.
fn attributes(ts: &[TokenTree], k: usize) -> Vec<Vec<TokenTree>> {
    let mut found = Vec::new();
    let mut k = k;
    while k > 0 {
        match &ts[k - 1] {
            // The file's own, `#![..]`, are of no item.
            TokenTree::Group(g)
                if g.delimiter() == Delimiter::Bracket
                    && k > 1
                    && punct_at(ts, k - 2, '#') =>
            {
                found.push(g.stream().into_iter().collect());
                // The `#` before it.
                k = k.saturating_sub(2);
            }
            // `pub(crate)`, and the name of an ABI.
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                k -= 1
            }
            TokenTree::Literal(_) => k -= 1,
            TokenTree::Ident(id)
                if ["pub", "const", "async", "unsafe", "extern"]
                    .contains(&id.to_string().as_str()) =>
            {
                k -= 1
            }
            _ => break,
        }
    }
    found
}

/// The path by which the tree of a `use` brings `name` in, if it names it:
/// `a::name`, `a::{b, name}` or `a::b as name`. A glob names nothing.
fn used(tree: &[TokenTree], before: &str, name: &str) -> Option<String> {
    // The braces, which stand last.
    if let Some(g) = tree.last().and_then(braces) {
        let before = format!("{before}{}", squeezed(&tree[..tree.len() - 1]));
        return super::split_commas(g)
            .iter()
            .find_map(|part| used(part, &before, name));
    }
    let (path, given) = match tree {
        [path @ .., a, TokenTree::Ident(n)] if is_ident(a, "as") => {
            (path, n.to_string())
        }
        [.., TokenTree::Ident(n)] => (tree, n.to_string()),
        _ => return None,
    };
    // `a::foo::{self}` is `a::foo`.
    let of_self = path.len() == 1 && word(path, 0, "self");
    if of_self && !before.is_empty() {
        let whole = before.trim_end_matches(':');
        let last = whole.rsplit(':').next().unwrap_or(whole);
        let given = if given == "self" { last } else { &given };
        return (given == name).then(|| whole.to_string());
    }
    (given == name).then(|| format!("{before}{}", squeezed(path)))
}
