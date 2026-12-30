// SPDX-License-Identifier: Apache-2.0
//! The netlists of the units of `units.rs`, a file in each language, for
//! the tools that read them: `gen DIR`. The one with a port of no bits is in
//! Verilog alone, since VHDL has no type for the port.
fn main() {
    let dir = std::env::args().nth(1).expect("a directory");
    let write = |name: &str, end: &str, text: String| {
        std::fs::write(format!("{dir}/{name}.{end}"), text).expect("a file");
    };
    for u in undriven_units::units() {
        write(&u.name, "v", u.verilog());
        write(&u.name, "vhd", u.vhdl());
    }
    write(
        "empty",
        "v",
        undriven_units::Empty::lowered("empty").verilog(),
    );
}
