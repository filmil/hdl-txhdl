// SPDX-License-Identifier: Apache-2.0
//! A number of 2^31 or more that no width is known for is written in
//! Verilog with the bits it needs (issue 2307). It was a plain decimal,
//! which is signed and has 32 bits there, so a register of forty bits took
//! the sign of 4294967295 and held forty ones. Here is what is written for
//! one alone, in a choice, in a sum and on an output, in Verilog and in
//! VHDL, beside what the Rust run gives.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

#[derive(Trace, Default)]
pub struct Big {
    pub plain: Reg<U<40>>,
    pub least: Reg<U<40>>,
    pub under: Reg<U<40>>,
    pub pick: Reg<U<40>>,
    pub sum: Reg<U<40>>,
    pub wide: Reg<U<40>>,
}

#[lower]
impl Unit for Big {
    async fn run(&mut self, s: In<Bit>, q: Out<U<40>>) {
        loop {
            DefaultClock::rising().await;
            let c = s.get();
            with!(self <= {
                plain: 0xffff_ffffu64,
                least: 0x8000_0000u64,
                under: 0x7fff_ffffu64,
                pick: mux(c, 0xffff_ffffu64, 1),
                sum: mux(c, U::<40>::from(0xffff_ffffu64), U::from(1u8)) + 1,
                wide: 0xab_cdef_0123u64,
            });
            q.set(mux(c, 0xffff_ffffu64, 0));
        }
    }
}

#[test]
fn the_rust_run_puts_zeros_above_a_large_number() {
    let (s_out, s_in) = signal::<Bit, DefaultClock>();
    let (q_out, q) = signal::<U<40>, DefaultClock>();
    let mut unit = Big::default();
    let regs = [
        unit.plain, unit.least, unit.under, unit.pick, unit.sum, unit.wide,
    ];
    let mut sim = Running::new(unit.run(s_in, q_out));
    s_out.set(Bit::One);
    sim.cycle();
    stop();
    assert_eq!(
        regs.map(|r| r.get().raw()),
        [
            0xffff_ffff,
            0x8000_0000,
            0x7fff_ffff,
            0xffff_ffff,
            0x1_0000_0000,
            0xab_cdef_0123,
        ]
    );
    assert_eq!(q.get().raw(), 0xffff_ffff);
}

#[test]
fn the_verilog_sizes_a_large_number() {
    let v = Big::lowered("big").verilog();
    for want in [
        "plain <= 32'hffffffff;",
        "least <= 32'h80000000;",
        "under <= 2147483647;",
        "pick <= (s ? 32'hffffffff : 1);",
        // Added to, the numbers have a width of their own (issue 2310).
        &format!(
            "sum <= ((s ? 40'b{:040b} : 40'h1) + 40'h1);",
            0xffff_ffffu64
        ),
        "wide <= 40'habcdef0123;",
        "assign q = (s ? 32'hffffffff : 0);",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn the_vhdl_sizes_a_number_at_what_takes_it() {
    let v = Big::lowered("big").vhdl();
    let ones = format!("unsigned'(\"{:040b}\")", 0xffff_ffffu64);
    for want in [
        format!("plain <= {ones};"),
        format!("least <= unsigned'(\"{:040b}\");", 0x8000_0000u64),
        "under <= to_unsigned(2147483647, 40);".into(),
        format!("pick <= {ones} when "),
        format!("wide <= unsigned'(\"{:040b}\");", 0xab_cdef_0123u64),
        format!("q <= {ones} when "),
    ] {
        assert!(v.contains(&want), "no `{want}` in\n{v}");
    }
    // An integer in VHDL ends at 2^31 - 1, in a sum as well.
    assert!(!v.contains("4294967295"), "a large integer in\n{v}");
}

#[test]
#[should_panic(expected = "beyond 31 bits")]
fn the_lean_model_refuses_a_large_number() {
    let _ = txhdl::netlist::lean::lean(&Big::lowered("big"));
}
