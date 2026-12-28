// SPDX-License-Identifier: Apache-2.0
//! An output set on one edge of a clock and read by another unit on the
//! other (issue 2240). The run holds what the process read at its edge, and
//! the netlist's assignment moves with the registers, so the two differ for
//! such a reader where a register changes on the output's own edge. The
//! lowering refuses that where the units are joined, at any depth.
use txhdl::comp::{
    chan, join2, mux, signal, Clock, DefaultClock, In, Out, Reg, Rx, Tx, Unit,
    Wire,
};
use txhdl::netlist::Lowered;
use txhdl::types::U;
use txhdl::{lower, Trace, Value};

type W = U<8>;

/// What a unit is refused with when it is lowered, if it is.
fn refusal(
    lowered: impl FnOnce() -> Lowered + std::panic::UnwindSafe,
) -> String {
    match std::panic::catch_unwind(lowered) {
        Ok(_) => String::new(),
        Err(e) => match e.downcast::<String>() {
            Ok(s) => *s,
            Err(_) => "a panic with no text".to_string(),
        },
    }
}

/// Two units in a row.
macro_rules! row {
    ($top:ident $give:ident $take:ident) => {
        #[derive(Trace, Default)]
        pub struct $top {
            pub give: $give,
            pub take: $take,
        }

        #[lower]
        impl Unit for $top {
            async fn run(&mut self, d: In<W>, s: Out<W>) {
                let (w_out, w) = signal::<W, DefaultClock>();
                join2(self.give.run(d, w_out), self.take.run(w, s)).await;
            }
        }
    };
}

/// A unit that sets an output, one that reads it, and the two joined. The
/// edges are the register's, the output's and the reader's.
macro_rules! pair {
    ($top:ident $give:ident $take:ident: $reg:ident $out:ident $read:ident) => {
        #[derive(Trace, Default)]
        pub struct $give {
            pub r: Reg<W>,
        }

        #[lower]
        impl Unit for $give {
            async fn run(&mut self, d: In<W>, q: Out<W>) {
                let this = &*self;
                join2(
                    async {
                        loop {
                            DefaultClock::$reg().await;
                            this.r.set(d.get());
                        }
                    },
                    async {
                        loop {
                            DefaultClock::$out().await;
                            let now = this.r.get() + 1;
                            q.set(now);
                        }
                    },
                )
                .await;
            }
        }

        #[derive(Trace, Default)]
        pub struct $take {
            pub seen: Reg<W>,
        }

        #[lower]
        impl Unit for $take {
            async fn run(&mut self, q: In<W>, s: Out<W>) {
                loop {
                    DefaultClock::$read().await;
                    self.seen.set(q.get());
                    s.set(self.seen);
                }
            }
        }

        row!($top $give $take);
    };
}

pair!(Rrr GiveRrr TakeRrr: rising rising rising);
pair!(Rrf GiveRrf TakeRrf: rising rising falling);
pair!(Ffr GiveFfr TakeFfr: falling falling rising);
pair!(Fff GiveFff TakeFff: falling falling falling);
pair!(Rfr GiveRfr TakeRfr: rising falling rising);
pair!(Rff GiveRff TakeRff: rising falling falling);
pair!(Frr GiveFrr TakeFrr: falling rising rising);
pair!(Frf GiveFrf TakeFrf: falling rising falling);

#[test]
fn six_pairs_of_eight_are_lowered() {
    for (name, no) in [
        ("rrr", refusal(|| Rrr::lowered("u"))),
        ("fff", refusal(|| Fff::lowered("u"))),
        ("rfr", refusal(|| Rfr::lowered("u"))),
        ("rff", refusal(|| Rff::lowered("u"))),
        ("frr", refusal(|| Frr::lowered("u"))),
        ("frf", refusal(|| Frf::lowered("u"))),
    ] {
        assert_eq!(no, "", "{name}");
    }
}

#[test]
fn a_register_on_the_outputs_edge_is_refused_for_the_other() {
    let no = refusal(|| Rrf::lowered("u"));
    let want = "`u`: the wire `w` is set by `give` on the rising edge of \
                `clk`, from a register that changes on that edge, and read \
                by `take` on the falling edge of `clk`.";
    assert!(no.starts_with(want), "{no}");
    let no = refusal(|| Ffr::lowered("u"));
    let want = "`u`: the wire `w` is set by `give` on the falling edge of \
                `clk`, from a register that changes on that edge, and read \
                by `take` on the rising edge of `clk`.";
    assert!(no.starts_with(want), "{no}");
    assert!(no.contains("set the output on the rising edge"), "{no}");
}

/// A unit around one other, whose ports are its own.
macro_rules! wrap {
    ($outer:ident $inner:ident) => {
        #[derive(Trace, Default)]
        pub struct $outer {
            pub inner: $inner,
        }

        #[lower]
        impl Unit for $outer {
            async fn run(&mut self, i: In<W>, o: Out<W>) {
                self.inner.run(i, o).await;
            }
        }
    };
}

wrap!(WrappedGive GiveRrf);
wrap!(TwiceGive WrappedGive);
wrap!(WrappedTake TakeRrf);
row!(GiveInside TwiceGive TakeRrf);
row!(TakeInside GiveRrf WrappedTake);
wrap!(GoodGive GiveRfr);
wrap!(GoodTake TakeRfr);
row!(GoodInside GoodGive GoodTake);

#[test]
fn a_pair_is_found_through_the_units_around_it() {
    let no = refusal(|| GiveInside::lowered("u"));
    assert!(
        no.contains("is set by `give.inner.inner` on the rising"),
        "{no}"
    );
    let no = refusal(|| TakeInside::lowered("u"));
    assert!(no.contains("read by `take.inner` on the falling"), "{no}");
    assert_eq!(refusal(|| GoodInside::lowered("u")), "");
    // Alone each is as good as any: who reads or sets its port is not seen.
    assert_eq!(refusal(|| WrappedGive::lowered("u")), "");
    assert_eq!(refusal(|| WrappedTake::lowered("u")), "");
}

/// An output that follows an input: when that moves is not known.
#[derive(Trace, Default)]
pub struct Follow {
    pub n: Reg<W>,
}

#[lower]
impl Unit for Follow {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            q.set(d.get() + 1);
        }
    }
}

row!(FollowFalling Follow TakeRrf);
row!(FollowRising Follow TakeRrr);

#[test]
fn an_output_from_an_input_is_read_on_its_own_edge() {
    let no = refusal(|| FollowFalling::lowered("u"));
    assert!(no.contains("from an input of its own"), "{no}");
    assert_eq!(refusal(|| FollowRising::lowered("u")), "");
}

/// An output of a process of two waits, set to a number after each. The
/// netlist chooses between the two by the wait the process is at, whose
/// register changes on the process's own edge.
#[derive(Trace, Default)]
pub struct Pulse {
    pub n: Reg<W>,
}

#[lower]
impl Unit for Pulse {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(d.get());
            q.set(1);
            DefaultClock::rising().await;
            q.set(0);
        }
    }
}

row!(PulseFalling Pulse TakeRrf);
row!(PulseRising Pulse TakeRrr);

#[test]
fn an_output_of_two_waits_moves_with_the_wait() {
    let v = Pulse::lowered("u").verilog();
    assert!(v.contains("at_wait"), "{v}");
    let no = refusal(|| PulseFalling::lowered("u"));
    assert!(
        no.contains("from a register that changes on that edge"),
        "{no}"
    );
    assert_eq!(refusal(|| PulseRising::lowered("u")), "");
}

/// The same with one wait and a choice of two numbers by a register.
#[derive(Trace, Default)]
pub struct Choice {
    pub on: Reg<W>,
}

#[lower]
impl Unit for Choice {
    async fn run(&mut self, d: In<W>, q: Out<W>) {
        loop {
            DefaultClock::rising().await;
            self.on.set(d.get());
            let one = U::<8>::from(1u8);
            q.set(mux(self.on == 3, one, U::<8>::from(0u8)));
        }
    }
}

row!(ChoiceFalling Choice TakeRrf);
row!(ChoiceRising Choice TakeRrr);

#[test]
fn a_condition_over_an_output_counts() {
    let no = refusal(|| ChoiceFalling::lowered("u"));
    assert!(
        no.contains("from a register that changes on that edge"),
        "{no}"
    );
    assert_eq!(refusal(|| ChoiceRising::lowered("u")), "");
}

/// A field that is a wire, between two processes of one unit.
macro_rules! field {
    ($unit:ident: $reg:ident $set:ident $read:ident) => {
        #[derive(Trace, Default)]
        pub struct $unit {
            pub r: Reg<W>,
            pub w: Wire<W>,
            pub seen: Reg<W>,
        }

        #[lower]
        impl Unit for $unit {
            async fn run(&mut self, d: In<W>, s: Out<W>) {
                let this = &*self;
                join2(
                    async {
                        loop {
                            DefaultClock::$reg().await;
                            this.r.set(d.get());
                        }
                    },
                    join2(
                        async {
                            loop {
                                DefaultClock::$set().await;
                                this.w.set(this.r.get() + 1);
                            }
                        },
                        async {
                            loop {
                                DefaultClock::$read().await;
                                this.seen.set(this.w.get());
                                s.set(this.seen);
                            }
                        },
                    ),
                )
                .await;
            }
        }
    };
}

field!(FieldRrr: rising rising rising);
field!(FieldRrf: rising rising falling);
field!(FieldRfr: rising falling rising);

#[test]
fn a_field_that_is_a_wire_is_held_to_it_too() {
    let no = refusal(|| FieldRrf::lowered("u"));
    let want = "`u`: the wire `w` is set by a process of the unit on the \
                rising edge of `clk`, from a register that changes on that \
                edge, and read by a process of the unit on the falling";
    assert!(no.starts_with(want), "{no}");
    assert_eq!(refusal(|| FieldRrr::lowered("u")), "");
    assert_eq!(refusal(|| FieldRfr::lowered("u")), "");
}

/// A value whose fields are ports of the module, passed whole.
#[derive(Value, Clone, Copy, Default, Debug)]
#[value(ports)]
pub struct Duo {
    pub a: W,
    pub b: W,
}

#[derive(Trace, Default)]
pub struct GiveDuo {
    pub r: Reg<W>,
}

#[lower]
impl Unit for GiveDuo {
    async fn run(&mut self, d: In<W>, q: Out<Duo>) {
        loop {
            DefaultClock::rising().await;
            self.r.set(d.get());
            q.set(Duo {
                a: self.r.get(),
                b: self.r.get(),
            });
        }
    }
}

macro_rules! duo {
    ($top:ident $take:ident: $read:ident) => {
        #[derive(Trace, Default)]
        pub struct $take {
            pub seen: Reg<W>,
        }

        #[lower]
        impl Unit for $take {
            async fn run(&mut self, q: In<Duo>, s: Out<W>) {
                loop {
                    DefaultClock::$read().await;
                    self.seen.set(q.get().b);
                    s.set(self.seen);
                }
            }
        }

        #[derive(Trace, Default)]
        pub struct $top {
            pub give: GiveDuo,
            pub take: $take,
        }

        #[lower]
        impl Unit for $top {
            async fn run(&mut self, d: In<W>, s: Out<W>) {
                let (w_out, w) = signal::<Duo, DefaultClock>();
                join2(self.give.run(d, w_out), self.take.run(w, s)).await;
            }
        }
    };
}

duo!(DuoFalling TakeDuoFalling: falling);
duo!(DuoRising TakeDuoRising: rising);

#[test]
fn a_port_group_is_one_wire() {
    let no = refusal(|| DuoFalling::lowered("u"));
    assert!(no.contains("the wire `w` is set by `give`"), "{no}");
    assert_eq!(refusal(|| DuoRising::lowered("u")), "");
}

/// A channel from a sender on one edge to a taker on one.
macro_rules! chans {
    ($top:ident $give:ident $take:ident $around:ident:
     $send:ident $recv:ident) => {
        #[derive(Trace, Default)]
        pub struct $give {
            pub n: Reg<W>,
        }

        #[lower]
        impl Unit for $give {
            async fn run(&mut self, _i: (), q: Tx<W>) {
                loop {
                    DefaultClock::$send().await;
                    if q.ready().to_bool() {
                        q.send(self.n);
                        self.n.set(self.n + 1);
                    }
                }
            }
        }

        /// The sender in a unit of its own, which passes its port on.
        #[derive(Trace, Default)]
        pub struct $around {
            pub inner: $give,
        }

        #[lower]
        impl Unit for $around {
            async fn run(&mut self, _i: (), q: Tx<W>) {
                self.inner.run((), q).await;
            }
        }

        #[derive(Trace, Default)]
        pub struct $take {
            pub seen: Reg<W>,
        }

        #[lower]
        impl Unit for $take {
            async fn run(&mut self, q: Rx<W>, s: Out<W>) {
                loop {
                    DefaultClock::$recv().await;
                    let d = q.head();
                    let got = q.peek().is_some();
                    q.recv_if(got);
                    if got {
                        self.seen.set(d);
                    }
                    s.set(self.seen);
                }
            }
        }

        #[derive(Trace, Default)]
        pub struct $top {
            pub give: $around,
            pub take: $take,
        }

        #[lower]
        impl Unit for $top {
            async fn run(&mut self, _i: (), s: Out<W>) {
                let (tx, rx) = chan::<W, DefaultClock>();
                join2(self.give.run((), tx), self.take.run(rx, s)).await;
            }
        }
    };
}

chans!(Crr SendRr TakeRr AroundRr: rising rising);
chans!(Crf SendRf TakeRf AroundRf: rising falling);
chans!(Cfr SendFr TakeFr AroundFr: falling rising);
chans!(Cff SendFf TakeFf AroundFf: falling falling);

#[test]
fn a_channel_has_both_ends_on_the_rising_edge() {
    assert_eq!(refusal(|| Crr::lowered("u")), "");
    let no = refusal(|| Crf::lowered("u"));
    assert!(no.contains("has an end in `take`"), "{no}");
    for no in [refusal(|| Cfr::lowered("u")), refusal(|| Cff::lowered("u"))] {
        assert!(no.contains("has an end in `give.inner`"), "{no}");
    }
    // The unit that passes the port on makes no channel.
    assert_eq!(refusal(|| AroundFr::lowered("u")), "");
}
