// SPDX-License-Identifier: Apache-2.0
//! A value of one bit as the place of a word or a bit, and as the amount of a
//! shift. VHDL has one bit as a `std_logic`, which its `to_integer` does not
//! take, and the netlist of such a unit did not compile (issue 2408).
mod common;
use common::Rng;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{
    mux, signal, Clock, DefaultClock, In, Mem, Out, Reg, Running, Unit,
};
use txhdl::funcs::sra;
use txhdl::types::{Bit, U};
use txhdl::{lower, when, Trace};

#[derive(Trace, Default)]
pub struct OneBit {
    words: Mem<U<8>, 2>,
    flags: Mem<U<1>, 2>,
    last: Reg<U<1>>,
}

#[lower]
impl Unit for OneBit {
    async fn run(
        &mut self,
        (at, by, d, we): (In<U<1>>, In<U<1>>, In<U<8>>, In<Bit>),
        (word, mixed, up, down, arith, pick, low, part, forms): (
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<U<8>>,
            Out<Bit>,
            Out<Bit>,
            Out<U<8>>,
            [Out<U<8>>; 11],
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            let (i, d) = (at.get(), d.get());
            when!(we.get() => self {
                words.at(i): d,
                flags.at(i ^ by.get()): d.slice::<6, 1>()
            });
            self.last.set(i);
            word.set(self.words.read(i));
            // A place that is computed, and one that is a part of a value.
            mixed.set(self.words.read(i ^ by.get()));
            part.set(self.words.read(d.slice::<3, 1>()));
            up.set(d << (i.raw() as usize));
            down.set(d >> (i.raw() as usize));
            arith.set(sra(d, i.raw() as usize));
            pick.set(d.bit(i.raw() as usize));
            low.set(d.slice::<4, 2>().bit(i.raw() as usize));
            // What else has one bit: a `Bit`, a register, a complement, a
            // comparison, a choice, a word of a memory, a number.
            forms[0].set(self.words.read(we.get().zext::<1>()));
            forms[1].set(self.words.read(self.last.get()));
            forms[2].set(self.words.read(!i));
            forms[3].set(self.words.read(!d.slice::<3, 1>()));
            let same = Bit::from(i == by.get());
            forms[4].set(self.words.read(same.zext::<1>()));
            forms[5].set(self.words.read(mux(we.get(), i, by.get())));
            forms[6].set(self.words.read(d.slice::<3, 1>() ^ by.get()));
            let two = d.slice::<3, 1>() ^ d.slice::<6, 1>();
            forms[7].set(self.words.read(two));
            forms[8].set(self.words.read(self.flags.read(by.get())));
            forms[9].set(self.words.read(i ^ 1));
            forms[10].set(d << ((i ^ by.get()).raw() as usize));
        }
    }
}

fn main() {
    let (at_out, at) = signal::<U<1>, DefaultClock>();
    let (by_out, by) = signal::<U<1>, DefaultClock>();
    let (d_out, d) = signal::<U<8>, DefaultClock>();
    let (we_out, we) = signal::<Bit, DefaultClock>();
    let (word_out, word) = signal::<U<8>, DefaultClock>();
    let (mixed_out, mixed) = signal::<U<8>, DefaultClock>();
    let (up_out, up) = signal::<U<8>, DefaultClock>();
    let (down_out, down) = signal::<U<8>, DefaultClock>();
    let (arith_out, arith) = signal::<U<8>, DefaultClock>();
    let (pick_out, pick) = signal::<Bit, DefaultClock>();
    let (low_out, low) = signal::<Bit, DefaultClock>();
    let (part_out, part) = signal::<U<8>, DefaultClock>();
    let forms = [(); 11].map(|()| signal::<U<8>, DefaultClock>());
    let read = forms.each_ref().map(|(_, q)| q.clone());
    let forms_out = forms.map(|(out, _)| out);
    let mut unit = OneBit::default();
    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<DefaultClock>();
        wave.add("at", &at);
        wave.add("by", &by);
        wave.add("d", &d);
        wave.add("we", &we);
        wave.add("word", &word);
        wave.add("mixed", &mixed);
        wave.add("up", &up);
        wave.add("down", &down);
        wave.add("arith", &arith);
        wave.add("pick", &pick);
        wave.add("low", &low);
        wave.add("part", &part);
        for (n, q) in read.iter().enumerate() {
            wave.add(&format!("forms_{n}"), q);
        }
        wave.add("one_bit", &unit);
        wave.start();
    }
    let mut sim = Running::new(unit.run(
        (at, by, d, we),
        (
            word_out, mixed_out, up_out, down_out, arith_out, pick_out,
            low_out, part_out, forms_out,
        ),
    ));
    let mut rng = Rng(0x2408);
    let (mut words, mut flags, mut last) = ([0u8; 2], [0usize; 2], 0);
    for t in 0..400 {
        let (i, k) = (rng.below(2), rng.below(2));
        let (d, w) = (rng.bits() as u8, rng.now(4));
        at_out.set(U::<1>::from(i as u8));
        by_out.set(U::<1>::from(k as u8));
        d_out.set(U::<8>::from(d));
        we_out.set(Bit::from_bool(w));
        sim.cycle();
        // A word is read as it was before this clock's write.
        let got = [&word, &mixed, &up, &down, &arith, &part]
            .map(|q| q.get().raw() as u8);
        let want = [
            words[i],
            words[i ^ k],
            d << i,
            d >> i,
            (d as i8 >> i) as u8,
            words[usize::from((d >> 3) & 1)],
        ];
        assert_eq!(got, want, "clock {t}: d {d:#x}, at {i}, by {k}");
        let bit = |n: usize| usize::from((d >> n) & 1);
        let got = [&pick, &low].map(|q| usize::from(q.get().to_bool()));
        assert_eq!(got, [bit(i), bit(4 + i)], "clock {t}: d {d:#x}, at {i}");
        let got = read.each_ref().map(|q| q.get().raw() as u8);
        let want = [
            words[usize::from(w)],
            words[last],
            words[1 - i],
            words[1 - bit(3)],
            words[usize::from(i == k)],
            words[if w { i } else { k }],
            words[bit(3) ^ k],
            words[bit(3) ^ bit(6)],
            words[flags[k]],
            words[1 - i],
            d << (i ^ k),
        ];
        assert_eq!(got, want, "clock {t}: d {d:#x}, at {i}, by {k}, we {w}");
        if w {
            words[i] = d;
            flags[i ^ k] = bit(6);
        }
        last = i;
    }
    println!("400 clocks");
    stop();
    txhdl::netlist::write_vhdl_from_env(&OneBit::lowered("one_bit"));
}
