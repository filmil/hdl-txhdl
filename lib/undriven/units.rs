// SPDX-License-Identifier: Apache-2.0
//! Units with outputs that nothing drives, and units whose outputs are driven
//! in each way there is (issue 2231): for the test of their netlists' text,
//! and for the tools that read the netlists.
use txhdl::comp::trace::Kind;
use txhdl::comp::{Clock, DefaultClock, In, Out, Pad, Reg, Rx, Tx, Unit};
use txhdl::netlist::{foreign, Lower, Lowered};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, Ports, Trace, Value};

/// Whether something is offered, and nothing more.
#[derive(Trace, Default)]
pub struct Look {
    pub seen: Reg<Bit>,
}

#[lower]
impl Unit for Look {
    async fn run(&mut self, inp: Rx<U<8>>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.seen.set(inp.peek().is_some());
            q.set(self.seen);
        }
    }
}

/// The same on the other side: whether there is room, and nothing sent.
#[derive(Trace, Default)]
pub struct Room {
    pub seen: Reg<Bit>,
}

#[lower]
impl Unit for Room {
    async fn run(&mut self, a: In<Bit>, (out, q): (Tx<U<8>>, Out<Bit>)) {
        loop {
            DefaultClock::rising().await;
            self.seen.set(out.ready() & a.get());
            q.set(self.seen);
        }
    }
}

/// An output that nothing sets.
#[derive(Trace, Default)]
pub struct Unset {
    pub n: Reg<U<8>>,
}

#[allow(unused_variables)]
#[lower]
impl Unit for Unset {
    async fn run(&mut self, a: In<U<8>>, (q, spare): (Out<U<8>>, Out<U<8>>)) {
        loop {
            DefaultClock::rising().await;
            self.n.set(a.get());
            q.set(self.n);
        }
    }
}

/// An array of channels of which one is taken from.
#[derive(Trace, Default)]
pub struct Some1 {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Some1 {
    async fn run(&mut self, ins: [Rx<U<8>>; 2], q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let got = ins[0].recv().unwrap_or_default();
            self.n.set(got);
            q.set(self.n);
        }
    }
}

/// Two channels in a struct.
#[derive(Ports)]
pub struct Pair {
    pub used: Rx<U<8>>,
    pub spare: Rx<U<8>>,
}

/// A struct of ports of which one is taken from.
#[derive(Trace, Default)]
pub struct Field {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Field {
    async fn run(&mut self, pair: Pair, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let got = pair.used.recv().unwrap_or_default();
            self.n.set(got);
            q.set(self.n);
        }
    }
}

/// A unit of units: one output is a child's, and nothing drives the other.
#[derive(Trace, Default)]
pub struct Outer {
    pub kid: Look,
}

#[allow(unused_variables)]
#[lower]
impl Unit for Outer {
    async fn run(&mut self, inp: Rx<U<8>>, (q, spare): (Out<Bit>, Out<Bit>)) {
        join!(self.kid.run(inp, q)).await;
    }
}

/// A group of plain values, one port per field at the module's edge.
#[derive(Value, Clone, Copy, Default)]
#[value(ports)]
pub struct Pins {
    pub irq: Bit,
    pub data: U<4>,
}

/// An output that is a group, which the unit drives whole: the netlist
/// drives the fields' ports from it.
#[derive(Trace, Default)]
pub struct Whole {
    pub n: Reg<U<4>>,
}

#[lower]
impl Unit for Whole {
    async fn run(&mut self, a: In<U<4>>, q: Out<Pins>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(a.get());
            q.set(Pins {
                irq: a.get().bit(0),
                data: self.n.get(),
            });
        }
    }
}

/// A module from outside, whose body the netlist does not write.
#[derive(Trace, Default)]
pub struct Ext {}

impl Unit<In<Bit>, Out<Bit>> for Ext {
    async fn run(&mut self, a: In<Bit>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            q.set(a.get());
        }
    }
}

impl Lower for Ext {
    fn lowered_as(name: &str) -> Lowered {
        let ports = [("a", Kind::In, 1), ("q", Kind::Out, 1)];
        foreign(name, "ext", &ports, &[], &[("clk", DefaultClock::NAME)])
    }
}

/// The module from outside as a child, which drives the parent's output.
#[derive(Trace, Default)]
pub struct Holds {
    pub ext: Ext,
}

#[lower]
impl Unit for Holds {
    async fn run(&mut self, a: In<Bit>, q: Out<Bit>) {
        join!(self.ext.run(a, q)).await;
    }
}

/// The parent of a unit that drives a group: its output is the group whole.
#[derive(Trace, Default)]
pub struct Carry {
    pub kid: Whole,
}

#[lower]
impl Unit for Carry {
    async fn run(&mut self, a: In<U<4>>, q: Out<Pins>) {
        join!(self.kid.run(a, q)).await;
    }
}

/// A group that a unit has and never sets.
#[derive(Trace, Default)]
pub struct Idle {
    pub r: Reg<U<4>>,
}

#[allow(unused_variables)]
#[lower]
impl Unit for Idle {
    async fn run(&mut self, a: In<U<4>>, (q, n): (Out<Pins>, Out<U<4>>)) {
        loop {
            DefaultClock::rising().await;
            self.r.set(a.get());
            n.set(self.r);
        }
    }
}

/// A bit, a clock later.
#[derive(Trace, Default)]
pub struct Later {
    pub r: Reg<Bit>,
}

#[lower]
impl Unit for Later {
    async fn run(&mut self, a: In<Bit>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(a.get());
            q.set(self.r);
        }
    }
}

/// A group taken apart, one field a child's and the other nobody's.
#[derive(Trace, Default)]
pub struct Halves {
    pub kid: Later,
}

#[lower]
impl Unit for Halves {
    async fn run(&mut self, a: In<Bit>, q: Out<Pins>) {
        let ends = q.split();
        join!(self.kid.run(a, ends.irq)).await;
    }
}

/// Every word that comes, sent on.
#[derive(Trace, Default)]
pub struct Sends {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Sends {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let go = inp.peek().is_some() & out.ready();
            let x = inp.head();
            let _ = inp.recv_if(out.ready());
            if go.to_bool() {
                self.n.set(x);
                out.send(x);
            }
        }
    }
}

/// The same through a child.
#[derive(Trace, Default)]
pub struct Passes {
    pub kid: Sends,
}

#[lower]
impl Unit for Passes {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
        join!(self.kid.run(inp, out)).await;
    }
}

/// A channel of a value with no bits, on which nothing is sent.
#[derive(Trace, Default)]
pub struct Empty {
    pub seen: Reg<Bit>,
}

#[lower]
impl Unit for Empty {
    async fn run(&mut self, a: In<Bit>, (out, q): (Tx<U<0>>, Out<Bit>)) {
        loop {
            DefaultClock::rising().await;
            self.seen.set(out.ready() & a.get());
            q.set(self.seen);
        }
    }
}

/// A module from outside with a pad.
#[derive(Trace, Default)]
pub struct ExtPad {}

impl Unit<In<Bit>, Pad<U<4>>> for ExtPad {
    async fn run(&mut self, _a: In<Bit>, _pins: Pad<U<4>>) {
        loop {
            DefaultClock::rising().await;
        }
    }
}

impl Lower for ExtPad {
    fn lowered_as(name: &str) -> Lowered {
        let ports = [("a", Kind::In, 1), ("pins", Kind::Pad, 4)];
        foreign(name, "ext_pad", &ports, &[], &[("clk", DefaultClock::NAME)])
    }
}

/// The pad of a child, at the parent's edge.
#[derive(Trace, Default)]
pub struct Padded {
    pub ext: ExtPad,
}

#[lower]
impl Unit for Padded {
    async fn run(&mut self, a: In<Bit>, pins: Pad<U<4>>) {
        join!(self.ext.run(a, pins)).await;
    }
}

/// Those that need no module from outside, by the name of the module.
pub fn units() -> Vec<Lowered> {
    vec![
        Look::lowered("look"),
        Room::lowered("room"),
        Unset::lowered("unset"),
        Some1::lowered("some1"),
        Field::lowered("field"),
        Outer::lowered("outer"),
        Whole::lowered("whole"),
        Carry::lowered("carry"),
        Idle::lowered("idle"),
        Halves::lowered("halves"),
        Sends::lowered("sends"),
        Passes::lowered("passes"),
    ]
}
