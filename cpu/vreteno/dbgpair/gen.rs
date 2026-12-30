// SPDX-License-Identifier: Apache-2.0
//! The netlist of the core and its debug module, with the program in the
//! core's instruction memory, on standard output.
use dbgpair::{program, Dbgpair};

fn main() {
    let mut net = Dbgpair::lowered("dbgpair");
    let text: Vec<u128> = program().iter().map(|w| u128::from(*w)).collect();
    let cpu = net.instances.iter_mut().find(|i| i.name == "cpu");
    let hart = &mut cpu.expect("the hart").unit;
    let core = hart.instances.iter_mut().find(|i| i.name == "core");
    core.expect("its core").unit.init("imem", &text);
    print!("{}", net.verilog());
}
