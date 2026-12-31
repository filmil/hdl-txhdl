// SPDX-License-Identifier: Apache-2.0
//! A name that nothing in the unit declares is refused when the netlist is
//! made, with the unit and the name (issue 2360). What is declared in any of
//! the ways a unit has is not.
use txhdl::comp::{
    chan, join2, signal, Clock, DefaultClock, In, Mem, Out, Reg, Regs, Rx, Tx,
    Unit,
};
use txhdl::netlist::{Expr, Lowered, Stmt, Target};
use txhdl::types::U;
use txhdl::{lower, with, Trace};

type B = U<8>;

/// A plain value in a unit is no hardware.
#[derive(Trace, Default)]
pub struct Limit {
    pub limit: B,
}
#[lower]
impl Unit for Limit {
    async fn run(&mut self, d: In<B>, q: Out<B>) {
        loop {
            DefaultClock::rising().await;
            q.set(d.get() + self.limit);
        }
    }
}

#[test]
#[should_panic(expected = "`limit` of `limited` is a plain value")]
fn a_plain_field_is_refused() {
    let _ = Limit::lowered("limited");
}

/// The lowering takes the first name behind the `=` for the channel.
#[lower]
fn pack(v: Option<B>) -> B {
    v.unwrap_or_default()
}
#[derive(Trace, Default)]
pub struct Packs {}
#[lower]
impl Unit for Packs {
    async fn run(&mut self, rx: Rx<B>, q: Out<B>) {
        loop {
            DefaultClock::rising().await;
            let v = pack(rx.recv());
            q.set(v);
        }
    }
}

#[test]
#[should_panic(expected = "of `packs` would have the name `pack_")]
fn a_net_of_no_channel_is_refused() {
    let _ = Packs::lowered("packs");
}

/// A tuple with a `mut` in it binds another name.
#[derive(Trace, Default)]
pub struct Tuple {}
#[lower]
impl Unit for Tuple {
    #[allow(unused_mut)]
    async fn run(&mut self, d: In<B>, q: Out<B>) {
        loop {
            DefaultClock::rising().await;
            let (mut a, b) = (d.get() + 1, d.get() + 2);
            q.set(a + b);
        }
    }
}

#[test]
#[should_panic(expected = "of `tuple` would have the name `a`")]
fn a_name_that_a_pattern_binds_is_refused() {
    let _ = Tuple::lowered("tuple");
}

/// Names in every way that a process has them. `next` is a word that both
/// languages reserve, so the netlist has it by another.
#[derive(Trace, Default)]
pub struct All {
    pub kept: Reg<B>,
    pub next: Reg<B>,
    pub many: Regs<B, 2>,
    pub words: Mem<B, 4>,
}
#[lower]
impl Unit for All {
    async fn run(
        &mut self,
        (rx, signal, at): (Rx<B>, In<B>, In<U<2>>),
        (tx, q): (Tx<B>, Out<B>),
    ) {
        loop {
            DefaultClock::rising().await;
            let (offered, word) = rx.take();
            let sum = word + signal.get();
            with!(self <= {
                offered ? kept: sum,
                next: self.kept,
                many[0]: self.next,
                many[1]: self.many[0],
                offered ? words.at(at.get()): sum,
            });
            if tx.ready().to_bool() {
                tx.send(self.words.read(at.get()));
            }
            q.set(self.many[1]);
        }
    }
}

/// Two waits, a counted loop and an output held between them.
#[derive(Trace, Default)]
pub struct Waits {
    pub n: Reg<B>,
}
#[lower]
impl Unit for Waits {
    async fn run(&mut self, d: In<B>, q: Out<B>) {
        loop {
            DefaultClock::rising().await;
            q.set(d.get());
            for _ in 0..3u32 {
                DefaultClock::rising().await;
                self.n.set(self.n + U::<8>::from(1u8));
            }
        }
    }
}

/// Passes a word on, by channels that are called as a word which both
/// languages reserve, and as another channel's net.
#[derive(Trace, Default)]
pub struct Passes {}
#[lower]
impl Unit for Passes {
    async fn run(
        &mut self,
        (next, a): (Rx<B>, Rx<B>),
        (a_data, out): (Tx<B>, Tx<B>),
    ) {
        loop {
            DefaultClock::rising().await;
            let go = next.valid() & a_data.ready();
            let word = next.recv_if(go).unwrap_or_default();
            if go.to_bool() {
                a_data.send(word);
            }
            let on = a.valid() & out.ready();
            let other = a.recv_if(on).unwrap_or_default();
            if on.to_bool() {
                out.send(other);
            }
        }
    }
}

/// Children joined by a channel, by a wire, and to the unit's own ports.
#[derive(Trace, Default)]
pub struct Pair {
    pub passes: Passes,
    pub all: All,
    pub waits: Waits,
}
#[lower]
impl Unit for Pair {
    async fn run(
        &mut self,
        (next, a, d, at): (Rx<B>, Rx<B>, In<B>, In<U<2>>),
        (tx, out, q): (Tx<B>, Tx<B>, Out<B>),
    ) {
        let (mid_o, mid_i) = signal::<B, DefaultClock>();
        let (words_tx, words_rx) = chan::<B, DefaultClock>();
        join2(
            self.passes.run((next, a), (words_tx, out)),
            join2(
                self.all.run((words_rx, d, at), (tx, mid_o)),
                self.waits.run(mid_i, q),
            ),
        )
        .await;
    }
}

#[test]
fn what_a_unit_declares_is_known() {
    for v in [
        All::lowered("all").verilog(),
        Waits::lowered("waits").verilog(),
        Passes::lowered("passes").verilog(),
        Pair::lowered("pair").verilog(),
    ] {
        assert!(v.contains("endmodule"), "{v}");
    }
}

/// By hand, since the macro finds what a child is joined to by itself.
#[test]
#[should_panic(expected = "is joined to `elsewhere`")]
fn a_child_joined_to_nothing_is_refused() {
    let mut l = Pair::lowered("pair");
    l.instances[0].conns[0].1 = "elsewhere".into();
    let _ = l.checked();
}

/// In a condition, a memory's address, a wire and a target as well.
#[test]
fn a_name_is_refused_wherever_it_stands() {
    let ghost = || Expr::name("ghost");
    let kept = || Target::Name("kept".into());
    let bodies = [
        Stmt::Drive(kept(), ghost()),
        Stmt::Drive(Target::Name("ghost".into()), Expr::name("kept")),
        Stmt::Drive(Target::Word("words".into(), ghost()), Expr::name("kept")),
        Stmt::Drive(Target::Word("ghost".into(), Expr::Num(1)), Expr::Num(1)),
        Stmt::Drive(
            kept(),
            Expr::Index(Box::new(Expr::name("words")), Box::new(ghost())),
        ),
        Stmt::If(vec![(ghost(), vec![])], vec![]),
        Stmt::When(ghost(), vec![], vec![(kept(), Expr::Num(1))]),
        Stmt::Guard(ghost()),
    ];
    for (k, st) in bodies.into_iter().enumerate() {
        let mut l = All::lowered("all");
        l.procs[0].body.push(st);
        refused(l, &format!("form {k}"));
    }
    let mut l = All::lowered("all");
    l.wires.push(("w".into(), ghost()));
    refused(l, "a wire");
}

fn refused(l: Lowered, what: &str) {
    let run = std::panic::AssertUnwindSafe(|| l.checked());
    let why = std::panic::catch_unwind(run).err();
    let why = why.unwrap_or_else(|| panic!("{what} passes"));
    let why = why.downcast_ref::<String>().expect("a message");
    assert!(why.contains("the name `ghost`"), "{what}: {why}");
}
