// SPDX-License-Identifier: Apache-2.0
//! A wire has one driver, so what would give it two is refused when the unit
//! is lowered: two processes that set one output or one register (issue
//! 2186), or that write one memory (issue 2198), and a channel sent on or
//! received from twice in a turn (issue 2183). What gives each of them one
//! driver lowers as before, and is evaluated beside the Rust run.
use std::collections::HashMap;
use txhdl::comp::trace::stop;
use txhdl::comp::{
    chan, join2, signal, until, Clock, DefaultClock, In, Mem, Mems, Out, Reg,
    Regs, Running, Rx, Tx, Unit, Wire,
};
use txhdl::netlist::{Expr, Lowered, Stmt, Target};
use txhdl::types::{Bit, U};
use txhdl::{case, lower, with, Trace};

/// Holds the Verilog to one place that drives `target`.
fn one_driver(v: &str, target: &str) {
    let of = |l: &&str| l.trim_start().starts_with(target);
    assert_eq!(v.lines().filter(of).count(), 1, "`{target}` once in\n{v}");
}

/// A netlist, with the value and the width of each input and register.
struct Net {
    l: Lowered,
    now: HashMap<String, (u128, usize)>,
}

impl Net {
    fn new(l: Lowered) -> Net {
        let zero =
            |(f, _, w, _): &(&str, _, usize, _)| (f.to_string(), (0, *w));
        let now = l.fields.iter().map(zero).collect();
        Net { l, now }
    }
    fn eval(&self, e: &Expr) -> (u128, usize) {
        match e {
            Expr::Name(n) => match self.now.get(n) {
                Some(v) => *v,
                None => {
                    let wire = self.l.wires.iter().find(|(w, _)| w == n);
                    let (_, e) = wire.unwrap_or_else(|| panic!("no `{n}`"));
                    self.eval(e)
                }
            },
            Expr::Num(k) => (*k, 0),
            Expr::Bits(w, b) => (u128::from_str_radix(b, 2).unwrap(), *w),
            // A word of a memory, zero until it is written.
            Expr::Index(m, a) => {
                let Expr::Name(m) = &**m else {
                    panic!("a bit of a value is not read here");
                };
                let word = format!("{m}[{}]", self.eval(a).0);
                let of = self.now[m.as_str()].1;
                self.now.get(&word).copied().unwrap_or((0, of))
            }
            Expr::Bin(op, a, b) => {
                let ((a, wa), (b, wb)) = (self.eval(a), self.eval(b));
                let w = wa.max(wb);
                match *op {
                    "+" => ((a + b) & ((1 << w) - 1), w),
                    "&" => (a & b, w),
                    "|" => (a | b, w),
                    "&&" => (u128::from(a != 0 && b != 0), 1),
                    op => panic!("`{op}` is not read here"),
                }
            }
            e => panic!("{e:?} is not read here"),
        }
    }
    fn run(&self, body: &[Stmt], next: &mut HashMap<String, u128>) {
        for st in body {
            match st {
                Stmt::Drive(Target::Name(n), e) => {
                    next.insert(n.clone(), self.eval(e).0);
                }
                Stmt::Drive(Target::Word(m, a), e) => {
                    let word = format!("{m}[{}]", self.eval(a).0);
                    next.insert(word, self.eval(e).0);
                }
                Stmt::If(arms, els) => {
                    let arm = arms.iter().find(|(c, _)| self.eval(c).0 != 0);
                    self.run(arm.map_or(els, |(_, b)| b), next);
                }
                _ => panic!("a statement that is not read here"),
            }
        }
    }
    /// One edge with these inputs: what each net is driven to, which a
    /// register keeps.
    fn edge(
        &mut self,
        inputs: &[(&str, u128, usize)],
    ) -> HashMap<String, u128> {
        for (n, v, w) in inputs {
            self.now.insert(n.to_string(), (*v, *w));
        }
        let mut next = HashMap::new();
        for p in &self.l.procs {
            self.run(&p.body, &mut next);
        }
        for (f, _, _, _) in &self.l.fields {
            if let Some(v) = next.get(*f) {
                self.now.get_mut(*f).unwrap().0 = *v;
            }
        }
        for (word, v) in next.iter().filter(|(n, _)| n.ends_with(']')) {
            let m = word.split('[').next().unwrap();
            self.now.insert(word.clone(), (*v, self.now[m].1));
        }
        next
    }
}

/// Pseudorandom bits, the same in each run.
fn random(x: &mut u32) -> u32 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    *x >> 8
}

/// Two processes on one output.
#[derive(Trace, Default)]
pub struct Contended {}

#[lower]
impl Unit for Contended {
    async fn run(&mut self, (d, e): (In<U<8>>, In<U<8>>), q: Out<U<8>>) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    q.set(d.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    q.set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "`q` of `contended` is driven by two processes")]
fn two_processes_on_one_output_are_refused() {
    let _ = Contended::lowered("contended");
}

/// Two processes on one register, each under a condition.
#[derive(Trace, Default)]
pub struct Counted {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Counted {
    async fn run(&mut self, (up, clear): (In<Bit>, In<Bit>), q: Out<U<8>>) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { up.get() ? n: self.n + 1 });
                    q.set(self.n.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    if clear.get().to_bool() {
                        self.n.set(U::from(0u8));
                    }
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "register `n` of `counted` is set by two processes")]
fn two_processes_on_one_register_are_refused() {
    let _ = Counted::lowered("counted");
}

/// Two processes, each on an output and a register of its own, though the
/// second reads the first's register. The first sets its register twice and
/// the second its output, and the last value is the one that counts (issue
/// 2180).
#[derive(Trace, Default)]
pub struct Apart {
    pub m: Reg<U<8>>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Apart {
    async fn run(
        &mut self,
        (d, e): (In<U<8>>, In<U<8>>),
        (p, q): (Out<U<8>>, Out<U<8>>),
    ) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    self.m.set(e.get());
                    self.m.set(d.get() + 1);
                    p.set(self.m.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    self.n.set(self.m.get());
                    q.set(self.n.get());
                    q.set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
fn what_one_process_drives_is_taken() {
    let v = Apart::lowered("apart").verilog();
    one_driver(&v, "assign p = m;");
    one_driver(&v, "assign p ");
    one_driver(&v, "assign q = e;");
    one_driver(&v, "assign q ");
    one_driver(&v, "n <= m;");
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (e_out, e_in) = signal::<U<8>, DefaultClock>();
    let (p_out, p) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut unit = Apart::default();
    let (m, n) = (unit.m, unit.n);
    let mut sim = Running::new(unit.run((d_in, e_in), (p_out, q_out)));
    let mut net = Net::new(Apart::lowered("apart"));
    let mut x = 1;
    for edge in 0..256 {
        let (d, e) = (random(&mut x) & 255, random(&mut x) & 255);
        d_out.set(U::from(d));
        e_out.set(U::from(e));
        sim.cycle();
        let next = net.edge(&[("d", d.into(), 8), ("e", e.into(), 8)]);
        let got = [m.get(), n.get(), p.get(), q.get()].map(|v| v.raw());
        assert_eq!(["m", "n", "p", "q"].map(|k| next[k]), got, "edge {edge}");
    }
    stop();
}

/// Two processes on the elements of one array of outputs, by a loop's
/// variable: each element is a wire of its own name.
#[derive(Trace, Default)]
pub struct Crossed {}

#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for Crossed {
    async fn run(
        &mut self,
        (d, e): (In<U<8>>, In<U<8>>),
        outs: [Out<U<8>>; 2],
    ) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    for i in 0..2 {
                        outs[i].set(d.get());
                    }
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    outs[1].set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "`outs_1` of `crossed` is driven by two processes")]
fn two_processes_on_one_element_are_refused() {
    let _ = Crossed::lowered("crossed");
}

/// Two processes on two elements of one array.
#[derive(Trace, Default)]
pub struct Lanes {}

#[lower]
impl Unit for Lanes {
    async fn run(
        &mut self,
        (d, e): (In<U<8>>, In<U<8>>),
        outs: [Out<U<8>>; 2],
    ) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    outs[0].set(d.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    outs[1].set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
fn two_processes_on_two_elements_are_taken() {
    let v = Lanes::lowered("lanes").verilog();
    one_driver(&v, "assign outs_0 = d;");
    one_driver(&v, "assign outs_0 ");
    one_driver(&v, "assign outs_1 = e;");
    one_driver(&v, "assign outs_1 ");
}

/// Two processes on the registers of one array: an element each, and one
/// that both set, the first by a loop's variable.
#[derive(Trace, Default)]
pub struct Rows {
    pub r: Regs<U<8>, 2>,
}

#[lower]
impl Unit for Rows {
    async fn run(&mut self, (d, e): (In<U<8>>, In<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    self.r[0].set(d.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    self.r[1].set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
fn two_processes_on_two_registers_of_an_array_are_taken() {
    let v = Rows::lowered("rows").verilog();
    one_driver(&v, "r_0 <= d;");
    one_driver(&v, "r_1 <= e;");
}

#[derive(Trace, Default)]
pub struct Overlaid {
    pub r: Regs<U<8>, 2>,
}

#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for Overlaid {
    async fn run(&mut self, (d, e): (In<U<8>>, In<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    for i in 0..2 {
                        self.r[i].set(d.get());
                    }
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    self.r[1].set(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "register `r_1` of `overlaid` is set by two")]
fn two_processes_on_one_register_of_an_array_are_refused() {
    let _ = Overlaid::lowered("overlaid");
}

/// A `Wire` set twice in a turn, and read between.
#[derive(Trace, Default)]
pub struct Wired {
    pub w: Wire<U<8>>,
    pub r: Reg<U<8>>,
}

#[lower]
impl Unit for Wired {
    async fn run(&mut self, (d, e): (In<U<8>>, In<U<8>>), _o: ()) {
        loop {
            DefaultClock::rising().await;
            self.w.set(d.get());
            self.r.set(self.w.get());
            self.w.set(e.get());
        }
    }
}

#[test]
#[should_panic(expected = "the wire `w` of `wired` is set twice in a turn")]
fn a_wire_set_twice_in_a_turn_is_refused() {
    let _ = Wired::lowered("wired");
}

/// One channel received from twice in a turn.
#[derive(Trace, Default)]
pub struct Takes {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Takes {
    async fn run(&mut self, (a, b, rx): (In<Bit>, In<Bit>, Rx<U<8>>), _o: ()) {
        loop {
            DefaultClock::rising().await;
            let _ = rx.recv_if(a.get());
            let _ = rx.recv_if(b.get());
            self.n.set(self.n + 1);
        }
    }
}

#[test]
#[should_panic(expected = "`rx_ready` of `takes` is driven twice in a turn")]
fn two_receives_in_a_turn_are_refused() {
    let _ = Takes::lowered("takes");
}

/// One channel received from once, with the conditions joined, which is what
/// the message says to write.
#[derive(Trace, Default)]
pub struct Joined {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Joined {
    async fn run(&mut self, (a, b, rx): (In<Bit>, In<Bit>, Rx<U<8>>), _o: ()) {
        loop {
            DefaultClock::rising().await;
            let got = rx.recv_if(a.get() | b.get());
            if got.is_some() {
                self.n.set(self.n + 1);
            }
        }
    }
}

#[test]
fn one_receive_with_the_conditions_joined_is_taken() {
    let v = Joined::lowered("joined").verilog();
    one_driver(&v, "assign rx_ready ");
    let (a_out, a_in) = signal::<Bit, DefaultClock>();
    let (b_out, b_in) = signal::<Bit, DefaultClock>();
    let (tx, rx) = chan::<U<8>, DefaultClock>();
    let mut unit = Joined::default();
    let n = unit.n;
    let mut sim = Running::new(unit.run((a_in, b_in, rx), ()));
    let mut net = Net::new(Joined::lowered("joined"));
    let mut x = 1;
    // How many are in the channel at the edge. One sent below is made after
    // the edge, so it is there at the edge after the next.
    let (mut inside, mut sent) = (0u32, 0);
    let mut taken = 0;
    for edge in 0..1024 {
        let (a, b) = (random(&mut x) & 1, random(&mut x) & 1);
        a_out.set(Bit::from(a == 1));
        b_out.set(Bit::from(b == 1));
        sim.cycle();
        let valid = u128::from(inside > 0);
        let next = net.edge(&[
            ("a", a.into(), 1),
            ("b", b.into(), 1),
            ("rx_valid", valid, 1),
            ("rx_data", 0, 8),
        ]);
        let takes = next["rx_ready"] != 0 && inside > 0;
        assert_eq!(takes, inside > 0 && a + b > 0, "edge {edge}");
        assert_eq!(net.now["n"].0, n.get().raw(), "`n` at edge {edge}");
        taken += u32::from(takes);
        inside = inside + sent - u32::from(takes);
        sent = 0;
        if random(&mut x) & 1 == 0 && tx.ready().to_bool() {
            tx.send(U::from(7u8));
            sent = 1;
        }
    }
    stop();
    assert!(taken > 100, "{taken} are taken");
}

/// One channel sent on twice in a turn, which the Rust run stops at too.
#[derive(Trace, Default)]
pub struct Sends {
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Sends {
    async fn run(&mut self, d: In<U<8>>, tx: Tx<U<8>>) {
        loop {
            until(DefaultClock::rising, || tx.ready().to_bool()).await;
            tx.send(d.get());
            tx.send(self.n.get());
            self.n.set(self.n + 1);
        }
    }
}

#[test]
#[should_panic(expected = "of `sends` is driven twice in a turn")]
fn two_sends_in_a_turn_are_refused() {
    let _ = Sends::lowered("sends");
}

/// One channel received from in two processes.
#[derive(Trace, Default)]
pub struct Halves {
    pub m: Reg<U<8>>,
    pub n: Reg<U<8>>,
}

#[lower]
impl Unit for Halves {
    async fn run(&mut self, (a, b, rx): (In<Bit>, In<Bit>, Rx<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    let _ = rx.recv_if(a.get());
                    self.m.set(self.m + 1);
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    let _ = rx.recv_if(b.get());
                    self.n.set(self.n + 1);
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "`rx_ready` of `halves` is driven by two processes")]
fn one_channel_in_two_processes_is_refused() {
    let _ = Halves::lowered("halves");
}

/// Two processes that send on one channel.
#[derive(Trace, Default)]
pub struct Senders {}

#[lower]
impl Unit for Senders {
    async fn run(&mut self, (d, e): (In<U<8>>, In<U<8>>), tx: Tx<U<8>>) {
        join2(
            async {
                loop {
                    until(DefaultClock::rising, || tx.ready().to_bool()).await;
                    tx.send(d.get());
                }
            },
            async {
                loop {
                    until(DefaultClock::rising, || tx.ready().to_bool()).await;
                    tx.send(e.get());
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "of `senders` is driven by two processes")]
fn two_processes_that_send_on_one_channel_are_refused() {
    let _ = Senders::lowered("senders");
}

/// One process takes from a channel and another sends on a second one.
#[derive(Trace, Default)]
pub struct Relay {
    pub r: Reg<U<8>>,
}

#[lower]
impl Unit for Relay {
    async fn run(&mut self, rx: Rx<U<8>>, tx: Tx<U<8>>) {
        join2(
            async {
                loop {
                    let v = rx.wait().await;
                    self.r.set(v);
                }
            },
            async {
                loop {
                    until(DefaultClock::rising, || tx.ready().to_bool()).await;
                    tx.send(self.r.get());
                }
            },
        )
        .await;
    }
}

#[test]
fn two_processes_on_two_channels_are_taken() {
    let v = Relay::lowered("relay").verilog();
    one_driver(&v, "assign rx_ready ");
    one_driver(&v, "assign tx_valid ");
    one_driver(&v, "assign tx_data ");
}

/// Two processes that write one memory, the second under a condition.
#[derive(Trace, Default)]
pub struct Shared {
    pub m: Mem<U<8>, 4>,
    pub r: Reg<U<8>>,
}

#[lower]
impl Unit for Shared {
    async fn run(
        &mut self,
        (a, d, c): (In<U<2>>, In<U<8>>, In<Bit>),
        q: Out<U<8>>,
    ) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m.at(a.get()): d.get() });
                    q.set(self.r.get());
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    self.r.set(self.m.read(a.get()));
                    if c.get().to_bool() {
                        self.m.at(U::<2>::from(0u8)).set(self.r.get());
                    }
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "memory `m` of `shared` is written by two processes")]
fn two_processes_that_write_one_memory_are_refused() {
    let _ = Shared::lowered("shared");
}

/// Two processes, each with a memory of its own to write, which the other
/// reads.
#[derive(Trace, Default)]
pub struct Crossing {
    pub m: Mem<U<8>, 4>,
    pub n: Mem<U<8>, 4>,
}

#[lower]
impl Unit for Crossing {
    async fn run(
        &mut self,
        (a, d): (In<U<2>>, In<U<8>>),
        (p, q): (Out<U<8>>, Out<U<8>>),
    ) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m.at(a.get()): d.get() });
                    p.set(self.n.read(a.get()));
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { n.at(a.get()): self.m.read(a.get()) });
                    q.set(self.m.read(a.get()));
                }
            },
        )
        .await;
    }
}

#[test]
fn a_memory_with_one_writer_is_read_by_any_process() {
    let l = Crossing::lowered("crossing");
    let v = l.verilog();
    one_driver(&v, "m[a] <=");
    one_driver(&v, "n[a] <=");
    let h = l.vhdl();
    for m in ["m(", "n("] {
        let of = |l: &&str| l.trim_start().starts_with(m) && l.contains(" <= ");
        assert_eq!(h.lines().filter(of).count(), 1, "`{m}` once in\n{h}");
    }
    let (a_out, a_in) = signal::<U<2>, DefaultClock>();
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (p_out, p) = signal::<U<8>, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut unit = Crossing::default();
    let mut sim = Running::new(unit.run((a_in, d_in), (p_out, q_out)));
    let mut net = Net::new(l);
    let mut x = 1;
    for edge in 0..256 {
        let (a, d) = (random(&mut x) & 3, random(&mut x) & 255);
        a_out.set(U::from(a));
        d_out.set(U::from(d));
        sim.cycle();
        let next = net.edge(&[("a", a.into(), 2), ("d", d.into(), 8)]);
        let got = [p.get().raw(), q.get().raw()];
        assert_eq!([next["p"], next["q"]], got, "edge {edge}");
    }
    stop();
}

/// One process that writes one memory in both arms of an `if`, which is what
/// the refusal says to write.
#[derive(Trace, Default)]
pub struct Either {
    pub m: Mem<U<8>, 4>,
}

#[lower]
impl Unit for Either {
    async fn run(
        &mut self,
        (a, b, d, c): (In<U<2>>, In<U<2>>, In<U<8>>, In<Bit>),
        q: Out<U<8>>,
    ) {
        loop {
            DefaultClock::rising().await;
            if c.get().to_bool() {
                self.m.at(a.get()).set(d.get());
            } else {
                self.m.at(b.get()).set(d.get() + 1);
            }
            q.set(self.m.read(a.get()));
        }
    }
}

#[test]
fn one_process_writes_a_memory_in_two_arms() {
    let (a_out, a_in) = signal::<U<2>, DefaultClock>();
    let (b_out, b_in) = signal::<U<2>, DefaultClock>();
    let (d_out, d_in) = signal::<U<8>, DefaultClock>();
    let (c_out, c_in) = signal::<Bit, DefaultClock>();
    let (q_out, q) = signal::<U<8>, DefaultClock>();
    let mut unit = Either::default();
    let mut sim = Running::new(unit.run((a_in, b_in, d_in, c_in), q_out));
    let mut net = Net::new(Either::lowered("either"));
    let mut x = 1;
    for edge in 0..256 {
        let (a, b) = (random(&mut x) & 3, random(&mut x) & 3);
        let (d, c) = (random(&mut x) & 255, random(&mut x) & 1);
        a_out.set(U::from(a));
        b_out.set(U::from(b));
        d_out.set(U::from(d));
        c_out.set(Bit::from(c == 1));
        sim.cycle();
        let next = net.edge(&[
            ("a", a.into(), 2),
            ("b", b.into(), 2),
            ("d", d.into(), 8),
            ("c", c.into(), 1),
        ]);
        assert_eq!(next["q"], q.get().raw(), "edge {edge}");
    }
    stop();
}

/// The second writer is in an `else`.
#[derive(Trace, Default)]
pub struct Else {
    pub m: Mem<U<8>, 4>,
    pub r: Reg<U<8>>,
}

#[lower]
impl Unit for Else {
    async fn run(&mut self, (a, d, c): (In<U<2>>, In<U<8>>, In<Bit>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m.at(a.get()): d.get() });
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    if c.get().to_bool() {
                        self.r.set(d.get());
                    } else {
                        self.m.at(a.get()).set(self.r.get());
                    }
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "memory `m` of `other` is written by two processes")]
fn a_second_writer_in_an_else_is_refused() {
    let _ = Else::lowered("other");
}

/// The second writer is in a `case!`.
#[derive(Trace, Default)]
pub struct Cased {
    pub m: Mem<U<8>, 4>,
}

#[lower]
impl Unit for Cased {
    async fn run(&mut self, (a, d): (In<U<2>>, In<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m.at(a.get()): d.get() });
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    let s = d.get().raw();
                    case!(s => {
                        3 => { self.m.at(a.get()) <= d.get() },
                        _ => { },
                    });
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "memory `m` of `cased` is written by two processes")]
fn a_second_writer_in_a_case_is_refused() {
    let _ = Cased::lowered("cased");
}

/// Two processes on two memories of an array.
#[derive(Trace, Default)]
pub struct Banks {
    pub m: Mems<U<8>, 4, 2>,
}

#[lower]
impl Unit for Banks {
    async fn run(&mut self, (a, d): (In<U<2>>, In<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m[0].at(a.get()): d.get() });
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m[1].at(a.get()): d.get() });
                }
            },
        )
        .await;
    }
}

#[test]
fn two_processes_on_two_memories_of_an_array_are_taken() {
    let v = Banks::lowered("banks").verilog();
    one_driver(&v, "m_0[a] <=");
    one_driver(&v, "m_1[a] <=");
}

/// Two processes on one memory of an array, one by a loop's variable.
#[derive(Trace, Default)]
pub struct Overlap {
    pub m: Mems<U<8>, 4, 2>,
}

#[allow(clippy::needless_range_loop)]
#[lower]
impl Unit for Overlap {
    async fn run(&mut self, (a, d): (In<U<2>>, In<U<8>>), _o: ()) {
        join2(
            async {
                loop {
                    DefaultClock::rising().await;
                    for i in 0..2 {
                        with!(self <= { m[i].at(a.get()): d.get() });
                    }
                }
            },
            async {
                loop {
                    DefaultClock::rising().await;
                    with!(self <= { m[1].at(a.get()): d.get() });
                }
            },
        )
        .await;
    }
}

#[test]
#[should_panic(expected = "memory `m_1` of `overlap` is written by two")]
fn two_processes_on_one_memory_of_an_array_are_refused() {
    let _ = Overlap::lowered("overlap");
}
