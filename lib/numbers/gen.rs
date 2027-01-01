// SPDX-License-Identifier: Apache-2.0
//! Choices of plain numbers beside a value and inside a comparison, where a
//! carry that Rust drops would be seen (issue 2310), and the ways to write
//! what is computed from one. Numbers beside 130 bits, which are more than a
//! number of Rust's has. And the numbers that take the width of the value they
//! meet, with none written (issue 2392). `gen V VHD TB_V TB_VHD ..`, four files
//! for each of the four units: the netlists, and for each a bench that holds it
//! to what Rust gives for every `x` and `c` and some `y`.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Out, Reg, Running, Unit,
};
use txhdl::netlist::Lowered;
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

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

#[derive(Trace, Default)]
pub struct Tall {
    pub kept: Reg<U<130, 2>>,
}

#[lower]
impl Unit for Tall {
    async fn run(
        &mut self,
        (x, y, c): (In<U<2>>, In<U<16>>, In<Bit>),
        (pick, drop, big, moved): (Out<Bit>, Out<Bit>, Out<Bit>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            let w = y.get().zext_wide::<130, 2>();
            pick.set(Bit::from(w + mux(c.get(), 1u8, 2u8) < 300u16));
            drop.set(Bit::from(w - mux(c.get(), 1u8, 2u8) > w));
            // One of more than 31 bits, which VHDL has as a string of bits.
            big.set(Bit::from(w + 0x8000_0001u64 < 0x1_0000_0000u64));
            // What is computed from a number shifted has the register's width.
            with!(self <= { kept: (1u128 << (x.get().raw() as usize)) | 4 });
            moved.set(Bit::from(self.kept.get() < 300u16));
        }
    }
}

const TALL: [&str; 4] = ["pick", "drop", "big", "moved"];

/// What these are, in numbers that have room for them.
fn tall(_x: U<2>, y: U<16>, c: Bit) -> [bool; 4] {
    let y = y.raw();
    let less = if c.to_bool() { 1 } else { 2 };
    [y + less < 300, y < less, y + 0x8000_0001 < 1 << 32, true]
}

const ONE: u8 = 1;
const TWO: u8 = 2;
const THREE: u8 = 3;
const MOST: u8 = 255;

#[derive(Trace, Default)]
pub struct Short {}

#[lower]
impl Unit for Short {
    async fn run(
        &mut self,
        (x, y, c): (In<U<2>>, In<U<16>>, In<Bit>),
        (clear, raw, konst, own, both, plain, sum, typed, less, high, neg): (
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
            clear.set(Bit::from((y.get() & !1) > 254u16));
            raw.set(Bit::from((y.get().raw() & !1) == 254));
            konst.set(Bit::from((y.get() & !U::from(ONE)) > 254u16));
            // A type that is no narrower than the value.
            own.set(Bit::from((x.get() & !1u8) + (x.get() & !ONE) > 1u8));
            both.set(Bit::from((y.get() & !(1 | (1 << 2))) > 250u16));
            plain.set(Bit::from(x.get() + mux(c.get(), 2, 3) > 2u8));
            sum.set(Bit::from(x.get() + (mux(c.get(), 2, 3) + 1) > 2u8));
            typed.set(Bit::from(
                x.get() + (mux(c.get(), U::from(TWO), U::from(THREE)) + 1)
                    > 2u8,
            ));
            less.set(Bit::from(y.get() + (mux(c.get(), 2, 3) - 3) > 300u16));
            high.set(Bit::from(
                y.get() + ((mux(c.get(), 2, 3) << 3) | 1) > 300u16,
            ));
            neg.set(Bit::from(x.get() + !mux(c.get(), 1, 2) > 1u8));
        }
    }
}

const SHORT: [&str; 11] = [
    "clear", "raw", "konst", "own", "both", "plain", "sum", "typed", "less",
    "high", "neg",
];

/// What these are, with every number at the width it takes.
fn short(x: U<2>, y: U<16>, c: Bit) -> [bool; 11] {
    let (x, y) = (x.raw() as u8, y.raw() as u16);
    let of = |a: u8, b: u8| if c.to_bool() { a } else { b };
    let wide = |a: u8, b: u8| u16::from(of(a, b));
    let two = |v: u8| v & 3;
    [
        y & 0xfffe > 254,
        y & 0xfffe == 254,
        y & 0xfffe > 254,
        two((x & 2) + (x & 2)) > 1,
        y & 0xfffa > 250,
        two(x + of(2, 3)) > 2,
        two(x + of(3, 4)) > 2,
        two(x + of(3, 4)) > 2,
        y.wrapping_add(wide(2, 3)).wrapping_sub(3) > 300,
        y.wrapping_add(wide(17, 25)) > 300,
        two(x + two(!of(1, 2))) > 1,
    ]
}

/// Further ways to write them.
#[derive(Trace, Default)]
pub struct Forms {}

#[lower]
fn cleared(y: U<16>) -> U<16> {
    y & !1
}

#[lower]
impl Unit for Forms {
    async fn run(
        &mut self,
        (x, y, c): (In<U<2>>, In<U<16>>, In<Bit>),
        (left, arm, front, nest, times, odd, one, call, paren, add, wide): (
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
            left.set(Bit::from(x.get() + (1 + mux(c.get(), 2, 3)) > 2u8));
            arm.set(Bit::from((y.get() & mux(c.get(), !1, 0)) > 254u16));
            front.set(Bit::from((!1 & y.get().raw()) == 254));
            let on = Bit::from(x.get() == 1u8);
            nest.set(Bit::from(
                x.get() + (mux(c.get(), mux(on, 1, 2), 3) + 1) > 2u8,
            ));
            // In a `u8` the constant would lose what carries.
            times.set(Bit::from(
                y.get() + MOST * mux(c.get(), 2, 3) * 300 > 22000u16,
            ));
            odd.set(Bit::from(y.get() + (mux(c.get(), 2, 3) ^ 1) > 300u16));
            one.set(Bit::from(
                x.get().slice::<0, 1>() + (mux(c.get(), 1, 0) + 1) == 1u8,
            ));
            call.set(Bit::from(cleared(y.get()) > 254u16));
            paren.set(Bit::from((x.get() & !(1u8)) > 1u8));
            add.set(Bit::from(
                x.get() + (mux(c.get(), 2, 3) + (1 + 2) + U::from(THREE)) > 2u8,
            ));
            // The ones of a `!` go on above 128 bits.
            wide.set(Bit::from(
                y.get().zext_wide::<130, 2>() + !mux(c.get(), 1, 2) < 300u16,
            ));
        }
    }
}

const FORMS: [&str; 11] = [
    "left", "arm", "front", "nest", "times", "odd", "one", "call", "paren",
    "add", "wide",
];

/// What these are, with every number at the width it takes.
fn forms(x: U<2>, y: U<16>, c: Bit) -> [bool; 11] {
    let (x, y) = (x.raw() as u8, y.raw() as u16);
    let of = |a: u16, b: u16| if c.to_bool() { a } else { b };
    let two = |v: u16| v & 3;
    let wx = u16::from(x);
    // `y - 2` or `y - 3`, which below zero is a large number.
    let less = y.checked_sub(of(2, 3));
    [
        two(wx + of(3, 4)) > 2,
        y & of(0xfffe, 0) > 254,
        y & 0xfffe == 254,
        two(wx + of(if x == 1 { 2 } else { 3 }, 4)) > 2,
        y.wrapping_add(of(21928, 32892)) > 22000,
        y.wrapping_add(of(3, 2)) > 300,
        (wx + of(2, 1)) & 1 == 1,
        y & 0xfffe > 254,
        x & 2 > 1,
        two(wx + of(8, 9)) > 2,
        less.is_some_and(|v| v < 300),
    ]
}

/// The values of `y`, those among them that carry out of 16 bits.
const YS: [u16; 6] = [0, 1, 255, 300, 65400, 65535];

/// Holds `$by_hand` to the unit itself, as Rust runs it.
macro_rules! ran {
    ($unit:ident, $by_hand:ident, $names:ident) => {
        for (a, b) in (0..4u8).flat_map(|x| YS.map(|y| (x, y))) {
            for bit in [Bit::Zero, Bit::One] {
                let (x_out, x) = signal::<U<2>, DefaultClock>();
                let (y_out, y) = signal::<U<16>, DefaultClock>();
                let (c_out, c) = signal::<Bit, DefaultClock>();
                let q = [(); 11].map(|()| signal::<Bit, DefaultClock>());
                let read = q.each_ref().map(|(_, i)| i.clone());
                let [d, e, f, g, h, i, j, k, l, m, n] = q.map(|(o, _)| o);
                let mut unit = $unit::default();
                let to = (d, e, f, g, h, i, j, k, l, m, n);
                let mut sim = Running::new(unit.run((x, y, c), to));
                x_out.set(U::from(a));
                y_out.set(U::from(b));
                c_out.set(bit);
                sim.cycle();
                sim.cycle();
                stop();
                let got = read.map(|q| q.get().to_bool());
                let want = $by_hand(a.into(), b.into(), bit);
                assert_eq!(got, want, "x {a}, y {b}, c {bit:?}: {:?}", $names);
            }
        }
    };
}

fn main() {
    let to: Vec<String> = std::env::args().skip(1).collect();
    bench("carry", Carry::lowered("carry"), NAMES, rust, &to[..4]);
    bench("tall", Tall::lowered("tall"), TALL, tall, &to[4..8]);
    bench("short", Short::lowered("short"), SHORT, short, &to[8..12]);
    bench("forms", Forms::lowered("forms"), FORMS, forms, &to[12..]);
    // The same in Rust as a unit's body has it: what it is held to is by hand.
    ran!(Short, short, SHORT);
    ran!(Forms, forms, FORMS);
}

/// The two netlists of `l` and their benches.
fn bench<const M: usize>(
    unit: &str,
    l: Lowered,
    names: [&str; M],
    rust: fn(U<2>, U<16>, Bit) -> [bool; M],
    to: &[String],
) {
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
            for (n, want) in names.iter().zip(rust(x.into(), y.into(), bit)) {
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
    let all_names = names.join(", ");
    let v: String = [
        &format!("// Written by gen.rs.\nmodule {unit}_tb;\n"),
        "  reg clk = 0, rst = 0, c = 0;\n",
        "  reg [1:0] x = 0;\n  reg [15:0] y = 0;\n",
        &format!("  wire {all_names};\n  integer bad = 0;\n"),
        &format!("  {unit} u(.clk(clk), .rst(rst), .x(x), .y(y), .c(c)"),
        &names.map(|n| format!(", .{n}({n})")).concat(),
        ");\n  initial begin\n",
        &v,
        &format!("    $display(\"%0d of {all} differ\", bad);\n"),
        "    if (bad != 0) $fatal(1);\n    $finish;\n  end\nendmodule\n",
    ]
    .concat();
    let h: String = [
        "-- Written by gen.rs.\nlibrary ieee;\n",
        "use ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n",
        &format!("entity {unit}_tb is\nend entity;\n"),
        &format!("architecture sim of {unit}_tb is\n"),
        "  signal clk, rst, c : std_logic := '0';\n",
        "  signal x : unsigned(1 downto 0) := \"00\";\n",
        "  signal y : unsigned(15 downto 0) := (others => '0');\n",
        &format!("  signal {all_names} : std_logic;\nbegin\n"),
        &format!("  u : entity work.{unit}\n"),
        "    port map (clk => clk, rst => rst, x => x, y => y, c => c",
        &names.map(|n| format!(", {n} => {n}")).concat(),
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
