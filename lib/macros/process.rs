// SPDX-License-Identifier: Apache-2.0
//! A process of a unit as an `async fn` of it (issue 2237).
//!
//! `join!(self.sample(d), self.show(q)).await` in `run` joins two functions
//! of the unit, which stand in an `impl` of its own under `#[lower]`. For
//! the netlist each call is replaced by the function's body, with the ports
//! the call gives in the place of its parameters, and what comes out is read
//! as if it had been written in `run` as an `async` block. The Rust run
//! calls the function. The two agree because the attribute on the function's
//! `impl` rewrites its loops for the reset as the one on `run` does there.
//!
//! The function is found in the unit's file, as a helper is. What cannot be
//! read right is refused by name. That the function read is the one that Rust
//! compiles is checked when `lowered` runs: the attribute on the `impl` has
//! the compiled tokens, and leaves their text in a constant beside the
//! function, with which the text read from the file is compared. The
//! constant has the module too, and the two `impl`s must stand in one: the
//! netlist takes a name in the body as the unit's module has it.
use super::outside::{
    bare, is_group, is_lint, join_at, names_self, shown, word,
};
use super::{
    condition, err, fn_run, is_ident, named, ours, punct_at, restarting,
    split_commas, text_of,
};
use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

/// An `async fn` of an `impl` that names a unit.
struct ProcessFn {
    name: String,
    span: Span,
    /// The type of the `impl`, as written, with no spaces.
    ty: String,
    /// Whether the `impl` is under `#[lower]`.
    marked: bool,
    /// Why it cannot be read as a process, if it cannot.
    fault: Option<String>,
    params: Vec<String>,
    /// Whether it is a `const fn`.
    of_const: bool,
    body: Vec<TokenTree>,
    /// The parameters and the body as text with no spaces.
    text: String,
    /// Where the body stands among the tokens of the `impl`'s braces.
    at: usize,
}

/// What a call of a process becomes.
#[derive(Clone, Copy, PartialEq)]
enum Make {
    /// The function's body, for the netlist.
    Body,
    /// The call in `own_reset(..)`, for the run of a unit with an `rst`.
    OwnReset,
}

/// The unit whose `run` is read, and the functions its file has for it.
struct Reader<'a> {
    unit: &'a [TokenTree],
    fns: Option<Vec<ProcessFn>>,
    make: Make,
    /// The functions whose bodies were read, each with its text.
    read: Vec<(String, String)>,
}

/// `run`'s body for the netlist: each call of a process of the unit, `unit`
/// being its type as `impl Unit for` names it, is the function's body. With
/// it, the statements that check in `lowered` that Rust compiled the
/// functions which were read.
pub(crate) fn inlined(
    body: TokenStream,
    unit: &[TokenTree],
) -> Result<(TokenStream, String), TokenStream> {
    let (ts, read) = read(body, unit, Make::Body)?;
    let checks = read
        .iter()
        .map(|(name, text)| {
            format!(
                "::txhdl::netlist::same_process(name, \"{name}\", \
                 Self::{}, (::core::module_path!(), {}));\n",
                constant(name),
                Literal::string(text)
            )
        })
        .collect();
    Ok((ts, checks))
}

/// The tokens of `impl Unit for X` with each call of a process in `run`
/// told that the unit answers the reset itself: a unit that declares `rst`.
/// The function's loops are rewritten for the reset without knowing that.
pub(crate) fn owning_reset(
    toks: &[TokenTree],
    unit: &[TokenTree],
) -> Result<Vec<TokenTree>, TokenStream> {
    let mut out = toks.to_vec();
    let Some(TokenTree::Group(body)) = out.pop() else {
        return Ok(toks.to_vec());
    };
    let mut bt: Vec<TokenTree> = body.stream().into_iter().collect();
    let run = fn_run(&bt).and_then(|r| braces_after(&bt, r));
    if let Some((at, f)) = run {
        let (ts, _) = read(f.stream(), unit, Make::OwnReset)?;
        bt[at] = braces(ts, f.span());
    }
    out.push(braces(bt.into_iter().collect(), body.span()));
    Ok(out)
}

fn read(
    body: TokenStream,
    unit: &[TokenTree],
    make: Make,
) -> Result<(TokenStream, Vec<(String, String)>), TokenStream> {
    let end = (0..unit.len())
        .find(|&k| is_ident(&unit[k], "where"))
        .unwrap_or(unit.len());
    let mut reader = Reader {
        unit: &unit[..end],
        fns: None,
        make,
        read: Vec::new(),
    };
    let ts: Vec<TokenTree> = body.into_iter().collect();
    let selves = ["self".to_string()];
    let ts = reader.statements(&ts, &selves, &[])?;
    Ok((ts.into_iter().collect(), reader.read))
}

/// `#[lower]` on an `impl` of the unit's own: the loops of its processes
/// restart on a reset, as those written in `run` do (issue 1883), and all
/// else stays as it is written. Beside each process stands its text as it is
/// compiled, before that change, for `lowered` to compare.
pub(crate) fn lower_impl(toks: &[TokenTree]) -> TokenStream {
    let Some(TokenTree::Group(body)) = toks.last() else {
        return err(Span::call_site(), "expected an impl body");
    };
    let mut bt: Vec<TokenTree> = body.stream().into_iter().collect();
    let mut any = false;
    let mut texts = TokenStream::new();
    for f in functions(&bt, "", true) {
        if let Some(why) = &f.fault {
            if holds_processes(&f.body) {
                return err(f.span, &message(&f.name, why));
            }
            continue;
        }
        any = true;
        let ts = restarting(f.body);
        bt[f.at] = braces(ts.into_iter().collect(), bt[f.at].span());
        texts.extend(
            format!(
                "#[doc(hidden)] #[allow(non_upper_case_globals, dead_code)] \
                 pub const {}: (&'static str, &'static str) = \
                 (::core::module_path!(), {});",
                constant(&f.name),
                Literal::string(&f.text)
            )
            .parse::<TokenStream>()
            .unwrap(),
        );
    }
    bt.extend(texts);
    if !any {
        return err(
            Span::call_site(),
            "`#[lower]` stands on `impl Unit<..> for X`, or on an `impl X` \
             that holds a process, an `async fn` that takes `&self`; this \
             is neither (issue 2237)",
        );
    }
    let mut out: Vec<TokenTree> = toks[..toks.len() - 1].to_vec();
    out.push(braces(bt.into_iter().collect(), body.span()));
    with_conditions(out).into_iter().collect()
}

/// The tokens of an `impl` with a `Bit` taken by each `if` in the bodies of
/// its functions (issue 2212), but for a `const fn`, and with each call that
/// the lowering takes for TxHDL's held to be that (issue 2341).
pub(crate) fn with_conditions(mut toks: Vec<TokenTree>) -> Vec<TokenTree> {
    let Some(TokenTree::Group(body)) = toks.last().cloned() else {
        return toks;
    };
    let mut bt: Vec<TokenTree> = body.stream().into_iter().collect();
    let helpers: Vec<String> = crate::HELPERS
        .with(|h| h.borrow().iter().map(|h| h.name.clone()).collect());
    for f in functions(&bt, "", true) {
        if !f.of_const {
            let mut ts = condition::wrapped(f.body.into_iter().collect());
            // What is lowered: `run`, and the processes.
            if f.name == "run" || f.fault.is_none() {
                ts = ours::held(ts, &helpers);
            }
            bt[f.at] = braces(ts, bt[f.at].span());
        }
    }
    toks.pop();
    toks.push(braces(bt.into_iter().collect(), body.span()));
    toks
}

impl Reader<'_> {
    /// The statements of `run` or of an `async` block in it, with the calls
    /// of processes among them replaced. `selves` is `self` and the names
    /// given to it so far, and `stack` the functions this is the body of,
    /// the outermost first. A loop is not looked into: a call in it is no
    /// process of its own.
    fn statements(
        &mut self,
        ts: &[TokenTree],
        selves: &[String],
        stack: &[String],
    ) -> Result<Vec<TokenTree>, TokenStream> {
        let mut selves = selves.to_vec();
        let mut out = Vec::new();
        let mut k = 0;
        while k < ts.len() {
            if is_lint(ts, k) {
                out.extend_from_slice(&ts[k..k + 2]);
                k += 2;
                continue;
            }
            let end = statement_end(ts, k);
            let st = &ts[k..end];
            if names_self(st) {
                selves.push(st[1].to_string());
            }
            out.extend(self.statement(st, &selves, stack)?);
            k = end;
            if punct_at(ts, k, ';') {
                out.push(ts[k].clone());
                k += 1;
            }
        }
        Ok(out)
    }

    fn statement(
        &mut self,
        st: &[TokenTree],
        selves: &[String],
        stack: &[String],
    ) -> Result<Vec<TokenTree>, TokenStream> {
        if let Some((_, next)) = join_at(st, 0) {
            let mut out = self.join(&st[..next], selves, stack)?;
            out.extend_from_slice(&st[next..]);
            return Ok(out);
        }
        let Some((name, args, next)) = call_at(st, selves) else {
            return Ok(st.to_vec());
        };
        let awaited = punct_at(st, next, '.') && word(st, next + 1, "await");
        if awaited && next + 2 == st.len() {
            let mut out =
                self.process(&st[..next], name, args, selves, stack)?;
            if self.make == Make::OwnReset {
                out.extend_from_slice(&st[next..]);
            }
            return Ok(out);
        }
        if !awaited && self.is_process(&name.to_string()) {
            return Err(refused(
                name,
                "is a process and has no `.await`, so the Rust run would not \
                 run it",
            ));
        }
        Ok(st.to_vec())
    }

    /// A join and its arguments, each read as a process.
    fn join(
        &mut self,
        ts: &[TokenTree],
        selves: &[String],
        stack: &[String],
    ) -> Result<Vec<TokenTree>, TokenStream> {
        let Some(TokenTree::Group(g)) = ts.last() else {
            return Ok(ts.to_vec());
        };
        let mut args = Vec::new();
        for (k, arg) in split_commas(g).into_iter().enumerate() {
            if k > 0 {
                args.extend(",".parse::<TokenStream>().unwrap());
            }
            args.extend(self.argument(arg, selves, stack)?);
        }
        let mut ng = Group::new(g.delimiter(), args.into_iter().collect());
        ng.set_span(g.span());
        let mut out = ts[..ts.len() - 1].to_vec();
        out.push(TokenTree::Group(ng));
        Ok(out)
    }

    fn argument(
        &mut self,
        arg: Vec<TokenTree>,
        selves: &[String],
        stack: &[String],
    ) -> Result<Vec<TokenTree>, TokenStream> {
        let inner = bare(arg.clone());
        if matches!(join_at(&inner, 0), Some((_, n)) if n == inner.len()) {
            return self.join(&inner, selves, stack);
        }
        if let Some((name, args, next)) = call_at(&inner, selves) {
            if next == inner.len() {
                let body = self.process(&inner, name, args, selves, stack)?;
                if self.make == Make::OwnReset {
                    return Ok(body);
                }
                let mut out: Vec<TokenTree> = "async"
                    .parse::<TokenStream>()
                    .unwrap()
                    .into_iter()
                    .collect();
                out.push(braces(body.into_iter().collect(), name.span()));
                return Ok(out);
            }
        }
        if let (true, Some(TokenTree::Group(g))) =
            (word(&inner, 0, "async"), inner.last())
        {
            let ts: Vec<TokenTree> = g.stream().into_iter().collect();
            let body = self.statements(&ts, selves, stack)?;
            let mut out = inner[..inner.len() - 1].to_vec();
            out.push(braces(body.into_iter().collect(), g.span()));
            return Ok(out);
        }
        Ok(arg)
    }

    /// Whether the unit has a function of this name that holds a process.
    fn is_process(&mut self, name: &str) -> bool {
        self.found(name).iter().any(|f| holds_processes(&f.body))
    }

    /// The functions of this name in the `impl`s that name the unit.
    fn found(&mut self, name: &str) -> Vec<&ProcessFn> {
        let unit = self.unit;
        let fns = self.fns.get_or_insert_with(|| in_file(unit));
        fns.iter().filter(|f| f.name == name).collect()
    }

    /// A call of a process, `call` its tokens: its body, or the call wrapped.
    fn process(
        &mut self,
        call: &[TokenTree],
        name: &TokenTree,
        args: &Group,
        selves: &[String],
        stack: &[String],
    ) -> Result<Vec<TokenTree>, TokenStream> {
        let called = name.to_string();
        let unit = squeezed(self.unit);
        let make = self.make;
        let found = self.found(&called);
        let f: &ProcessFn = match found.as_slice() {
            [f] => f,
            [] => return Err(refused(name, NOT_FOUND)),
            _ => return Err(refused(name, FOUND_TWICE)),
        };
        if !f.marked {
            return Err(refused(
                name,
                "stands in an `impl` without `#[lower]`, so a reset would not \
                 restart it in the Rust run: put `#[lower]` on that `impl`",
            ));
        }
        if f.ty != unit {
            return Err(refused(
                name,
                &format!(
                    "is a function of `{}`, and the unit is `{unit}`: write \
                     the two alike",
                    f.ty
                ),
            ));
        }
        if let Some(why) = &f.fault {
            return Err(refused(name, why));
        }
        if stack.contains(&called) {
            return Err(refused(
                name,
                "runs itself, and a netlist has no end of it",
            ));
        }
        if make == Make::OwnReset {
            let call = Group::new(
                Delimiter::Parenthesis,
                call.iter().cloned().collect(),
            );
            let mut out: Vec<TokenTree> = "::txhdl::comp::own_reset"
                .parse::<TokenStream>()
                .unwrap()
                .into_iter()
                .collect();
            out.push(TokenTree::Group(call));
            return Ok(out);
        }
        let given = split_commas(args);
        if given.len() != f.params.len() {
            return Err(refused(
                name,
                &format!(
                    "takes {} and is given {}",
                    counted(f.params.len()),
                    given.len()
                ),
            ));
        }
        let mut names: Vec<(String, Vec<TokenTree>)> = Vec::new();
        for (p, a) in f.params.iter().zip(&given) {
            let Some(port) = port_of(a, selves) else {
                return Err(refused(
                    name,
                    &format!(
                        "is given `{}`: a process takes ports of `run` by \
                         their names, `d`, `d.clone()` or `&d`",
                        shown(a)
                    ),
                ));
            };
            if matches!(port.as_slice(), [t] if t.to_string() == *p) {
                continue;
            }
            let root = port[0].to_string();
            if let Some(b) = [p, &root].into_iter().find(|n| binds(&f.body, n))
            {
                return Err(refused(
                    name,
                    &format!(
                        "takes the port `{}` as `{p}`, and gives the name \
                         `{b}` to something else in its body: give one of \
                         them another name",
                        shown(&port)
                    ),
                ));
            }
            names.push((p.clone(), port));
        }
        let body = renamed(&f.body, &names);
        let read = (called.clone(), f.text.clone());
        if !self.read.contains(&read) {
            self.read.push(read);
        }
        let mut stack = stack.to_vec();
        stack.push(called);
        let body = self.statements(&body, &["self".to_string()], &stack)?;
        if !has_loop(&body) {
            return Err(refused(
                name,
                "has no `loop`, so it is no process: a process is a loop that \
                 waits for an edge",
            ));
        }
        // What is wrong in the body is told at the call: the tokens of the
        // file read here have no place the compiler can show.
        Ok(placed(body, name.span()))
    }
}

const NOT_FOUND: &str =
    "is not found: a process is an `async fn` of the unit, in an `impl` under \
     `#[lower]` in the file of the unit, and not one that a macro writes";
const FOUND_TWICE: &str = "is found more than once in this file, so which one \
                           the netlist takes is not known";

/// `self.name(..)` at the head of some tokens, by `self` or a name for it:
/// the name, the arguments, and the place behind them. A child's `run`,
/// `self.kid.run(..)`, is none.
fn call_at<'a>(
    ts: &'a [TokenTree],
    selves: &[String],
) -> Option<(&'a TokenTree, &'a Group, usize)> {
    let (Some(TokenTree::Ident(s)), Some(name), Some(TokenTree::Group(g))) =
        (ts.first(), ts.get(2), ts.get(3))
    else {
        return None;
    };
    (selves.contains(&s.to_string())
        && punct_at(ts, 1, '.')
        && matches!(name, TokenTree::Ident(_))
        && g.delimiter() == Delimiter::Parenthesis)
        .then_some((name, g, 4))
}

/// Where the statement at `ts[k]` ends: at its `;`, or behind the braces of
/// a `loop`, an `if` and the like, which need none.
fn statement_end(ts: &[TokenTree], k: usize) -> usize {
    let label = punct_at(ts, k, '\'') && punct_at(ts, k + 2, ':');
    let first = if label { k + 3 } else { k };
    let block = ["loop", "if", "for", "while", "match", "unsafe"]
        .iter()
        .any(|w| word(ts, first, w))
        || is_group(ts, first, Delimiter::Brace);
    (k..ts.len())
        .find_map(|j| {
            if punct_at(ts, j, ';') {
                return Some(j);
            }
            let more = word(ts, j + 1, "else")
                || punct_at(ts, j + 1, '.')
                || punct_at(ts, j + 1, '?');
            (block && is_group(ts, j, Delimiter::Brace) && !more)
                .then_some(j + 1)
        })
        .unwrap_or(ts.len())
}

/// The port an argument names, `d`, `d.clone()`, `&d` or `side.d`.
fn port_of(arg: &[TokenTree], selves: &[String]) -> Option<Vec<TokenTree>> {
    let mut a = arg;
    if punct_at(a, 0, '&') {
        a = &a[1..];
    }
    if let [head @ .., dot, clone, TokenTree::Group(g)] = a {
        if matches!(dot, TokenTree::Punct(p) if p.as_char() == '.')
            && is_ident(clone, "clone")
            && g.stream().is_empty()
        {
            a = head;
        }
    }
    let path = a.len() % 2 == 1
        && a.iter().enumerate().all(|(k, t)| {
            if k % 2 == 0 {
                matches!(t, TokenTree::Ident(_))
            } else {
                matches!(t, TokenTree::Punct(p) if p.as_char() == '.')
            }
        });
    (path && !selves.contains(&a[0].to_string())).then(|| a.to_vec())
}

/// A function's body with its parameters' names replaced, all at once, by
/// the ports they are given.
///
/// Only a name that stands for itself is replaced: not a field or a method,
/// `self.d` or `x.d()`; not the field a struct or `with!` sets, `d: ..`; not
/// a part of a path, a label, a call or a macro of that name.
fn renamed(
    ts: &[TokenTree],
    names: &[(String, Vec<TokenTree>)],
) -> Vec<TokenTree> {
    let mut out = Vec::with_capacity(ts.len());
    for (k, t) in ts.iter().enumerate() {
        match t {
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                let ts = renamed(&inner, names).into_iter().collect();
                let mut ng = Group::new(g.delimiter(), ts);
                ng.set_span(g.span());
                out.push(TokenTree::Group(ng));
            }
            TokenTree::Ident(id) if stands_alone(ts, k) => {
                match names.iter().find(|(n, _)| *n == id.to_string()) {
                    Some((_, port)) => out.extend(port.iter().cloned()),
                    None => out.push(t.clone()),
                }
            }
            _ => out.push(t.clone()),
        }
    }
    out
}

/// Whether the name at `ts[k]` is one of its own, as `renamed` says.
fn stands_alone(ts: &[TokenTree], k: usize) -> bool {
    let before = |j: usize, c| k >= j && punct_at(ts, k - j, c);
    let after = |j: usize, c| punct_at(ts, k + j, c);
    // `a..d` is a range, and `d` a name in it.
    let field = before(1, '.') && !before(2, '.');
    let path =
        before(1, ':') && before(2, ':') || after(1, ':') && after(2, ':');
    let set = after(1, ':');
    let label = before(1, '\'');
    let called = is_group(ts, k + 1, Delimiter::Parenthesis);
    let macro_ = after(1, '!') && !after(2, '=');
    !(field || path || set || label || called || macro_)
}

/// Whether a body gives a name to something: in a `let`, a `for`, an arm of
/// a `match`, a closure's parameters, or an item of its own.
fn binds(ts: &[TokenTree], name: &str) -> bool {
    // Whether the name is in a pattern, whose groups are patterns too. In
    // braces the `x` of `Beat { x: v }` is a field, and that of `Beat { x }`
    // a name; elsewhere `x: W` is a name with its type.
    fn within(ts: &[TokenTree], name: &str, fields: bool) -> bool {
        ts.iter().enumerate().any(|(k, t)| match t {
            TokenTree::Group(g) => {
                let ts: Vec<TokenTree> = g.stream().into_iter().collect();
                within(&ts, name, g.delimiter() == Delimiter::Brace)
            }
            t => {
                let label = fields && punct_at(ts, k + 1, ':');
                let field = k > 0 && punct_at(ts, k - 1, '.');
                let read = punct_at(ts, k + 1, '.');
                is_ident(t, name) && !(label || field || read)
            }
        })
    }
    let until = |from: usize, stop: &dyn Fn(usize) -> bool| {
        (from..ts.len()).find(|&k| stop(k)).unwrap_or(ts.len())
    };
    ts.iter().enumerate().any(|(k, t)| match t {
        TokenTree::Group(g) => {
            let ts: Vec<TokenTree> = g.stream().into_iter().collect();
            binds(&ts, name)
        }
        t if is_ident(t, "let") => {
            let end = until(k + 1, &|j| {
                let colon = |j| punct_at(ts, j, ':');
                punct_at(ts, j, '=')
                    || punct_at(ts, j, ';')
                    || colon(j) && !colon(j + 1) && !colon(j - 1)
            });
            within(&ts[k + 1..end], name, false)
        }
        t if is_ident(t, "for") => {
            let end = until(k + 1, &|j| word(ts, j, "in"));
            within(&ts[k + 1..end], name, false)
        }
        t if ["const", "static"].iter().any(|w| is_ident(t, w)) => {
            word(ts, k + 1, name)
        }
        // A function written in the body: its name and its parameters.
        t if is_ident(t, "fn") => {
            let end = until(k + 1, &|j| is_group(ts, j, Delimiter::Brace));
            within(&ts[k + 1..end], name, false)
        }
        // `=>`: the pattern before it, back to the arm before that, which
        // ends with a comma or with the braces behind its own `=>`. Other
        // braces are the pattern's, `Beat { x, .. } =>`.
        TokenTree::Punct(p)
            if p.as_char() == '=' && punct_at(ts, k + 1, '>') =>
        {
            let from = (0..k)
                .rev()
                .find_map(|j| {
                    let arrow =
                        punct_at(ts, j, '=') && punct_at(ts, j + 1, '>');
                    let body = is_group(ts, j + 2, Delimiter::Brace);
                    match (punct_at(ts, j, ','), arrow) {
                        (true, _) => Some(j + 1),
                        (_, true) => Some(j + 2 + usize::from(body)),
                        _ => None,
                    }
                })
                .unwrap_or(0);
            within(&ts[from.min(k)..k], name, false)
        }
        // A closure's `|a, b|`, where no value stands before the bar.
        TokenTree::Punct(p) if p.as_char() == '|' => {
            let opens = k == 0
                || word(ts, k - 1, "move")
                || matches!(&ts[k - 1], TokenTree::Punct(q)
                    if q.as_char() != '|'
                        && (q.as_char() != '>'
                            || k > 1 && punct_at(ts, k - 2, '=')));
            opens && {
                let end = until(k + 1, &|j| punct_at(ts, j, '|'));
                within(&ts[k + 1..end], name, false)
            }
        }
        _ => false,
    })
}

/// The functions of the `impl`s that name the unit, in the file the macro
/// is called from.
fn in_file(unit: &[TokenTree]) -> Vec<ProcessFn> {
    let file = Span::call_site().local_file();
    let text = file.and_then(|p| std::fs::read_to_string(p).ok());
    let ts = text.and_then(|t| t.parse::<TokenStream>().ok());
    let mut out = Vec::new();
    if let Some(ts) = ts {
        let ts: Vec<TokenTree> = ts.into_iter().collect();
        impls(&ts, &head(unit), &mut out);
    }
    out
}

/// Finds the `impl`s of a type of this name among a file's tokens, in its
/// modules and functions too, but not in what a macro is given.
fn impls(ts: &[TokenTree], unit: &str, out: &mut Vec<ProcessFn>) {
    let mut k = 0;
    while k < ts.len() {
        // `-> impl Trait` is a type.
        let starts = word(ts, k, "impl")
            && !(k > 0 && punct_at(ts, k - 1, '>'))
            && !(k > 0 && punct_at(ts, k - 1, ':'));
        if starts {
            let Some((b, body)) = braces_after(ts, k) else {
                return;
            };
            if let Some(ty) = own_type(&ts[k + 1..b]) {
                if head(ty) == unit {
                    let attrs = attributes_before(ts, k);
                    let bt: Vec<TokenTree> =
                        body.stream().into_iter().collect();
                    let marked = attrs.iter().any(is_lower);
                    let bad =
                        attrs.iter().find(|a| !is_lower(a) && !harmless(a));
                    for mut f in functions(&bt, &squeezed(ty), marked) {
                        if let Some(a) = bad {
                            f.fault.get_or_insert(attributed(a));
                        }
                        out.push(f);
                    }
                }
            }
            k = b + 1;
            continue;
        }
        if let TokenTree::Group(g) = &ts[k] {
            let of_macro = k > 0 && punct_at(ts, k - 1, '!')
                || k > 1 && punct_at(ts, k - 2, '!');
            if g.delimiter() == Delimiter::Brace && !of_macro {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                impls(&inner, unit, out);
            }
        }
        k += 1;
    }
}

/// The braces of the item at `ts[k]`, and their place: not those in the
/// arguments of a type, `U<{ N }>`.
fn braces_after(ts: &[TokenTree], k: usize) -> Option<(usize, &Group)> {
    let mut depth = 0i32;
    for (j, t) in ts.iter().enumerate().skip(k) {
        match t {
            TokenTree::Group(g)
                if depth == 0 && g.delimiter() == Delimiter::Brace =>
            {
                return Some((j, g))
            }
            _ if punct_at(ts, j, '<') => depth += 1,
            _ if punct_at(ts, j, '>') && !named::after_dash(ts, j) => {
                depth -= 1
            }
            _ => {}
        }
    }
    None
}

/// The type of an `impl` of its own, from the tokens between `impl` and its
/// braces, without its parameters and its `where`; nothing for a trait's.
fn own_type(ts: &[TokenTree]) -> Option<&[TokenTree]> {
    let mut depth = 0i32;
    let (mut from, mut to) = (0, ts.len());
    for k in 0..ts.len() {
        if punct_at(ts, k, '<') {
            depth += 1;
        } else if punct_at(ts, k, '>') && !named::after_dash(ts, k) {
            depth -= 1;
            if depth == 0 && punct_at(ts, 0, '<') && from == 0 {
                from = k + 1;
            }
        } else if depth == 0 && is_ident(&ts[k], "for") {
            return None;
        } else if depth == 0 && is_ident(&ts[k], "where") {
            to = k;
            break;
        }
    }
    (from < to).then(|| &ts[from..to])
}

/// The name of a type without its path and its arguments.
fn head(ty: &[TokenTree]) -> String {
    let end = (0..ty.len())
        .find(|&k| punct_at(ty, k, '<'))
        .unwrap_or(ty.len());
    let last = ty[..end].iter().rev().find_map(|t| match t {
        TokenTree::Ident(id) => Some(id.to_string()),
        _ => None,
    });
    last.unwrap_or_default()
}

/// The functions among the tokens of an `impl`'s braces.
fn functions(ts: &[TokenTree], ty: &str, marked: bool) -> Vec<ProcessFn> {
    let mut out = Vec::new();
    let mut from = 0;
    for k in 0..ts.len() {
        // An item ends with `;` or with its braces, a macro's call too.
        let braced = k >= from && is_group(ts, k, Delimiter::Brace);
        if punct_at(ts, k, ';') || braced {
            from = from.max(k + 1);
        }
        if !word(ts, k, "fn") || k < from {
            continue;
        }
        let Some(name @ TokenTree::Ident(_)) = ts.get(k + 1) else {
            continue;
        };
        let Some((at, body)) = braces_after(ts, k) else {
            break;
        };
        let (fault, params) = signature(ts, from, k, at);
        let text = squeezed(&ts[k + 2..=at]);
        out.push(ProcessFn {
            name: name.to_string(),
            span: name.span(),
            ty: ty.to_string(),
            marked,
            fault,
            params,
            of_const: ts[from..k].iter().any(|t| is_ident(t, "const")),
            body: body.stream().into_iter().collect(),
            text,
            at,
        });
        from = at + 1;
    }
    out
}

/// Why the function whose `fn` is at `ts[k]`, its item beginning at
/// `ts[from]` and its body at `ts[at]`, is no process, if it is none; and
/// the names of its parameters.
fn signature(
    ts: &[TokenTree],
    from: usize,
    k: usize,
    at: usize,
) -> (Option<String>, Vec<String>) {
    let mut head = from;
    while punct_at(ts, head, '#') {
        // `#![..]` at the head of the `impl` is one for all of it.
        let at = head + 1 + usize::from(punct_at(ts, head + 1, '!'));
        if let Some(TokenTree::Group(a)) = ts.get(at) {
            if !harmless(a) {
                return (Some(attributed(a)), Vec::new());
            }
        }
        head = at + 1;
    }
    let no = |why: &str| (Some(why.to_string()), Vec::new());
    let words: Vec<String> = ts[head..k]
        .iter()
        .filter(|t| matches!(t, TokenTree::Ident(_)))
        .map(|t| t.to_string())
        .filter(|w| w != "pub")
        .collect();
    if words != ["async"] {
        return no("is no plain `async fn`, and a process is one");
    }
    let Some(TokenTree::Group(params)) = ts.get(k + 2) else {
        return no(
            "has generic parameters of its own, which the netlist does not \
             read: the unit's own are there for it to use",
        );
    };
    if k + 3 != at {
        return no("has a return type or a `where`, and a process has neither");
    }
    let mut ps = super::split_type_commas(params).into_iter();
    let of_self = ps.next().unwrap_or_default();
    if squeezed(&of_self) != "&self" {
        return no(
            "does not take `&self`: two processes of a unit cannot both hold \
             it by `&mut self`, and a register is set by `&self`",
        );
    }
    let mut names = Vec::new();
    for p in ps {
        let p = &p[usize::from(word(&p, 0, "mut"))..];
        match p {
            [n @ TokenTree::Ident(_), ..] if punct_at(p, 1, ':') => {
                names.push(n.to_string())
            }
            _ => {
                return no("takes a parameter apart: a port of a process is \
                     `name: In<T>`")
            }
        }
    }
    (None, names)
}

/// The attributes that stand before `ts[k]`.
fn attributes_before(ts: &[TokenTree], k: usize) -> Vec<Group> {
    let mut out = Vec::new();
    let mut k = k;
    while k >= 2 && punct_at(ts, k - 2, '#') {
        if let TokenTree::Group(g) = &ts[k - 1] {
            out.push(g.clone());
        }
        k -= 2;
    }
    out
}

/// `#[lower]`, by any path.
fn is_lower(attr: &Group) -> bool {
    let ts: Vec<TokenTree> = attr.stream().into_iter().collect();
    ts.last().is_some_and(|t| is_ident(t, "lower"))
}

/// Whether an attribute says nothing that the netlist has to know: a
/// comment, or a word for a lint. `#[cfg(..)]` may take the function away.
fn harmless(attr: &Group) -> bool {
    let first = attr.stream().into_iter().next();
    ["doc", "allow", "expect", "warn", "deny", "inline"]
        .iter()
        .any(|w| first.as_ref().is_some_and(|t| is_ident(t, w)))
}

fn attributed(attr: &Group) -> String {
    let ts: Vec<TokenTree> = attr.stream().into_iter().collect();
    format!(
        "stands under `#[{}]`, which the netlist does not see",
        shown(&ts)
    )
}

/// Whether some tokens hold a loop, or a join, which holds loops.
fn holds_processes(ts: &[TokenTree]) -> bool {
    has_loop(ts) || (0..ts.len()).any(|k| join_at(ts, k).is_some())
}

fn has_loop(ts: &[TokenTree]) -> bool {
    ts.iter().any(|t| match t {
        TokenTree::Group(g) => {
            let ts: Vec<TokenTree> = g.stream().into_iter().collect();
            has_loop(&ts)
        }
        t => is_ident(t, "loop"),
    })
}

fn placed(ts: Vec<TokenTree>, span: Span) -> Vec<TokenTree> {
    ts.into_iter()
        .map(|t| match t {
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                let ts = placed(inner, span).into_iter().collect();
                let mut ng = Group::new(g.delimiter(), ts);
                ng.set_span(span);
                TokenTree::Group(ng)
            }
            mut t => {
                t.set_span(span);
                t
            }
        })
        .collect()
}

fn braces(ts: TokenStream, span: Span) -> TokenTree {
    let mut g = Group::new(Delimiter::Brace, ts);
    g.set_span(span);
    TokenTree::Group(g)
}

/// The constant that holds the module and the text of a process as Rust
/// compiled it.
fn constant(name: &str) -> String {
    format!("__TXHDL_PROCESS_{name}")
}

/// Tokens as text with no spaces, to compare what was written, however it
/// was laid out.
fn squeezed(ts: &[TokenTree]) -> String {
    text_of(ts).split_whitespace().collect()
}

fn counted(n: usize) -> String {
    match n {
        0 => "no port".to_string(),
        1 => "one port".to_string(),
        n => format!("{n} ports"),
    }
}

fn message(name: &str, why: &str) -> String {
    // The message becomes a string literal, as in `outside`.
    format!("`self.{name}(..)` {why} (issue 2237)").replace('\\', "\\\\")
}

fn refused(name: &TokenTree, why: &str) -> TokenStream {
    err(name.span(), &message(&name.to_string(), why))
}
