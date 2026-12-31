// SPDX-License-Identifier: Apache-2.0
//! FireSim's circuit for its GCD example, with the design replaced by a
//! Verilog black box of the same ports (issue 2229). The clock bridge, the
//! peek-poke bridge and the module that joins them stay as FireSim has them.
//!
//! The two files are read as text. What is looked for has to be there once,
//! and the design's ports, the modules around it and the two bridges have to be
//! those known here, so another version of the example stops the build.

/// The design's ports beside its clock and its reset, as the example has them.
const PORTS: &str = "output io : { flip a : UInt<16>, flip b : UInt<16>, \
    flip e : UInt<1>, z : UInt<16>, v : UInt<1>}";

/// The design as a black box. `gcd_box` is `gcd_box.v`. FIRRTL names a port of
/// the bundle `io_a` in Verilog, and the reset is a `UInt<1>`, as the
/// peek-poke bridge drives it.
fn black_box() -> String {
    format!(
        "  extmodule GCDDUT :\n    input clock : Clock\n    \
         input reset : UInt<1>\n    {PORTS}\n    defname = gcd_box\n\n"
    )
}

/// Where `what` is in `text`, which has it once.
fn once(text: &str, what: &str) -> usize {
    assert_eq!(text.matches(what).count(), 1, "`{what}` in the example");
    text.find(what).unwrap_or_default()
}

/// The names of the modules in `text`, black boxes too, in order.
fn modules(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|l| {
            let black = l.strip_prefix("  extmodule ");
            black.or_else(|| l.strip_prefix("  module "))
        })
        .map(|name| name.trim_end_matches(" :"))
        .collect()
}

/// The circuit: GCD's three modules, between the clock bridge and the
/// peek-poke bridge, become the black box.
pub fn circuit(gcd: &str) -> String {
    let from = once(gcd, "  module GCDInner :\n");
    let to = once(gcd, "  extmodule PeekPokeBridge :\n");
    let cut = gcd.get(from..to).expect("the bridge is behind the design");
    assert_eq!(modules(cut), ["GCDInner", "GCDInner_1", "GCDDUT"]);
    let dut = &cut[once(cut, "  module GCDDUT :\n")..];
    let ports: Vec<&str> = dut
        .lines()
        .skip(1)
        .map(|l| l.split(" @[").next().unwrap_or(l).trim())
        .take_while(|l| !l.is_empty())
        .collect();
    let want = ["input clock : Clock", "input reset : Reset", PORTS];
    assert_eq!(ports, want, "the design's ports are others");
    let made = format!("{}{}{}", &gcd[..from], black_box(), &gcd[to..]);
    let left = ["RationalClockBridge", "GCDDUT", "PeekPokeBridge", "GCD"];
    assert_eq!(modules(&made), left);
    made
}

/// The circuit with the black box in a plain module, for FireAxe to cut there
/// (issue 2245): FireAxe wraps the module that it cuts out, and makes that
/// wrapper for a FIRRTL module only. The module's name is the one that the
/// configurations in FireSim's own compiler cut out, so none has to be built.
pub fn circuit_to_cut(gcd: &str) -> String {
    let whole = circuit(gcd);
    let from = once(&whole, "  extmodule GCDDUT :\n");
    let to = once(&whole, "  extmodule PeekPokeBridge :\n");
    let boxed = black_box().replace("extmodule GCDDUT", "extmodule GcdBox");
    let inputs: String = ["a", "b", "e"]
        .iter()
        .map(|p| format!("    box.io.{p} <= io.{p}\n"))
        .collect();
    let around = format!(
        "  module RocketTile :\n    input clock : Clock\n    \
         input reset : UInt<1>\n    {PORTS}\n\n    inst box of GcdBox\n    \
         box.clock <= clock\n    box.reset <= reset\n{inputs}    \
         io.z <= box.io.z\n    io.v <= box.io.v\n\n"
    );
    let made = format!("{}{boxed}{around}{}", &whole[..from], &whole[to..]);
    once(&made, "inst dut of GCDDUT");
    let made = made.replace("inst dut of GCDDUT", "inst dut of RocketTile");
    let left = [
        "RationalClockBridge",
        "GcdBox",
        "RocketTile",
        "PeekPokeBridge",
        "GCD",
    ];
    assert_eq!(modules(&made), left);
    made
}

/// A wire between two units, one of which FireAxe cuts out: its name, its type,
/// and whether the near one drives it, the one that stays.
type Wire = (&'static str, &'static str, bool);

/// The wires between the two units of `pair.rs`.
const WIRES: [Wire; 6] = [
    ("ask_valid", "UInt<1>", true),
    ("ask", "UInt<16>", true),
    ("ask_ready", "UInt<1>", false),
    ("answer_valid", "UInt<1>", false),
    ("answer", "UInt<16>", false),
    ("answer_ready", "UInt<1>", true),
];

/// The wires between the two units of `through.rs`: the word, and what the far
/// one makes of it in the same cycle.
const THROUGH: [Wire; 2] =
    [("word", "UInt<16>", true), ("more", "UInt<16>", false)];

/// The circuit with the two units of `pair.rs` in the design's place.
pub fn pair_circuit(gcd: &str) -> String {
    two_boxes(gcd, "near_box", "far_box", &WIRES)
}

/// The same with the two of `through.rs`.
pub fn through_circuit(gcd: &str) -> String {
    two_boxes(gcd, "sum_box", "more_box", &THROUGH)
}

/// The circuit with two units in the design's place (issue 2245), each a black
/// box, of the modules `near_name` and `far_name` in Verilog, with `wires`
/// between them; the far one in the module that FireAxe cuts out. Uncut, the
/// same circuit is the whole of the two.
fn two_boxes(
    gcd: &str,
    near_name: &str,
    far_name: &str,
    all: &[Wire],
) -> String {
    let whole = circuit(gcd);
    let from = once(&whole, "  extmodule GCDDUT :\n");
    let to = once(&whole, "  extmodule PeekPokeBridge :\n");
    let clocked = "    input clock : Clock\n    input reset : UInt<1>\n";
    let wires = |near: bool| -> String {
        let port = |(name, of, drives): &(&str, &str, bool)| {
            let way = if *drives == near { "output" } else { "input" };
            format!("    {way} {name} : {of}\n")
        };
        all.iter().map(port).collect()
    };
    // `to` is driven by `from` for the wires that the near side drives, or
    // for the others.
    let join = |near: bool, to: &str, from: &str| -> String {
        all.iter()
            .filter(|w| w.2 == near)
            .map(|(name, _, _)| format!("    {to}{name} <= {from}{name}\n"))
            .collect()
    };
    let near = format!(
        "  extmodule NearBox :\n{clocked}    {PORTS}\n{}    \
         defname = {near_name}\n\n",
        wires(true)
    );
    let far = format!(
        "  extmodule FarBox :\n{clocked}{}    defname = {far_name}\n\n",
        wires(false)
    );
    let tile = format!(
        "  module RocketTile :\n{clocked}{}\n    inst box of FarBox\n    \
         box.clock <= clock\n    box.reset <= reset\n{}{}\n",
        wires(false),
        join(true, "box.", ""),
        join(false, "", "box."),
    );
    let dut = format!(
        "  module GCDDUT :\n{clocked}    {PORTS}\n\n    \
         inst near of NearBox\n    inst far of RocketTile\n    \
         near.clock <= clock\n    near.reset <= reset\n    \
         far.clock <= clock\n    far.reset <= reset\n    \
         near.io.a <= io.a\n    near.io.b <= io.b\n    \
         near.io.e <= io.e\n    io.z <= near.io.z\n    \
         io.v <= near.io.v\n{}{}\n",
        join(true, "far.", "near."),
        join(false, "near.", "far."),
    );
    let made =
        format!("{}{near}{far}{tile}{dut}{}", &whole[..from], &whole[to..]);
    let left = [
        "RationalClockBridge",
        "NearBox",
        "FarBox",
        "RocketTile",
        "GCDDUT",
        "PeekPokeBridge",
        "GCD",
    ];
    assert_eq!(modules(&made), left);
    made
}

/// The annotations of the two bridges, without those on GCD's insides. The
/// file is a list with one object at each indent of two.
pub fn annotations(gcd: &str) -> String {
    let body = gcd.trim();
    let body = body.strip_prefix('[').and_then(|b| b.strip_suffix(']'));
    let body = body.expect("a list of annotations");
    let bridges: Vec<&str> = body
        .split("\n  },")
        .map(|a| a.trim_end().trim_end_matches("\n  }").trim_end())
        .filter(|a| a.contains("\"firesim.lib.bridgeutils.BridgeAnnotation\""))
        .collect();
    let of = |k: usize, name: &str| {
        let target = format!("\"target\":\"~GCD|{name}\"");
        bridges.get(k).is_some_and(|a| a.contains(&target))
    };
    assert!(
        bridges.len() == 2
            && of(0, "RationalClockBridge")
            && of(1, "PeekPokeBridge"),
        "the example's bridges are others"
    );
    let made = format!("[{}\n  }}\n]\n", bridges.join("\n  },"));
    assert!(!made.contains("GCDInner"), "GCD's insides are still named");
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIR: &str = include_str!("../../testdata/GCD.fir");
    const ANNO: &str = include_str!("../../testdata/GCD.anno.json");

    #[test]
    fn the_design_is_a_box_and_all_else_stays() {
        let made = circuit(FIR);
        assert_eq!(made.matches("extmodule ").count(), 3, "{made}");
        assert_eq!(made.matches("  module ").count(), 1, "{made}");
        assert!(made.contains("inst dut of GCDDUT"));
        let kept = &FIR[FIR.find("  extmodule PeekPokeBridge").unwrap()..];
        assert!(made.ends_with(kept));
    }

    /// The box is in the module to be cut out, and nowhere else; the module
    /// that joins the bridges has that module in its place.
    #[test]
    fn the_box_to_cut_is_in_a_module_of_its_own() {
        let made = circuit_to_cut(FIR);
        assert_eq!(made.matches("inst box of GcdBox").count(), 1, "{made}");
        assert_eq!(made.matches("inst dut of RocketTile").count(), 1);
        assert_eq!(made.matches("defname = gcd_box").count(), 1);
        assert!(!made.contains("GCDDUT"), "{made}");
        // Each port of the bundle is joined once, in its own direction.
        for joined in ["box.io.a <= io.a", "box.io.b <= io.b"] {
            assert_eq!(made.matches(joined).count(), 1, "{made}");
        }
        for joined in
            ["box.io.e <= io.e", "io.z <= box.io.z", "io.v <= box.io.v"]
        {
            assert_eq!(made.matches(joined).count(), 1, "{made}");
        }
    }

    /// Each wire between the two units is joined twice: between the near box
    /// and the module that is cut out, and between that module and its box.
    #[test]
    fn the_wires_of_the_pair_are_all_joined() {
        joined(&pair_circuit(FIR), &WIRES);
        joined(&through_circuit(FIR), &THROUGH);
    }

    fn joined(made: &str, wires: &[Wire]) {
        for &(name, _, near) in wires {
            let (across, inside) = if near {
                let across = format!("    far.{name} <= near.{name}\n");
                (across, format!("    box.{name} <= {name}\n"))
            } else {
                let across = format!("    near.{name} <= far.{name}\n");
                (across, format!("    {name} <= box.{name}\n"))
            };
            assert_eq!(made.matches(&across).count(), 1, "{made}");
            assert_eq!(made.matches(&inside).count(), 1, "{made}");
        }
        assert_eq!(made.matches("inst far of RocketTile").count(), 1);
    }

    /// Another example stops the build: a port more, or a module between.
    #[test]
    fn another_example_is_refused() {
        let refused = |fir: String| {
            let quiet = std::panic::catch_unwind(|| circuit(&fir));
            assert!(quiet.is_err(), "taken:\n{fir}");
        };
        let dut = "  module GCDDUT :\n    input clock : Clock\n";
        refused(FIR.replace(dut, &format!("{dut}    input more : UInt<1>\n")));
        refused(FIR.replace(dut, &format!("  module Other :\n\n{dut}")));
        let named = "~GCD|PeekPokeBridge\"";
        let other = ANNO.replace(named, "~GCD|OtherBridge\"");
        assert!(std::panic::catch_unwind(|| annotations(&other)).is_err());
    }

    #[test]
    fn the_two_bridges_keep_their_annotations() {
        let made = annotations(ANNO);
        for one in ["~GCD|RationalClockBridge\"", "~GCD|PeekPokeBridge\""] {
            assert!(made.contains(one), "{made}");
        }
        let (open, close) = (made.matches('{').count(), made.matches('}'));
        assert_eq!(open, close.count(), "{made}");
        assert!(!made.contains("FAMEModel") && !made.contains("FpgaDebug"));
    }
}
