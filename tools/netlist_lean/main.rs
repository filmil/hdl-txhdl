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
use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// The `attribute \init` of the wire: its value before the first edge.
    init: Option<Vec<Bit>>,
}

/// A cell: its type, its parameters and its connections.
#[derive(Debug)]
struct Cell {
    kind: String,
    name: String,
    // Ordered maps: the order of the connections decides the order of the
    // Lean text, which must be the same bytes on every run.
    params: BTreeMap<String, i64>,
    conns: BTreeMap<String, Sig>,
}

/// The target of a module-level `connect`.
#[derive(Clone, Debug)]
enum Target {
    /// A whole wire.
    Wire(String),
    /// A single bit of a wire.
    Bit(String, usize),
}

/// The one module of the netlist.
#[derive(Debug, Default)]
struct Module {
    name: String,
    wires: Vec<Wire>,
    cells: Vec<Cell>,
    /// `connect LHS RHS` of the module: a whole wire or a single bit.
    aliases: Vec<(Target, Sig)>,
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
    // The `init` attribute that waits for the wire it belongs to.
    let mut pending_init: Option<Vec<Bit>> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let toks = tokens(line);
        // An `init` attribute is of a wire, and only of the one that follows
        // it: before any other construct it would wait, and be taken by the
        // next wire.
        if pending_init.is_some()
            && !matches!(toks[0].as_str(), "attribute" | "wire")
        {
            return Err(format!(
                "an init attribute that is not on a wire, before: {line}"
            ));
        }
        match toks[0].as_str() {
            "attribute" => {
                if toks.get(1).map(|t| t.as_str()) == Some("\\init") {
                    if pending_init.is_some() {
                        return Err(format!(
                            "two init attributes before one wire: {line}"
                        ));
                    }
                    let v = toks.get(2).ok_or("an init without a value")?;
                    pending_init = Some(
                        const_bits(v)
                            .map_err(|e| format!("an initial value: {e}"))?,
                    );
                }
            }
            "autoidx" => {}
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
                let init = pending_init.take();
                if let Some(b) = &init {
                    if b.len() != width {
                        return Err(format!(
                            "{name}: an initial value of {} bits for a wire of {width}",
                            b.len()
                        ));
                    }
                }
                m.wires.push(Wire {
                    name,
                    width,
                    input,
                    output,
                    init,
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
                    params: BTreeMap::new(),
                    conns: BTreeMap::new(),
                });
            }
            "parameter" => {
                let Some(c) = cell.as_mut() else {
                    // A parameter of the module itself, which `chparam` has
                    // set (issue 2112): every width in the netlist is a
                    // number already, so the line is read as exactly
                    // `parameter \NAME VALUE`, its value as a number, and set
                    // aside. It is a record, checked against nothing here.
                    // The build checks the line against the width the target
                    // names: absent or 1 at width 1, the Verilog's own
                    // default, where the proof does not depend on `chparam`
                    // at all, and `\W 2` at width 2, which Lean's check of
                    // the widths holds as well.
                    if module.is_none() {
                        return Err("a parameter outside a module".into());
                    }
                    if toks.get(1).map(|s| s.as_str()) == Some("signed") {
                        return Err(format!(
                            "a signed module parameter: {line}"
                        ));
                    }
                    let v = toks.get(2).ok_or("a parameter without a value")?;
                    let name = toks[1].strip_prefix('\\').unwrap_or("");
                    if name.is_empty()
                        || !name.chars().all(|c| {
                            c.is_ascii_alphanumeric() || "_$.".contains(c)
                        })
                    {
                        return Err(format!(
                            "a module parameter that is no name: {line}"
                        ));
                    }
                    if toks.len() != 3 {
                        return Err(format!(
                            "a module parameter with more than a name and \
                             a value: {line}"
                        ));
                    }
                    param_value(v)
                        .map_err(|e| format!("a module parameter: {e}"))?;
                    continue;
                };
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
                        Sig::Wire(w) => m.aliases.push((Target::Wire(w), rhs)),
                        Sig::Slice(w, hi, lo) if hi == lo => {
                            m.aliases.push((Target::Bit(w, lo), rhs));
                        }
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

/// Whether a cell kind is a supported flip-flop.
fn is_ff(kind: &str) -> bool {
    matches!(
        kind,
        "$dff"
            | "$_DFF_P_"
            | "$_DFFE_PP_"
            | "$_SDFF_PP0_"
            | "$_SDFF_PP1_"
            | "$_SDFF_PN0_"
            | "$_SDFF_PN1_"
    )
}

/// Whether a cell kind, which is not a supported flip-flop, holds state:
/// a flip-flop or a latch of any kind, a set-reset cell, a memory or a
/// state machine, in Yosys's word-level names (`$adff`) and its gate-level
/// ones (`$_DFF_N_`, `$_DLATCH_P_`, `$_SR_PP_`), and the flip-flops
/// without a clock port (`$ff`, `$_FF_`). Yosys writes the gate-level
/// names in capitals, so the kind is read in lower case.
fn holds_state(kind: &str) -> bool {
    let k = kind.to_ascii_lowercase();
    k.trim_matches(|c| c == '$' || c == '_') == "ff"
        || ["dff", "latch", "mem", "sr", "fsm"]
            .iter()
            .any(|w| k.contains(w))
}

/// Where one bit of a wire's value comes from.
#[derive(Clone, Debug)]
enum BitSource {
    /// The `Q` output of a one-bit flip-flop, by cell index.
    Register(usize),
    /// The `Y` output of a one-bit gate cell, by cell index.
    Cell(usize),
    /// A module-level `connect` to this bit.
    Alias(Sig),
}

/// Where a wire's value comes from.
#[derive(Clone, Debug)]
enum Source {
    /// An input port.
    Input,
    /// The output of a whole-wire flip-flop (`$dff`, or a one-bit FF on
    /// a one-bit wire), by cell index.
    Register(usize),
    /// A port `Y` of a cell, by index.
    Cell(usize),
    /// An alias of a signal.
    Alias(Sig),
    /// Driven bit by bit, least significant bit first.
    Bits(Vec<Option<BitSource>>),
}

/// One node of the dependency graph: a whole wire, or one bit of a
/// bit-driven combinational wire.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Node {
    Wire(String),
    Bit(String, usize),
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
    /// Wires whose bits are all driven by flip-flops (either one
    /// whole-wire FF or one one-bit FF per bit).
    reg_wires: HashSet<String>,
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
        let set_whole = |source: &mut HashMap<String, Source>,
                         name: &str,
                         s: Source|
         -> Result<()> {
            if !index.contains_key(name) {
                return Err(format!("{name} is not a wire of the module"));
            }
            if source.insert(name.to_string(), s).is_some() {
                return Err(format!("{name} has more than one driver"));
            }
            Ok(())
        };
        let set_bit = |source: &mut HashMap<String, Source>,
                       name: &str,
                       bit: usize,
                       s: BitSource|
         -> Result<()> {
            let &wi = index
                .get(name)
                .ok_or_else(|| format!("{name} is not a wire of the module"))?;
            let width = m.wires[wi].width;
            if bit >= width {
                return Err(format!("a slice past the top of {name}"));
            }
            let entry = source
                .entry(name.to_string())
                .or_insert_with(|| Source::Bits(vec![None; width]));
            match entry {
                Source::Bits(bs) => {
                    if bs[bit].is_some() {
                        return Err(format!(
                            "{name}[{bit}] has more than one driver"
                        ));
                    }
                    bs[bit] = Some(s);
                    Ok(())
                }
                _ => Err(format!("{name} has more than one driver")),
            }
        };
        for w in &m.wires {
            if w.input {
                set_whole(&mut source, &w.name, Source::Input)?;
            }
        }
        for (ci, c) in m.cells.iter().enumerate() {
            let ff = is_ff(&c.kind);
            if !ff && holds_state(&c.kind) {
                return Err(format!(
                    "the cell type {} ({}) holds state, and the tool reads only the plain flip-flops of its table",
                    c.kind, c.name
                ));
            }
            let out = if ff { "Q" } else { "Y" };
            let conn = c
                .conns
                .get(out)
                .ok_or_else(|| format!("{} {} has no {out}", c.kind, c.name))?;
            match conn {
                Sig::Wire(w) => set_whole(
                    &mut source,
                    w,
                    if ff {
                        Source::Register(ci)
                    } else {
                        Source::Cell(ci)
                    },
                )?,
                Sig::Slice(w, hi, lo) if hi == lo => set_bit(
                    &mut source,
                    w,
                    *lo,
                    if ff {
                        BitSource::Register(ci)
                    } else {
                        BitSource::Cell(ci)
                    },
                )?,
                _ => {
                    return Err(format!(
                        "{} {}: its output {out} is not a whole wire or single bit, which the tool does not read",
                        c.kind, c.name
                    ));
                }
            }
        }
        for (lhs, rhs) in &m.aliases {
            match lhs {
                Target::Wire(w) => {
                    set_whole(&mut source, w, Source::Alias(rhs.clone()))?
                }
                Target::Bit(w, b) => {
                    set_bit(&mut source, w, *b, BitSource::Alias(rhs.clone()))?
                }
            }
        }
        let mut reg_wires = HashSet::new();
        for (name, src) in &source {
            match src {
                Source::Register(_) => {
                    reg_wires.insert(name.clone());
                }
                Source::Bits(bs) => {
                    let any_reg = bs
                        .iter()
                        .any(|b| matches!(b, Some(BitSource::Register(_))));
                    if any_reg {
                        if !bs
                            .iter()
                            .all(|b| matches!(b, Some(BitSource::Register(_))))
                        {
                            return Err(format!(
                                "{name} is only partly driven by flip-flops"
                            ));
                        }
                        reg_wires.insert(name.clone());
                    }
                }
                _ => {}
            }
        }
        Ok(Net {
            m,
            unit,
            bool_inputs,
            index,
            source,
            reg_wires,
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

    /// Whether `w` is a combinational wire driven bit by bit.
    fn is_comb_bits(&self, w: &str) -> bool {
        matches!(self.source.get(w), Some(Source::Bits(_)))
            && !self.reg_wires.contains(w)
    }

    /// The nodes a signal reads.
    fn reads_nodes(&self, s: &Sig, out: &mut Vec<Node>) -> Result<()> {
        match s {
            Sig::Const(_) => {}
            Sig::Wire(w) => {
                if self.is_comb_bits(w) {
                    let width = self.width_of(w)?;
                    for b in 0..width {
                        out.push(Node::Bit(w.clone(), b));
                    }
                } else {
                    out.push(Node::Wire(w.clone()));
                }
            }
            Sig::Slice(w, hi, lo) => {
                let width = self.width_of(w)?;
                if *hi >= width {
                    return Err(format!("a slice past the top of {w}"));
                }
                if self.is_comb_bits(w) {
                    for b in *lo..=*hi {
                        out.push(Node::Bit(w.clone(), b));
                    }
                } else {
                    out.push(Node::Wire(w.clone()));
                }
            }
            Sig::Cat(ps) => {
                for p in ps {
                    self.reads_nodes(p, out)?;
                }
            }
        }
        Ok(())
    }

    /// A signal as a Lean expression over the bindings `w<index>` and
    /// `b<index>_<bit>`.
    fn sig(&self, s: &Sig) -> Result<String> {
        Ok(match s {
            Sig::Const(b) => lean_const(b)?,
            Sig::Wire(w) => {
                let wi = self.index[w];
                if self.is_comb_bits(w) {
                    let width = self.m.wires[wi].width;
                    let parts: Vec<String> = (0..width)
                        .rev()
                        .map(|b| format!("b{wi}_{b}"))
                        .collect();
                    if parts.len() == 1 {
                        parts[0].clone()
                    } else {
                        format!("({})", parts.join(" ++ "))
                    }
                } else {
                    format!("w{wi}")
                }
            }
            Sig::Slice(w, hi, lo) => {
                let wi = self.index[w];
                if self.is_comb_bits(w) {
                    let parts: Vec<String> = (*lo..=*hi)
                        .rev()
                        .map(|b| format!("b{wi}_{b}"))
                        .collect();
                    if parts.len() == 1 {
                        parts[0].clone()
                    } else {
                        format!("({})", parts.join(" ++ "))
                    }
                } else {
                    format!("(w{wi}.extractLsb' {} {})", lo, hi - lo + 1)
                }
            }
            Sig::Cat(ps) => {
                let parts: Result<Vec<String>> =
                    ps.iter().map(|p| self.sig(p)).collect();
                format!("({})", parts?.join(" ++ "))
            }
        })
    }

    /// A one-bit signal, checked to be one bit wide.
    fn bit1(&self, s: &Sig) -> Result<String> {
        if self.sig_width(s)? != 1 {
            return Err(format!(
                "expected a one-bit signal, got {} bits",
                self.sig_width(s)?
            ));
        }
        self.sig(s)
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
        // Yosys internal one-bit gate cells carry no width parameters.
        match c.kind.as_str() {
            "$_BUF_" => return self.bit1(self.port(c, "A")?),
            "$_NOT_" => {
                return Ok(format!("(~~~ {})", self.bit1(self.port(c, "A")?)?));
            }
            "$_AND_" | "$_NAND_" | "$_OR_" | "$_NOR_" | "$_XOR_"
            | "$_XNOR_" | "$_ANDNOT_" | "$_ORNOT_" => {
                let a = self.bit1(self.port(c, "A")?)?;
                let b = self.bit1(self.port(c, "B")?)?;
                return Ok(match c.kind.as_str() {
                    "$_AND_" => format!("({a} &&& {b})"),
                    "$_NAND_" => format!("(~~~ ({a} &&& {b}))"),
                    "$_OR_" => format!("({a} ||| {b})"),
                    "$_NOR_" => format!("(~~~ ({a} ||| {b}))"),
                    "$_XOR_" => format!("({a} ^^^ {b})"),
                    "$_XNOR_" => format!("(~~~ ({a} ^^^ {b}))"),
                    "$_ANDNOT_" => format!("({a} &&& (~~~ {b}))"),
                    _ => format!("({a} ||| (~~~ {b}))"),
                });
            }
            "$_MUX_" | "$_NMUX_" => {
                let a = self.bit1(self.port(c, "A")?)?;
                let b = self.bit1(self.port(c, "B")?)?;
                let s = self.bit1(self.port(c, "S")?)?;
                let m = format!("(if ({s} != 0#1) then {b} else {a})");
                return Ok(if c.kind == "$_NMUX_" {
                    format!("(~~~ {m})")
                } else {
                    m
                });
            }
            _ => {}
        }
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
                    "the cell type {other} ({}), which the tool does not read; its table: $not $pos $neg $and $or $xor $xnor $add $sub $mul $shl $shr $eq $ne $lt $le $gt $ge $logic_not $logic_and $logic_or $reduce_and $reduce_or $reduce_bool $mux $dff $_BUF_ $_NOT_ $_AND_ $_NAND_ $_OR_ $_NOR_ $_XOR_ $_XNOR_ $_ANDNOT_ $_ORNOT_ $_MUX_ $_NMUX_ $_DFF_P_ $_DFFE_PP_ $_SDFF_PP0_ $_SDFF_PP1_ $_SDFF_PN0_ $_SDFF_PN1_",
                    c.name
                ));
            }
        })
    }

    /// The next-state Lean expression of a flip-flop cell.
    fn ff_next(&self, c: &Cell, width: usize) -> Result<String> {
        let d = self.port(c, "D")?;
        if self.sig_width(d)? != width {
            return Err(format!(
                "{} {}: D and Q differ in width",
                c.kind, c.name
            ));
        }
        let d_expr = self.sig(d)?;
        match c.kind.as_str() {
            "$dff" | "$_DFF_P_" => Ok(d_expr),
            // A register with an enable (issue 2112): it takes D where the
            // enable is set, and keeps what it holds otherwise. Of the
            // registers with an enable only this one, the positive clock
            // and the positive enable, is read; a synchronous reset is read
            // on its own, in the four `$_SDFF_` cells without an enable;
            // every other register cell, the other enable polarities, an
            // enable with a reset, an asynchronous reset, is refused by
            // name as state the tool does not read.
            "$_DFFE_PP_" => {
                let e = self.bit1(self.port(c, "E")?)?;
                let q = self.sig(self.port(c, "Q")?)?;
                Ok(format!("(if ({e} != 0#1) then {d_expr} else {q})"))
            }
            "$_SDFF_PP0_" | "$_SDFF_PP1_" | "$_SDFF_PN0_" | "$_SDFF_PN1_" => {
                let r = self.bit1(self.port(c, "R")?)?;
                let active = if c.kind.contains("_PP") {
                    format!("({r} != 0#1)")
                } else {
                    format!("({r} == 0#1)")
                };
                let rst_val =
                    if c.kind.ends_with("1_") { "1#1" } else { "0#1" };
                Ok(format!("(if {active} then {rst_val} else {d_expr})"))
            }
            _ => unreachable!(),
        }
    }

    /// The Lean text of the module.
    fn lean(&self) -> Result<String> {
        let m = self.m;
        // Every cell is read, whether anything reads its output or not: a
        // cell outside the table is refused wherever it is.
        for c in &m.cells {
            if !is_ff(&c.kind) {
                self.emit_cell(c)?;
            }
        }
        // The clock: one input, the clock of every register.
        let mut clock: Option<String> = None;
        let mut ff_cells: Vec<&Cell> = Vec::new();
        for c in &m.cells {
            if !is_ff(&c.kind) {
                continue;
            }
            if c.kind == "$dff"
                && c.params.get("CLK_POLARITY").copied().unwrap_or(1) != 1
            {
                return Err(format!("$dff {}: a falling edge", c.name));
            }
            let clk_port = if c.kind == "$dff" { "CLK" } else { "C" };
            match self.port(c, clk_port)? {
                Sig::Wire(w) => match &clock {
                    None => clock = Some(w.clone()),
                    Some(k) if k == w => {}
                    Some(k) => return Err(format!("two clocks: {k} and {w}")),
                },
                _ => {
                    return Err(format!(
                        "{} {}: a clock that is not a whole wire",
                        c.kind, c.name
                    ))
                }
            }
            ff_cells.push(c);
        }
        let clock =
            clock.ok_or("no register: a unit with no state is not checked")?;
        // The clock is the unit's `clk` port, unmodified, straight into the
        // registers: a gated, divided or inverted clock is another circuit.
        let clock_port = self
            .index
            .get(&clock)
            .map(|&i| &m.wires[i])
            .filter(|w| w.input && w.width == 1);
        if clock != "\\clk" || clock_port.is_none() {
            return Err(format!(
                "the clock of the registers is {clock}, and the tool reads only the one-bit input port clk, unmodified"
            ));
        }
        fn wires_of(s: &Sig, out: &mut Vec<String>) {
            match s {
                Sig::Const(_) => {}
                Sig::Wire(w) | Sig::Slice(w, _, _) => out.push(w.clone()),
                Sig::Cat(ps) => ps.iter().for_each(|p| wires_of(p, out)),
            }
        }
        let reads_clock = |s: &Sig| {
            let mut v = Vec::new();
            wires_of(s, &mut v);
            v.contains(&clock)
        };
        for c in &m.cells {
            let clk_port = match c.kind.as_str() {
                "$dff" => Some("CLK"),
                k if is_ff(k) => Some("C"),
                _ => None,
            };
            for (p, s) in &c.conns {
                if Some(p.as_str()) == clk_port {
                    continue;
                }
                if reads_clock(s) {
                    return Err(format!(
                        "{} {} reads the clock {clock} at its port {p}, which only the registers' clock port may",
                        c.kind, c.name
                    ));
                }
            }
        }
        for (lhs, rhs) in &m.aliases {
            if matches!(lhs, Target::Wire(w) | Target::Bit(w, _) if *w == clock)
            {
                return Err(format!(
                    "the clock {clock} is the target of a connection, and only the registers' clock port may read it"
                ));
            }
            if reads_clock(rhs) {
                let l = match lhs {
                    Target::Wire(w) | Target::Bit(w, _) => w,
                };
                return Err(format!(
                    "{l} is connected to the clock {clock}, which only the registers' clock port may read"
                ));
            }
        }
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

        // The wires (and bits of bit-driven combinational wires) to
        // compute, in an order that reads only what is computed: depth
        // first from the registers' inputs and the outputs.
        let mut order: Vec<Node> = Vec::new();
        let mut state: HashMap<Node, u8> = HashMap::new(); // 1 in progress, 2 done
        let mut roots: Vec<Node> = Vec::new();
        for w in &outputs {
            self.reads_nodes(&Sig::Wire(w.name.clone()), &mut roots)?;
        }
        for c in &ff_cells {
            self.reads_nodes(self.port(c, "D")?, &mut roots)?;
            if c.kind.starts_with("$_SDFF_") {
                self.reads_nodes(self.port(c, "R")?, &mut roots)?;
            }
            if c.kind == "$_DFFE_PP_" {
                self.reads_nodes(self.port(c, "E")?, &mut roots)?;
                self.reads_nodes(self.port(c, "Q")?, &mut roots)?;
            }
        }
        let mut stack: Vec<(Node, bool)> =
            roots.iter().rev().map(|r| (r.clone(), false)).collect();
        while let Some((node, expanded)) = stack.pop() {
            if expanded {
                state.insert(node.clone(), 2);
                order.push(node);
                continue;
            }
            match state.get(&node) {
                Some(2) => continue,
                Some(1) => {
                    let label = match &node {
                        Node::Wire(w) => w.clone(),
                        Node::Bit(w, b) => format!("{w}[{b}]"),
                    };
                    return Err(format!(
                        "a combinational loop through {label}"
                    ));
                }
                _ => {}
            }
            state.insert(node.clone(), 1);
            stack.push((node.clone(), true));
            let mut deps = Vec::new();
            match &node {
                Node::Wire(w) => {
                    match self.source.get(w).ok_or_else(|| {
                        format!("{w} is read and has no driver")
                    })? {
                        Source::Input | Source::Register(_) => {}
                        Source::Bits(_) if self.reg_wires.contains(w) => {}
                        Source::Alias(s) => self.reads_nodes(s, &mut deps)?,
                        Source::Cell(ci) => {
                            for (p, s) in &m.cells[*ci].conns {
                                if p != "Y" {
                                    self.reads_nodes(s, &mut deps)?;
                                }
                            }
                        }
                        Source::Bits(_) => unreachable!(),
                    }
                }
                Node::Bit(w, b) => {
                    let bsrc = match self.source.get(w) {
                        Some(Source::Bits(bs)) => bs[*b].as_ref(),
                        _ => None,
                    }
                    .ok_or_else(|| {
                        format!("{w}[{b}] is read and has no driver")
                    })?;
                    match bsrc {
                        BitSource::Register(_) => {}
                        BitSource::Alias(s) => {
                            self.reads_nodes(s, &mut deps)?;
                        }
                        BitSource::Cell(ci) => {
                            for (p, s) in &m.cells[*ci].conns {
                                if p != "Y" {
                                    self.reads_nodes(s, &mut deps)?;
                                }
                            }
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
        let mut seen: HashSet<Node> = HashSet::new();
        let mut out = String::new();
        let u = format!("«{}»", self.unit);
        writeln!(out, "-- Generated by netlist_lean from the netlist of the Verilog of the unit `{}`.", m.name).unwrap();
        writeln!(out, "namespace {u}.Net\n").unwrap();
        writeln!(out, "/-- One rising edge of the netlist: the state after it, and the outputs before it. -/").unwrap();
        writeln!(out, "def edge (s : {u}.State) (i : {u}.Inputs) : {u}.State × {u}.Outputs :=").unwrap();
        for node in order {
            if !seen.insert(node.clone()) {
                continue;
            }
            match node {
                Node::Wire(w) => {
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
                        Source::Register(_) => {
                            format!("s.{}", lean_name(&w)?)
                        }
                        Source::Bits(_) if self.reg_wires.contains(&w) => {
                            format!("s.{}", lean_name(&w)?)
                        }
                        Source::Alias(s) => {
                            if self.sig_width(s)? != width {
                                return Err(format!(
                                    "{w} is connected to a signal of another width"
                                ));
                            }
                            self.sig(s)?
                        }
                        Source::Cell(ci) => self.emit_cell(&m.cells[*ci])?,
                        Source::Bits(_) => unreachable!(),
                    };
                    writeln!(
                        out,
                        "  let w{wi} : BitVec {width} := {e}  -- {w}"
                    )
                    .unwrap();
                }
                Node::Bit(w, b) => {
                    let wi = self.index[&w];
                    let bsrc = match &self.source[&w] {
                        Source::Bits(bs) => bs[b].as_ref().unwrap(),
                        _ => unreachable!(),
                    };
                    let e = match bsrc {
                        BitSource::Alias(s) => self.bit1(s)?,
                        BitSource::Cell(ci) => self.emit_cell(&m.cells[*ci])?,
                        BitSource::Register(_) => unreachable!(),
                    };
                    writeln!(
                        out,
                        "  let b{wi}_{b} : BitVec 1 := {e}  -- {w}[{b}]"
                    )
                    .unwrap();
                }
            }
        }
        // State fields, in wire declaration order for deterministic output.
        let mut st = Vec::new();
        for w in &m.wires {
            if !self.reg_wires.contains(&w.name) {
                continue;
            }
            let next_expr = match &self.source[&w.name] {
                Source::Register(ci) => self.ff_next(&m.cells[*ci], w.width)?,
                Source::Bits(bs) => {
                    let mut parts = Vec::with_capacity(bs.len());
                    for b in bs.iter().rev() {
                        let Some(BitSource::Register(ci)) = b else {
                            unreachable!()
                        };
                        parts.push(self.ff_next(&m.cells[*ci], 1)?);
                    }
                    if parts.len() == 1 {
                        parts[0].clone()
                    } else {
                        format!("({})", parts.join(" ++ "))
                    }
                }
                _ => unreachable!(),
            };
            st.push(format!("{} := {next_expr}", lean_name(&w.name)?));
        }
        let mut os = Vec::new();
        for w in &outputs {
            os.push(format!(
                "{} := {}",
                lean_name(&w.name)?,
                self.sig(&Sig::Wire(w.name.clone()))?
            ));
        }
        writeln!(
            out,
            "  ({{ {} }}, {{ {} }})\n",
            st.join(", "),
            os.join(", ")
        )
        .unwrap();
        // The registers before the first edge, from the `init` attributes
        // of their wires: all of them or none.
        let mut inits = Vec::new();
        let mut missing = Vec::new();
        for w in &m.wires {
            if !self.reg_wires.contains(&w.name) {
                continue;
            }
            match &w.init {
                Some(b) => inits.push(format!(
                    "{} := {}",
                    lean_name(&w.name)?,
                    lean_const(b)?
                )),
                None => missing.push(w.name.clone()),
            }
        }
        if !inits.is_empty() {
            if !missing.is_empty() {
                return Err(format!(
                    "the registers {missing:?} have no initial value and the others have"
                ));
            }
            writeln!(
                out,
                "/-- The registers before the first edge, as the Verilog gives them. -/"
            )
            .unwrap();
            writeln!(
                out,
                "def init : {u}.State := {{ {} }}\n",
                inits.join(", ")
            )
            .unwrap();
        }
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
