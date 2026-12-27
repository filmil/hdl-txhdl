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
