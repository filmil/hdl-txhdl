// SPDX-License-Identifier: Apache-2.0
//! The netlist Yosys reads from a unit's Verilog, as a Lean 4 function of
//! one clock edge (issue 2106).
//!
//! The input is the text `write_rtlil` prints after `proc -noopt`,
//! `flatten` and `opt_clean`: a word-level netlist of one module, with the
//! names the Verilog writer printed. The output is a Lean file with the
//! function `edge`, over the types of the unit's Lean model
//! (`txhdl::netlist::lean`, issue 2105): the state after one rising edge
//! and the outputs before it. The theorem that `edge` agrees with the
//! model's `step` for every state and input is a file of its own, which
//! Lean checks; this tool only says what the netlist is.
//!
//! The tool is a closed table, as the model's printer is. It reads one
//! module, with cells from the list in `emit_cell` and no others; a
//! cell, a parameter or a connection it does not know makes it stop with
//! a message that names it, and no output. It means what Yosys means by
//! each cell: an operand is widened to the width of the result, or of
//! the other operand of a comparison, by zero extension, and every
//! operand here is unsigned (a signed cell is refused).
//!
//! The registers are the `$dff` cells' outputs, by name: each is a field
//! of the model's `State`. The inputs are the module's input ports but
//! the clock, by name: each is a field of `Inputs`. The outputs are the
//! output ports, by name. A port named by `--bool-input` is a one-bit
//! input that the model has as a `Bool`, as the netlist's reset is.
//!
//! Usage: netlist_lean UNIT FILE [--bool-input NAME]...
//!
//! `UNIT` is the Lean namespace of the model, as the model prints it
//! (`Digit`); the output goes to the standard output.
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

/// What the tool refuses, and why.
type Result<T> = std::result::Result<T, String>;

/// One bit of a constant.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Bit {
    Zero,
    One,
}

/// A signal, as RTLIL writes it.
#[derive(Clone, Debug, PartialEq)]
enum Sig {
    /// A constant, least significant bit first.
    Const(Vec<Bit>),
    /// A whole wire.
    Wire(String),
    /// Bits `hi` down to `lo` of a wire.
    Slice(String, usize, usize),
    /// A concatenation, the most significant part first.
    Cat(Vec<Sig>),
}

/// A wire of the module.
#[derive(Debug)]
struct Wire {
    name: String,
    width: usize,
    input: bool,
    output: bool,
}

/// A cell: its type, its parameters and its connections.
#[derive(Debug)]
struct Cell {
    kind: String,
    name: String,
    params: HashMap<String, i64>,
    conns: HashMap<String, Sig>,
}

/// The one module of the netlist.
#[derive(Debug, Default)]
struct Module {
    name: String,
    wires: Vec<Wire>,
    cells: Vec<Cell>,
    /// `connect LHS RHS` of the module: the left is a whole wire.
    aliases: Vec<(String, Sig)>,
}

/// The tokens of a line: words, with `{` and `}` apart.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in line.chars() {
        match c {
            '{' | '}' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                out.push(c.to_string());
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// An integer parameter: `4`, `-1`, or a sized binary constant such as
/// `32'00000000000000000000000000000100`.
fn param_value(tok: &str) -> Result<i64> {
    if let Some((w, bits)) = tok.split_once('\'') {
        let _ = w;
        if bits.chars().any(|c| c != '0' && c != '1') {
            return Err(format!(
                "a parameter value with an undefined bit: {tok}"
            ));
        }
        return i64::from_str_radix(bits, 2)
            .map_err(|_| format!("a parameter value too wide: {tok}"));
    }
    tok.parse::<i64>()
        .map_err(|_| format!("a parameter value that is not an integer: {tok}"))
}

/// A constant such as `4'0101`, least significant bit first.
fn const_bits(tok: &str) -> Result<Vec<Bit>> {
    let (w, bits) = tok
        .split_once('\'')
        .ok_or_else(|| format!("not a constant: {tok}"))?;
    let w: usize = w.parse().map_err(|_| format!("not a constant: {tok}"))?;
    if bits.len() != w {
        return Err(format!(
            "a constant whose width is not its digits': {tok}"
        ));
    }
    let mut v = Vec::with_capacity(w);
    for c in bits.chars().rev() {
        v.push(match c {
            '0' => Bit::Zero,
            '1' => Bit::One,
            _ => {
                return Err(format!(
                    "a constant with an undefined bit (x, z, m or -): {tok}"
                ))
            }
        });
    }
    Ok(v)
}

/// A signal from `toks[*pos..]`; leaves `pos` after it.
fn parse_sig(toks: &[String], pos: &mut usize) -> Result<Sig> {
    let t = toks.get(*pos).ok_or("a signal is missing")?.clone();
    *pos += 1;
    if t == "{" {
        let mut parts = Vec::new();
        loop {
            match toks.get(*pos).map(|s| s.as_str()) {
                Some("}") => {
                    *pos += 1;
                    break;
                }
                Some(_) => parts.push(parse_sig(toks, pos)?),
                None => return Err("a concatenation that is not closed".into()),
            }
        }
        return Ok(Sig::Cat(parts));
    }
    if t.starts_with('\\') || t.starts_with('$') {
        // Yosys writes a slice apart from the name, `\a [1:0]`: a name
        // may hold brackets itself, as `$0\count[3:0]` does.
        let slice = match toks.get(*pos) {
            Some(n) if n.starts_with('[') => {
                *pos += 1;
                Some(n.clone())
            }
            _ => None,
        };
        return match slice {
            None => Ok(Sig::Wire(t)),
            Some(s) => {
                let inner = s.trim_start_matches('[').trim_end_matches(']');
                let (hi, lo) = match inner.split_once(':') {
                    Some((h, l)) => (h, l),
                    None => (inner, inner),
                };
                let hi: usize = hi.parse().map_err(|_| {
                    format!("a slice that is not a range of bits: {s}")
                })?;
                let lo: usize = lo.parse().map_err(|_| {
                    format!("a slice that is not a range of bits: {s}")
                })?;
                if hi < lo {
                    return Err(format!("a slice that runs upwards: {s}"));
                }
                Ok(Sig::Slice(t, hi, lo))
            }
        };
    }
    Ok(Sig::Const(const_bits(&t)?))
}

/// The module `text` holds, which must hold exactly one.
fn parse(text: &str) -> Result<Module> {
    let mut module: Option<Module> = None;
    let mut done = false;
    let mut cell: Option<Cell> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let toks = tokens(line);
        match toks[0].as_str() {
            "attribute" | "autoidx" => {}
            "module" => {
                if done || module.is_some() {
                    return Err(
                        "more than one module: flatten the design first".into(),
                    );
                }
                let name = toks.get(1).ok_or("a module without a name")?;
                module = Some(Module {
                    name: name.trim_start_matches('\\').to_string(),
                    ..Module::default()
                });
            }
            "wire" => {
                let m = module.as_mut().ok_or("a wire outside a module")?;
                let (mut width, mut input, mut output) = (1usize, false, false);
                let mut i = 1;
                while i + 1 < toks.len() {
                    match toks[i].as_str() {
                        "width" => {
                            width = toks[i + 1].parse().map_err(|_| {
                                format!(
                                    "a wire width that is not a number: {line}"
                                )
                            })?;
                            i += 2;
                        }
                        "input" => {
                            input = true;
                            i += 2;
                        }
                        "output" => {
                            output = true;
                            i += 2;
                        }
                        "inout" | "upto" | "signed" | "real" | "offset" => {
                            return Err(format!("a wire with `{}`, which the tool does not read: {line}", toks[i]));
                        }
                        _ => {
                            return Err(format!(
                                "a wire line the tool does not read: {line}"
                            ))
                        }
                    }
                }
                let name = toks.last().ok_or("a wire without a name")?.clone();
                if width == 0 {
                    return Err(format!("a wire of width 0: {name}"));
                }
                m.wires.push(Wire {
                    name,
                    width,
                    input,
                    output,
                });
            }
            "cell" => {
                if cell.is_some() {
                    return Err("a cell inside a cell".into());
                }
                let kind = toks.get(1).ok_or("a cell without a type")?.clone();
                let name = toks.get(2).ok_or("a cell without a name")?.clone();
                cell = Some(Cell {
                    kind,
                    name,
                    params: HashMap::new(),
                    conns: HashMap::new(),
                });
            }
            "parameter" => {
                let c = cell.as_mut().ok_or("a parameter outside a cell")?;
                let mut i = 1;
                if toks.get(i).map(|s| s.as_str()) == Some("signed") {
                    return Err(format!(
                        "a signed parameter in {}: {line}",
                        c.kind
                    ));
                }
                let name = toks
                    .get(i)
                    .ok_or("a parameter without a name")?
                    .trim_start_matches('\\')
                    .to_string();
                i += 1;
                let v = toks.get(i).ok_or("a parameter without a value")?;
                c.params.insert(
                    name,
                    param_value(v)
                        .map_err(|e| format!("{} {}: {e}", c.kind, c.name))?,
                );
            }
            "connect" => {
                let mut pos = 1;
                if let Some(c) = cell.as_mut() {
                    let port = toks
                        .get(pos)
                        .ok_or("a connection without a port")?
                        .trim_start_matches('\\')
                        .to_string();
                    pos += 1;
                    let sig = parse_sig(&toks, &mut pos)?;
                    c.conns.insert(port, sig);
                } else {
                    let m = module
                        .as_mut()
                        .ok_or("a connection outside a module")?;
                    let lhs = parse_sig(&toks, &mut pos)?;
                    let rhs = parse_sig(&toks, &mut pos)?;
                    match lhs {
                        Sig::Wire(w) => m.aliases.push((w, rhs)),
                        other => {
                            return Err(format!("a module connection to a part of a wire, which the tool does not read: {other:?}"));
                        }
                    }
                }
            }
            "end" => {
                if let Some(c) = cell.take() {
                    module
                        .as_mut()
                        .ok_or("a cell outside a module")?
                        .cells
                        .push(c);
                } else {
                    done = true;
                }
            }
            "memory" | "process" | "switch" | "sync" | "case" | "update"
            | "assign" | "init" => {
                return Err(format!("`{}` in the netlist: `proc` and the memory passes were not run, or the unit has a memory", toks[0]));
            }
            other => {
                return Err(format!("a line the tool does not read: {other}"))
            }
        }
    }
    let m = module.ok_or("no module")?;
    if !done {
        return Err("the module is not closed".into());
    }
    Ok(m)
}

/// Where a wire's value comes from.
#[derive(Clone, Debug)]
enum Source {
    /// An input port.
    Input,
    /// The output of a `$dff`: the state.
    Register,
    /// A port `Y` of a cell, by index.
    Cell(usize),
    /// An alias of a signal.
    Alias(Sig),
}

/// The Lean name of a Yosys name for a port or a register: the name
/// between guillemets, which is the Verilog's name.
fn lean_name(n: &str) -> Result<String> {
    let bare = n.trim_start_matches('\\');
    if n.starts_with('$') || bare.is_empty() {
        return Err(format!("{n} is not a name the Verilog writer printed"));
    }
    if bare
        .chars()
        .any(|c| !(c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(format!(
            "{n} is not a name of letters, digits and underscores"
        ));
    }
    Ok(format!("«{bare}»"))
}

/// A constant as a Lean literal.
fn lean_const(bits: &[Bit]) -> Result<String> {
    if bits.len() > 62 {
        return Err("a constant wider than 62 bits".into());
    }
    let mut v: u64 = 0;
    for (i, b) in bits.iter().enumerate() {
        if *b == Bit::One {
            v |= 1 << i;
        }
    }
    Ok(format!("({}#{})", v, bits.len()))
}

/// The translation of one module.
struct Net<'a> {
    m: &'a Module,
    unit: &'a str,
    bool_inputs: &'a [String],
    index: HashMap<String, usize>,
    source: HashMap<String, Source>,
}

impl<'a> Net<'a> {
    fn new(
        m: &'a Module,
        unit: &'a str,
        bool_inputs: &'a [String],
    ) -> Result<Self> {
        let mut index = HashMap::new();
        for (i, w) in m.wires.iter().enumerate() {
            if index.insert(w.name.clone(), i).is_some() {
                return Err(format!("the wire {} is declared twice", w.name));
            }
        }
        let mut source: HashMap<String, Source> = HashMap::new();
        let mut set = |name: &str, s: Source| -> Result<()> {
            if !index.contains_key(name) {
                return Err(format!("{name} is not a wire of the module"));
            }
            if source.insert(name.to_string(), s).is_some() {
                return Err(format!("{name} has more than one driver"));
            }
            Ok(())
        };
        for w in &m.wires {
            if w.input {
                set(&w.name, Source::Input)?;
            }
        }
        for (ci, c) in m.cells.iter().enumerate() {
            let out = if c.kind == "$dff" { "Q" } else { "Y" };
            let conn = c
                .conns
                .get(out)
                .ok_or_else(|| format!("{} {} has no {out}", c.kind, c.name))?;
            match conn {
                Sig::Wire(w) => set(
                    w,
                    if c.kind == "$dff" {
                        Source::Register
                    } else {
                        Source::Cell(ci)
                    },
                )?,
                _ => {
                    return Err(format!(
                        "{} {}: its output {out} is not a whole wire, which the tool does not read",
                        c.kind, c.name
                    ));
                }
            }
        }
        for (lhs, rhs) in &m.aliases {
            set(lhs, Source::Alias(rhs.clone()))?;
        }
        Ok(Net {
            m,
            unit,
            bool_inputs,
            index,
            source,
        })
    }

    fn width_of(&self, w: &str) -> Result<usize> {
        self.index
            .get(w)
            .map(|&i| self.m.wires[i].width)
            .ok_or_else(|| format!("{w} is not a wire of the module"))
    }

    fn sig_width(&self, s: &Sig) -> Result<usize> {
        Ok(match s {
            Sig::Const(b) => b.len(),
            Sig::Wire(w) => self.width_of(w)?,
            Sig::Slice(w, hi, lo) => {
                if *hi >= self.width_of(w)? {
                    return Err(format!("a slice past the top of {w}"));
                }
                hi - lo + 1
            }
            Sig::Cat(ps) => {
                let mut n = 0;
                for p in ps {
                    n += self.sig_width(p)?;
                }
                n
            }
        })
    }

    /// The wires a signal reads.
    fn reads(s: &Sig, out: &mut Vec<String>) {
        match s {
            Sig::Const(_) => {}
            Sig::Wire(w) | Sig::Slice(w, _, _) => out.push(w.clone()),
            Sig::Cat(ps) => ps.iter().for_each(|p| Self::reads(p, out)),
        }
    }

    /// A signal as a Lean expression over the bindings `w<index>`.
    fn sig(&self, s: &Sig) -> Result<String> {
        Ok(match s {
            Sig::Const(b) => lean_const(b)?,
            Sig::Wire(w) => format!("w{}", self.index[w]),
            Sig::Slice(w, hi, lo) => format!(
                "(w{}.extractLsb' {} {})",
                self.index[w],
                lo,
                hi - lo + 1
            ),
            Sig::Cat(ps) => {
                let parts: Result<Vec<String>> =
                    ps.iter().map(|p| self.sig(p)).collect();
                format!("({})", parts?.join(" ++ "))
            }
        })
    }

    /// An operand at the width `to`, zero extended or cut.
    fn at(&self, s: &Sig, to: usize) -> Result<String> {
        Ok(format!("({}.setWidth {})", self.sig(s)?, to))
    }

    fn param(&self, c: &Cell, p: &str) -> Result<usize> {
        let v = *c.params.get(p).ok_or_else(|| {
            format!("{} {} has no parameter {p}", c.kind, c.name)
        })?;
        if v < 0 {
            return Err(format!("{} {}: {p} is negative", c.kind, c.name));
        }
        Ok(v as usize)
    }

    fn port<'c>(&self, c: &'c Cell, p: &str) -> Result<&'c Sig> {
        c.conns
            .get(p)
            .ok_or_else(|| format!("{} {} has no {p}", c.kind, c.name))
    }

    /// A Boolean as a bit vector of the width `to`.
    fn bool_to(&self, b: String, to: usize) -> String {
        format!("(BitVec.ofBool {b}).setWidth {to}")
    }

    /// The Lean expression of the output of a combinational cell.
    fn emit_cell(&self, c: &Cell) -> Result<String> {
        for p in ["A_SIGNED", "B_SIGNED"] {
            if c.params.get(p).copied().unwrap_or(0) != 0 {
                return Err(format!(
                    "{} {}: a signed operand, which the tool does not read",
                    c.kind, c.name
                ));
            }
        }
        // A multiplexer has one width for both inputs and its output.
        let y =
            self.param(c, if c.kind == "$mux" { "WIDTH" } else { "Y_WIDTH" })?;
        let a_w = |s: &Self| s.param(c, "A_WIDTH");
        let b_w = |s: &Self| s.param(c, "B_WIDTH");
        Ok(match c.kind.as_str() {
            "$not" => format!("(~~~ {})", self.at(self.port(c, "A")?, y)?),
            "$pos" => self.at(self.port(c, "A")?, y)?,
            "$neg" => format!("(- {})", self.at(self.port(c, "A")?, y)?),
            "$and" | "$or" | "$xor" | "$xnor" | "$add" | "$sub" | "$mul" => {
                let a = self.at(self.port(c, "A")?, y)?;
                let b = self.at(self.port(c, "B")?, y)?;
                match c.kind.as_str() {
                    "$and" => format!("({a} &&& {b})"),
                    "$or" => format!("({a} ||| {b})"),
                    "$xor" => format!("({a} ^^^ {b})"),
                    "$xnor" => format!("(~~~ ({a} ^^^ {b}))"),
                    "$add" => format!("({a} + {b})"),
                    "$sub" => format!("({a} - {b})"),
                    _ => format!("({a} * {b})"),
                }
            }
            "$shl" => {
                let a = self.at(self.port(c, "A")?, y)?;
                let b = self.sig(self.port(c, "B")?)?;
                format!("({a} <<< {b})")
            }
            // Shift at max(A_WIDTH, Y_WIDTH) before cutting to Y_WIDTH,
            // so high bits of A shift into the low Y_WIDTH bits when
            // A_WIDTH > Y_WIDTH.
            "$shr" => {
                let w = a_w(self)?.max(y);
                let a = self.at(self.port(c, "A")?, w)?;
                let b = self.sig(self.port(c, "B")?)?;
                format!("(({a} >>> {b}).setWidth {y})")
            }
            "$eq" | "$ne" | "$lt" | "$le" | "$gt" | "$ge" => {
                let w = a_w(self)?.max(b_w(self)?);
                let a = self.at(self.port(c, "A")?, w)?;
                let b = self.at(self.port(c, "B")?, w)?;
                let t = match c.kind.as_str() {
                    "$eq" => format!("({a} == {b})"),
                    "$ne" => format!("({a} != {b})"),
                    "$lt" => format!("(BitVec.ult {a} {b})"),
                    "$le" => format!("(BitVec.ule {a} {b})"),
                    "$gt" => format!("(BitVec.ult {b} {a})"),
                    _ => format!("(BitVec.ule {b} {a})"),
                };
                format!("({})", self.bool_to(t, y))
            }
            "$logic_not" | "$reduce_or" | "$reduce_bool" | "$reduce_and" => {
                let w = a_w(self)?;
                let a = self.at(self.port(c, "A")?, w)?;
                let t = match c.kind.as_str() {
                    "$logic_not" => format!("({a} == 0#{w})"),
                    "$reduce_and" => format!("({a} == (~~~ 0#{w}))"),
                    _ => format!("({a} != 0#{w})"),
                };
                format!("({})", self.bool_to(t, y))
            }
            "$logic_and" | "$logic_or" => {
                let (aw, bw) = (a_w(self)?, b_w(self)?);
                let a = self.at(self.port(c, "A")?, aw)?;
                let b = self.at(self.port(c, "B")?, bw)?;
                let op = if c.kind == "$logic_and" { "&&" } else { "||" };
                format!(
                    "({})",
                    self.bool_to(
                        format!("(({a} != 0#{aw}) {op} ({b} != 0#{bw}))"),
                        y
                    )
                )
            }
            "$mux" => {
                let w = self.param(c, "WIDTH")?;
                let a = self.at(self.port(c, "A")?, w)?;
                let b = self.at(self.port(c, "B")?, w)?;
                let s = self.sig(self.port(c, "S")?)?;
                format!("(if ({s} != 0#1) then {b} else {a})")
            }
            other => {
                return Err(format!(
                    "the cell type {other} ({}), which the tool does not read; its table: $not $pos $neg $and $or $xor $xnor $add $sub $mul $shl $shr $eq $ne $lt $le $gt $ge $logic_not $logic_and $logic_or $reduce_and $reduce_or $reduce_bool $mux $dff",
                    c.name
                ));
            }
        })
    }

    /// The Lean text of the module.
    fn lean(&self) -> Result<String> {
        let m = self.m;
        // The clock: one input, the clock of every register.
        let mut clock: Option<String> = None;
        let mut regs: Vec<(&Cell, String)> = Vec::new();
        for c in &m.cells {
            if c.kind != "$dff" {
                continue;
            }
            if c.params.get("CLK_POLARITY").copied().unwrap_or(1) != 1 {
                return Err(format!("$dff {}: a falling edge", c.name));
            }
            match self.port(c, "CLK")? {
                Sig::Wire(w) => match &clock {
                    None => clock = Some(w.clone()),
                    Some(k) if k == w => {}
                    Some(k) => return Err(format!("two clocks: {k} and {w}")),
                },
                _ => {
                    return Err(format!(
                        "$dff {}: a clock that is not a whole wire",
                        c.name
                    ))
                }
            }
            let q = match self.port(c, "Q")? {
                Sig::Wire(w) => w.clone(),
                _ => unreachable!(),
            };
            regs.push((c, q));
        }
        let clock =
            clock.ok_or("no register: a unit with no state is not checked")?;
        let inputs: Vec<&Wire> = m
            .wires
            .iter()
            .filter(|w| w.input && w.name != clock)
            .collect();
        let outputs: Vec<&Wire> = m.wires.iter().filter(|w| w.output).collect();
        for b in self.bool_inputs {
            let ok = inputs
                .iter()
                .any(|w| w.name.trim_start_matches('\\') == b && w.width == 1);
            if !ok {
                return Err(format!(
                    "--bool-input {b} is not a one-bit input of the module"
                ));
            }
        }

        // The wires to compute, in an order that reads only what is
        // computed: depth first from the registers' inputs and the
        // outputs.
        let mut order: Vec<String> = Vec::new();
        let mut state: HashMap<String, u8> = HashMap::new(); // 1 in progress, 2 done
        let mut roots: Vec<String> =
            outputs.iter().map(|w| w.name.clone()).collect();
        for (c, _) in &regs {
            Self::reads(self.port(c, "D")?, &mut roots);
        }
        let mut stack: Vec<(String, bool)> =
            roots.iter().rev().map(|r| (r.clone(), false)).collect();
        while let Some((w, expanded)) = stack.pop() {
            if expanded {
                state.insert(w.clone(), 2);
                order.push(w);
                continue;
            }
            match state.get(&w) {
                Some(2) => continue,
                Some(1) => {
                    return Err(format!("a combinational loop through {w}"))
                }
                _ => {}
            }
            state.insert(w.clone(), 1);
            stack.push((w.clone(), true));
            let mut deps = Vec::new();
            match self
                .source
                .get(&w)
                .ok_or_else(|| format!("{w} is read and has no driver"))?
            {
                Source::Input | Source::Register => {}
                Source::Alias(s) => Self::reads(s, &mut deps),
                Source::Cell(ci) => {
                    for (p, s) in &m.cells[*ci].conns {
                        if p != "Y" {
                            Self::reads(s, &mut deps);
                        }
                    }
                }
            }
            for d in deps.into_iter().rev() {
                if state.get(&d) != Some(&2) {
                    stack.push((d, false));
                }
            }
        }
        // The registers' outputs are bound at the start, whether read or
        // not: they are the model's state.
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = String::new();
        let u = format!("«{}»", self.unit);
        writeln!(out, "-- Generated by netlist_lean from the netlist of the Verilog of the unit `{}`.", m.name).unwrap();
        writeln!(out, "namespace {u}.Net\n").unwrap();
        writeln!(out, "/-- One rising edge of the netlist: the state after it, and the outputs before it. -/").unwrap();
        writeln!(out, "def edge (s : {u}.State) (i : {u}.Inputs) : {u}.State × {u}.Outputs :=").unwrap();
        for w in order {
            if !seen.insert(w.clone()) {
                continue;
            }
            let wi = self.index[&w];
            let width = m.wires[wi].width;
            let e = match &self.source[&w] {
                Source::Input => {
                    let n = lean_name(&w)?;
                    if self
                        .bool_inputs
                        .iter()
                        .any(|b| b == w.trim_start_matches('\\'))
                    {
                        format!("BitVec.ofBool i.{n}")
                    } else {
                        format!("i.{n}")
                    }
                }
                Source::Register => format!("s.{}", lean_name(&w)?),
                Source::Alias(s) => {
                    if self.sig_width(s)? != width {
                        return Err(format!(
                            "{w} is connected to a signal of another width"
                        ));
                    }
                    self.sig(s)?
                }
                Source::Cell(ci) => self.emit_cell(&m.cells[*ci])?,
            };
            writeln!(out, "  let w{wi} : BitVec {width} := {e}  -- {w}")
                .unwrap();
        }
        // A register that nothing reads is still a field of the state:
        // its next value is bound by the D input below.
        let mut st = Vec::new();
        for (c, q) in &regs {
            let d = self.port(c, "D")?;
            let qi = self.index[q];
            if self.sig_width(d)? != m.wires[qi].width {
                return Err(format!(
                    "$dff {}: D and Q differ in width",
                    c.name
                ));
            }
            st.push(format!("{} := {}", lean_name(q)?, self.sig(d)?));
        }
        let mut os = Vec::new();
        for w in &outputs {
            os.push(format!(
                "{} := w{}",
                lean_name(&w.name)?,
                self.index[&w.name]
            ));
        }
        writeln!(
            out,
            "  ({{ {} }}, {{ {} }})\n",
            st.join(", "),
            os.join(", ")
        )
        .unwrap();
        writeln!(out, "end {u}.Net").unwrap();
        Ok(out)
    }
}

/// The Lean text of the netlist in `text`, for the model namespace `unit`.
fn translate(text: &str, unit: &str, bool_inputs: &[String]) -> Result<String> {
    let m = parse(text)?;
    Net::new(&m, unit, bool_inputs)?.lean()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut positional = Vec::new();
    let mut bools = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--bool-input" {
            match args.get(i + 1) {
                Some(n) => bools.push(n.clone()),
                None => {
                    eprintln!("netlist_lean: --bool-input needs a name");
                    std::process::exit(2);
                }
            }
            i += 2;
        } else {
            positional.push(args[i].clone());
            i += 1;
        }
    }
    if positional.len() != 2 {
        eprintln!("usage: netlist_lean UNIT FILE [--bool-input NAME]...");
        std::process::exit(2);
    }
    let text = match std::fs::read_to_string(&positional[1]) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("netlist_lean: {}: {e}", positional[1]);
            std::process::exit(2);
        }
    };
    match translate(&text, &positional[0], &bools) {
        Ok(s) => print!("{s}"),
        Err(e) => {
            eprintln!("netlist_lean: refused: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests;
