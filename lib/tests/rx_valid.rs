// SPDX-License-Identifier: Apache-2.0
//! `rx.valid()` (issue 2211): whether a channel offers something, as a
//! `Bit`, the counterpart of `tx.ready()`. It is `peek().is_some()` in the
//! run and the channel's `_valid` in the netlist, and it takes nothing.
use txhdl::comp::{
    chan, mux, until, Clock, DefaultClock, In, Out, Reg, Running, Rx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Ports, Trace};

/// The two ways of asking, a register each, and a use beside `!` and `&`.
#[derive(Trace, Default)]
pub struct Ask {
    pub short: Reg<Bit>,
    pub long: Reg<Bit>,
    pub held: Reg<Bit>,
}

#[lower]
impl Unit<Rx<U<8>>, Out<Bit>> for Ask {
    async fn run(&mut self, inp: Rx<U<8>>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            with!(self <= {
                short: inp.valid(),
                long: Bit::from(inp.peek().is_some()),
                held: inp.valid() & !self.short.get(),
            });
            q.set(self.held.get());
        }
    }
}

/// A wait, a value and an `if` that ask with `valid()`.
#[derive(Trace, Default)]
pub struct Short {
    pub seen: Reg<Bit>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit<Rx<U<8>>, Out<U<8>>> for Short {
    async fn run(&mut self, inp: Rx<U<8>>, q: Out<U<8>>) {
        loop {
            until(DefaultClock::rising, || inp.valid().to_bool()).await;
            let got = inp.recv().unwrap_or_default();
            with!(self <= { seen: inp.valid() & !self.seen.get() });
            if inp.valid().to_bool() {
                self.n.set(got);
            }
            q.set(self.n);
        }
    }
}

/// The same, asked with `peek().is_some()`.
#[derive(Trace, Default)]
pub struct Long {
    pub seen: Reg<Bit>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit<Rx<U<8>>, Out<U<8>>> for Long {
    async fn run(&mut self, inp: Rx<U<8>>, q: Out<U<8>>) {
        loop {
            until(DefaultClock::rising, || inp.peek().is_some()).await;
            let got = inp.recv().unwrap_or_default();
            with!(self <= {
                seen: Bit::from(inp.peek().is_some()) & !self.seen.get(),
            });
            if inp.peek().is_some() {
                self.n.set(got);
            }
            q.set(self.n);
        }
    }
}

/// A side of two ports, as an interface's is.
#[derive(Ports)]
pub struct Side {
    pub ar: Rx<U<8>>,
    pub en: In<Bit>,
}

/// A field of a struct of ports, asked with `valid()`.
#[derive(Trace, Default)]
pub struct FieldShort {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for FieldShort {
    async fn run(&mut self, side: Side, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let go = side.en.get() & side.ar.valid();
            let got = side.ar.recv_if(go).unwrap_or_default();
            if go.to_bool() {
                self.n.set(got);
            }
            q.set(self.n);
        }
    }
}

/// The same, asked with `peek().is_some()`.
#[derive(Trace, Default)]
pub struct FieldLong {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for FieldLong {
    async fn run(&mut self, side: Side, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let go = side.en.get() & side.ar.peek().is_some();
            let got = side.ar.recv_if(go).unwrap_or_default();
            if go.to_bool() {
                self.n.set(got);
            }
            q.set(self.n);
        }
    }
}

/// The channels of an array, asked in a `for` with `valid()`.
#[derive(Trace, Default)]
pub struct EachShort {
    pub n: Reg<U<8>>,
}

// The lowering unrolls a `for` over a range.
#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for EachShort {
    async fn run(&mut self, ins: [Rx<U<8>>; 2], q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let mut found = Bit::Zero;
            let mut pick = self.n.get();
            for i in 0..2 {
                let mine = ins[i].valid() & !found;
                let _ = ins[i].recv_if(mine);
                pick = mux(mine, ins[i].head(), pick);
                found = found | mine;
            }
            self.n.set(pick);
            q.set(self.n);
        }
    }
}

/// The same, asked with `peek().is_some()`.
#[derive(Trace, Default)]
pub struct EachLong {
    pub n: Reg<U<8>>,
}

// The lowering unrolls a `for` over a range.
#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for EachLong {
    async fn run(&mut self, ins: [Rx<U<8>>; 2], q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let mut found = Bit::Zero;
            let mut pick = self.n.get();
            for i in 0..2 {
                let mine = Bit::from(ins[i].peek().is_some()) & !found;
                let _ = ins[i].recv_if(mine);
                pick = mux(mine, ins[i].head(), pick);
                found = found | mine;
            }
            self.n.set(pick);
            q.set(self.n);
        }
    }
}

#[test]
fn the_netlist_reads_the_channels_valid() {
    let v = Ask::lowered("ask").verilog();
    for want in [
        "short <= inp_valid;",
        "long <= inp_valid;",
        "held <= (inp_valid & (~short));",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
    // Asking takes nothing: the channel's ready has one driver, a 0, which
    // the netlist writes as nothing in the unit drives it (issue 2231).
    let ready: Vec<&str> =
        v.lines().filter(|l| l.contains("inp_ready = ")).collect();
    assert_eq!(ready.len(), 1, "{v}");
    assert!(ready[0].starts_with("  assign inp_ready = 1'b0;"), "{v}");
}

#[test]
fn asking_takes_nothing() {
    let (tx, rx) = chan::<U<8>, DefaultClock>();
    let mut sim = Running::new(async move {
        loop {
            DefaultClock::rising().await;
        }
    });
    assert_eq!(rx.valid(), Bit::Zero);
    tx.send(U::<8>::from(7u8));
    // In the step of the send the offer is not there yet.
    assert_eq!(rx.valid(), Bit::Zero);
    sim.cycle();
    // Asked twice, a cycle apart, the offer is still there.
    for _ in 0..2 {
        assert_eq!(rx.valid(), Bit::One);
        assert_eq!(rx.valid().to_bool(), rx.peek().is_some());
        sim.cycle();
    }
    assert_eq!(rx.recv(), Some(U::<8>::from(7u8)));
    // In the step of the take it is still there.
    assert_eq!(rx.valid(), Bit::One);
    sim.cycle();
    assert_eq!(rx.valid(), Bit::Zero);
}

#[test]
fn both_ways_of_asking_give_the_same_netlist() {
    let (short, long) = (Short::lowered("u"), Long::lowered("u"));
    assert_eq!(short.verilog(), long.verilog());
    assert_eq!(short.vhdl(), long.vhdl());
}

#[test]
fn a_field_and_an_element_are_asked_like_a_name() {
    let pairs = [
        (FieldShort::lowered("f"), FieldLong::lowered("f")),
        (EachShort::lowered("e"), EachLong::lowered("e")),
    ];
    for (short, long) in pairs {
        assert_eq!(short.verilog(), long.verilog());
        assert_eq!(short.vhdl(), long.vhdl());
    }
}
