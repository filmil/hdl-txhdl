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
