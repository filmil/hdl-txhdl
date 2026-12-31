// SPDX-License-Identifier: Apache-2.0
//! What a unit may do with signed values: `+`, `==`, `!=`, a choice and a
//! register are the same with a sign and without (issue 2390). The comparison
//! of two is that of the same bits in a `U<N>`. `gen V VHD TB_V TB_VHD`: the
//! netlists, and for each a bench that holds it to what Rust gives for every
//! `x` and `y`.
use txhdl::comp::{mux, Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, I, U};
use txhdl::{lower, with, Trace};

#[derive(Trace, Default)]
pub struct Signs {
    pub kept: Reg<I<4>>,
}

#[lower]
impl Unit for Signs {
    async fn run(
        &mut self,
        (x, y, a, b): (In<I<4>>, In<I<4>>, In<U<4>>, In<U<4>>),
        (sum, pick, last, same, other, less): (
            Out<I<4>>,
            Out<I<4>>,
            Out<I<4>>,
            Out<Bit>,
            Out<Bit>,
            Out<Bit>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let equal = Bit::from(x.get() == y.get());
            sum.set(x.get() + y.get());
            pick.set(mux(equal, x.get(), x.get() + y.get()));
            same.set(equal);
            other.set(Bit::from(x.get() != y.get()));
            // `a` and `b` have the bits of `x` and `y`.
            less.set(a.get().lt_signed(b.get()));
            with!(self <= { kept: x.get() + y.get() });
            last.set(self.kept.get());
        }
    }
}

/// The bits of a value as a number, for the benches.
fn bits(v: I<4>) -> u128 {
    U::<4>::from_i(v).raw()
}

fn main() {
    let to: Vec<String> = std::env::args().skip(1).collect();
    let l = Signs::lowered("signs");
    std::fs::write(&to[0], l.verilog()).expect("written");
    std::fs::write(&to[1], l.vhdl()).expect("written");
    let (mut v, mut h) = (String::new(), String::new());
    for (i, j) in (0..16u8).flat_map(|i| (0..16u8).map(move |j| (i, j))) {
        let (x, y) = (U::<4>::from(i).to_i(), U::<4>::from(j).to_i());
        let sum = bits(x + y);
        let pick = if x == y { bits(x) } else { sum };
        let same = u8::from(x == y);
        let other = 1 - same;
        let less = u8::from(x.raw() < y.raw());
        let said = format!("DIFFERS: x {}, y {}", x.raw(), y.raw());
        v += &format!(
            "    x = {i}; y = {j}; #1 clk = 1; #1 clk = 0; #1;\n    \
             if (sum != {sum} || pick != {pick} || last != {sum} \
             || same != {same} || other != {other} || less != {less}) \
             begin\n      \
             bad = bad + 1; $display(\"{said}\");\n    end\n"
        );
        h += &format!(
            "    x <= to_unsigned({i}, 4); y <= to_unsigned({j}, 4);\n    \
             wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0';\n    \
             wait for 1 ns;\n    \
             if sum /= {sum} or pick /= {pick} or last /= {sum}\n      \
             or same /= '{same}' or other /= '{other}' or less /= '{less}' \
             then\n      \
             bad := bad + 1; report \"{said}\";\n    end if;\n"
        );
    }
    let v: String = [
        "// Written by gen.rs.\nmodule signs_tb;\n",
        "  reg clk = 0, rst = 0;\n  reg [3:0] x = 0, y = 0;\n",
        "  wire [3:0] sum, pick, last;\n  wire same, other, less;\n",
        "  integer bad = 0;\n",
        "  signs u(.clk(clk), .rst(rst), .x(x), .y(y), .a(x), .b(y),\n",
        "    .sum(sum), .pick(pick), .last(last), .same(same),\n",
        "    .other(other), .less(less));\n  initial begin\n",
        &v,
        "    $display(\"%0d of 256 differ\", bad);\n",
        "    if (bad != 0) $fatal(1);\n    $finish;\n  end\nendmodule\n",
    ]
    .concat();
    let h: String = [
        "-- Written by gen.rs.\nlibrary ieee;\n",
        "use ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n",
        "entity signs_tb is\nend entity;\n",
        "architecture sim of signs_tb is\n",
        "  signal clk, rst : std_logic := '0';\n",
        "  signal x, y : unsigned(3 downto 0) := \"0000\";\n",
        "  signal sum, pick, last : unsigned(3 downto 0);\n",
        "  signal same, other, less : std_logic;\nbegin\n",
        "  u : entity work.signs\n",
        "    port map (clk => clk, rst => rst, x => x, y => y,\n",
        "      a => x, b => y, sum => sum, pick => pick, last => last,\n",
        "      same => same, other => other, less => less);\n",
        "  process\n    variable bad : natural := 0;\n  begin\n",
        &h,
        "    assert bad = 0 report \"of 256 differ: \"",
        " & integer'image(bad) severity failure;\n    wait;\n",
        "  end process;\nend architecture;\n",
    ]
    .concat();
    std::fs::write(&to[2], v).expect("written");
    std::fs::write(&to[3], h).expect("written");
}
