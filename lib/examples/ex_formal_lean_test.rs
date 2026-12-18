// SPDX-License-Identifier: Apache-2.0
//! The digit of `ex_formal` prints the Lean 4 model checked in as
//! `lib/lean/ex_formal.lean` (issue 2105), so a change to the generator or to the digit shows as
//! a difference in that file, which is checked with Lean by hand.

// The example whole, for its `Digit`; its `main` is not run here.
#[allow(dead_code)]
#[path = "ex_formal.rs"]
mod ex_formal;

#[test]
fn the_digit_prints_its_checked_in_model() {
    let got = txhdl::netlist::lean::lean(&ex_formal::Digit::lowered("digit"));
    assert_eq!(
        got,
        include_str!("../lean/ex_formal.lean"),
        "print it again with: bazel run //lib/examples:ex_formal -- --lean \
         > lib/lean/ex_formal.lean, and check it with Lean"
    );
}
