// SPDX-License-Identifier: Apache-2.0
//! Names that the netlist makes from a port's, a memory's or for a wait,
//! each beside the same name written in the unit (issue 2222). A `let` or
//! the made name gives way, every name is declared once, and each use
//! reads its own. What nothing gives way for is refused.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    chan, signal, Clock, DefaultClock, In, Mem, Out, Reg, Running, Rx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// A `let rx_data` beside the channel `rx`.
#[derive(Trace, Default)]
pub struct Chan {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Chan {
    async fn run(&mut self, (rx, a): (Rx<U<8>>, In<U<8>>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let got = rx.recv().unwrap_or_default();
            let rx_data = a.get() + 1;
            with!(self <= { n: got ^ rx_data });
            q.set(self.n);
        }
    }
}

/// The same with the `let` before the take, which must not read it, and
/// a `let rst` where the netlist adds the reset.
#[derive(Trace, Default)]
pub struct Before {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Before {
    async fn run(&mut self, (rx, a): (Rx<U<8>>, In<U<8>>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let rx_data = a.get() + 1;
            let rst = rx_data & 0x7f;
            let got = rx.recv().unwrap_or_default();
            with!(self <= { n: got ^ rst });
            q.set(self.n);
        }
    }
}

/// A `let at_wait` in a body of two waits.
#[derive(Trace, Default)]
pub struct Waits {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Waits {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let at_wait = a.get() + 1;
            self.n.set(at_wait);
            q.set(self.n);
            DefaultClock::rising().await;
            self.n.set(a.get());
        }
    }
}

/// Registers `m_i` and `m_t` beside the memory `m`, whose counter in
/// Verilog and whose type in VHDL have those names.
#[derive(Trace, Default)]
pub struct Memory {
    pub m: Mem<U<8>, 4>,
    pub m_i: Reg<U<8>>,
    pub m_t: Reg<U<8>>,
}

#[lower]
impl Unit for Memory {
    async fn run(&mut self, (a, i): (In<U<8>>, In<U<2>>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                Bit::One ? m.at(i.get()): a.get(),
                m_i: self.m.read(i.get()),
                m_t: self.m_i.get(),
            });
            q.set(self.m_t);
        }
    }
}

/// A register and a `let` named as the functions that the VHDL declares,
/// a port named as one it uses, and two `let`s that VHDL reads as one.
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Functions {
    pub mux: Reg<U<8>>,
}

#[lower]
impl Unit for Functions {
    #[allow(non_snake_case)]
    async fn run(&mut self, resize: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let tobit = resize.get() + 1;
            let one = tobit ^ self.mux.get();
            let ONE = one + 1;
            self.mux.set(ONE);
            q.set(self.mux);
        }
    }
}

/// Two registers that VHDL takes for one.
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Capital {
    pub n: Reg<U<8>>,
    pub N: Reg<U<8>>,
}

#[lower]
impl Unit for Capital {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= { n: a.get(), N: self.n.get() });
            q.set(self.N);
        }
    }
}

/// The names a Verilog module declares, ports included.
fn declared(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in v.lines() {
        let t = l.trim_start();
        let kinds = ["input", "output", "wire", "reg", "integer", "signed"];
        if !kinds.iter().any(|k| t.starts_with(&format!("{k} "))) {
            continue;
        }
        // Several ports may stand on one line.
        for one in t.split('=').next().unwrap().split(',') {
            let name = one
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .find(|w| {
                    w.starts_with(|c: char| c.is_alphabetic())
                        && !kinds.contains(w)
                });
            out.extend(name.map(str::to_string));
        }
    }
    out
}

/// The names declared more than once, in capitals or not.
fn twice(v: &str) -> Vec<String> {
    let all = declared(v);
    let times =
        |n: &String| all.iter().filter(|m| m.eq_ignore_ascii_case(n)).count();
    all.iter().filter(|n| times(n) > 1).cloned().collect()
}

/// The Verilog of a unit, which declares each name once and has `wants`.
fn once(v: String, wants: &[&str]) {
    assert!(twice(&v).is_empty(), "{:?} twice in\n{v}", twice(&v));
    for want in wants {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn a_let_gives_way_to_a_channels_data() {
    // The take reads the channel, and the sum its own wire.
    once(
        Chan::lowered("chan").verilog(),
        &[
            "n <= (rx_data ^ rx_data_w);",
            "assign rx_data_w = (a + 8'h1);",
        ],
    );
}

#[test]
fn a_take_after_the_let_still_reads_the_channel() {
    once(
        Before::lowered("before").verilog(),
        &[
            "assign rx_data_w = (a + 8'h1);",
            "assign rst_w = (rx_data_w & ",
            "n <= (rx_data ^ rst_w);",
        ],
    );
}

/// The Rust run of a unit with four at `a` and one transaction of 0x30:
/// the values of `n`, a cycle each.
macro_rules! run {
    ($unit:ty) => {{
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let (a_out, a) = signal::<U<8>, DefaultClock>();
        let (q_out, _q) = signal::<U<8>, DefaultClock>();
        let mut unit = <$unit>::default();
        let n = unit.n;
        let mut sim = Running::new(unit.run((rx, a), q_out));
        a_out.set(U::from(4u8));
        tx.send(U::from(0x30u8));
        let mut seen = Vec::new();
        for _ in 0..4 {
            sim.cycle();
            seen.push(n.get().raw());
        }
        stop();
        seen
    }};
}

/// The other half of the two tests above, which hold the netlist's text:
/// in Rust the names never met, so the run says which value is right, the
/// channel's with the sum, once, and the sum alone else.
#[test]
fn the_runs_take_the_channel_and_the_sum() {
    for seen in [run!(Chan), run!(Before)] {
        let both = seen.iter().filter(|v| **v == 0x30 ^ 5).count();
        assert_eq!(both, 1, "{seen:?}");
        assert_eq!(seen.last(), Some(&5), "{seen:?}");
    }
}

#[test]
fn a_let_gives_way_to_the_register_of_the_wait() {
    once(
        Waits::lowered("waits").verilog(),
        &["n <= at_wait_w;", "assign at_wait_w = (a + 8'h1);"],
    );
}

#[test]
fn a_memorys_counter_gives_way_to_a_register() {
    once(
        Memory::lowered("memory").verilog(),
        &["integer m_i2;", "m[m_i2] = 0;", "m_i <= m[i];"],
    );
}

#[test]
fn a_memorys_type_gives_way_to_a_register() {
    let h = Memory::lowered("memory").vhdl();
    for want in ["type m_t2 is array", "signal m : m_t2 :=", "signal m_t :"] {
        assert!(h.contains(want), "no `{want}` in\n{h}");
    }
}

#[test]
fn the_functions_of_the_vhdl_keep_their_names() {
    let net = Functions::lowered("functions");
    let h = net.vhdl().to_ascii_lowercase();
    for name in ["mux", "tobit"] {
        assert!(!h.contains(&format!("signal {name} ")), "`{name}` in\n{h}");
    }
    assert!(h.contains("resize_rw : in"), "the port in\n{h}");
    // The port's new name, and its own as where its trace is.
    let ports = net.ports_file();
    assert!(ports.contains("resize_rw in 8 resize\n"), "{ports}");
    // `ONE` gives way to `one`, and reads it.
    once(
        net.verilog(),
        &["assign one = ", "assign ONE_w = (one + 8'h1);", "<= ONE_w;"],
    );
}

/// A register named as the clock but for its capitals.
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Clocked {
    pub CLK: Reg<U<8>>,
}

#[lower]
impl Unit for Clocked {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.CLK.set(a.get());
            q.set(self.CLK);
        }
    }
}

#[test]
#[should_panic(expected = "for the field `CLK` and for the clock `clk`")]
fn a_clocks_name_in_capitals_is_refused() {
    let _ = Clocked::lowered("clocked");
}

#[test]
#[should_panic(expected = "would declare `N` twice, for the field `n`")]
fn two_names_that_vhdl_reads_as_one_are_refused() {
    let _ = Capital::lowered("capital");
}

/// A port that is written `bit_rw`, beside a register that VHDL reads as
/// the same name (issue 2235).
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Escaped {
    pub BIT_RW: Reg<U<8>>,
}

#[lower]
impl Unit for Escaped {
    async fn run(&mut self, bit: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.BIT_RW.set(bit.get());
            q.set(self.BIT_RW);
        }
    }
}

#[test]
#[should_panic(expected = "`bit_rw`, is already taken in `escaped`, by \
                           `BIT_RW`")]
fn an_escaped_port_and_a_register_in_capitals_are_refused() {
    let _ = Escaped::lowered("escaped").vhdl();
}

/// The same beside a child, which is an instance of that name.
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Parent {
    pub BIT_RW: Functions,
}

#[lower]
impl Unit for Parent {
    async fn run(&mut self, bit: In<U<8>>, q: Out<U<8>>) {
        self.BIT_RW.run(bit, q).await;
    }
}

#[test]
#[should_panic(expected = "`bit_rw`, is already taken in `parent`, by \
                           `BIT_RW`")]
fn an_escaped_port_and_a_child_in_capitals_are_refused() {
    let _ = Parent::lowered("parent").vhdl();
}

/// An inlined function that reads its argument twice, and a `let` of its
/// own: a wire each.
#[lower]
fn folded(x: U<8>) -> U<8> {
    let s = x ^ (x >> 1u32);
    s + (s >> 2u32)
}

/// Registers with the names of those wires, and of a closure's.
#[derive(Trace, Default)]
pub struct Inlined {
    pub folded_x_1: Reg<U<8>>,
    pub folded_s_2: Reg<U<8>>,
    pub half_y_3: Reg<U<8>>,
}

#[lower]
impl Unit for Inlined {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.folded_x_1.set(folded(a.get() + 1));
            let half = |y: U<8>| y ^ (y >> 3u32);
            self.half_y_3.set(half(a.get() + 2));
            self.folded_s_2.set(self.folded_x_1.get());
            q.set(self.folded_s_2.get() ^ self.half_y_3.get());
        }
    }
}

#[test]
fn an_inlined_calls_wire_gives_way_and_its_readers_follow() {
    let l = Inlined::lowered("inlined");
    once(
        l.verilog(),
        &[
            "assign folded_x_1_w = (a + 8'h1);",
            "assign folded_s_2_w = (folded_x_1_w ^ (folded_x_1_w >>",
            "folded_x_1 <= (folded_s_2_w + (folded_s_2_w >>",
            "assign half_y_3_w = (a + 8'h2);",
            "half_y_3 <= (half_y_3_w ^ (half_y_3_w >>",
            "folded_s_2 <= folded_x_1;",
        ],
    );
    let v = l.vhdl();
    for want in [
        "folded_s_2_w <= (folded_x_1_w xor ",
        "folded_x_1 <= (folded_s_2_w + ",
        "half_y_3 <= (half_y_3_w xor ",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

/// A `let` with the name of a wire that a call before it has made, and a
/// register of that name too.
#[derive(Trace, Default)]
pub struct LetAfter {
    pub folded_x_1: Reg<U<8>>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for LetAfter {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.folded_x_1.set(folded(a.get() + 1));
            let folded_x_1 = a.get() + 2;
            self.n.set(folded_x_1 ^ (folded_x_1 >> 3u32));
            q.set(self.folded_x_1.get() ^ self.n.get());
        }
    }
}

#[test]
fn a_let_gives_way_to_an_inlined_calls_wire() {
    once(
        LetAfter::lowered("let_after").verilog(),
        &[
            "assign folded_x_1_w_w = (a + 8'h1);",
            "assign folded_s_2 = (folded_x_1_w_w ^ (folded_x_1_w_w >>",
            "assign folded_x_1_w = (a + 8'h2);",
            "n <= (folded_x_1_w ^ (folded_x_1_w >>",
        ],
    );
}

/// The same without the register.
#[derive(Trace, Default)]
pub struct LetAlone {
    pub m: Reg<U<8>>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for LetAlone {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.m.set(folded(a.get() + 1));
            let folded_x_1 = a.get() + 2;
            self.n.set(folded_x_1 ^ (folded_x_1 >> 3u32));
            q.set(self.m.get() ^ self.n.get());
        }
    }
}

#[test]
fn a_let_gives_way_with_no_register_of_the_name() {
    once(
        LetAlone::lowered("let_alone").verilog(),
        &[
            "assign folded_x_1 = (a + 8'h1);",
            "assign folded_s_2 = (folded_x_1 ^ (folded_x_1 >>",
            "assign folded_x_1_w = (a + 8'h2);",
            "n <= (folded_x_1_w ^ (folded_x_1_w >>",
        ],
    );
}

/// A call in each arm of an `if` and of a `match`, and a register with the
/// name of the wire in the second of each.
#[derive(Trace, Default)]
pub struct Arms {
    pub folded_x_3: Reg<U<8>>,
    pub folded_s_8: Reg<U<8>>,
}

#[lower]
impl Unit for Arms {
    async fn run(&mut self, (a, which): (In<U<8>>, In<Bit>), q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            if which.get() {
                self.folded_x_3.set(folded(a.get() + 1));
            } else {
                self.folded_x_3.set(folded(a.get() + 2));
            }
            self.folded_s_8.set(match which.get() {
                Bit::One => folded(a.get() + 3),
                Bit::Zero => folded(a.get() + 4),
            });
            q.set(self.folded_x_3.get() ^ self.folded_s_8.get());
        }
    }
}

#[test]
fn a_call_in_an_arm_has_the_wire_of_its_own() {
    once(
        Arms::lowered("arms").verilog(),
        &[
            "assign folded_s_2 = (folded_x_1 ^ (folded_x_1 >>",
            "assign folded_x_3_w = (a + 8'h2);",
            "assign folded_s_4 = (folded_x_3_w ^ (folded_x_3_w >>",
            "assign folded_s_6 = (folded_x_5 ^ (folded_x_5 >>",
            "assign folded_s_8_w = (folded_x_7 ^ (folded_x_7 >>",
            "folded_x_3 <= (folded_s_2 + (folded_s_2 >>",
            "folded_x_3 <= (folded_s_4 + (folded_s_4 >>",
            "(folded_s_6 + (folded_s_6 >>",
            "(folded_s_8_w + (folded_s_8_w >>",
        ],
    );
}

/// A call within a function that is inlined, of a value that has a wire
/// already.
#[lower]
fn mixed(y: U<8>) -> U<8> {
    let t = y ^ (y >> 3u32);
    folded(t) ^ t
}

#[derive(Trace, Default)]
pub struct Within {
    pub mixed_t_2: Reg<U<8>>,
}

#[lower]
impl Unit for Within {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.mixed_t_2.set(mixed(a.get() + 1));
            q.set(self.mixed_t_2.get());
        }
    }
}

/// A value that has a wire gets no second one in the call within.
#[test]
fn a_call_within_a_call_reads_the_wire_by_its_second_name() {
    let l = Within::lowered("within");
    let wires: Vec<&str> = l.wires.iter().map(|(w, _)| w.as_str()).collect();
    assert_eq!(wires, ["mixed_y_1", "mixed_t_2_w", "folded_s_3"]);
    once(
        l.verilog(),
        &["assign folded_s_3 = (mixed_t_2_w ^ (mixed_t_2_w >>"],
    );
}

/// A parameter and a function with names that only Rust's `r#` allows.
#[lower]
fn r#final(r#in: U<8>) -> U<8> {
    r#in ^ (r#in >> 1u32)
}

#[derive(Trace, Default)]
pub struct Raw {
    pub final_in_1: Reg<U<8>>,
}

#[lower]
impl Unit for Raw {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.final_in_1.set(r#final(a.get() + 1));
            q.set(self.final_in_1.get());
        }
    }
}

#[test]
fn a_raw_name_makes_a_name_of_the_netlist() {
    let v = Raw::lowered("raw").verilog();
    assert!(!v.contains('#'), "{v}");
    once(
        v,
        &[
            "assign final_in_1_w = (a + 8'h1);",
            "final_in_1 <= (final_in_1_w ^ (final_in_1_w >>",
        ],
    );
}

/// The `let` before the call, whose wire gives way to a field alone.
#[derive(Trace, Default)]
pub struct LetBefore {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for LetBefore {
    async fn run(&mut self, a: In<U<8>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let folded_x_1 = a.get() + 2;
            self.n.set(folded(a.get() + 1) ^ folded_x_1);
            q.set(self.n.get() ^ folded_x_1);
        }
    }
}

#[test]
#[should_panic(expected = "would declare `folded_x_1` twice")]
fn a_let_before_the_call_is_refused() {
    let _ = LetBefore::lowered("let_before");
}
