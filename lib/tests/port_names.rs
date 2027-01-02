// SPDX-License-Identifier: Apache-2.0
//! Names that end as a channel's nets do, `_data`, `_valid` and `_ready`, on
//! what is no channel (issue 2402). A channel `words` has the nets
//! `words_data`, `words_valid` and `words_ready`, and the lowering took the
//! ending for the sign of one, whatever the port was. Each unit here is held
//! to its twin, which has names that say nothing.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Rx, Tx, Unit};
use txhdl::netlist::Lowered;
use txhdl::types::{Bit, U};
use txhdl::{lower, Ports, Trace, Transaction, Value};

#[derive(Value, Transaction, Clone, Copy, Default, Debug, PartialEq)]
pub struct Pair {
    pub hi: U<3>,
    pub lo: U<5>,
}

#[derive(Value, Transaction, Clone, Copy, Default, Debug, PartialEq)]
pub struct Turned {
    pub lo: U<5>,
    pub hi: U<3>,
}

/// Two wires, one called as the other's data would be, and a channel.
#[derive(Trace, Default)]
pub struct Plain {}

#[lower]
impl Unit for Plain {
    async fn run(
        &mut self,
        (line, line_data, words): (In<Turned>, In<Pair>, Rx<Pair>),
        (a, b, c): (Out<U<5>>, Out<U<5>>, Out<U<5>>),
    ) {
        loop {
            DefaultClock::rising().await;
            a.set(line.get().lo);
            b.set(line_data.get().lo);
            c.set(words.head().lo);
            let _ = words.recv();
        }
    }
}

#[test]
fn a_field_is_read_by_the_type_of_its_own_port() {
    let v = Plain::lowered("plain").verilog();
    for net in ["line[7:3]", "line_data[4:0]", "words_data[4:0]"] {
        assert!(v.contains(&format!("= {net};")), "no {net}: {v}");
    }
}

/// The same in a struct of ports.
#[derive(Ports)]
pub struct Side {
    pub line: In<Turned>,
    pub line_data: In<Pair>,
    pub words: Rx<Pair>,
}

#[derive(Trace, Default)]
pub struct Sided {}

#[lower]
impl Unit for Sided {
    async fn run(
        &mut self,
        bus: Side,
        (a, b, c): (Out<U<5>>, Out<U<5>>, Out<U<5>>),
    ) {
        loop {
            DefaultClock::rising().await;
            a.set(bus.line.get().lo);
            b.set(bus.line_data.get().lo);
            c.set(bus.words.head().lo);
            let _ = bus.words.recv();
        }
    }
}

#[test]
fn a_field_of_a_port_in_a_struct_is_too() {
    let v = Sided::lowered("sided").verilog();
    for net in ["bus_line[7:3]", "bus_line_data[4:0]", "bus_words_data[4:0]"] {
        assert!(v.contains(&format!("= {net};")), "no {net}: {v}");
    }
}

/// An output that is no handshake, set in two of three waits.
#[derive(Trace, Default)]
pub struct Valid {}

#[lower]
impl Unit for Valid {
    async fn run(&mut self, go: In<Bit>, done_valid: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            done_valid.set(go.get());
            DefaultClock::rising().await;
            DefaultClock::rising().await;
            done_valid.set(Bit::Zero);
        }
    }
}

/// Its twin.
#[derive(Trace, Default)]
pub struct Flag {}

#[lower]
impl Unit for Flag {
    async fn run(&mut self, go: In<Bit>, flag: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            flag.set(go.get());
            DefaultClock::rising().await;
            DefaultClock::rising().await;
            flag.set(Bit::Zero);
        }
    }
}

/// Both netlists of `named` are those of its twin, but that one's `plain` is
/// called `name` there.
fn twins(named: Lowered, twin: Lowered, plain: &str, name: &str) {
    let v = twin.verilog().replace(plain, name);
    assert_eq!(named.verilog(), v);
    assert_eq!(named.vhdl(), twin.vhdl().replace(plain, name));
}

/// An output holds what it was last set to, whatever its name.
#[test]
fn an_output_called_valid_is_held_between_waits() {
    let named = Valid::lowered("unit");
    let v = named.verilog();
    assert!(v.contains("done_valid_held"), "not held: {v}");
    twins(named, Flag::lowered("unit"), "flag", "done_valid");
}

/// A register called as the data of the wire beside it would be.
#[derive(Trace, Default)]
pub struct Beside {
    pub line_data: Reg<U<8>>,
}

#[lower]
impl Unit for Beside {
    async fn run(&mut self, line: In<U<8>>, out: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.line_data.set(line.get());
            DefaultClock::rising().await;
            out.set(self.line_data.get());
        }
    }
}

/// Its twin.
#[derive(Trace, Default)]
pub struct Kept {
    pub kept: Reg<U<8>>,
}

#[lower]
impl Unit for Kept {
    async fn run(&mut self, line: In<U<8>>, out: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.kept.set(line.get());
            DefaultClock::rising().await;
            out.set(self.kept.get());
        }
    }
}

/// A register is written at the edge, whatever its name.
#[test]
fn a_register_beside_a_port_is_a_register() {
    let named = Beside::lowered("unit");
    let v = named.verilog();
    assert!(v.contains("line_data <= line;"), "no register: {v}");
    twins(named, Kept::lowered("unit"), "kept", "line_data");
}

/// A struct with a channel in it.
#[derive(Ports)]
pub struct Ends {
    pub put: Tx<U<8>>,
}

/// A channel of each way to have one, in a process with a wait for each: by
/// itself, in a struct of ports, and as an element of an array.
#[derive(Trace, Default)]
pub struct Sends {}

#[lower]
impl Unit for Sends {
    async fn run(
        &mut self,
        (n, words): (In<U<8>>, Rx<U<8>>),
        (one, bus, many): (Tx<U<8>>, Ends, [Tx<U<8>>; 2]),
    ) {
        loop {
            DefaultClock::rising().await;
            one.send(n.get());
            DefaultClock::rising().await;
            bus.put.send(n.get());
            DefaultClock::rising().await;
            many[0].send(n.get());
            DefaultClock::rising().await;
            many[1].send(n.get());
            DefaultClock::rising().await;
            let _ = words.recv();
        }
    }
}

/// A channel's handshake is `1` in its own state and is not held.
#[test]
fn a_channels_handshake_is_not_held() {
    let v = Sends::lowered("sends").verilog();
    assert!(!v.contains("_held"), "held: {v}");
    for net in [
        "one_valid",
        "bus_put_valid",
        "many_0_valid",
        "many_1_valid",
        "words_ready",
    ] {
        let drive = format!("assign {net} = ");
        let line = v.lines().find(|l| l.contains(&drive));
        let line = line.unwrap_or_else(|| panic!("no {net}: {v}"));
        assert!(line.contains("at_wait"), "in every state: {line}");
    }
}
