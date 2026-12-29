// SPDX-License-Identifier: Apache-2.0
//! The netlist of the pipeline with four lines, on standard output.
use pipehand::Mac;

fn main() {
    print!("{}", Mac::<4>::lowered("mac").verilog());
}
