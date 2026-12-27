// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2211): `valid()` here is a method of the packet and
//! not of a channel. The lowering goes by the name of a method, so without
//! a check it would read a net `pkt_valid` that means something else, or
//! nothing. The macro refuses it by name, once in each of the three units.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace, Value};

/// A packet that says whether it holds something.
#[derive(Clone, Copy, Default, Value)]
pub struct Packet {
    pub valid: Bit,
    pub data: U<8>,
}

impl Packet {
    /// Whether the packet is one.
    pub fn valid(&self) -> Bit {
        self.valid
    }
}

/// Asked of a name that the body bound.
#[derive(Trace, Default)]
pub struct Bound {
    seen: Reg<Bit>,
}

#[lower]
impl Unit for Bound {
    async fn run(&mut self, p: In<Packet>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            let pkt = p.get();
            self.seen.set(pkt.valid());
            q.set(self.seen);
        }
    }
}

/// Asked of the port's value.
#[derive(Trace, Default)]
pub struct Port {
    seen: Reg<Bit>,
}

#[lower]
impl Unit for Port {
    async fn run(&mut self, p: In<Packet>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.seen.set(p.get().valid());
            q.set(self.seen);
        }
    }
}

/// Asked of a register's value.
#[derive(Trace, Default)]
pub struct Held {
    held: Reg<Packet>,
    seen: Reg<Bit>,
}

#[lower]
impl Unit for Held {
    async fn run(&mut self, p: In<Packet>, q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.held.set(p.get());
            self.seen.set(self.held.get().valid());
            q.set(self.seen);
        }
    }
}
