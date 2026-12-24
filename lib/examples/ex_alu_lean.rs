// SPDX-License-Identifier: Apache-2.0
//! The unit newly admitted by widening `slt` to any target width
//! (issue 2112): `ex_alu`'s `Alu`. `ex_alu.rs` is included unchanged
//! as a module; every operation in its table is replayed in Lean.
#[path = "ex_alu.rs"]
#[allow(dead_code)]
mod alu_ex;

use alu_ex::{Alu, Op};
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::U;

fn main() {
    let (op_out, op) = signal::<Op, DefaultClock>();
    let (a_out, a) = signal::<U<32>, DefaultClock>();
    let (b_out, b) = signal::<U<32>, DefaultClock>();
    let (y_out, y) = signal::<U<32>, DefaultClock>();
    let mut alu = Alu::default();
    let result = alu.r;
    let init = vec![("r", result.get().raw())];
    let mut sim = Running::new(alu.run((op, a, b), y_out));
    let table: [(Op, u32, u32); 10] = [
        (Op::Add, 7, 5),
        (Op::Sub, 7, 9),
        (Op::And, 0xF0F0, 0xFF00),
        (Op::Or, 0xF0F0, 0x0F0F),
        (Op::Xor, 0xFFFF, 0x0FF0),
        (Op::Sll, 1, 31),
        (Op::Srl, 0x8000_0000, 4),
        (Op::Sra, 0x8000_0000, 4),
        (Op::Slt, 0xFFFF_FFFF, 1),
        (Op::Sltu, 0xFFFF_FFFF, 1),
    ];
    let mut cycles = Vec::new();
    for (o, x, z) in table {
        op_out.set(o);
        a_out.set(x);
        b_out.set(z);
        sim.cycle();
        cycles.push(Cycle {
            inputs: vec![
                ("op", o as u128),
                ("a", u128::from(x)),
                ("b", u128::from(z)),
            ],
            reset: false,
            state: vec![("r", result.get().raw())],
            words: vec![],
            outputs: vec![("y", y.get().raw())],
        });
    }
    sim.cycle();
    cycles.push(Cycle {
        inputs: vec![
            ("op", Op::Sltu as u128),
            ("a", 0xFFFF_FFFFu128),
            ("b", 1u128),
        ],
        reset: false,
        state: vec![("r", result.get().raw())],
        words: vec![],
        outputs: vec![("y", y.get().raw())],
    });
    stop();
    let net = Alu::lowered("alu");
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}
