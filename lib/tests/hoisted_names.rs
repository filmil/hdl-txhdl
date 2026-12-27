// SPDX-License-Identifier: Apache-2.0
//! A wire the user names `sl0` beside the netlist's own (issue 2222).
//! A computed value that needs a wire of its own gets one named `sl<n>`,
//! and a computed `let` is a wire named as it is written. The netlist
//! takes the first `sl<n>` that the unit does not use, in capitals or not,
//! since VHDL takes `SL1` and `sl1` for one name.
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

/// A bit of a value of six bits chosen by three, a sum named `sl0`, and a
/// register named `SL1`.
#[allow(non_snake_case)]
#[derive(Trace, Default)]
pub struct Clash {
    pub bit: Reg<Bit>,
    pub total: Reg<U<8>>,
    pub SL1: Reg<U<8>>,
}

#[lower]
impl Unit for Clash {
    async fn run(
        &mut self,
        (x, i, a, b): (In<U<6>>, In<U<3>>, In<U<8>>, In<U<8>>),
        q: Out<Bit>,
    ) {
        loop {
            DefaultClock::rising().await;
            // A computed `let`: the wire is named as written.
            let sl0 = a.get() + b.get();
            with!(self <= {
                bit: x.get().bit(i.get().raw() as usize),
                total: sl0,
                SL1: a.get(),
            });
            q.set(self.bit.get());
        }
    }
}

/// The same bit, in a unit that uses no such name.
#[derive(Trace, Default)]
pub struct Free {
    pub bit: Reg<Bit>,
}

#[lower]
impl Unit for Free {
    async fn run(&mut self, (x, i): (In<U<6>>, In<U<3>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.bit.set(x.get().bit(i.get().raw() as usize));
            q.set(self.bit.get());
        }
    }
}

/// How many lines declare `name`, as a wire in Verilog or as a signal in
/// VHDL.
fn declarations(text: &str, name: &str) -> usize {
    text.lines()
        .filter(|l| {
            let t = l.trim_start();
            ["wire", "reg", "signal"].iter().any(|k| t.starts_with(k))
                && t.split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|w| w == name)
        })
        .count()
}

/// The number of times a text declares `name`, for VHDL in any case.
fn vhdl_declarations(text: &str, name: &str) -> usize {
    declarations(&text.to_ascii_lowercase(), &name.to_ascii_lowercase())
}

#[test]
fn a_wire_named_sl0_is_not_the_one_the_netlist_makes() {
    let net = Clash::lowered("clash");
    let (v, h) = (net.verilog(), net.vhdl());
    for name in ["sl0", "SL1", "sl2"] {
        assert_eq!(declarations(&v, name), 1, "`{name}` in\n{v}");
        assert_eq!(vhdl_declarations(&h, name), 1, "`{name}` in\n{h}");
    }
    // The sum keeps the name it was given; the bit reads the made wire.
    for want in ["assign sl0 = (a + b);", "total <= sl0;", "<= sl2[i];"] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn a_unit_without_such_a_name_has_sl0() {
    let v = Free::lowered("free").verilog();
    assert!(v.contains("bit_rw <= sl0[i];"), "{v}");
}
