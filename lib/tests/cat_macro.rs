// SPDX-License-Identifier: Apache-2.0
//! `cat!` (issue 2210): the operands joined, the first on top, as the
//! chain of `concat` it stands for. That a width which is not the sum is
//! refused is held by `probe_cat_width`, where Rust builds the unit, and
//! here, where the unit is only lowered.
use txhdl::comp::trace::stop;
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Mem, Out, Reg, Regs, Running, Tx,
    Unit,
};
use txhdl::netlist::lean::lean;
use txhdl::types::{Bit, U};
use txhdl::{cat, lower, with, Trace, Transaction, Value};

/// Joined by `cat!`, with a register and a `Bit` among the operands.
#[derive(Trace, Default)]
pub struct Short {
    pub held: Reg<U<4>>,
    pub all: Reg<U<17>>,
    pub two: Reg<U<12>>,
    pub cmp: Reg<U<2>>,
}

#[lower]
impl Unit for Short {
    async fn run(&mut self, (a, b): (In<U<8>>, In<Bit>), q: Out<U<17>>) {
        loop {
            DefaultClock::rising().await;
            let (a, b) = (a.get(), b.get());
            with!(self <= {
                held: a.slice::<0, 4>(),
                all: cat!(a, b, self.held, a.slice::<4, 4>()),
                two: cat!(a + 1, self.held),
                cmp: cat!(a == 3, b),
            });
            q.set(self.all);
        }
    }
}

/// The same, joined by `concat`.
#[derive(Trace, Default)]
pub struct Long {
    pub held: Reg<U<4>>,
    pub all: Reg<U<17>>,
    pub two: Reg<U<12>>,
    pub cmp: Reg<U<2>>,
}

#[lower]
impl Unit for Long {
    async fn run(&mut self, (a, b): (In<U<8>>, In<Bit>), q: Out<U<17>>) {
        loop {
            DefaultClock::rising().await;
            let (a, b) = (a.get(), b.get());
            with!(self <= {
                held: a.slice::<0, 4>(),
                all: a
                    .concat::<_, 9>(b.zext::<1>())
                    .concat::<_, 13>(self.held.get())
                    .concat::<_, 17>(a.slice::<4, 4>()),
                two: (a + 1).concat::<_, 12>(self.held.get()),
                cmp: Bit::from(a == 3)
                    .zext::<1>()
                    .concat::<_, 2>(b.zext::<1>()),
            });
            q.set(self.all);
        }
    }
}

/// A joined value of two limbs in a netlist.
#[derive(Trace, Default)]
pub struct Wide {
    pub n: Reg<U<200, 2>>,
}

#[lower]
impl Unit for Wide {
    async fn run(&mut self, (a, b): (In<U<100>>, In<U<99>>), q: Out<Bit>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(cat!(a.get(), Bit::One, b.get()));
            q.set(self.n.get().bit(199));
        }
    }
}

/// A byte beside a nibble.
#[derive(Transaction, Value, Clone, Copy, Default, Debug)]
pub struct Beat {
    pub high: U<8>,
    pub low: U<4>,
}

/// `cat!` in each place a value goes: a channel's data, a field of a
/// struct that is sent and of one that is held, an element of an array of
/// registers, a word of a memory, and an output.
#[derive(Trace, Default)]
pub struct Places {
    pub beat: Reg<Beat>,
    pub each: Regs<U<8>, 2>,
    pub words: Mem<U<8>, 4>,
}

#[lower]
impl Unit for Places {
    async fn run(
        &mut self,
        (a, b): (In<U<4>>, In<U<2>>),
        (raw, beats, q): (Tx<U<8>>, Tx<Beat>, Out<U<8>>),
    ) {
        loop {
            DefaultClock::rising().await;
            let (a, b) = (a.get(), b.get());
            if (raw.ready() & beats.ready()).to_bool() {
                raw.send(cat!(a, b, b));
                beats.send(Beat {
                    high: cat!(b, b, a),
                    low: cat!(b, b),
                });
            }
            with!(self <= {
                beat: Beat { high: cat!(a, a), low: cat!(b, b) },
                Bit::One ? words.at(b): cat!(a, b, b),
            });
            for i in 0..2 {
                with!(self <= { each[i]: cat!(b, a, b) });
            }
            q.set(cat!(a, !b, b));
        }
    }
}

/// Twelve bits into a register of sixteen, in one arm of a choice. It is
/// never run, so Rust does not build the check that it has, and the
/// lowering has to refuse it.
#[derive(Trace, Default)]
pub struct WrongDrive<const N: usize> {
    pub n: Reg<U<16>>,
}

#[lower]
impl<const N: usize> Unit for WrongDrive<N> {
    async fn run(&mut self, (a, b): (In<U<8>>, In<U<4>>), q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            let on = b.get() == 0;
            self.n.set(mux(on, self.n.get(), cat!(a.get(), b.get())));
            q.set(self.n);
        }
    }
}

/// The same by way of a wire, which is as wide as its value.
#[derive(Trace, Default)]
pub struct WrongWire<const N: usize> {
    pub n: Reg<U<16>>,
}

#[lower]
impl<const N: usize> Unit for WrongWire<N> {
    async fn run(&mut self, (a, b): (In<U<8>>, In<U<4>>), q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            let w = cat!(a.get(), b.get());
            self.n.set(w);
            q.set(self.n);
        }
    }
}

/// Twelve bits into a channel of eight.
#[derive(Trace, Default)]
pub struct WrongSend<const N: usize> {
    pub n: Reg<U<4>>,
}

#[lower]
impl<const N: usize> Unit for WrongSend<N> {
    async fn run(&mut self, a: In<U<4>>, out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let a = a.get();
            self.n.set(a);
            if out.ready().to_bool() {
                out.send(cat!(a, a, a));
            }
        }
    }
}

/// Eight bits into the nibble of a struct that is sent.
#[derive(Trace, Default)]
pub struct WrongField<const N: usize> {
    pub n: Reg<U<4>>,
}

#[lower]
impl<const N: usize> Unit for WrongField<N> {
    async fn run(&mut self, a: In<U<8>>, out: Tx<Beat>) {
        loop {
            DefaultClock::rising().await;
            let a = a.get();
            let low = a.slice::<0, 4>();
            self.n.set(low);
            if out.ready().to_bool() {
                out.send(Beat {
                    high: a,
                    low: cat!(low, low),
                });
            }
        }
    }
}

/// Twelve bits into an element of eight.
#[derive(Trace, Default)]
pub struct WrongEach<const N: usize> {
    pub each: Regs<U<8>, 2>,
}

#[lower]
impl<const N: usize> Unit for WrongEach<N> {
    async fn run(&mut self, a: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let a = a.get();
            with!(self <= { each[1]: cat!(a, a, a) });
            q.set(self.each[1].get());
        }
    }
}

/// One more than twelve bits, into sixteen.
#[derive(Trace, Default)]
pub struct WrongPlusOne<const N: usize> {
    pub n: Reg<U<16>>,
}

#[lower]
impl<const N: usize> Unit for WrongPlusOne<N> {
    async fn run(&mut self, (a, b): (In<U<8>>, In<U<4>>), q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(cat!(a.get(), b.get()) + 1);
            q.set(self.n);
        }
    }
}

/// By way of a wire computed from the wire of the `cat!`.
#[derive(Trace, Default)]
pub struct WrongChain<const N: usize> {
    pub n: Reg<U<16>>,
}

#[lower]
impl<const N: usize> Unit for WrongChain<N> {
    async fn run(&mut self, (a, b): (In<U<8>>, In<U<4>>), q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            let first = cat!(a.get(), b.get());
            let second = !first;
            let third = second << 2;
            self.n.set(third);
            q.set(self.n);
        }
    }
}

/// An output of a body of two waits, which goes by a held register.
#[derive(Trace, Default)]
pub struct Later {
    pub n: Reg<U<4>>,
}

#[lower]
impl Unit for Later {
    async fn run(&mut self, a: In<U<4>>, q: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(a.get());
            DefaultClock::rising().await;
            q.set(cat!(self.n, a.get()));
        }
    }
}

/// The same with eight bits into an output of sixteen.
#[derive(Trace, Default)]
pub struct WrongLater<const N: usize> {
    pub n: Reg<U<4>>,
}

#[lower]
impl<const N: usize> Unit for WrongLater<N> {
    async fn run(&mut self, a: In<U<4>>, q: Out<U<16>>) {
        loop {
            DefaultClock::rising().await;
            self.n.set(a.get());
            DefaultClock::rising().await;
            q.set(cat!(self.n, a.get()));
        }
    }
}

#[test]
#[should_panic(expected = "joins 12 bits, and 16 are taken where it goes")]
fn a_wrong_sum_in_an_addition_is_refused_by_the_lowering() {
    let _ = WrongPlusOne::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 12 bits, and 16 are taken where it goes")]
fn a_wrong_sum_by_way_of_two_wires_is_refused_by_the_lowering() {
    let _ = WrongChain::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 8 bits, and 16 are taken where it goes")]
fn a_wrong_sum_into_a_held_output_is_refused_by_the_lowering() {
    let _ = WrongLater::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 16 bits, and 12 are taken where it goes")]
fn a_wrong_sum_in_a_field_is_refused_by_the_lowering() {
    let _ = WrongField::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 12 bits, and 8 are taken where it goes")]
fn a_wrong_sum_into_a_channel_is_refused_by_the_lowering() {
    let _ = WrongSend::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 12 bits, and 8 are taken where it goes")]
fn a_wrong_sum_into_an_element_is_refused_by_the_lowering() {
    let _ = WrongEach::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 12 bits, and 16 are taken where it goes")]
fn a_wrong_sum_by_way_of_a_wire_is_refused_by_the_lowering() {
    let _ = WrongWire::<1>::lowered("u");
}

#[test]
#[should_panic(expected = "joins 12 bits, and 16 are taken where it goes")]
fn a_wrong_sum_into_a_register_is_refused_by_the_lowering() {
    let _ = WrongDrive::<1>::lowered("u");
}

#[test]
fn a_wide_joined_value_is_whole_in_the_netlist() {
    let net = Wide::lowered("wide");
    let (v, h) = (net.verilog(), net.vhdl());
    assert!(v.contains("n <= {{a, 1'b1}, b};"), "{v}");
    assert!(h.contains("(199 downto 0)"), "{h}");
}

#[test]
fn a_cat_is_taken_in_every_place_a_value_goes() {
    let v = Places::lowered("places").verilog();
    for want in [
        "assign raw_data = {{a, b}, b};",
        "words[b] <= {{a, b}, b};",
        "each_0 <= {{b, a}, b};",
        "each_1 <= {{b, a}, b};",
        "assign q = {{a, (~b)}, b};",
    ] {
        assert!(v.contains(want), "no `{want}` in\n{v}");
    }
}

#[test]
fn both_forms_give_the_same_netlist() {
    let (short, long) = (Short::lowered("u"), Long::lowered("u"));
    assert_eq!(short.verilog(), long.verilog());
    assert_eq!(short.vhdl(), long.vhdl());
}

#[test]
fn the_first_operand_is_on_top() {
    let w: U<13> = cat!(U::<8>::from(0xa5u8), Bit::One, U::<4>::from(3u8));
    assert_eq!(w.raw(), 0xa5 << 5 | 1 << 4 | 3);
}

#[test]
fn a_joined_value_may_be_wider_than_a_limb() {
    let (a, b) = (U::<100>::from(1u8) << 99, U::<60>::from(5u8));
    let w: U<161, 2> = cat!(a, b, Bit::One);
    assert_eq!(w.limbs(), [5 << 1 | 1, 1 << (99 + 61 - 128)]);
    // A low operand of more than a limb, below one that crosses into it.
    let back: U<200, 2> = cat!(U::<39>::from(3u8), w);
    assert_eq!(back.limbs()[0], w.limbs()[0]);
    assert_eq!(back.limbs()[1], w.limbs()[1] | 3 << (161 - 128));
    let full: U<132, 2> = cat!(U::<4>::from(9u8), !U::<128>::from(0u8));
    assert_eq!(full.limbs(), [u128::MAX, 9]);
}

#[test]
fn a_comparison_is_one_bit_of_a_joined_value() {
    let (a, b) = (U::<4>::from(9u8), U::<4>::from(9u8));
    let w: U<6> = cat!(a == b, a, a > b);
    assert_eq!(w.raw(), 0b11_0010);
}

#[test]
fn a_held_output_takes_a_cat() {
    let v = Later::lowered("later").verilog();
    assert!(v.contains("{n, a}"), "{v}");
}

#[test]
fn the_run_joins_as_the_netlist_does() {
    let (a_out, a) = signal::<U<8>, DefaultClock>();
    let (b_out, b) = signal::<Bit, DefaultClock>();
    let (q_out, _q) = signal::<U<17>, DefaultClock>();
    let mut unit = Short::default();
    let (all, two, cmp) = (unit.all, unit.two, unit.cmp);
    let mut sim = Running::new(unit.run((a, b), q_out));
    a_out.set(U::from(0xa5u8));
    b_out.set(Bit::One);
    for _ in 0..3 {
        sim.cycle();
    }
    stop();
    // `held` is the low nibble, 5, an operand as the register itself.
    assert_eq!(all.get().raw(), 0xa5 << 9 | 1 << 8 | 5 << 4 | 0xa);
    assert_eq!(two.get().raw(), 0xa6 << 4 | 5);
    assert_eq!(cmp.get().raw(), 0b01);
}

#[test]
fn a_wide_run_joins_across_the_limbs() {
    let (a_out, a) = signal::<U<100>, DefaultClock>();
    let (b_out, b) = signal::<U<99>, DefaultClock>();
    let (q_out, _q) = signal::<Bit, DefaultClock>();
    let mut unit = Wide::default();
    let n = unit.n;
    let mut sim = Running::new(unit.run((a, b), q_out));
    a_out.set(U::<100>::from(1u8) << 99);
    b_out.set(U::from(3u8));
    for _ in 0..2 {
        sim.cycle();
    }
    stop();
    assert_eq!(n.get().limbs(), [1 << 99 | 3, 1 << (199 - 128)]);
}

/// The mark that a `cat!` has until it is checked is a cast to a width
/// that nothing has, so its number would show if one got out.
#[test]
fn no_mark_reaches_a_writer() {
    let mark = usize::MAX.to_string();
    for net in [
        Short::lowered("s"),
        Places::lowered("p"),
        Later::lowered("l"),
    ] {
        let print = std::panic::AssertUnwindSafe(|| lean(&net));
        // The model, or why the printer refuses the unit.
        let model = match std::panic::catch_unwind(print) {
            Ok(model) => model,
            Err(e) => match e.downcast::<String>() {
                Ok(why) => *why,
                Err(_) => panic!("a refusal that is no text"),
            },
        };
        for text in [net.verilog(), net.vhdl(), model] {
            assert!(!text.contains(&mark), "{text}");
            assert!(!text.contains("a cast"), "{text}");
        }
    }
}
