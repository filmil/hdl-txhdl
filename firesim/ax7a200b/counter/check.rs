// SPDX-License-Identifier: Apache-2.0
//! Whether a design may be cut in two by FireAxe (issue 2385). FireAxe does not
//! see into a black box. A path through one from an input to an output within
//! a cycle, which nobody has told it of, gives wrong values and no message:
//! `through.rs` shows that. TxHDL's netlist knows every such path, so each unit
//! at a cut is asked for them, the one that is cut out and the one that stays,
//! before FireSim's compiler makes a half.
//!
//! A path in the circuit's own modules, outside of the boxes, needs no check
//! here: FireAxe follows every connection of those itself, and in the exact
//! mode, which the halves are made in, it refuses a chain of more than two
//! such paths over a cut (`CheckCombLogic.scala`).
use txhdl::comp::trace::Kind;
use txhdl::netlist::Lowered;

/// A path that is known: the unit, its input, and the output that depends on
/// it within the cycle. This is the one list of them. A path that FireAxe is
/// told of has its place here too, once a design with one can be cut (issue
/// 2384).
type Path = (&'static str, &'static str, &'static str);

/// `More` has its path on purpose, and its test wants the wrong values.
const KNOWN: [Path; 1] = [("more", "word", "more")];

/// Refuses the unit `name` if it has a path that is not in the list, or none
/// where the list has one, or if its paths cannot be told.
pub fn paths(name: &str, net: &Lowered) -> Result<(), String> {
    of_list(name, net, &KNOWN)
}

fn of_list(name: &str, net: &Lowered, known: &[Path]) -> Result<(), String> {
    let plain = |k: &Kind| matches!(k, Kind::In | Kind::Out);
    if let Some((p, ..)) = net.ports.iter().find(|(_, k, ..)| !plain(k)) {
        return Err(format!(
            "`{name}` cannot be cut out or stay beside a cut: its port `{p}` \
             is a channel or a pad, and whether its `ready` depends on another \
             port within a cycle is not known here (issue 2385)"
        ));
    }
    let found = net.comb_paths();
    let listed = |i: &str, o: &str| {
        known
            .iter()
            .any(|(u, a, b)| *u == name && *a == i && *b == o)
    };
    if let Some((i, o)) = found.iter().find(|(i, o)| !listed(i, o)) {
        return Err(format!(
            "`{name}` cannot be cut out or stay beside a cut: its output `{o}` \
             depends on its input `{i}` within the cycle. FireAxe is not told \
             of that, and the halves would give wrong values with no message \
             (issues 2245 and 2385)"
        ));
    }
    let gone = known.iter().find(|(u, a, b)| {
        *u == name && !found.iter().any(|(i, o)| i == a && o == b)
    });
    match gone {
        Some((_, i, o)) => Err(format!(
            "`{name}` has no path from `{i}` to `{o}` within the cycle any \
             more: take it off the list in check.rs"
        )),
        None => Ok(()),
    }
}

/// The names and the signs of Verilog's text, without its comments.
fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or_default();
        let mut word = String::new();
        for c in line.chars().chain([' ']) {
            if c.is_ascii_alphanumeric() || c == '_' {
                word.push(c);
                continue;
            }
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        }
    }
    out
}

/// The modules of FireSim's own that its circuit has as black boxes: the two
/// bridges, which it knows.
const BRIDGES: [&str; 2] = ["RationalClockBridge", "PeekPokeBridge"];

/// The Verilog modules of a circuit's black boxes: a box's `defname`, or its own
/// name if it has none.
fn black_boxes(circuit: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut inside = false;
    for l in circuit.lines() {
        let mut words = l
            .split(|c: char| c.is_whitespace() || ":=".contains(c))
            .filter(|w| !w.is_empty());
        match (words.next(), words.next()) {
            (Some("extmodule"), Some(name)) => {
                inside = true;
                found.push(name);
            }
            (Some("module"), _) => inside = false,
            (Some("defname"), Some(name)) if inside => {
                found.pop();
                found.push(name);
            }
            _ => {}
        }
    }
    found
}

/// Refuses a circuit with a black box that none of `boxes` is, by the names of
/// their modules: a unit that was not named here was not asked. `boxes` are
/// texts of Verilog, one module each.
pub fn all_named(circuit: &str, boxes: &[String]) -> Result<(), String> {
    let modules: Vec<String> = boxes
        .iter()
        .filter_map(|b| tokens(b).into_iter().nth(1))
        .collect();
    let mut in_it = black_boxes(circuit);
    in_it.retain(|n| !BRIDGES.contains(n));
    match in_it.iter().find(|n| !modules.iter().any(|m| m == *n)) {
        Some(n) => Err(format!(
            "the circuit has the black box `{n}`, and its unit was not asked \
             for a path within a cycle: name it in _AT_THE_CUT (issue 2385)"
        )),
        None if in_it.is_empty() => {
            Err("the circuit has no black box of ours".to_string())
        }
        None => Ok(()),
    }
}

/// Refuses a box, the Verilog by hand around the unit `unit`, that does more
/// than join the unit's ports to its own by their names, each of its own once.
/// FireAxe does not see what a box does itself, and the unit's netlist does not
/// say it. A name that is no port would be a wire that Verilog makes unasked,
/// and could join two ports of the unit. Two ports that have changed places are
/// not seen here: the design is wrong in one piece then too, which the test of
/// that finds.
pub fn names_alone(unit: &str, text: &str) -> Result<(), String> {
    let all = tokens(text);
    let is_name = |t: &str| {
        t.starts_with(|c: char| c.is_ascii_alphabetic()) && !t.contains(' ')
    };
    let head = all.iter().position(|t| t == ")").unwrap_or(all.len());
    let sign = |t: &str| ["(", ",", "[", ":", "]"].contains(&t);
    let number = |t: &str| t.chars().all(|c| c.is_ascii_digit());
    let mut rest = all[head..].iter().map(String::as_str);
    let mut next = |what: &str| -> Result<String, String> {
        let got = rest.next().unwrap_or("the end");
        let fits = match what {
            "a name" => is_name(got),
            "`,` or `)`" => got == "," || got == ")",
            sign => got == sign,
        };
        fits.then(|| got.to_string())
            .ok_or_else(|| wrong(unit, got, what))
    };
    // Its own ports: names, and their widths by numbers.
    let odd = |t: &&String| !(is_name(t) || sign(t) || number(t));
    if let Some(t) = all[..head].iter().find(odd) {
        return Err(wrong(unit, t, "a port"));
    }
    // The name of a port is the last word before a comma or the end.
    let mut own: Vec<&str> = (0..head)
        .filter(|k| is_name(&all[*k]))
        .filter(|k| *k + 1 == head || all[*k + 1] == ",")
        .map(|k| all[k].as_str())
        .collect();
    let mut joined = Vec::new();
    for what in [")", ";", unit, "a name", "("] {
        next(what)?;
    }
    loop {
        for what in [".", "a name", "("] {
            next(what)?;
        }
        joined.push(next("a name")?);
        next(")")?;
        if next("`,` or `)`")? == ")" {
            break;
        }
    }
    for what in [";", "endmodule", "the end"] {
        next(what)?;
    }
    own.sort_unstable();
    joined.sort_unstable();
    if own == joined {
        return Ok(());
    }
    Err(format!(
        "the box of `{unit}` has to join each of its ports once: its ports are \
         {own:?}, and it joins {joined:?} (issue 2385)"
    ))
}

fn wrong(unit: &str, got: &str, what: &str) -> String {
    format!(
        "the box of `{unit}` has to join ports by their names and do nothing \
         else: `{got}` stands where {what} should be (issue 2385)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{counter::Counter, pair, through};
    use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
    use txhdl::types::U;
    use txhdl::{lower, Trace};

    #[test]
    fn the_units_that_are_cut_have_the_paths_of_the_list() {
        for (name, net) in [
            ("counter", Counter::lowered("counter")),
            ("near", pair::Near::lowered("near")),
            ("far", pair::Far::lowered("far")),
            ("sum", through::Sum::lowered("sum")),
            ("more", through::More::lowered("more")),
        ] {
            assert_eq!(paths(name, &net), Ok(()));
        }
    }

    /// Both ways: a path that nobody has listed, by the names of its two
    /// ports, and one that is listed and is not there.
    #[test]
    fn the_list_is_exact() {
        let more = through::More::lowered("more");
        let e = of_list("more", &more, &[]).unwrap_err();
        assert!(
            e.contains("output `more` depends on its input `word`"),
            "{e}"
        );
        let sum = through::Sum::lowered("sum");
        let e = of_list("sum", &sum, &[("sum", "a", "z")]).unwrap_err();
        assert!(e.contains("no path from `a` to `z`"), "{e}");
    }

    #[derive(Trace, Default)]
    pub struct Passes {}
    #[lower]
    impl Unit for Passes {
        async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
            loop {
                DefaultClock::rising().await;
                let v = inp.recv_if(out.ready());
                if v.is_some() {
                    out.send(v.unwrap_or_default());
                }
            }
        }
    }

    #[test]
    fn a_channel_at_the_edge_is_refused() {
        let e = paths("passes", &Passes::lowered("passes")).unwrap_err();
        assert!(e.contains("its port `inp` is a channel"), "{e}");
    }

    const BOX: &str = include_str!("more_box.v");

    /// A design that is cut with one of its units left out of the list.
    #[test]
    fn every_box_of_the_circuit_is_named() {
        let fir = include_str!("../../testdata/GCD.fir");
        let of = |boxes: &[&str]| {
            let boxes: Vec<String> =
                boxes.iter().map(|b| b.to_string()).collect();
            all_named(&crate::circuit::through_circuit(fir), &boxes)
        };
        assert_eq!(of(&[BOX, include_str!("sum_box.v")]), Ok(()));
        let e = of(&[include_str!("sum_box.v")]).unwrap_err();
        assert!(e.contains("black box `more_box`"), "{e}");
        assert!(all_named("", &[]).is_err());
    }

    /// A box without a `defname` has its own name in Verilog.
    #[test]
    fn a_box_is_known_by_its_own_name_too() {
        let fir = "circuit x :\n  extmodule One :\n    input a : UInt<1>\n\n  \
                   extmodule Two :\n    defname=two_box\n\n  extmodule Three :\n\
                   \n  module x :\n    input defname : UInt<1>\n";
        assert_eq!(black_boxes(fir), ["One", "two_box", "Three"]);
        let boxes = ["module One(input a);".to_string()];
        let e = all_named(fir, &boxes).unwrap_err();
        assert!(e.contains("black box `two_box`"), "{e}");
    }

    #[test]
    fn the_boxes_join_names_alone() {
        for (unit, text) in [
            ("counter", include_str!("gcd_box.v")),
            ("near", include_str!("near_box.v")),
            ("far", include_str!("far_box.v")),
            ("sum", include_str!("sum_box.v")),
            ("more", BOX),
        ] {
            assert_eq!(names_alone(unit, text), Ok(()));
        }
    }

    /// Each kind of logic that a box could have of its own.
    #[test]
    fn a_box_with_logic_is_refused() {
        for (from, to) in [
            (".word(word)", ".word(word & more)"),
            (".word(word)", ".word(~word)"),
            (".word(word)", ".word(word[3])"),
            (".word(word)", ".word(16'h0)"),
            ("  more unit_more (", "  wire x = word;\n  more unit_more ("),
            ("  more unit_more (", "  other unit_more ("),
            ("  more unit_more (", "  more #(1) unit_more ("),
            ("endmodule", "  assign more = word;\nendmodule"),
            ("endmodule", "endmodule\nmodule x(input a); endmodule"),
            ("  output [15:0] more", "  output [15:0] more = word"),
            // A wire that Verilog makes unasked, a port twice, and one that
            // nothing is joined to.
            (".more(more)", ".more(other)"),
            (".more(more)", ".more(word)"),
            ("    .rst(reset),\n", ""),
        ] {
            assert_eq!(BOX.matches(from).count(), 1, "{from}");
            let e = names_alone("more", &BOX.replace(from, to));
            assert!(e.is_err(), "taken: {to}");
        }
    }
}
