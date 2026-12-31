// SPDX-License-Identifier: Apache-2.0
//! Choices of plain numbers beside a value and inside a comparison, where a
//! carry that Rust drops would be seen (issue 2310), and the ways to write
//! what is computed from one. `gen V VHD TB_V TB_VHD`: the netlists, and for
//! each a bench that holds it to what Rust gives for every `x` and `c` and
//! some `y`.
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

#[derive(Trace, Default)]
pub struct Carry {}

#[lower]
impl Unit for Carry {
    async fn run(
        &mut self,
        (x, y, c): (In<U<2>>, In<U<16>>, In<Bit>),
        (sum, less, nest, wide, tall, low, same, up, more, flip, down): (
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            // The numbers have the width of what they are beside.
            sum.set(Bit::from(x.get() + mux(c.get(), 2u8, 3u8) > 2u8));
            less.set(Bit::from(x.get() - mux(c.get(), 2u8, 3u8) > 2u8));
            let one = Bit::from(x.get() == 1u8);
            nest.set(Bit::from(
                mux(c.get(), mux(one, U::from(2u8), U::from(3u8)), x.get())
                    + x.get()
                    > 2u8,
            ));
            // Of the 10 Rust takes the low two bits.
            wide.set(Bit::from(x.get() + mux(c.get(), 10u8, 3u8) > 2u8));
            tall.set(Bit::from(y.get() + mux(c.get(), 200u8, 3u8) > 200u8));
            // An integer, and a cast that cuts 259 to 3.
            low.set(Bit::from(
                x.get().raw() as u8 == mux(c.get(), 259u16, 1u16) as u8,
            ));
            // Numbers alone.
            same.set(Bit::from(mux(c.get(), 2u8, 3u8) == 2));
            up.set(Bit::from(x.get() << mux(c.get(), 0u8, 1u8) > 1u8));
            // Computed with, they have a width of their own.
            more.set(Bit::from(
                mux(c.get(), U::<8>::from(2u8), U::from(3u8)) + 1 > 3u8,
            ));
            flip.set(Bit::from(
                y.get() + !mux(c.get(), U::<16>::from(0u8), U::from(1u8))
                    > 300u16,
            ));
            down.set(Bit::from(
                x.get()
                    + (mux(c.get(), U::<2>::from(1u8), U::from(3u8)) >> 1u32)
                    > 2u8,
            ));
        }
    }
}

const NAMES: [&str; 11] = [
    "sum", "less", "nest", "wide", "tall", "low", "same", "up", "more", "flip",
    "down",
];

/// The same expressions, run.
fn rust(x: U<2>, y: U<16>, c: Bit) -> [bool; 11] {
    let one = Bit::from(x == 1u8);
    [
        x + mux(c, 2u8, 3u8) > 2u8,
        x - mux(c, 2u8, 3u8) > 2u8,
        mux(c, mux(one, U::from(2u8), U::from(3u8)), x) + x > 2u8,
        x + mux(c, 10u8, 3u8) > 2u8,
        y + mux(c, 200u8, 3u8) > 200u8,
        x.raw() as u8 == mux(c, 259u16, 1u16) as u8,
        mux(c, 2u8, 3u8) == 2,
        x << mux(c, 0u8, 1u8) > 1u8,
        mux(c, U::<8>::from(2u8), U::from(3u8)) + 1 > 3u8,
        y + !mux(c, U::<16>::from(0u8), U::from(1u8)) > 300u16,
        x + (mux(c, U::<2>::from(1u8), U::from(3u8)) >> 1u32) > 2u8,
    ]
}

/// The values of `y`, those among them that carry out of 16 bits.
const YS: [u16; 6] = [0, 1, 255, 300, 65400, 65535];

fn main() {
    let to: Vec<String> = std::env::args().skip(1).collect();
    let l = Carry::lowered("carry");
    std::fs::write(&to[0], l.verilog()).expect("written");
    std::fs::write(&to[1], l.vhdl()).expect("written");
    let (mut v, mut h) = (String::new(), String::new());
    let mut all = 0;
    for (x, y) in (0..4u8).flat_map(|x| YS.map(|y| (x, y))) {
        for (c, bit) in [(0, Bit::Zero), (1, Bit::One)] {
            v += &format!(
                "    x = {x}; y = {y}; c = {c}; \
                 #1 clk = 1; #1 clk = 0; #1;\n"
            );
            h += &format!(
                "    x <= to_unsigned({x}, 2); y <= to_unsigned({y}, 16);\n    \
                 c <= '{c}'; wait for 1 ns;\n    \
                 clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;\n"
            );
            for (n, want) in NAMES.iter().zip(rust(x.into(), y.into(), bit)) {
                all += 1;
                let want = u8::from(want);
                let said = format!("DIFFERS: {n}, x {x}, y {y}, c {c}");
                v += &format!(
                    "    if ({n} != {want}) begin bad = bad + 1; \
                     $display(\"{said}, Rust {want}\"); end\n"
                );
                h += &format!(
                    "    if {n} /= '{want}' then bad := bad + 1; \
                     report \"{said}, Rust {want}\"; end if;\n"
                );
            }
        }
    }
    let names = NAMES.join(", ");
    let v: String = [
        "// Written by gen.rs.\nmodule carry_tb;\n",
        "  reg clk = 0, rst = 0, c = 0;\n",
        "  reg [1:0] x = 0;\n  reg [15:0] y = 0;\n",
        &format!("  wire {names};\n  integer bad = 0;\n"),
        "  carry u(.clk(clk), .rst(rst), .x(x), .y(y), .c(c)",
        &NAMES.map(|n| format!(", .{n}({n})")).concat(),
        ");\n  initial begin\n",
        &v,
        &format!("    $display(\"%0d of {all} differ\", bad);\n"),
        "    if (bad != 0) $fatal(1);\n    $finish;\n  end\nendmodule\n",
    ]
    .concat();
    let h: String = [
        "-- Written by gen.rs.\nlibrary ieee;\n",
        "use ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n",
        "entity carry_tb is\nend entity;\n",
        "architecture sim of carry_tb is\n",
        "  signal clk, rst, c : std_logic := '0';\n",
        "  signal x : unsigned(1 downto 0) := \"00\";\n",
        "  signal y : unsigned(15 downto 0) := (others => '0');\n",
        &format!("  signal {names} : std_logic;\nbegin\n"),
        "  u : entity work.carry\n",
        "    port map (clk => clk, rst => rst, x => x, y => y, c => c",
        &NAMES.map(|n| format!(", {n} => {n}")).concat(),
        ");\n  process\n    variable bad : natural := 0;\n  begin\n",
        &h,
        &format!("    assert bad = 0 report \"of {all} differ: \""),
        " & integer'image(bad) severity failure;\n    wait;\n",
        "  end process;\nend architecture;\n",
    ]
    .concat();
    std::fs::write(&to[2], v).expect("written");
    std::fs::write(&to[3], h).expect("written");
}
