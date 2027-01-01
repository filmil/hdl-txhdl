// SPDX-License-Identifier: Apache-2.0
//! A process of several waits, lowered to a state machine (issue 501).
//!
//! A loop body that waits more than once is cut at its waits into
//! segments, one per wait, and the segments are the states of a
//! machine: a hidden register, `at_wait`, holds the number of the
//! wait the process is at, and each segment's statements happen at
//! the edge when the register holds its number and the wait's own
//! condition holds. The register then moves to the next wait, and
//! after the last it moves back to the first, which is the loop.
//!
//! What a segment may hold is what a loop of one wait may hold after
//! its wait, with the differences a state brings:
//!
//! * a register is driven inside the state's arm, so it changes only
//!   at the edge that leaves the state;
//! * a `send` offers while the process is in the state and its wait's
//!   condition holds, so `valid` is the state's condition, and a
//!   channel sent from several states offers the state's data;
//! * a receive takes in its state alone, so `ready` is the state's
//!   condition;
//! * an output port keeps what a state set until a state sets it
//!   again, as the run's wire does, so it is held in a register the
//!   unit does not declare, `<port>_held`, set in the state's arm; the
//!   port is the state's expression while the state is about to leave
//!   and the register otherwise, which is the run's wire seen a cycle
//!   ahead, as every wire of the netlist is;
//! * a `let` is a wire too, and a wire computed in one state is not
//!   what it was by the next, so a name bound in one segment is not
//!   read in a later one; what crosses a wait is held in a register.
//!
//! A `for` whose body waits is a counted loop: its states once, and a
//! register the unit does not declare counting the turns, so its
//! bound may be anything `lowered` can evaluate. A body whose waits
//! are all under `if` may take no edge on a turn, so such a loop is
//! unrolled instead, a state per turn, and its bounds are written
//! out. A `for` that does not wait is left to the state's own
//! lowering.
//!
//! A wait under `if` is a state with a way around it: the state before
//! the `if` goes to the wait inside when the condition holds at its
//! edge and past the `if` otherwise, so its next value is a choice.
//! What sits in an arm before its wait happens in the state before
//! the `if`, under the arm's condition; what follows the `if` happens
//! in every state the `if` can end in, and is lowered once for all of
//! them, under the union of their conditions.
//!
//! Every wait is on one clock and one edge, since the machine is one
//! clocked block.
use super::{
    assigned_var, ebin, ename, err, inline_name, is_ident, lower_stmts,
    path_colon, stmts_of, tr, Cx, DYN, RAW,
};
use proc_macro::{
    Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream,
    TokenTree,
};

/// What a register the netlist adds and the unit does not declare
/// holds, so that a field of the same name is refused with words that
/// say so (#1888).
pub(crate) enum Hidden {
    /// The wait a loop of several waits is at.
    Wait,
    /// The count of a `for` whose body waits.
    Counter,
    /// What the named output port was last set to.
    Held(String),
    /// What the named `#[axi]` port offers while it waits for `ready`.
    Axi(String),
}

impl Hidden {
    /// The start of the message for a field that takes its name.
    pub(crate) fn what(&self) -> String {
        match self {
            Hidden::Wait => "the loop waits more than once, so the netlist \
                             keeps the wait it is at in a register"
                .to_string(),
            Hidden::Counter => "the loop counts a `for` whose body waits, so \
                                the netlist keeps its count in a register"
                .to_string(),
            Hidden::Held(port) => format!(
                "the loop waits more than once, so the netlist keeps what \
                 port `{port}` was last set to in a register"
            ),
            Hidden::Axi(port) => format!(
                "`#[axi]` port `{port}` holds its offer while it waits for \
                 `ready`, so the netlist keeps that in a register"
            ),
        }
    }
}

/// The name of the hidden register of the `k`th process of several
/// waits in a unit, counted from one.
pub(crate) fn reg_name(k: usize) -> String {
    if k == 1 {
        "at_wait".to_string()
    } else {
        format!("at_wait{k}")
    }
}

/// A binary literal of `w` bits holding `v`.
fn bits(w: usize, v: usize) -> String {
    format!("NlE::Bits({w}, \"{:0>w$b}\".to_string())", v, w = w)
}

/// The text of a statement, as `lower_stmts` reads it: the tokens
/// written out with nothing between them.
fn text(ts: &[TokenTree]) -> String {
    ts.iter()
        .map(|t| t.to_string())
        .collect::<Vec<_>>()
        .join("")
}

/// The source of an expression, for what reads it as Rust again: with
/// spaces, so that `n as u32` is not one word (issue 2158).
fn source(ts: &[TokenTree]) -> String {
    ts.iter().cloned().collect::<TokenStream>().to_string()
}

/// Whether a statement is a wait: it ends in `.await`.
pub(crate) fn is_wait(ts: &[TokenTree]) -> bool {
    text(ts).ends_with(".await")
}

/// The expression a drive of `net` assigns, if `s` is such a drive:
/// the text between the target and the closing parenthesis.
fn drive_of<'a>(s: &'a str, net: &str) -> Option<&'a str> {
    let head = format!("NlS::Drive(NlT::Name(\"{net}\".to_string()), ");
    s.strip_prefix(&head).and_then(|r| r.strip_suffix(')'))
}

/// The net a drive assigns, if `s` is a drive of a plain name.
fn driven(s: &str) -> Option<&str> {
    let r = s.strip_prefix("NlS::Drive(NlT::Name(\"")?;
    let end = r.find('"')?;
    Some(&r[..end])
}

/// The first identifier among `ts`, at any depth, that is one of
/// `names`, unless it follows a `.`, which makes it a field or a
/// method rather than a name of the body, or is followed by a single
/// `:`, which makes it a field's name in a struct literal or pattern,
/// `addr: value`, and not a use (issue 1024). The shorthand `Issue {
/// addr, .. }` is a use, and is still found.
fn first_use(ts: &[TokenTree], names: &[String]) -> Option<(String, Span)> {
    // After a `.` it is a field's or a method's, after a `::` or before one
    // a path's, and after an `as` a type's.
    let mut other = false;
    for (k, t) in ts.iter().enumerate() {
        match t {
            TokenTree::Ident(i)
                if !other
                    && !names_a_field(&ts[k + 1..])
                    && !path_colon(ts, k + 1) =>
            {
                let s = i.to_string();
                if names.contains(&s) {
                    return Some((s, i.span()));
                }
            }
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                if let Some(u) = first_use(&inner, names) {
                    return Some(u);
                }
            }
            _ => {}
        }
        other = is_ident(t, "as")
            || matches!(t, TokenTree::Punct(p)
                // The dot of a range, `..n`, is no field's.
                if (p.as_char() == '.' && !dot_before(ts, k))
                    || (p.as_char() == ':' && k > 0 && path_colon(ts, k - 1)));
    }
    None
}

/// Whether the token before `ts[k]` is a dot.
fn dot_before(ts: &[TokenTree], k: usize) -> bool {
    k > 0 && matches!(&ts[k - 1], TokenTree::Punct(p) if p.as_char() == '.')
}

/// Whether the tokens after an identifier make it a field's name, as
/// `name: value` does: a single `:`, and not the first of a path's two,
/// which comes joined to the second.
fn names_a_field(rest: &[TokenTree]) -> bool {
    match rest.first() {
        Some(TokenTree::Punct(p)) => {
            p.as_char() == ':' && p.spacing() == Spacing::Alone
        }
        _ => false,
    }
}

/// The names a `let` statement binds, `mut` or not: one, or those of a
/// tuple, at any depth; and how many of its tokens come before what it
/// binds them to.
fn bound_by(ts: &[TokenTree]) -> (Vec<String>, usize) {
    fn names(ts: &[TokenTree], out: &mut Vec<String>) {
        for t in ts {
            match t {
                TokenTree::Ident(i) if !is_ident(t, "mut") => {
                    out.push(i.to_string())
                }
                TokenTree::Group(g) => {
                    let inner: Vec<TokenTree> =
                        g.stream().into_iter().collect();
                    names(&inner, out);
                }
                _ => {}
            }
        }
    }
    if ts.len() < 2 || !is_ident(&ts[0], "let") {
        return (Vec::new(), 0);
    }
    let at = |c: char| {
        ts.iter()
            .position(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == c))
    };
    let eq = at('=').unwrap_or(ts.len());
    // A type may stand between the names and the `=`.
    let end = at(':').unwrap_or(eq).min(eq);
    let mut out = Vec::new();
    names(&ts[1..end], &mut out);
    (out, (eq + 1).min(ts.len()))
}

/// A path: the conditions of the `if` arms a statement sits under,
/// each as the tokens of a condition and whether it is the failure of
/// that condition, which is what the arms below it and the way past
/// an `if` with no `else` are under. A wait begins a new path, so the
/// conditions of one are all read in the turn of the state it is of.
type Path = Vec<(Cond, bool)>;

/// The condition of an `if` that waits, or of a `for` that does: its
/// tokens, and its number among the body's conditions.
#[derive(Clone)]
struct Cond {
    at: usize,
    ts: Vec<TokenTree>,
}

/// What happens in a state: a statement, or the reading of a condition
/// where its `if` stands, which writes nothing (issue 2196).
#[derive(Clone)]
enum Item {
    Stmt(Vec<TokenTree>),
    Reads(Cond),
}

/// What the names of a condition stood for where its `if` stands, and the
/// states that were open there. It is translated in more places than one,
/// for each statement and each state behind it, where the state's own
/// names are gone or are another's (issue 2196).
struct Read {
    names: Vec<(String, String)>,
    states: Vec<usize>,
}

/// Whether a path is the way past every `if` on it: only failures, so
/// that the state's default next covers it once the branches taken
/// on the conditions come first.
fn fallthrough(p: &Path) -> bool {
    p.iter().all(|(_, failed)| *failed)
}

/// One state of the machine: the wait that opens it, the statements
/// that happen in it alone, each under its path, the branches an `if`
/// opened from here, each to the state its wait made, and the state
/// after them all.
struct State {
    wait: Vec<TokenTree>,
    items: Vec<(Path, Item)>,
    branches: Vec<(Path, usize)>,
    next: Option<usize>,
}

/// Statements that several states share: what follows an `if` whose
/// arms end in different states, or that has no `else`. Each member
/// is a state with the path it is under there, and the statements
/// are lowered once, under the union of the members' conditions,
/// rather than once per member (issue 596).
struct Tail {
    members: Vec<(usize, Path)>,
    items: Vec<Item>,
}

/// The states and the tails in the order the body makes them, which
/// is the order they are lowered in, so that a name bound in one is
/// known to the next.
enum Piece {
    State(usize),
    Tail(usize),
}

/// The conjunction of a path, `(a) && !(b)`, in state `k`, each condition
/// with its names as they stood where it was read. A value read then is an
/// expression of that turn's nets, so in the turn of another state it
/// would be another value, and is refused.
fn conj(
    path: &Path,
    k: usize,
    read: &[Option<Read>],
) -> Result<String, String> {
    let mut all: Option<String> = None;
    for (c, failed) in path {
        let names = match read.get(c.at) {
            Some(Some(r)) if r.states.contains(&k) => &r.names,
            _ => {
                return Err(format!(
                    "the condition `{}` is read in a turn that is not its \
                     own: keep it in a register",
                    source(&c.ts)
                ))
            }
        };
        let e = tr(&c.ts, names)?;
        let e = if *failed {
            format!("NlE::Not(Box::new({e}))")
        } else {
            e
        };
        all = Some(match all {
            None => e,
            Some(a) => ebin("&&", &a, &e),
        });
    }
    all.ok_or_else(|| "empty expression".to_string())
}

/// Whether every condition of a path has been read by now. One read in a
/// tail, which several states share, is read after those states.
fn all_read(path: &Path, read: &[Option<Read>]) -> bool {
    path.iter()
        .all(|(c, _)| matches!(read.get(c.at), Some(Some(_))))
}

/// `subst` as it stands, for a condition that reads some of its names. A
/// Rust variable's value is taken now, into a variable that nothing assigns
/// to, whose code goes onto `code`.
fn taken_names(
    ts: &[TokenTree],
    subst: &[(String, String)],
    code: &mut Vec<String>,
) -> Vec<(String, String)> {
    let mut names = subst.to_vec();
    for k in 0..names.len() {
        let (n, v) = names[k].clone();
        // A name bound again hides the one before it.
        let hidden = names[k + 1..].iter().any(|(m, _)| *m == n);
        if !v.starts_with("__l_") || hidden {
            continue;
        }
        if first_use(ts, std::slice::from_ref(&n)).is_some() {
            let at = format!("__l_{}", inline_name("cond", "v"));
            code.push(format!("{RAW}let {at}: NlE = {v};"));
            names[k].1 = format!("{at}.clone()");
        }
    }
    names
}

/// The arms of `if c { .. } else if d { .. } else { .. }`: each arm's
/// condition, none for the `else`, and its body's tokens; nothing if
/// `st` is not an `if`.
fn if_parts(
    st: &[TokenTree],
) -> Option<Vec<(Option<Vec<TokenTree>>, Vec<TokenTree>)>> {
    if st.is_empty() || !is_ident(&st[0], "if") {
        return None;
    }
    let brace = |t: &TokenTree| {
        matches!(t, TokenTree::Group(g)
                if g.delimiter() == Delimiter::Brace)
    };
    let mut arms = Vec::new();
    let mut i = 0;
    loop {
        let b = st[i + 1..].iter().position(brace)?;
        if b == 0 {
            return None;
        }
        let cond = st[i + 1..i + 1 + b].to_vec();
        let TokenTree::Group(g) = &st[i + 1 + b] else {
            return None;
        };
        arms.push((Some(cond), g.stream().into_iter().collect()));
        i += 2 + b;
        match (st.get(i), st.get(i + 1)) {
            (Some(e), Some(f)) if is_ident(e, "else") && is_ident(f, "if") => {
                i += 1;
            }
            (Some(e), Some(TokenTree::Group(g)))
                if is_ident(e, "else") && brace(&st[i + 1]) =>
            {
                arms.push((None, g.stream().into_iter().collect()));
                return Some(arms);
            }
            (None, _) => return Some(arms),
            _ => return None,
        }
    }
}

/// Whether two sets of open states are the same states under the
/// same paths.
fn same_members(a: &[(usize, Path)], b: &[(usize, Path)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((s, p), (t, q))| s == t && same_path(p, q))
}

/// What the walk builds: the states, the tails, their order, and the
/// counters of the `for` loops that wait, each a register the unit
/// does not declare, with its name and the Rust of its width. The
/// counters are numbered from `first`, the count the unit's earlier
/// processes have, so two processes' counters are two registers
/// (#1893).
struct Plan {
    states: Vec<State>,
    tails: Vec<Tail>,
    order: Vec<Piece>,
    counters: Vec<(String, String)>,
    first: usize,
    /// What the open blocks of the body have bound, so far.
    locals: Vec<Local>,
    /// How many conditions the paths have.
    conds: usize,
}

impl Plan {
    /// The condition `ts`, read where the walk is, in the `open` states.
    fn cond(&mut self, ts: &[TokenTree], open: &[(usize, Path)]) -> Cond {
        let c = Cond {
            at: self.conds,
            ts: ts.to_vec(),
        };
        self.conds += 1;
        push_item(self, open, Item::Reads(c.clone()));
        c
    }
}

/// A name that the body binds and the netlist's own code does not know: a
/// `let`'s, or the counter that stands for a loop's variable.
struct Local {
    name: String,
    /// What it is, for a message: "the `let` `n`".
    what: String,
    /// The one register its value reads, if it reads one.
    register: Option<String>,
}

/// What a `let` binds, `mut` or not, one name or a tuple's.
fn locals_of(st: &[TokenTree]) -> Vec<Local> {
    let (names, _) = bound_by(st);
    names
        .into_iter()
        .map(|name| Local {
            what: format!("the `let` `{name}`"),
            name,
            register: register_read(st),
        })
        .collect()
}

/// A statement into every open state: the one state's items when the
/// walk is in one, otherwise the tail those states share, the last
/// piece's if it is for them or a new one.
fn push_item(plan: &mut Plan, open: &[(usize, Path)], st: Item) {
    if let [(s, p)] = open {
        plan.states[*s].items.push((p.clone(), st));
        return;
    }
    let same = match plan.order.last() {
        Some(Piece::Tail(t)) => same_members(&plan.tails[*t].members, open),
        _ => false,
    };
    if !same {
        plan.order.push(Piece::Tail(plan.tails.len()));
        plan.tails.push(Tail {
            members: open.to_vec(),
            items: Vec::new(),
        });
    }
    plan.tails.last_mut().unwrap().items.push(st);
}

/// `name.set(e)` as tokens, a drive of a register the unit does not
/// declare, which the lowering reads as any register's.
fn set_stmt(name: &str, e: &[TokenTree], span: Span) -> Vec<TokenTree> {
    let mut g = Group::new(Delimiter::Parenthesis, e.iter().cloned().collect());
    g.set_span(span);
    let mut dot = Punct::new('.', Spacing::Alone);
    dot.set_span(span);
    vec![
        TokenTree::Ident(Ident::new(name, span)),
        TokenTree::Punct(dot),
        TokenTree::Ident(Ident::new("set", span)),
        TokenTree::Group(g),
    ]
}

/// A `for` that waits, as a counted loop rather than unrolled (issue
/// 602): a register the unit does not declare counts the turns.
/// Entering the loop sets it to the low bound; the statements before
/// the body's first wait happen in the state before, with the
/// variable read as the low bound; the body's states read the
/// variable as the counter; the body's last state goes back to its
/// first while the counter is short of the last value, adding one,
/// the set-up statements happening there with the variable read as
/// the counter plus one; otherwise it goes on.
fn walk_for(
    plan: &mut Plan,
    var: &str,
    range: &[TokenTree],
    body: &[TokenTree],
    open: Vec<(usize, Path)>,
    span: Span,
) -> Result<Vec<(usize, Path)>, TokenStream> {
    // The bounds: `lo..hi` or `lo..=hi`, as tokens the netlist
    // evaluates when `lowered` runs, so a const parameter will do.
    let is_dot =
        |t: &TokenTree| matches!(t, TokenTree::Punct(p) if p.as_char() == '.');
    let dots = (0..range.len().saturating_sub(1))
        .find(|&i| is_dot(&range[i]) && is_dot(&range[i + 1]))
        .ok_or_else(|| {
            err(
                span,
                "a `for` in a lowered body goes over a range, `lo..hi`",
            )
        })?;
    let lo: Vec<TokenTree> = range[..dots].to_vec();
    let punct = |t: Option<&TokenTree>, c: char| {
        matches!(t, Some(TokenTree::Punct(p))
                if p.as_char() == c)
    };
    let mut after = dots;
    while punct(range.get(after), '.') {
        after += 1;
    }
    let closed = punct(range.get(after), '=');
    if closed {
        after += 1;
    }
    // As the integers they are, where Rust compares them, and with a
    // register's `.raw()` off, where the netlist counts with them.
    let (lo_int, hi_int) = (uncast(lo), uncast(range[after..].to_vec()));
    let (lo, hi) = (unwrapped(lo_int.clone()), unwrapped(hi_int.clone()));
    if lo.is_empty() || hi.is_empty() {
        return Err(err(
            span,
            "a `for` that waits needs both bounds, `lo..hi`",
        ));
    }
    // The last value the counter takes: `hi` itself for `..=`, one
    // less otherwise. The less one goes under a computed bound's
    // `.raw()`, where it is the bound's own arithmetic; it is read only
    // once the range is known to hold a value, so it does not wrap.
    let last_text = match (closed, before_raw(&hi)) {
        (true, _) => format!("({})", source(&hi)),
        (false, Some(n)) => format!("(({}) - 1).raw()", source(&hi[..n])),
        (false, None) => format!("(({}) - 1)", source(&hi)),
    };
    // The same for the lowering: the last value of a bound that is still
    // an integer, `self.n.get().raw() as u32`, is marked as an integer's
    // own, which tells it from arithmetic the source does on one.
    let last_net = if !closed && before_raw(&hi).is_none() && reads_raw(&hi) {
        format!("{last_text}.raw()")
    } else {
        last_text.clone()
    };
    last_text
        .parse::<TokenStream>()
        .map_err(|_| err(span, "the bound of the `for` does not parse"))?;
    let n = plan.first + plan.counters.len();
    let reg = format!("for{n}");
    // The counter's width: from the last value when the bound is one
    // the netlist can evaluate, and from the register's own width when
    // the bound reads a register of the unit, `self.name.get()`, which
    // `lowered` looks up by name among the fields (issue 611). The
    // register is compared as it stands, so it holds still while the
    // loop runs.
    let of_register = |name: &str| {
        format!(
            "<Self as ::txhdl::netlist::Fields>::fields().iter()\
             .find(|f| f.0 == \"{name}\").map(|f| f.2).unwrap_or(1)"
        )
    };
    let width = match register_read(&hi) {
        Some(name) => of_register(&name),
        // Evaluated beside the body and not in it, where a `let` of the
        // body is not known (issue 2158).
        None if local_in(&hi, &plan.locals).is_some() => {
            let (local, sp) = local_in(&hi, &plan.locals).unwrap();
            return Err(err(sp, &local_bound(&local.what, &local.register)));
        }
        None if first_use(&hi, &["self".to_string()]).is_some() => {
            return Err(err(
                span,
                "the upper bound of a `for` that waits gives the counter its \
                 width, which is read from one register, `self.n.get()`: \
                 keep a bound of more than one in a register of its own",
            ));
        }
        None => format!(
            "{{ let l = ({last_text}) as usize; \
             std::cmp::max(1, (usize::BITS - l.leading_zeros()) as usize) }}"
        ),
    };
    // A low bound that reads a register widens the counter to it, so
    // that the counter can start where the register says.
    let width = match register_read(&lo) {
        Some(name) => format!("std::cmp::max({}, {width})", of_register(&name)),
        None => width,
    };
    plan.counters.push((reg.clone(), width));
    let sts = stmts_of(body);
    // The set-up: the statements before the body's first wait, which
    // must be plain, since they are repeated at the loop's end.
    let first = sts.iter().position(|st| is_wait(st)).ok_or_else(|| {
        err(span, "a `for` that waits has a wait at the top of its body")
    })?;
    for st in &sts[..first] {
        if waits_in(std::slice::from_ref(st)) > 0 {
            return Err(err(
                st[0].span(),
                "a `for` that waits begins with plain statements and a wait; \
                 an `if` that waits comes after the first wait",
            ));
        }
    }
    let counter: Vec<TokenTree> =
        vec![TokenTree::Ident(Ident::new(&reg, span))];
    let plus_one: Vec<TokenTree> = format!("({reg} + 1)")
        .parse::<TokenStream>()
        .unwrap()
        .into_iter()
        .collect();
    // Whether the range holds a value at all. A range that may be
    // empty, a bound read from a register or a const parameter, is
    // entered only when it holds one, and passed by otherwise, as a run
    // of `for _ in 0..0` runs the body no times; before issue 886 the
    // netlist always ran it once, and sixteen times for a four-bit
    // bound of zero, whose last value wrapped. A range of two literals
    // that holds a value needs no test.
    let literal = |ts: &[TokenTree]| match ts {
        [TokenTree::Literal(l)] => l
            .to_string()
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .replace('_', "")
            .parse::<u128>()
            .ok(),
        _ => None,
    };
    let holds = match (literal(&lo), literal(&hi)) {
        (Some(l), Some(h)) => Some(if closed { l <= h } else { l < h }),
        _ => None,
    };
    let nonempty: Vec<TokenTree> = format!(
        "({}) {} ({})",
        source(&lo_int),
        if closed { "<=" } else { "<" },
        source(&hi_int)
    )
    .parse::<TokenStream>()
    .unwrap()
    .into_iter()
    .collect();
    let (open, passed): (Vec<(usize, Path)>, Vec<(usize, Path)>) =
        if holds == Some(true) {
            (open, Vec::new())
        } else {
            let holds = plan.cond(&nonempty, &open);
            let under = |failed: bool| {
                open.iter()
                    .map(|(s, q)| {
                        let mut q = q.clone();
                        q.push((holds.clone(), failed));
                        (*s, q)
                    })
                    .collect()
            };
            (under(false), under(true))
        };
    // Entering: the counter to the low bound, and the set-up with the
    // variable as the low bound.
    push_item(plan, &open, Item::Stmt(set_stmt(&reg, &lo_int, span)));
    for st in &sts[..first] {
        push_item(plan, &open, Item::Stmt(substituted(st, var, &lo)));
    }
    // The body from its first wait, the variable the counter.
    let body_from = plan.states.len();
    let rest: Vec<Vec<TokenTree>> = sts[first..]
        .iter()
        .map(|st| substituted(st, var, &counter))
        .collect();
    // The body knows the loop's variable, as the counter, and the `let`s
    // before its first wait.
    let known = plan.locals.len();
    plan.locals.push(Local {
        name: reg.clone(),
        what: format!("`{var}`, the variable of a `for` that waits"),
        register: None,
    });
    for st in &sts[..first] {
        plan.locals.extend(locals_of(st));
    }
    let ends = walk(plan, &rest, open)?;
    plan.locals.truncate(known);
    // Going round: while the counter is short of the last value, the
    // counter plus one, the set-up with the variable as that, and back
    // to the body's first state; otherwise on.
    let more: Vec<TokenTree> = format!("{reg} != {last_net}")
        .parse::<TokenStream>()
        .unwrap()
        .into_iter()
        .collect();
    let more = plan.cond(&more, &ends);
    let again: Vec<(usize, Path)> = ends
        .iter()
        .map(|(s, q)| {
            let mut q = q.clone();
            q.push((more.clone(), false));
            (*s, q)
        })
        .collect();
    push_item(plan, &again, Item::Stmt(set_stmt(&reg, &plus_one, span)));
    for st in &sts[..first] {
        push_item(plan, &again, Item::Stmt(substituted(st, var, &plus_one)));
    }
    for (s, q) in &again {
        plan.states[*s].branches.push((q.clone(), body_from));
    }
    Ok(ends
        .into_iter()
        .map(|(s, mut q)| {
            q.push((more.clone(), true));
            (s, q)
        })
        .chain(passed)
        .collect())
}

/// The states of a body, walked in order. `open` are the states the
/// walk is in, each with the path it is under there: a statement goes
/// into every one of them, and a wait closes them all into a new
/// state. An `if` walks each arm from the same open states with the
/// arm's condition on the path, and what follows the `if` goes into
/// every state an arm ended in, and into the states the `if` was
/// entered from when it has no `else`. A statement that goes into
/// several states at once goes into a tail they share.
fn walk(
    plan: &mut Plan,
    sts: &[Vec<TokenTree>],
    open: Vec<(usize, Path)>,
) -> Result<Vec<(usize, Path)>, TokenStream> {
    let mut open = open;
    // A block's `let`s are gone after it.
    let known = plan.locals.len();
    for st in sts {
        plan.locals.extend(locals_of(st));
        if is_wait(st) {
            let n = plan.states.len();
            plan.states.push(State {
                wait: st.clone(),
                items: Vec::new(),
                branches: Vec::new(),
                next: None,
            });
            plan.order.push(Piece::State(n));
            for (s, p) in &open {
                if fallthrough(p) {
                    plan.states[*s].next = Some(n);
                } else {
                    plan.states[*s].branches.push((p.clone(), n));
                }
            }
            open = vec![(n, Vec::new())];
            continue;
        }
        if open.is_empty() {
            return Err(err(
                st[0].span(),
                "a loop must start by waiting for an edge",
            ));
        }
        if let Some(arms) = if_parts(st) {
            if waits_in(std::slice::from_ref(st)) > 0 {
                let mut after: Vec<(usize, Path)> = Vec::new();
                let mut nots: Path = Vec::new();
                let mut has_else = false;
                let arms: Vec<(Option<Cond>, Vec<TokenTree>)> = arms
                    .into_iter()
                    .map(|(c, body)| (c.map(|c| plan.cond(&c, &open)), body))
                    .collect();
                for (cond, body) in arms {
                    let mut p = nots.clone();
                    match &cond {
                        Some(c) => {
                            p.push((c.clone(), false));
                            nots.push((c.clone(), true));
                        }
                        None => has_else = true,
                    }
                    let from: Vec<(usize, Path)> = open
                        .iter()
                        .map(|(s, q)| {
                            let mut q = q.clone();
                            q.extend(p.iter().cloned());
                            (*s, q)
                        })
                        .collect();
                    after.extend(walk(plan, &stmts_of(&body), from)?);
                }
                if !has_else {
                    for (s, q) in &open {
                        let mut q = q.clone();
                        q.extend(nots.iter().cloned());
                        after.push((*s, q));
                    }
                }
                open = after;
                continue;
            }
        }
        if let Some((var, range, body)) = for_parts(st) {
            let sts = stmts_of(&body);
            if waits_in(&sts) > 0 {
                let span = st[0].span();
                if counted(&sts) {
                    open = walk_for(plan, &var, &range, &body, open, span)?;
                } else {
                    let turns = unrolled(&var, &range, &sts, span)?;
                    open = walk(plan, &turns, open)?;
                }
                continue;
            }
        }
        push_item(plan, &open, Item::Stmt(st.clone()));
    }
    plan.locals.truncate(known);
    Ok(open)
}

/// What the lowering of the pieces gathers as it goes: the
/// combinational drives (the net, the piece, its condition, the
/// expression), the output ports held in a register, and the names
/// bound by earlier pieces' `let`s, which a later one may not read.
struct Gathered<'a> {
    comb: Vec<(String, usize, String, String)>,
    held: Vec<String>,
    earlier: Vec<String>,
    /// The names that the arms of this piece have bound, once the arm is
    /// over.
    gone: Vec<String>,
    /// The conditions of the paths, by number, once they are read.
    read: Vec<Option<Read>>,
    pnames: &'a [String],
}

impl Gathered<'_> {
    /// Refuses tokens that read a name bound before an earlier wait.
    fn known(&self, ts: &[TokenTree]) -> Result<(), TokenStream> {
        match first_use(ts, &self.earlier) {
            Some((name, sp)) => Err(err(
                sp,
                &format!(
                    "`{name}` is bound before an earlier wait, and a \
                     `let` is a wire that does not hold: a value that \
                     crosses a wait is kept in a register"
                ),
            )),
            None => Ok(()),
        }
    }
    /// Checks what a statement reads, and takes the names it binds for its
    /// own. What a `let` binds its name to is read before that, so
    /// `let a = a + 1` reads the `a` of before.
    fn enter(&mut self, st: &[TokenTree]) -> Result<(), TokenStream> {
        let (fresh, from) = bound_by(st);
        self.known(&st[from..])?;
        self.earlier.retain(|e| !fresh.contains(e));
        Ok(())
    }
    /// Whether a name is an output port of the unit: a port that has its own
    /// name for its net, which a channel has not. Of those, only an output is
    /// driven.
    fn is_output(&self, net: &str) -> bool {
        matches!(super::port_net(net), Some((_, None)))
    }
    /// Whether a name is a net that a port owns: a wire, or a channel's data,
    /// valid or ready. Of a name that is driven, an output or one of those.
    fn is_port_net(&self, net: &str) -> bool {
        super::port_net(net).is_some()
    }
    /// Whether code that `lowered` runs drives a net of a port: `"q"`, a
    /// channel's `"tx_data"`, or one of an array, `"outs"` and an index
    /// after its mark.
    fn drives_a_port(&self, code: &str) -> bool {
        code.split("NlT::Name(\"").skip(1).any(|rest| {
            let net = rest.split('"').next().unwrap_or("");
            match net.split_once(DYN) {
                // The port by its own name, or by that of an element.
                Some((array, _)) => self.pnames.iter().any(|p| {
                    let of = p.split_once(DYN).map_or(p.as_str(), |(a, _)| a);
                    let k = of
                        .strip_prefix(array)
                        .and_then(|k| k.strip_prefix('_'))
                        .unwrap_or("");
                    let digit = |c: char| c.is_ascii_digit();
                    of == array || (!k.is_empty() && k.chars().all(digit))
                }),
                None => self.is_port_net(net),
            }
        })
    }
    /// A lowered statement sorted into the piece's arm or the wires: an
    /// output goes to its held register and to the wires, a channel's
    /// net to the wires, anything else to the arm.
    fn sort(
        &mut self,
        s: String,
        piece: usize,
        cond: &str,
        seq: &mut Vec<String>,
    ) {
        // The wires are written after every state, where a `let mut` has
        // another value, or a later state's `let` its name. So what they
        // read of one is read here (issue 2163).
        let mut taken = |e: &str| {
            if !e.contains("__l_") {
                return e.to_string();
            }
            let at = format!("__l_{}", inline_name("wire", "v"));
            seq.push(format!("{RAW}let {at}: NlE = {e};"));
            format!("{at}.clone()")
        };
        let port = driven(&s).is_some_and(|net| self.is_port_net(net));
        let cond = if port { taken(cond) } else { cond.to_string() };
        let cond = cond.as_str();
        match driven(&s) {
            Some(net) if self.is_output(net) => {
                let e = taken(drive_of(&s, net).unwrap_or(""));
                seq.push(format!(
                    "NlS::Drive(NlT::Name(\"{net}_held\".to_string()), {e})"
                ));
                if !self.held.contains(&net.to_string()) {
                    self.held.push(net.to_string());
                }
                self.comb
                    .push((net.to_string(), piece, cond.to_string(), e));
            }
            Some(net) if self.is_port_net(net) => {
                let e = taken(drive_of(&s, net).unwrap_or(""));
                self.comb
                    .push((net.to_string(), piece, cond.to_string(), e));
            }
            _ => seq.push(s),
        }
    }
}

/// The statements of a state, or of a path in one, as the code to run
/// before them and the list of them. Plain statements are the list as it
/// stands. Rust code among them, a `let mut` or an unrolled `for`, runs in
/// the scope of the process, pushing the statements in their order onto a
/// list of its own, which has a name then (issue 2163).
fn listed(items: Vec<String>) -> (Vec<String>, String) {
    if !items.iter().any(|s| s.starts_with(RAW)) {
        return (Vec::new(), format!("vec![{}]", items.join(",\n")));
    }
    let kept = format!("__l_{}", inline_name("kept", "b"));
    let list = format!("__l_{}", inline_name("arm", "b"));
    let mut code = vec![format!("{RAW}let {kept} = std::mem::take(&mut __b);")];
    code.extend(items);
    code.push(format!(
        "{RAW}let {list} = std::mem::replace(&mut __b, {kept});"
    ));
    (code, list)
}

/// The first name that `st`, a statement under a path, assigns or binds
/// again, of the Rust variables that `subst` has, the names from before it.
fn changes_outer(
    st: &[TokenTree],
    subst: &[(String, String)],
) -> Option<(String, Span)> {
    let outer = |n: &String| {
        let last = subst.iter().rev().find(|(k, _)| k == n);
        last.is_some_and(|(_, v)| v.starts_with("__l_"))
    };
    let (names, _) = bound_by(st);
    if let Some(n) = names.into_iter().find(outer) {
        return Some((n, st[0].span()));
    }
    assigned_var(st, subst)
}

/// Whether code only binds and assigns variables, and so writes no
/// statement of the netlist.
fn writes_none(items: &[String]) -> bool {
    items
        .iter()
        .all(|s| s.starts_with(RAW) && !s.contains("__b.push("))
}

/// The statements of a piece, each lowered as it would be after a
/// single wait, then sorted into the piece's arm or the wires. Those
/// under a path are lowered as one `if` on it, consecutive ones
/// together, so a `let` among them is read by the next. `states` are the
/// states the piece is of.
fn lower_items(
    cx: &mut Cx,
    g: &mut Gathered,
    items: &[(Path, Item)],
    (piece, states): (usize, &[usize]),
    cond: &str,
    seq: &mut Vec<String>,
) -> Result<(), TokenStream> {
    // The arms the statements are in, innermost last, each with how many
    // names were known before it.
    let mut arms: Vec<(&Path, usize)> = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let path = &items[i].0;
        let mut j = i;
        while j < items.len() && same_path(&items[j].0, path) {
            j += 1;
        }
        let group: Vec<&Item> = items[i..j].iter().map(|(_, st)| st).collect();
        i = j;
        // What an arm binds is gone after it, in the `else` as well
        // (issue 2196).
        while let Some((arm, known)) = arms.last() {
            if path.len() >= arm.len() && same_path(&path[..arm.len()], arm) {
                break;
            }
            let bound = cx.subst.drain(*known..).map(|(n, _)| n);
            g.gone.extend(bound);
            arms.pop();
        }
        let entered = arms.last().is_some_and(|(arm, _)| same_path(arm, path));
        if !path.is_empty() && !entered {
            arms.push((path, cx.subst.len()));
        }
        // How many names are from before the arm.
        let outer = arms.last().map(|(_, known)| *known);
        // Under a path, the statements are lowered as they are, with
        // the path's condition joined to the guard, so that a send or
        // a receive among them carries it; the register drives are
        // then put under an `if` on the path, and a wire, an output
        // held in its register included, takes the path with its
        // condition. Lowering them through an `if` of the source would
        // refuse an output there, which a state's output is not.
        let first = group.iter().find_map(|x| match x {
            Item::Stmt(st) => Some(st[0].span()),
            Item::Reads(_) => None,
        });
        let (guard, pc) = match first {
            Some(sp) if !path.is_empty() => {
                // A path with conditions is of one state.
                let pc =
                    conj(path, states[0], &g.read).map_err(|m| err(sp, &m))?;
                (ebin("&&", cond, &pc), Some(pc))
            }
            _ => (cond.to_string(), None),
        };
        cx.guard = Some(guard.clone());
        let mut under: Vec<String> = Vec::new();
        for item in group {
            let st = match item {
                Item::Stmt(st) => st,
                Item::Reads(c) => {
                    g.known(&c.ts)?;
                    let names = taken_names(&c.ts, &cx.subst, &mut under);
                    g.read[c.at] = Some(Read {
                        names,
                        states: states.to_vec(),
                    });
                    continue;
                }
            };
            if let Some(outer) = outer {
                if let Some((name, sp)) = changes_outer(st, &cx.subst[..outer])
                {
                    return Err(err(
                        sp,
                        &format!(
                            "`{name}` is a `let mut` from before an `if` with \
                             a wait inside, and is assigned or bound again \
                             under that `if` or after it: choose the value \
                             before it (issue 2174)"
                        ),
                    ));
                }
            }
            g.enter(st)?;
            let mut out = lower_stmts(cx, st, None)?;
            out.append(&mut cx.take_hoisted(0));
            for s in out {
                if s.starts_with(RAW) && g.drives_a_port(&s) {
                    return Err(err(
                        st[0].span(),
                        "an output or a `send` in an unrolled `for` of a body \
                         with several waits: drive it after the loop, or once \
                         a turn by hand (issue 2175)",
                    ));
                }
                g.sort(s, piece, &guard, &mut under);
            }
        }
        match pc {
            Some(pc) if !writes_none(&under) => {
                let (code, list) = listed(under);
                seq.extend(code);
                seq.push(format!("NlS::If(vec![({pc}, {list})], vec![])"));
            }
            _ => seq.append(&mut under),
        }
        cx.guard = Some(cond.to_string());
    }
    Ok(())
}

/// The statements of a loop body of several waits, as the Rust source
/// of the netlist's statements, the width of the hidden register
/// called `reg`, and the registers the outputs are held in. `sts` are
/// the body's statements, the first a wait; `pnames` the unit's
/// ports; `counters` how many counters of counted loops the unit's
/// earlier processes have, which this one's are numbered after;
/// `span` where the loop is, for what is refused about the whole of
/// it.
pub(crate) fn lower(
    cx: &mut Cx,
    sts: &[Vec<TokenTree>],
    reg: &str,
    pnames: &[String],
    counters: usize,
    span: Span,
) -> Result<(Vec<String>, usize, Vec<(String, String, Hidden)>), TokenStream> {
    // The states, one per wait, and what follows the last wait goes
    // back to the first.
    let sts: Vec<Vec<TokenTree>> = sts.to_vec();
    let mut plan = Plan {
        states: Vec::new(),
        tails: Vec::new(),
        order: Vec::new(),
        counters: Vec::new(),
        first: counters,
        locals: Vec::new(),
        conds: 0,
    };
    let open = walk(&mut plan, &sts, Vec::new())?;
    for (s, p) in open {
        if fallthrough(&p) {
            plan.states[s].next = Some(0);
        } else {
            plan.states[s].branches.push((p, 0));
        }
    }
    let n = plan.states.len();
    let width =
        std::cmp::max(1, usize::BITS - (n - 1).leading_zeros()) as usize;
    let at = |k: usize| ebin("==", &ename(reg), &bits(width, k));
    let mut g = Gathered {
        comb: Vec::new(),
        held: Vec::new(),
        earlier: Vec::new(),
        gone: Vec::new(),
        read: (0..plan.conds).map(|_| None).collect(),
        pnames,
    };
    // Where state `k` goes: the state after it, unless a branch taken
    // from here holds; the branches in the order written, the first
    // that holds winning.
    let goes = |k: usize, read: &[Option<Read>]| {
        let state = &plan.states[k];
        let mut next = bits(width, state.next.unwrap_or(0));
        for (path, to) in state.branches.iter().rev() {
            let c = conj(path, k, read)
                .map_err(|m| err(state.wait[0].span(), &m))?;
            next = format!(
                "NlE::Cond(Box::new({c}), Box::new({}), \
                 Box::new({next}))",
                bits(width, *to)
            );
        }
        Ok::<String, TokenStream>(format!(
            "NlS::Drive(NlT::Name(\"{reg}\".to_string()), {next})"
        ))
    };
    // The states that go by a condition which a later tail reads: each
    // with its place among the arms, its condition and its statements.
    let mut late: Vec<(usize, usize, String, String)> = Vec::new();
    let mut arms: Vec<String> = Vec::new();
    // The Rust code of the states that have any, before all statements.
    let mut before: Vec<String> = Vec::new();
    // Each state's condition, for the tails that share it.
    let mut conds: Vec<String> = vec![String::new(); n];
    let mut clock: Option<(String, bool)> = None;
    for (piece, what) in plan.order.iter().enumerate() {
        let start = cx.subst.len();
        cx.hoisted.clear();
        let mut seq: Vec<String> = Vec::new();
        let mut waits_for = None;
        let cond = match what {
            Piece::State(k) => {
                let k = *k;
                let state = &plan.states[k];
                cx.guard = None;
                cx.clock.clear();
                cx.falling = false;
                // The wait: its clock, its edge, and its condition,
                // which joins the state's.
                g.enter(&state.wait)?;
                let head = lower_stmts(cx, &state.wait, None)?;
                let mut cond = at(k);
                let mut rest: Vec<String> = Vec::new();
                for s in head {
                    if let Some(gd) = s.strip_prefix("NlS::Guard(") {
                        let gd = gd.strip_suffix(')').unwrap_or(gd);
                        cond = ebin("&&", &cond, gd);
                    } else {
                        rest.push(s);
                    }
                }
                for s in rest {
                    // An `#[axi]` port's offer: its `valid` and `data`
                    // are the state's, whether or not the channel has
                    // room, which only the move on waits for (#1871).
                    match s.strip_prefix("/*axi*/") {
                        Some(s) => {
                            g.sort(s.to_string(), piece, &at(k), &mut seq)
                        }
                        None => g.sort(s, piece, &cond, &mut seq),
                    }
                }
                // A wait on a channel names no clock and takes the
                // process's; the waits that name one name the same.
                match &clock {
                    _ if cx.clock.is_empty() => {}
                    None => clock = Some((cx.clock.clone(), cx.falling)),
                    Some((c, f)) if *c != cx.clock || *f != cx.falling => {
                        return Err(err(
                            state.wait[0].span(),
                            "a process of several waits waits on one \
                             clock, at one edge",
                        ));
                    }
                    Some(_) => {}
                }
                conds[k] = cond.clone();
                cx.guard = Some(cond.clone());
                let of = (piece, &[k][..]);
                lower_items(cx, &mut g, &state.items, of, &cond, &mut seq)?;
                if state.branches.iter().all(|(p, _)| all_read(p, &g.read)) {
                    seq.push(goes(k, &g.read)?);
                } else {
                    waits_for = Some(k);
                }
                cond
            }
            Piece::Tail(t) => {
                // A tail happens in any of its members: the union of
                // their conditions, each with the path it is under.
                let tail = &plan.tails[*t];
                let mut cond: Option<String> = None;
                // One that only reads conditions has nothing to be under.
                let writes =
                    tail.items.iter().any(|x| matches!(x, Item::Stmt(_)));
                for (s, path) in tail.members.iter().filter(|_| writes) {
                    let mut c = conds[*s].clone();
                    if !path.is_empty() {
                        let p = conj(path, *s, &g.read)
                            .map_err(|m| err(span, &m))?;
                        c = ebin("&&", &c, &p);
                    }
                    cond = Some(match cond {
                        None => c,
                        Some(a) => ebin("||", &a, &c),
                    });
                }
                let cond = cond.unwrap_or_default();
                cx.guard = Some(cond.clone());
                let states: Vec<usize> =
                    tail.members.iter().map(|(s, _)| *s).collect();
                let items: Vec<(Path, Item)> = tail
                    .items
                    .iter()
                    .map(|st| (Vec::new(), st.clone()))
                    .collect();
                let of = (piece, &states[..]);
                lower_items(cx, &mut g, &items, of, &cond, &mut seq)?;
                cond
            }
        };
        let mut bound = std::mem::take(&mut g.gone);
        bound.extend(cx.subst.drain(start..).map(|(name, _)| name));
        for name in bound {
            if !g.earlier.contains(&name) {
                g.earlier.push(name);
            }
        }
        if waits_for.is_none() && writes_none(&seq) {
            before.append(&mut seq);
            continue;
        }
        let (code, list) = listed(seq);
        before.extend(code);
        if let Some(k) = waits_for {
            late.push((arms.len(), k, cond.clone(), list.clone()));
        }
        arms.push(format!("NlS::If(vec![({cond}, {list})], vec![])"));
    }
    for (at, k, cond, list) in late {
        let next = goes(k, &g.read)?;
        arms[at] = format!(
            "NlS::If(vec![({cond}, {{ let mut __s: Vec<NlS> = {list}; \
             __s.push({next}); __s }})], vec![])"
        );
    }
    let Gathered { comb, held, .. } = g;
    let is_output = |net: &str| matches!(super::port_net(net), Some((_, None)));
    cx.guard = None;
    // The clock is the process's; none named is refused where a loop of
    // one wait is.
    if let Some((c, f)) = clock {
        cx.clock = c;
        cx.falling = f;
    } else {
        cx.clock.clear();
    }
    // The wires, one drive per net: a handshake is the union of its
    // states' conditions; data, and an output, the state's expression
    // selected on the register.
    let mut stmts: Vec<String> = before;
    let mut nets: Vec<String> = Vec::new();
    for (net, _, _, _) in &comb {
        if !nets.contains(net) {
            nets.push(net.clone());
        }
    }
    let one = "NlE::Bits(1, \"1\".to_string())";
    let ats: Vec<String> = (0..n).map(&at).collect();
    for net in nets {
        let mine: Vec<&(String, usize, String, String)> =
            comb.iter().filter(|(x, _, _, _)| *x == net).collect();
        let end = super::port_net(&net).and_then(|(_, end)| end);
        let e = if matches!(end, Some("valid" | "ready")) {
            let mut acc: Option<String> = None;
            for (_, _, cond, e) in &mine {
                // A handshake lowered after a wait carries the guard,
                // which is the state's condition here; one asserted
                // outright takes the condition, and so does one whose
                // terms the condition already holds, a put's send under
                // its own wait's ready (issue 904).
                let term = if e == one || implied(cond, e) {
                    cond.clone()
                } else if e.contains(cond.as_str()) {
                    e.clone()
                } else {
                    ebin("&&", cond, e)
                };
                acc = Some(match acc {
                    None => term,
                    Some(a) => ebin("||", &a, &term),
                });
            }
            acc.unwrap_or_default()
        } else if is_output(&net) {
            // An output is what the state about to leave sets, while
            // its wait's condition holds, and otherwise what it was
            // last set to, which its register holds. That is the run's
            // wire seen a cycle ahead, as the netlist's wires are: the
            // run sets it at the edge from what stood before the edge.
            let mut acc = ename(&format!("{net}_held"));
            for (cond, e) in last_outside(&mine, &ats).iter().rev() {
                acc = format!(
                    "NlE::Cond(Box::new({cond}), Box::new({e}), \
                     Box::new({acc}))"
                );
            }
            acc
        } else {
            // A channel sent from several states offers the state's
            // data, and where the data is the same in every state it
            // is one expression rather than a choice among copies.
            let mut sorted: Vec<&&(String, usize, String, String)> =
                mine.iter().collect();
            sorted.sort_by_key(|(_, k, _, _)| *k);
            let (_, _, _, last) = sorted[sorted.len() - 1];
            let mut acc = last.clone();
            if sorted.iter().any(|(_, _, _, e)| e != last) {
                for (_, _, cond, e) in sorted.iter().rev().skip(1) {
                    acc = format!(
                        "NlE::Cond(Box::new({cond}), Box::new({e}), \
                         Box::new({acc}))"
                    );
                }
            }
            acc
        };
        stmts
            .push(format!("NlS::Drive(NlT::Name(\"{net}\".to_string()), {e})"));
    }
    // A held output's register is as wide as the port, which the
    // generated code asks the value's type for.
    let mut regs: Vec<(String, String, Hidden)> = Vec::new();
    for net in &held {
        let ty = super::PTYPES.with(|p| {
            p.borrow()
                .iter()
                .find(|(n, _)| n == net)
                .map(|(_, t)| t.clone())
        });
        let Some(ty) = ty else {
            return Err(err(
                span,
                &format!("the type of the output `{net}` is not known"),
            ));
        };
        regs.push((
            format!("{net}_held"),
            format!("<{ty} as ::txhdl::types::Value>::WIDTH"),
            Hidden::Held(net.clone()),
        ));
    }
    regs.extend(
        plan.counters
            .iter()
            .map(|(r, w)| (r.clone(), w.clone(), Hidden::Counter)),
    );
    stmts.extend(arms);
    Ok((stmts, width, regs))
}

/// `for v in lo..hi { .. }`: the variable, the range's tokens and the
/// body's tokens, if `st` is such a statement.
fn for_parts(
    st: &[TokenTree],
) -> Option<(String, Vec<TokenTree>, Vec<TokenTree>)> {
    if st.len() < 5 || !is_ident(&st[0], "for") || !is_ident(&st[2], "in") {
        return None;
    }
    let TokenTree::Ident(v) = &st[1] else {
        return None;
    };
    let Some(TokenTree::Group(g)) = st.last() else {
        return None;
    };
    if g.delimiter() != Delimiter::Brace {
        return None;
    }
    let body: Vec<TokenTree> = g.stream().into_iter().collect();
    Some((v.to_string(), st[3..st.len() - 1].to_vec(), body))
}

/// How many waits the statements hold, those inside a `for` and under
/// `if` counted with the rest.
pub(crate) fn waits_in(sts: &[Vec<TokenTree>]) -> usize {
    sts.iter()
        .map(|st| {
            if is_wait(st) {
                return 1;
            }
            if let Some((_, _, body)) = for_parts(st) {
                return waits_in(&stmts_of(&body));
            }
            match if_parts(st) {
                Some(arms) => {
                    arms.iter().map(|(_, body)| waits_in(&stmts_of(body))).sum()
                }
                None => 0,
            }
        })
        .sum()
}

/// `ts` with the name `var` replaced by the tokens `with`, in
/// parentheses, at any depth; a name after `.` is a field or a method
/// and is left alone.
fn substituted(
    ts: &[TokenTree],
    var: &str,
    with: &[TokenTree],
) -> Vec<TokenTree> {
    // `_` names nothing, and a nested `for _` keeps its own `_`.
    if var == "_" {
        return ts.to_vec();
    }
    let mut out = Vec::with_capacity(ts.len());
    for (k, t) in ts.iter().enumerate() {
        // After a `.` it is a field's name, but not after the two of a
        // range, `0..i`.
        let field = dot_before(ts, k) && !dot_before(ts, k - 1);
        out.push(match t {
            TokenTree::Ident(i) if !field && i.to_string() == var => {
                let mut g = Group::new(
                    Delimiter::Parenthesis,
                    with.iter().cloned().collect(),
                );
                g.set_span(i.span());
                TokenTree::Group(g)
            }
            TokenTree::Group(g) => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                let mut n = Group::new(
                    g.delimiter(),
                    substituted(&inner, var, with).into_iter().collect(),
                );
                n.set_span(g.span());
                TokenTree::Group(n)
            }
            t => t.clone(),
        });
    }
    out
}

/// Whether two paths are the same conditions, read at the same places.
fn same_path(a: &[(Cond, bool)], b: &[(Cond, bool)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((x, f), (y, g))| f == g && x.at == y.at)
}

/// The bounds of a range written as numbers, `lo..hi` or `lo..=hi`.
fn bounds(range: &[TokenTree]) -> Option<(usize, usize)> {
    let t: String = range.iter().map(|t| t.to_string()).collect();
    let (lo, hi, closed) = match t.split_once("..=") {
        Some((a, b)) => (a, b, true),
        None => {
            let (a, b) = t.split_once("..")?;
            (a, b, false)
        }
    };
    let num = |s: &str| -> Option<usize> {
        let s = s.trim();
        let digits = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        digits.parse().ok()
    };
    let (lo, hi) = (num(lo)?, num(hi)?);
    Some((lo, if closed { hi + 1 } else { hi }))
}

/// Whether a `for` body is counted: it has a wait at its top level,
/// and nothing before that wait waits, so every turn takes at least
/// the one edge and the counter can move once per turn. A body whose
/// waits are all under `if` may take no edge at all on a turn, and is
/// unrolled instead.
fn counted(body: &[Vec<TokenTree>]) -> bool {
    match body.iter().position(|st| is_wait(st)) {
        Some(first) => body[..first]
            .iter()
            .all(|st| waits_in(std::slice::from_ref(st)) == 0),
        None => false,
    }
}

/// A `for` that waits only under `if`, unrolled: the body once per
/// value of the range, the variable a number in each. The bounds are
/// written out, since the macro counts the turns.
fn unrolled(
    var: &str,
    range: &[TokenTree],
    body: &[Vec<TokenTree>],
    span: Span,
) -> Result<Vec<Vec<TokenTree>>, TokenStream> {
    let Some((lo, hi)) = bounds(range) else {
        return Err(err(
            span,
            "a `for` whose waits are all under `if` is unrolled, a turn at a \
             time, so its bounds are numbers written out: `for i in 0..8`; \
             a `for` with a wait at the top of its body is counted, and \
             takes any bound",
        ));
    };
    let mut out = Vec::new();
    for k in lo..hi {
        let mut lit = Literal::usize_unsuffixed(k);
        lit.set_span(span);
        let with = [TokenTree::Literal(lit)];
        out.extend(body.iter().map(|st| substituted(st, var, &with)));
    }
    Ok(out)
}

/// The first name in a bound that the body binds, with its place.
fn local_in<'a>(
    hi: &[TokenTree],
    locals: &'a [Local],
) -> Option<(&'a Local, Span)> {
    let names: Vec<String> = locals.iter().map(|l| l.name.clone()).collect();
    let (name, sp) = first_use(hi, &names)?;
    Some((locals.iter().rev().find(|l| l.name == name)?, sp))
}

/// Why an upper bound may not read a local, `what`, and what to write.
fn local_bound(what: &str, register: &Option<String>) -> String {
    let instead = match register {
        Some(r) => format!(
            "read the register in the bound, `self.{r}.get().raw() as usize`"
        ),
        None => "write its value in the bound, or keep it in a register and \
                 read that"
            .to_string(),
    };
    format!(
        "the upper bound of a `for` that waits reads {what}, and gives the \
         counter its width where no local is known: {instead}"
    )
}

/// The register a bound reads, if the bound is `self.name.get()` or
/// that with arithmetic around it: the one field read through
/// `self`, or nothing when there is none or more than one.
fn register_read(ts: &[TokenTree]) -> Option<String> {
    fn gather(ts: &[TokenTree], found: &mut Vec<String>) {
        let dot = |t: &TokenTree| {
            matches!(t, TokenTree::Punct(p)
                    if p.as_char() == '.')
        };
        let mut i = 0;
        while i < ts.len() {
            if let TokenTree::Group(g) = &ts[i] {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                gather(&inner, found);
            }
            if i + 4 < ts.len()
                && is_ident(&ts[i], "self")
                && dot(&ts[i + 1])
                && dot(&ts[i + 3])
                && is_ident(&ts[i + 4], "get")
            {
                if let TokenTree::Ident(n) = &ts[i + 2] {
                    found.push(n.to_string());
                }
            }
            i += 1;
        }
    }
    let mut found: Vec<String> = Vec::new();
    gather(ts, &mut found);
    match found.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// A bound without the cast that Rust's range wants, `as usize`.
fn uncast(mut ts: Vec<TokenTree>) -> Vec<TokenTree> {
    let n = ts.len();
    if n >= 2 && is_ident(&ts[n - 2], "as") && is_ident(&ts[n - 1], "usize") {
        ts.truncate(n - 2);
    }
    ts
}

/// A bound, its cast off, with its integer clothing off. A register's
/// value is a `U`, and Rust's range wants an integer, so a bound on a
/// register is written `self.name.get().raw() as usize`; the netlist
/// counts to the register itself, so the `raw` comes off. The `raw` of a
/// computed bound, `(self.n.get() - 4).raw() as usize`, stays, and so
/// does that of a call, `self.bound().raw()`: it cuts the bound to its own
/// width, which a comparison with a wider counter or number would not
/// (issue 2151).
fn unwrapped(mut ts: Vec<TokenTree>) -> Vec<TokenTree> {
    let Some(n) = ends_in_raw(&ts) else {
        return ts;
    };
    // A register read as it stands: a path, an index of it, and `.get()`.
    let path = |t: &TokenTree| match t {
        TokenTree::Punct(p) => p.as_char() == '.',
        TokenTree::Group(g) => g.delimiter() == Delimiter::Bracket,
        TokenTree::Ident(_) | TokenTree::Literal(_) => true,
    };
    let get = n >= 2
        && is_ident(&ts[n - 2], "get")
        && matches!(&ts[n - 1], TokenTree::Group(g)
                if g.delimiter() == Delimiter::Parenthesis
                    && g.stream().is_empty());
    if get && ts[..n - 2].iter().all(path) {
        ts.truncate(n);
    }
    ts
}

/// Whether a bound has a `.raw()` anywhere in it.
fn reads_raw(ts: &[TokenTree]) -> bool {
    ts.iter().any(|t| match t {
        TokenTree::Ident(_) => is_ident(t, "raw"),
        TokenTree::Group(g) => {
            reads_raw(&g.stream().into_iter().collect::<Vec<_>>())
        }
        _ => false,
    })
}

/// Where the `.raw()` that ends a bound begins, if one ends it.
fn ends_in_raw(ts: &[TokenTree]) -> Option<usize> {
    let n = ts.len().checked_sub(3)?;
    let raw = matches!(&ts[n], TokenTree::Punct(p) if p.as_char() == '.')
        && is_ident(&ts[n + 1], "raw")
        && matches!(&ts[n + 2], TokenTree::Group(g)
                if g.delimiter() == Delimiter::Parenthesis);
    raw.then_some(n)
}

/// The length of what a bound's last `.raw()` is read of, if that is
/// the whole of the bound, `(self.n.get() - 4).raw()`, and not the last
/// term of it, `K + self.n.get().raw()`.
fn before_raw(ts: &[TokenTree]) -> Option<usize> {
    let n = ends_in_raw(ts)?;
    let mut generic = 0;
    let mut whole = true;
    for (i, t) in ts[..n].iter().enumerate() {
        let TokenTree::Punct(p) = t else { continue };
        match p.as_char() {
            '.' | ':' => {}
            // The angles of a turbofish, `zext::<8>()`.
            '<' if generic > 0
                || matches!(ts[..i].last(), Some(TokenTree::Punct(q))
                    if q.as_char() == ':') =>
            {
                generic += 1
            }
            '>' if generic > 0 => generic -= 1,
            _ if generic > 0 => {}
            _ => whole = false,
        }
    }
    whole.then_some(n)
}
/// The values an output is set to, each with its condition, in the order
/// for a chain of choices, the outermost first. `sets` has them in the
/// order the body makes them. The last value set in a turn is the
/// output's, as in the run, so a set goes outside of each earlier one
/// that may hold in the same turn, and one with the same condition takes
/// the earlier one's place. The others, which exclude each other as two
/// states do, stay in the order of the body (issue 2180).
fn last_outside<'a>(
    sets: &[&'a (String, usize, String, String)],
    ats: &[String],
) -> Vec<(&'a str, &'a str)> {
    let mut chain: Vec<(&str, &str)> = Vec::new();
    for (_, _, cond, e) in sets.iter().copied() {
        let place = chain
            .iter()
            .position(|(c, _)| *c == cond.as_str() || !exclude(c, cond, ats))
            .unwrap_or(chain.len());
        chain.retain(|(c, _)| *c != cond.as_str());
        chain.insert(place, (cond, e));
    }
    chain
}

/// Whether two conditions cannot hold at once, by their text: in each
/// pair of their alternatives one has a term whose failure the other has,
/// or the two are of different states, whose conditions `ats` has. What
/// is not seen to exclude is taken to hold together.
fn exclude(a: &str, b: &str, ats: &[String]) -> bool {
    let fails = |a: &str, b: &str| {
        conjuncts(a).iter().any(|t| {
            t.strip_prefix("NlE::Not(Box::new(")
                .and_then(|t| t.strip_suffix("))"))
                .is_some_and(|t| implied(b, t))
        })
    };
    let state = |e: &str| {
        conjuncts(e)
            .iter()
            .find_map(|t| ats.iter().position(|at| at == t))
    };
    terms(a, "||").iter().all(|a| {
        terms(b, "||").iter().all(|b| {
            matches!((state(a), state(b)), (Some(j), Some(k)) if j != k)
                || fails(a, b)
                || fails(b, a)
        })
    })
}

/// The terms of `e` taken apart at its top-level `&&`s.
fn conjuncts(e: &str) -> Vec<&str> {
    terms(e, "&&")
}

/// The terms of `e` taken apart at its top-level `op`s: the Rust
/// source of a netlist expression, `NlE::bin("&&", a, b)`, is `a` and
/// `b` for `&&`, each taken apart in turn; anything else is one term.
fn terms<'a>(e: &'a str, op: &str) -> Vec<&'a str> {
    let Some(inner) = e
        .strip_prefix(&format!("NlE::bin(\"{op}\", "))
        .and_then(|s| s.strip_suffix(')'))
    else {
        return vec![e];
    };
    // The comma between the two operands is the one at depth zero,
    // outside every bracket and every string.
    let (mut depth, mut quoted, mut escaped) = (0i32, false, false);
    for (i, c) in inner.char_indices() {
        if quoted {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                let (a, b) = (&inner[..i], inner[i + 1..].trim_start());
                let mut v = terms(a, op);
                v.extend(terms(b, op));
                return v;
            }
            _ => {}
        }
    }
    vec![e]
}

/// Whether `cond` implies `e` by holding every term of it, so that
/// `cond && e` is `cond`.
fn implied(cond: &str, e: &str) -> bool {
    let have = conjuncts(cond);
    conjuncts(e).iter().all(|t| have.contains(t))
}

#[cfg(test)]
mod tests {
    use super::{
        bits, conjuncts, drive_of, driven, exclude, implied, last_outside,
        reg_name,
    };

    #[test]
    fn the_register_is_numbered_from_the_second_process() {
        assert_eq!(reg_name(1), "at_wait");
        assert_eq!(reg_name(2), "at_wait2");
    }

    #[test]
    fn a_state_number_is_a_literal_of_the_register_width() {
        assert_eq!(bits(1, 0), "NlE::Bits(1, \"0\".to_string())");
        assert_eq!(bits(2, 3), "NlE::Bits(2, \"11\".to_string())");
        assert_eq!(bits(3, 2), "NlE::Bits(3, \"010\".to_string())");
    }

    #[test]
    fn a_drive_is_read_back_by_its_net() {
        let s = "NlS::Drive(NlT::Name(\"sums_valid\".to_string()), \
                 NlE::Name(\"go\".to_string()))";
        assert_eq!(driven(s), Some("sums_valid"));
        let e = "NlE::Name(\"go\".to_string())";
        assert_eq!(drive_of(s, "sums_valid"), Some(e));
        assert_eq!(drive_of(s, "held"), None);
        assert_eq!(driven("NlS::Guard(x)"), None);
        assert_eq!(driven("NlS::Drive(NlT::Word(m, a), e)"), None);
    }

    #[test]
    fn a_term_the_condition_holds_is_not_anded_in_again() {
        let at = "NlE::bin(\"==\", NlE::Name(\"at_wait\".to_string()), x)";
        let r = "NlE::Name(\"out_ready\".to_string())";
        let both = format!("NlE::bin(\"&&\", {at}, {r})");
        assert_eq!(conjuncts(&both), vec![at, r]);
        assert!(implied(&both, r));
        assert!(implied(&both, &both));
        // Under an or, a term is not implied.
        let either = format!("NlE::bin(\"||\", {at}, {r})");
        assert!(!implied(&either, r));
        assert!(!implied(r, &both));
    }

    #[test]
    fn a_later_set_goes_outside_of_one_it_may_hold_with() {
        let and = |a: &str, b: &str| format!("NlE::bin(\"&&\", {a}, {b})");
        let or = |a: &str, b: &str| format!("NlE::bin(\"||\", {a}, {b})");
        let not = |a: &str| format!("NlE::Not(Box::new({a}))");
        let ats = ["s0".to_string(), "s1".to_string()];
        assert!(exclude("s0", "s1", &ats));
        assert!(!exclude("s0", "s0", &ats));
        assert!(!exclude("s0", &and("s0", "c"), &ats));
        assert!(exclude(&and("s0", "c"), &and("s0", &not("c")), &ats));
        assert!(exclude(&and("c", "d"), &not(&and("c", "d")), &ats));
        assert!(!exclude("c", &not(&and("c", "d")), &ats));
        // A tail of the first state and the second holds with either.
        let tail = or("s1", &and("s0", &not("c")));
        assert!(!exclude("s0", &tail, &ats));
        assert!(!exclude("s1", &tail, &ats));
        assert!(!exclude(&tail, "s1", &ats));
        assert!(exclude(&and("s0", "c"), &tail, &ats));

        let chain = |sets: &[(&str, &str)]| {
            let sets: Vec<(String, usize, String, String)> = sets
                .iter()
                .map(|(c, e)| ("q".into(), 0, c.to_string(), e.to_string()))
                .collect();
            let sets: Vec<_> = sets.iter().collect();
            last_outside(&sets, &ats)
                .iter()
                .map(|(_, e)| e.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        // States stay as the body has them.
        assert_eq!(chain(&[("s0", "a"), ("s1", "b")]), "a b");
        // The same condition: the later one alone.
        assert_eq!(chain(&[("s0", "a"), ("s0", "b")]), "b");
        // One under a path, and one for a tail.
        let c = and("s0", "c");
        assert_eq!(chain(&[("s0", "a"), (&c, "b")]), "b a");
        assert_eq!(chain(&[("s0", "a"), (&tail, "b")]), "b a");
        // The same condition again, after one it holds with.
        assert_eq!(chain(&[("s0", "a"), (&c, "b"), ("s0", "d")]), "d b");
    }
}
