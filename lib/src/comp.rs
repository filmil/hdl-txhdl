// SPDX-License-Identifier: Apache-2.0
//! Components: units, wires, interfaces, clocks and configurations.
//!
//! One idea runs through the wiring half. Direction is not a property of
//! a wire, because the same wire is driven at one end and read at the
//! other. A signal is therefore created as a pair of ends, the way
//! `std::sync::mpsc` yields a sender and a receiver, and a unit never
//! holds a wire, only an end. Hardware inverts mpsc's cardinality: the
//! driver is unique and readers fan out, so [`In`] is `Clone` and
//! [`Out`] is not. One driver per wire is then a move, not a rule.

use crate::types::{Bit, Transaction};
use std::cell::Cell;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

// ---------------------------------------------------------------------
// Clocks

/// A clock domain, as a type. Which clock, and how it stands to the
/// other clocks of the design: a period and a phase, in a unit common
/// to all of them. The frequency in hertz is a physical fact and
/// belongs to the configuration; the ratio and the offset between two
/// clocks are what a design depends on, and they are here.
///
/// A clock with period 3 and phase 1 has edges at 1, 4, 7, ...; the
/// default is period 2 and phase 0, two ticks a cycle so that the
/// falling edge has a tick of its own, and a single-clock design never
/// mentions either. This is what SDC's `create_clock -period -waveform`
/// states, in the same terms.
pub trait Clock: 'static {
    /// What this clock is called in a netlist and in a waveform.
    const NAME: &'static str;
    /// Ticks between rising edges. Two per cycle for the default clock,
    /// so that its falling edge is a tick of its own.
    const PERIOD: u64 = 2;
    /// The tick of the first rising edge.
    const PHASE: u64 = 0;
    /// The next rising edge of this clock: the wait a process makes
    /// once per iteration. State is read after it, plainly.
    fn rising() -> Tick
    where
        Self: Sized,
    {
        rising::<Self>()
    }
    /// The next falling edge, half a period after a rising one.
    fn falling() -> Tick
    where
        Self: Sized,
    {
        falling::<Self>()
    }
    /// Whether this clock has a rising edge at tick `t`.
    fn rising_at(t: u64) -> bool {
        t >= Self::PHASE && (t - Self::PHASE).is_multiple_of(Self::PERIOD)
    }
    /// Whether this clock has a falling edge at tick `t`.
    fn falling_at(t: u64) -> bool {
        let f = Self::PHASE + Self::PERIOD / 2;
        t >= f && (t - f).is_multiple_of(Self::PERIOD)
    }
    /// Whether this clock is high at tick `t`: from a rising edge up to
    /// the falling one.
    fn high_at(t: u64) -> bool {
        t >= Self::PHASE && (t - Self::PHASE) % Self::PERIOD < Self::PERIOD / 2
    }
}

/// Which edge of a clock a wait is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    /// The edge on which a design's registers ordinarily latch.
    Rising,
    /// The other one, for the half of a design that wants it.
    Falling,
}

/// The one clock a single-clock design has. Named, because it is a
/// clock and not an absence of one: `In<u32>` is a complete type, and it
/// does not unify with any other domain.
pub struct DefaultClock;
impl Clock for DefaultClock {
    const NAME: &'static str = "clk";
}

/// The name the netlist gives the reset, on every module that has
/// anything clocked and on the net that joins a parent to its
/// children. A unit that reads the reset takes a port of this name
/// itself, and then the netlist uses that one rather than adding a
/// second.
pub const RESET_NAME: &str = "rst";

/// Whether the reset is asserted.
///
/// The reset is not a port, for the same reason the clock is not: it
/// reaches every unit, and a design that had to thread it by hand
/// would say nothing by doing so. A unit that only holds registers
/// needs to know nothing about it, because the registers go back to
/// what they held before the first edge on their own. A unit that
/// wants to *do* something under reset -- a core that must fetch from
/// the reset vector rather than merely forget where it was -- takes
/// an `In<Bit>` called `rst` and reads it, and the netlist joins that
/// port to the same net.
pub fn reset() -> bool {
    clock::RESET.with(|r| r.get())
}

/// Say that a unit answers the reset in its own body: it declares
/// `rst: In<Bit>` and reads it. `#[lower]` calls this at the top of
/// such a unit's `run`, so nobody writes it by hand.
///
/// The netlist gives such a unit no clearing branch, since what it
/// does under reset is in its body (issue 633), and so the run's reset
/// leaves its registers to the body too, rather than putting them back
/// on top of what the body drives (issue 878). Its memories are the
/// same: the netlist does not gate their writes on the reset, so the
/// run keeps a write the body makes under reset rather than dropping
/// it (issue 966). Only the unit's own registers and memories: a child
/// that declares no `rst` keeps the reset, as its module does in the
/// netlist.
pub fn answers_reset(unit: &impl trace::Traceable) {
    let own: Vec<usize> = trace::collect("u", unit)
        .into_iter()
        .filter(|p| p.kind == trace::Kind::Reg)
        .filter(|p| p.path.matches('.').count() == 1)
        .map(|p| p.cell)
        .collect();
    let mems: Vec<usize> = trace::memories("u", unit)
        .into_iter()
        .filter(|(path, _)| path.matches('.').count() == 1)
        .map(|(_, cell)| cell)
        .collect();
    clock::OWN_RESET
        .with(|o| o.borrow_mut().extend(own.into_iter().chain(mems)));
}

/// Assert or release the reset, for a testbench.
///
/// It takes effect at the next edge, as the netlist's `if (rst)`
/// inside the clocked block does, so asserting it between edges does
/// not change a register until the design's next tick.
pub fn set_reset(on: bool) {
    clock::RESET.with(|r| r.set(on))
}

// ---------------------------------------------------------------------
// Wires and their ends

/// A wire's value. A wire made by `signal()` holds its own; the end of
/// a field split from a port group's end (issue 1647) holds none and
/// reads and drives that field of the whole through its link, at once,
/// so a field's end is the whole's wire seen through a field.
struct Cellf<T: Copy> {
    v: Cell<T>,
    link: Option<FieldLink<T>>,
}

/// How the end of a split field reads and drives its field of the whole.
struct FieldLink<T> {
    get: Box<dyn Fn() -> T>,
    set: Box<dyn Fn(T)>,
}

impl<T: Copy> Cellf<T> {
    fn new(v: T) -> Self {
        Cellf {
            v: Cell::new(v),
            link: None,
        }
    }
    fn linked(get: impl Fn() -> T + 'static, set: impl Fn(T) + 'static) -> Self
    where
        T: Default,
    {
        Cellf {
            v: Cell::new(T::default()),
            link: Some(FieldLink {
                get: Box::new(get),
                set: Box::new(set),
            }),
        }
    }
    fn get(&self) -> T {
        match &self.link {
            Some(l) => (l.get)(),
            None => self.v.get(),
        }
    }
    fn set(&self, v: T) {
        match &self.link {
            Some(l) => (l.set)(v),
            None => self.v.set(v),
        }
    }
}

/// The markers the runtime's types give their parameters by, declared
/// once so every type reuses them (#1914): `Data<T>`, the value a
/// wire or a channel carries, and `Domain<C>`, the clock domain it is
/// in. The roles have no bounds; each type states its own.
pub mod named {
    txhdl_macros::named_markers!(pub Data, pub Domain);
}
pub use named::{Data, Domain, IsData, IsDomain};

/// One wire, in a clock domain. Never held by a unit; split into ends.
///
/// Its two type parameters are given by name (#1899): `Signal<Data<T>>`
/// is a wire of `T` in the default clock domain, and
/// `Signal<Data<T>, Domain<C>>` one in `C`'s. `Data` and `Domain` are
/// the shared markers of [`named`] (#1914), so the two cannot be
/// swapped.
#[txhdl_macros::named_type_params(reuse(Data, Domain))]
pub struct Signal<Data: Copy + Default, Domain: Clock = DefaultClock>(
    Rc<Cellf<Data>>,
    PhantomData<Domain>,
);

/// A channel's state. An elastic buffer of two entries, so a sender
/// and a receiver that both run every cycle pass one transaction per
/// cycle with `valid` and `ready` registered on both sides and no
/// combinational path between the units; and the two wires of the
/// current step, the offer and the take, each stamped with the step
/// it belongs to, since a wire not driven this step is low. A send
/// and a receive commit at the end of the step, as a register drive
/// does, so what a process sees is the buffer as the edge left it,
/// whichever process ran first.
///
/// An unregistered channel (issue 1293) is the same buffer with one
/// bypass: while it is empty, the receiver sees the sender's offer of
/// this step, and a take of it takes it this step, so it never enters
/// the buffer. `ready` stays the buffer as the edge left it. Only
/// `valid` and `data` are combinational, so the receiver must run after
/// the sender in the step, and a receiver that looked first is caught
/// when the sender offers.
struct ChanCell<T: Copy> {
    head: Cell<Option<T>>,
    tail: Cell<Option<T>>,
    push: Cell<Option<T>>,
    pop: Cell<bool>,
    offered: Cell<T>,
    offer_at: Cell<u64>,
    take_at: Cell<u64>,
    /// Where an unregistered channel was made, for the message that
    /// names it; `None` for a registered one.
    unreg: Cell<Option<&'static std::panic::Location<'static>>>,
    /// The step at which the receiver of an unregistered channel found
    /// it empty with nothing offered yet.
    looked_at: Cell<u64>,
    /// The receiver took this step's offer through the bypass.
    through: Cell<bool>,
    /// The sender's port is marked `#[axi]`: its `put` offers from the
    /// first edge it waits at, not only once there is room (#1871).
    axi: Cell<bool>,
    /// The channel's clock, at whose rising edges a reset empties it.
    clk: clock::Clk,
}

impl<T: Copy + Default> ChanCell<T> {
    fn new(clk: clock::Clk) -> Self {
        ChanCell {
            head: Cell::new(None),
            tail: Cell::new(None),
            push: Cell::new(None),
            pop: Cell::new(false),
            offered: Cell::new(T::default()),
            offer_at: Cell::new(u64::MAX),
            take_at: Cell::new(u64::MAX),
            unreg: Cell::new(None),
            looked_at: Cell::new(u64::MAX),
            through: Cell::new(false),
            axi: Cell::new(false),
            clk,
        }
    }
    /// What the receiver sees at the head: the buffer's head, or, on an
    /// unregistered channel whose buffer is empty, this step's offer.
    /// An unregistered channel found empty before any offer remembers
    /// the step, so that an offer after it in the step is caught.
    fn front(&self) -> Option<T> {
        if let Some(v) = self.head.get() {
            return Some(v);
        }
        self.unreg.get()?;
        if self.offering() {
            return Some(self.offered.get());
        }
        self.looked_at.set(now());
        None
    }
    /// Empty: what a reset leaves, and what the netlist's channel is
    /// with both its valid bits clear. A send or a take in the step is
    /// dropped with it, as the netlist's `if (rst)` drops them.
    fn empty(&self) {
        self.head.set(None);
        self.tail.set(None);
        self.push.set(None);
        self.pop.set(false);
        self.through.set(false);
    }
    /// Whether the sender offered at this step: the `valid` wire.
    fn offering(&self) -> bool {
        self.offer_at.get() == now()
    }
    /// Whether the receiver took at this step: the `ready` wire.
    fn taking(&self) -> bool {
        self.take_at.get() == now()
    }
}

impl<T: Copy + Default> Commit for ChanCell<T> {
    fn apply(&self) {
        // A reset wins over the send and the take, as a register's
        // wins over its drive (issue 729).
        if reset() {
            self.empty();
            return;
        }
        if self.pop.take() {
            self.head.set(self.tail.take());
        }
        // An offer taken through the bypass was taken, so it does not
        // enter the buffer.
        if self.through.take() {
            self.push.set(None);
        }
        if let Some(v) = self.push.take() {
            if self.head.get().is_none() {
                self.head.set(Some(v));
            } else {
                self.tail.set(Some(v));
            }
        }
    }
}

/// One channel: a transaction plus the handshake the compiler supplies.
pub struct Chan<T: Transaction, C: Clock = DefaultClock>(
    Rc<ChanCell<T>>,
    PhantomData<C>,
);

/// The driving end of a wire. Not `Clone`.
pub struct Out<T: Copy, C: Clock = DefaultClock>(Rc<Cellf<T>>, PhantomData<C>);
/// The reading end of a wire. `Clone`, because fanout is free.
pub struct In<T: Copy, C: Clock = DefaultClock>(Rc<Cellf<T>>, PhantomData<C>);
/// The sending end of a channel. Not `Clone`.
pub struct Tx<T: Transaction, C: Clock = DefaultClock>(
    Rc<ChanCell<T>>,
    PhantomData<C>,
);
/// The receiving end of a channel. `Clone`.
pub struct Rx<T: Transaction, C: Clock = DefaultClock>(
    Rc<ChanCell<T>>,
    PhantomData<C>,
);

/// A pad: a pin driven from both sides, which is what a memory's data
/// lines are. A design does not drive one itself. It takes a pad among
/// its ports and passes it, untouched, to the foreign module that
/// does, so that the netlist has an `inout` running from the top level
/// to that module. The simulation carries nothing on it: the foreign
/// module's model in Rust stands in for the chip on the other side, and
/// a pad is only the wire a netlist needs. `Clone`, since it is a
/// name and not a driver.
pub struct Pad<T: Copy, C: Clock = DefaultClock>(PhantomData<(T, C)>);

impl<T: Copy, C: Clock> Clone for Pad<T, C> {
    fn clone(&self) -> Self {
        Pad(PhantomData)
    }
}

impl<T: Copy, C: Clock> Default for Pad<T, C> {
    fn default() -> Self {
        Pad(PhantomData)
    }
}

/// A pad, to pass to a unit that takes one.
pub fn pad<T: Copy, C: Clock>() -> Pad<T, C> {
    Pad::default()
}

impl<T: Copy, C: Clock> Clone for In<T, C> {
    fn clone(&self) -> Self {
        In(self.0.clone(), PhantomData)
    }
}
impl<T: Transaction, C: Clock> Clone for Rx<T, C> {
    fn clone(&self) -> Self {
        Rx(self.0.clone(), PhantomData)
    }
}

impl<T: Copy, C: Clock> Out<T, C> {
    /// Drive the wire. Combinational: what is driven this step is
    /// what the reading end sees this step.
    pub fn set(&self, v: impl Into<T>) {
        self.0.set(v.into())
    }
}
impl<T: Copy, C: Clock> In<T, C> {
    /// Read the wire as it stands. A wire carries no promise about
    /// which process ran first, so a design that needs one puts a
    /// register in the way. Between two units it is read on the edge it
    /// is set on: on the other one the netlist may be a value ahead, and
    /// the lowering refuses that (issue 2240).
    pub fn get(&self) -> T {
        self.0.get()
    }
}
/// A port group (issue 1647): a struct of plain values that a unit takes
/// or gives as one port, `In<S, C>` or `Out<S, C>`, all in the clock
/// domain `C`, which a netlist lowers one port per field under the
/// field's own name. `#[derive(Value)]` with `#[value(ports)]` writes it,
/// with a struct of each field's end for each side, so that a unit of
/// units can hand each child the field it wants.
pub trait Group: crate::types::Value + Default + 'static {
    /// One `In<F, C>` per field `F`, under the field's name.
    type Ins<C: Clock>;
    /// One `Out<F, C>` per field `F`, under the field's name.
    type Outs<C: Clock>;
    /// The reading end of each field of `whole`.
    fn split_in<C: Clock>(whole: In<Self, C>) -> Self::Ins<C>;
    /// The driving end of each field of `whole`.
    fn split_out<C: Clock>(whole: Out<Self, C>) -> Self::Outs<C>;
}

impl<S: Group, C: Clock> In<S, C> {
    /// The reading end of each field, to hand to the units that read
    /// them: each reads its field of this wire as it stands.
    pub fn split(self) -> S::Ins<C> {
        S::split_in(self)
    }
}

impl<S: Group, C: Clock> Out<S, C> {
    /// The driving end of each field, to hand to the units that drive
    /// them: each drives its field of this wire and leaves the others.
    pub fn split(self) -> S::Outs<C> {
        S::split_out(self)
    }
}

/// Which end of a bundle a unit holds, so that one struct of ports
/// serves both ends (issue 1650): a field `S::Drive<T>` is an `Out<T>`
/// on the [`Driver`]'s side and an `In<T>` on the [`Receiver`]'s, and
/// `S::Read<T>` the other way round; `S::Send<T>` and `S::Recv<T>` are
/// a channel's two ends the same way. Every end is on `DefaultClock`.
/// `#[derive(Ports)]` on a struct with a parameter bounded by `Side`,
/// beside any others, writes [`Link`] both ways, so `link::<B<Driver>>()`
/// or `link::<B<Receiver>>()` makes the two ends at once. Every field of
/// such a struct goes through its side: a field that is the same end on
/// both sides, a plain `Out<T>`, has no opposite to be joined to, and
/// the derived `Link` does not compile.
pub trait Side: 'static {
    /// A wire the driver drives: its `Out` on the [`Driver`]'s side,
    /// its `In` on the [`Receiver`]'s.
    type Drive<T: crate::types::Value + Default + 'static>: Mirror
        + crate::netlist::PortField;
    /// A wire the driver reads: its `In` on the driver's side, its
    /// `Out` on the receiver's.
    type Read<T: crate::types::Value + Default + 'static>: Mirror
        + crate::netlist::PortField;
    /// A channel the driver sends on: its `Tx` on the driver's side,
    /// its `Rx` on the receiver's.
    type Send<T: Transaction + crate::types::Value>: Mirror
        + crate::netlist::PortField;
    /// A channel the driver receives from: its `Rx` on the driver's
    /// side, its `Tx` on the receiver's.
    type Recv<T: Transaction + crate::types::Value>: Mirror
        + crate::netlist::PortField;
}

/// The side of a bundle that drives its `Drive` wires and sends on its
/// `Send` channels.
pub struct Driver;

/// The other side: it reads what the [`Driver`] drives, and drives
/// what it reads.
pub struct Receiver;

impl Side for Driver {
    type Drive<T: crate::types::Value + Default + 'static> = Out<T>;
    type Read<T: crate::types::Value + Default + 'static> = In<T>;
    type Send<T: Transaction + crate::types::Value> = Tx<T>;
    type Recv<T: Transaction + crate::types::Value> = Rx<T>;
}

impl Side for Receiver {
    type Drive<T: crate::types::Value + Default + 'static> = In<T>;
    type Read<T: crate::types::Value + Default + 'static> = Out<T>;
    type Send<T: Transaction + crate::types::Value> = Rx<T>;
    type Recv<T: Transaction + crate::types::Value> = Tx<T>;
}

/// An end of a wire or a channel, made together with the end opposite
/// it: an `Out` with its `In`, a `Tx` with its `Rx`, and the reverse.
/// The `Link` that `#[derive(Ports)]` writes for a struct generic over
/// its [`Side`] makes each field with `Mirror::pair`, so every field's
/// type must be `Mirror`, and its `Other` must be the same field on the
/// other side: each of a side's ends is so.
pub trait Mirror: Sized {
    /// The end opposite this one.
    type Other;
    /// This end and the one opposite it, joined.
    fn pair() -> (Self, Self::Other);
}

impl<T: Copy + Default, C: Clock> Mirror for Out<T, C> {
    type Other = In<T, C>;
    fn pair() -> (Self, In<T, C>) {
        signal()
    }
}

impl<T: Copy + Default, C: Clock> Mirror for In<T, C> {
    type Other = Out<T, C>;
    fn pair() -> (Self, Out<T, C>) {
        let (o, i) = signal();
        (i, o)
    }
}

impl<T: Transaction, C: Clock> Mirror for Tx<T, C> {
    type Other = Rx<T, C>;
    fn pair() -> (Self, Rx<T, C>) {
        chan()
    }
}

impl<T: Transaction, C: Clock> Mirror for Rx<T, C> {
    type Other = Tx<T, C>;
    fn pair() -> (Self, Tx<T, C>) {
        let (t, r) = chan();
        (r, t)
    }
}

/// An array of ends, each made with its opposite (issue 1695).
impl<P: Mirror, const N: usize> Mirror for [P; N] {
    type Other = [P::Other; N];
    fn pair() -> (Self, [P::Other; N]) {
        let (mine, theirs): (Vec<P>, Vec<P::Other>) =
            (0..N).map(|_| P::pair()).unzip();
        let (Ok(mine), Ok(theirs)) = (mine.try_into(), theirs.try_into())
        else {
            unreachable!("N pairs were made")
        };
        (mine, theirs)
    }
}

impl<S: Copy + 'static, C: Clock> In<S, C> {
    /// The end of one field of this wire, through `get`, which
    /// `#[derive(Value)]` writes for a port group.
    #[doc(hidden)]
    pub fn project<F: Copy + Default + 'static>(
        &self,
        get: fn(S) -> F,
    ) -> In<F, C> {
        let whole = self.0.clone();
        In(
            Rc::new(Cellf::linked(
                move || get(whole.get()),
                |_| unreachable!("the reading end of a field is never driven"),
            )),
            PhantomData,
        )
    }
}

impl<S: Copy + 'static, C: Clock> Out<S, C> {
    /// The driving end of one field of this wire, through `get` and
    /// `put`, which `#[derive(Value)]` writes for a port group: a drive
    /// replaces that field of the whole and leaves the others as they
    /// stand.
    #[doc(hidden)]
    pub fn project<F: Copy + Default + 'static>(
        &self,
        get: fn(S) -> F,
        put: fn(&mut S, F),
    ) -> Out<F, C> {
        let (r, w) = (self.0.clone(), self.0.clone());
        Out(
            Rc::new(Cellf::linked(
                move || get(r.get()),
                move |v| {
                    let mut s = w.get();
                    put(&mut s, v);
                    w.set(s)
                },
            )),
            PhantomData,
        )
    }
}

impl<T: Transaction, C: Clock> Tx<T, C> {
    /// Offer a transaction: `valid` high and `data` this step, into
    /// the channel at the end of it. The sender asks `ready` first;
    /// sending into a channel with no room is the bug the handshake
    /// exists to prevent.
    ///
    /// One step is one offer. A channel has a single `valid` and a
    /// single `data`, so a second send in the same step would replace
    /// the first and lose a transaction; `ready`, which is the buffer
    /// as the edge left it, cannot say so, and both sends pass the
    /// check above. It is refused here instead. Two processes that
    /// share one end therefore arbitrate, as they must in hardware.
    pub fn send(&self, v: impl Into<T>) {
        assert!(self.ready().to_bool(), "send on a channel with no room");
        self.offer(v.into());
        self.0.push.set(Some(self.0.offered.get()));
        commit(self.0.clone());
    }
    /// The wires of an offer, `valid` and `data`, for this step, and
    /// nothing put into the channel: what a send is before its room is
    /// known, and all an `#[axi]` port's `put` does at an edge with no
    /// room (#1871). The netlist's channel stores no offer made while
    /// its `ready` is low, so the receiver never sees it.
    fn offer(&self, v: T) {
        assert!(!self.0.offering(), "two sends on one channel in one step");
        if let Some(at) = self.0.unreg.get() {
            assert!(
                self.0.looked_at.get() != now(),
                "the unregistered channel made at {at} was looked at by its \
                 receiver before its sender ran in this step; put the \
                 sender first in the join that runs them (issue 1293)"
            );
        }
        self.0.offered.set(v);
        self.0.offer_at.set(now());
    }
    /// Mark this port as AXI's, as `#[axi(port)]` on a lowered unit's
    /// `run` does first thing: from now on its [`put`](Self::put)
    /// offers from the first edge it waits at, holding the value it
    /// read there until the transaction is taken, as AXI requires of a
    /// source, instead of waiting for room before it offers (#1871).
    pub fn axi(&self) {
        self.0.axi.set(true);
    }
    /// Whether the channel has room for an offer at this step: the
    /// backpressure, as the edge left it.
    pub fn ready(&self) -> Bit {
        Bit::from_bool(self.0.tail.get().is_none())
    }
    /// Offer a transaction until it is taken: the next edge of the
    /// channel's clock at which the channel has room, and the send in
    /// the step that edge begins, which puts it in at the end of that
    /// step. An event, like `C::rising()` and `until`, and the sender's
    /// side of [`Rx::wait`]: what follows it happens in that step, so a
    /// register set after it takes its value at the edge the
    /// transaction is taken (issue 755).
    ///
    /// The transaction is a closure, read at that edge as `until`
    /// reads its condition, and not an argument read where `put` is
    /// called: a walker that sets its address after one `put` calls
    /// the next in the same step, before the address has moved.
    /// A closure that only returns a value read or worked out from a
    /// register before the call, `let word = pick(self.idx.get());`
    /// then `put(|| word)`, is the same mistake, though it is a closure.
    /// Read the registers inside it: `put(|| pick(self.idx.get()))`
    /// (issue 2280).
    ///
    /// It is `until(C::rising, || tx.ready().to_bool()).await` and then
    /// `tx.send(v())`, in that order.
    ///
    /// On a port marked [`axi`](Self::axi) it offers at every edge it
    /// waits at, not only at the one with room, so its `valid` does not
    /// wait on `ready`, as AXI requires of a source (#1871). The closure
    /// is read once, at the first of those edges, and that value is
    /// offered until it is taken, since AXI also requires the data to
    /// hold while it waits; a reset clears it, and nothing is offered
    /// while the reset is high, as AXI requires too. What follows
    /// still happens in the step it is taken.
    pub async fn put<V: Into<T>>(&self, mut v: impl FnMut() -> V) {
        if self.0.axi.get() {
            // The value offered, read at the first edge of the wait and
            // again after a reset, which clears what the netlist holds.
            let mut held: Option<T> = None;
            loop {
                rising::<C>().await;
                // AXI keeps a source's valid low through a reset.
                if reset() {
                    held = None;
                    continue;
                }
                let x = *held.get_or_insert_with(|| v().into());
                if self.ready().to_bool() {
                    self.send(x);
                    return;
                }
                self.offer(x);
            }
        }
        loop {
            rising::<C>().await;
            if self.ready().to_bool() {
                self.send(v());
                return;
            }
        }
    }
}
impl<T: Transaction, C: Clock> Rx<T, C> {
    /// The transaction at the channel's head, if any, left in place:
    /// `valid` and `data` as the edge left them, or, on an
    /// unregistered channel that is empty, as the sender offers them
    /// this step.
    pub fn peek(&self) -> Option<T> {
        self.0.front()
    }
    /// Whether a transaction is offered at this step, taking nothing:
    /// `peek().is_some()` as a `Bit`, and the counterpart of the
    /// sender's [`Tx::ready`] (issue 2211).
    pub fn valid(&self) -> Bit {
        Bit::from_bool(self.0.front().is_some())
    }
    /// Wait for a transaction: the next edge of the channel's clock at
    /// which the channel holds one, and take it. An event, like
    /// `C::rising()` and `until`; state is read after it.
    pub async fn wait(&self) -> T {
        loop {
            rising::<C>().await;
            if let Some(v) = self.recv() {
                return v;
            }
        }
    }
    /// Take the transaction at the head, if any: `ready` high this
    /// step, the head gone at the end of it. One take per step.
    pub fn recv(&self) -> Option<T> {
        let buffered = self.0.head.get().is_some();
        let v = self.0.front()?;
        if self.0.pop.get() || self.0.through.get() {
            return None;
        }
        if buffered {
            self.0.pop.set(true);
        } else {
            self.0.through.set(true);
        }
        self.0.take_at.set(now());
        commit(self.0.clone());
        Some(v)
    }
    /// Take whatever is offered: whether a transaction was, and it,
    /// or the default when none. What a process that serves the
    /// channel every cycle asks, `peek().is_some()` and
    /// `recv().unwrap_or_default()` in one.
    pub fn take(&self) -> (bool, T) {
        match self.recv() {
            Some(v) => (true, v),
            None => (false, T::default()),
        }
    }
    /// The head's data, as the edge left it, or the default when there
    /// is none: what a process looks at before deciding to take.
    pub fn head(&self) -> T {
        self.0.front().unwrap_or_default()
    }
    /// Take the head only under a condition: `ready` is the condition,
    /// which is what a process that runs every cycle says when it can
    /// take a transaction only if it has somewhere to put it.
    pub fn recv_if(&self, c: impl Into<Bit>) -> Option<T> {
        if c.into().to_bool() {
            self.recv()
        } else {
            None
        }
    }
}

/// What every member of an interface can do. `split` consumes the member
/// and returns its two ends, so the `interface!` macro never has to know
/// whether a member is a wire or a channel.
pub trait Member {
    /// The end that drives: an `Out` for a wire, a `Tx` for a
    /// channel.
    type Driver;
    /// The end that reads: an `In`, or an `Rx`.
    type Reader;
    /// A member with nothing connected to it yet.
    fn new() -> Self;
    /// Take it apart into its two ends. It consumes the member, so
    /// neither end can be made twice.
    fn split(self) -> (Self::Driver, Self::Reader);
}

impl<T: Copy + Default, C: Clock> Member for Signal<Data<T>, Domain<C>> {
    type Driver = Out<T, C>;
    type Reader = In<T, C>;
    fn new() -> Self {
        Signal(Rc::new(Cellf::new(T::default())), PhantomData)
    }
    fn split(self) -> (Out<T, C>, In<T, C>) {
        (Out(self.0.clone(), PhantomData), In(self.0, PhantomData))
    }
}

impl<T: Transaction, C: Clock> Member for Chan<T, C> {
    type Driver = Tx<T, C>;
    type Reader = Rx<T, C>;
    fn new() -> Self {
        let cell = Rc::new(ChanCell::new(clk_of::<C>()));
        let weak: std::rc::Weak<dyn Reset> =
            Rc::downgrade(&cell) as std::rc::Weak<dyn Reset>;
        // The channels a run let go of are forgotten here, so the list
        // holds only the ones still held.
        clock::CHANS.with(|c| {
            let mut c = c.borrow_mut();
            c.retain(|w| w.strong_count() > 0);
            c.push(weak)
        });
        Chan(cell, PhantomData)
    }
    fn split(self) -> (Tx<T, C>, Rx<T, C>) {
        (Tx(self.0.clone(), PhantomData), Rx(self.0, PhantomData))
    }
}

/// Create a wire and get its two ends. The whole point.
pub fn signal<T: Copy + Default, C: Clock>() -> (Out<T, C>, In<T, C>) {
    Signal::<Data<T>, Domain<C>>::new().split()
}

/// A wire held at `v` for good: what a unit of units passes a child
/// whose input it ties to a constant, as `self.child.run((a, tie(v)),
/// ..)` (issue 498).
///
/// Nothing else drives it, so the reading end sees `v` on every step.
/// In the parent's netlist it is a wire driven by the constant, joined
/// to the child's input. `v` is evaluated when the parent is lowered as
/// well as when it runs, so it is a constant: a literal, or a value
/// made from literals.
pub fn tie<T: Copy + Default, C: Clock>(v: T) -> In<T, C> {
    let (out, inp) = signal::<T, C>();
    out.set(v);
    inp
}

/// A struct of ports that can be made whole, with the struct the other
/// side holds: what `link::<B>()` makes (issue 498).
///
/// `B` is one side of a bundle of channels, a peripheral's say, and
/// `Host` the other, the same channels by the same names with each end
/// turned round. A unit of units makes both with one line, rather than
/// a `chan` per channel, and passes each on whole or a channel at a
/// time.
pub trait Link: Sized {
    /// The struct the other side holds.
    type Host;
    /// Both sides of a new bundle, as `chan` makes a channel's two
    /// ends.
    fn link() -> (Self::Host, Self);
}

/// A bundle made whole: the other side's struct, and `B` (issue 498).
/// Under `#[lower]`, `let (host, per) = link::<B>()` is a net per port
/// of `B`, each named for the net and the field.
pub fn link<B: Link>() -> (B::Host, B) {
    B::link()
}

/// Create a channel and get its two ends.
pub fn chan<T: Transaction, C: Clock>() -> (Tx<T, C>, Rx<T, C>) {
    Chan::<T, C>::new().split()
}

/// Create an unregistered channel and get its two ends (issue 1293):
/// what `#[unregistered]` on a `chan` in a unit of units makes.
///
/// It is a channel whose receiver sees an offer in the step it is made
/// while the buffer is empty, so a transaction crosses it in the same
/// cycle; `ready` is still the buffer as the edge left it. The receiver
/// has to run after the sender in the step: a receiver that looked at
/// the empty channel before its sender offered is refused with a panic
/// naming the line that made the channel.
#[track_caller]
pub fn chan_unregistered<T: Transaction, C: Clock>() -> (Tx<T, C>, Rx<T, C>) {
    let ch = Chan::<T, C>::new();
    ch.0.unreg.set(Some(std::panic::Location::caller()));
    ch.split()
}

// ---------------------------------------------------------------------
// State

/// A register. Interior mutability, so two processes of one unit may
/// both hold `&self` and still drive it. That is the repair for the
/// fact that two processes cannot both take `&mut self`.
///
/// A register is the cycle boundary, and its interface says so. `set`
/// is a drive and is plain: it states the next value. A read is the
/// value latched at the last edge: `get`, or the register itself in
/// an expression, `self.count + 1`, `self.count == 8`, `!self.busy`,
/// `x.set(self.count)`, since a register is `Copy` and has its value's
/// conversions and its `+ - & | ^ << >>` and `!`, but not `*`, `%` or
/// a unary `-`, which read `get()` first. The cell lives as long as
/// the program, which is what lets a handle be a plain copy; a unit
/// makes its registers once.
pub struct Reg<T: Copy + 'static, C: Clock = DefaultClock>(
    &'static RegCell<T>,
    PhantomData<C>,
);

/// A second handle on the same register: what a testbench keeps to
/// read a unit's state while the unit runs, and what an expression
/// takes when it names the register.
impl<T: Copy + 'static, C: Clock> Clone for Reg<T, C> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Copy + 'static, C: Clock> Copy for Reg<T, C> {}

// The operators of the value, on the register: `self.count + 1` is
// `self.count.get() + 1`. The right operand of the value's operators
// takes a register too, through the conversions below.
macro_rules! reg_ops {
    ($($tr:ident $f:ident),*) => { $(
        impl<T, R, C> std::ops::$tr<R> for Reg<T, C>
        where
            T: Copy + 'static + std::ops::$tr<R>,
            C: Clock,
        {
            type Output = T::Output;
            fn $f(self, o: R) -> T::Output {
                std::ops::$tr::$f(self.get(), o)
            }
        }
    )* };
}
reg_ops!(
    Add add,
    Sub sub,
    BitAnd bitand,
    BitOr bitor,
    BitXor bitxor,
    Shl shl,
    Shr shr
);
impl<T: Copy + 'static + std::ops::Not, C: Clock> std::ops::Not for Reg<T, C> {
    type Output = T::Output;
    fn not(self) -> T::Output {
        !self.get()
    }
}
impl<T: Copy + 'static + PartialEq<R>, R, C: Clock> PartialEq<R> for Reg<T, C> {
    fn eq(&self, o: &R) -> bool {
        self.get() == *o
    }
}
impl<T: Copy + 'static + PartialOrd<R>, R, C: Clock> PartialOrd<R>
    for Reg<T, C>
{
    fn partial_cmp(&self, o: &R) -> Option<std::cmp::Ordering> {
        self.get().partial_cmp(o)
    }
}
impl<const N: usize, const L: usize, C: Clock>
    From<Reg<crate::types::U<N, L>, C>> for crate::types::U<N, L>
{
    fn from(r: Reg<crate::types::U<N, L>, C>) -> crate::types::U<N, L> {
        r.get()
    }
}
impl<C: Clock> From<Reg<Bit, C>> for Bit {
    fn from(r: Reg<Bit, C>) -> Bit {
        r.get()
    }
}
// A register joins as its value does: `cat!(self.high, self.low)`.
impl<T: crate::types::Cat + 'static, C: Clock> crate::types::Cat for Reg<T, C> {
    const WIDTH: usize = T::WIDTH;
    fn widen<const M: usize, const L: usize>(self) -> crate::types::U<M, L> {
        self.get().widen()
    }
}
impl<C: Clock> From<Reg<Bit, C>> for bool {
    fn from(r: Reg<Bit, C>) -> bool {
        r.get().to_bool()
    }
}
impl<C: Clock> Reg<Bit, C> {
    /// The bit as a condition: `if self.busy.to_bool()`.
    pub fn to_bool(self) -> bool {
        self.get().to_bool()
    }
}
// Each of them as the condition of an `if` under `#[lower]` (issue 2212).
macro_rules! conditions {
    ($($t:ident),*) => { $(
        impl<C: Clock> crate::types::Condition for $t<Bit, C> {
            #[inline(always)]
            fn holds(&self) -> bool {
                self.get().to_bool()
            }
        }
    )* };
}
conditions!(Reg, In, Wire);
// A truth value on the left of a register of a bit: `ok & self.busy`.
macro_rules! bool_reg_ops {
    ($($tr:ident $f:ident),*) => { $(
        impl<C: Clock> std::ops::$tr<Reg<Bit, C>> for bool {
            type Output = Bit;
            fn $f(self, o: Reg<Bit, C>) -> Bit {
                std::ops::$tr::$f(self, o.get())
            }
        }
    )* };
}
bool_reg_ops!(BitAnd bitand, BitOr bitor, BitXor bitxor);

/// A wire a unit keeps as a field, for looking at: a `let` of the
/// loop that has a name in the trace as well as in the netlist. The
/// process drives it with `set` in the step and may read it back with
/// `get` in the same step. It is meant to be set before it is read: it
/// keeps the last value set, so a `get` before the step's `set` gives
/// the previous step's value, which the netlist's wire would not. In the
/// netlist it is the wire the `let` would have been; in a waveform
/// it shows under the unit's name like a register, which is what an
/// internal signal needs to be seen without a port for it.
pub struct Wire<T: Copy, C: Clock = DefaultClock>(Rc<Cellf<T>>, PhantomData<C>);

impl<T: Copy, C: Clock> Clone for Wire<T, C> {
    fn clone(&self) -> Self {
        Wire(self.0.clone(), PhantomData)
    }
}

impl<T: Copy + Default, C: Clock> Default for Wire<T, C> {
    fn default() -> Self {
        Wire(Rc::new(Cellf::new(T::default())), PhantomData)
    }
}

impl<T: Copy, C: Clock> Wire<T, C> {
    /// Drive it, combinationally, as an output port is driven.
    pub fn set(&self, v: impl Into<T>) {
        self.0.set(v.into())
    }
    /// Read it as it stands this step.
    pub fn get(&self) -> T {
        self.0.get()
    }
}

/// What a register holds: the latched value and the pending drive.
struct RegCell<T: Copy> {
    cur: Cell<T>,
    next: Cell<Option<T>>,
    /// What the register held before the first edge, and what a reset
    /// puts back. Kept rather than assumed zero so that the value
    /// `Reg::new` was given is the one a reset restores.
    init: T,
    /// The clock and edge the register latches on: those of the
    /// process that last drove it, and its own clock's rising edge
    /// before anything has. The reset puts it back at that edge.
    edge: Cell<(clock::Clk, Edge)>,
}

/// A drive scheduled for the end of the step.
trait Commit {
    fn apply(&self);
}

/// A register as the reset sees it: every one, driven or not.
trait Reset {
    /// Go back to the first value if the register latches at step `t`.
    fn reset_at(&self, t: u64);
}

impl<T: Copy> Reset for RegCell<T> {
    fn reset_at(&self, t: u64) {
        let (clk, edge) = self.edge.get();
        if clk.edge_at(t, edge) && !self.answers_own_reset() {
            self.next.take();
            self.cur.set(self.init);
        }
    }
}

impl<T: Copy + Default> Reset for ChanCell<T> {
    fn reset_at(&self, t: u64) {
        if self.clk.edge_at(t, Edge::Rising) {
            self.empty();
        }
    }
}

impl<T: Copy> RegCell<T> {
    /// Whether the register's unit answers the reset in its own body,
    /// so that the run's reset leaves it alone (issue 878).
    fn answers_own_reset(&self) -> bool {
        let at = self as *const RegCell<T> as usize;
        clock::OWN_RESET.with(|o| o.borrow().contains(&at))
    }
}

impl<T: Copy> Commit for RegCell<T> {
    fn apply(&self) {
        // A reset wins over the drive, and takes effect at the edge
        // rather than the moment it is asserted, which is what the
        // netlist's `if (rst)` inside the clocked block does. The
        // drive is still taken off the cell, so a register does not
        // latch a stale value on the edge after the reset.
        if reset() && !self.answers_own_reset() {
            self.next.take();
            self.cur.set(self.init);
            return;
        }
        if let Some(v) = self.next.take() {
            self.cur.set(v)
        }
    }
}

impl<T: Copy + Default + 'static, C: Clock> Default for Reg<T, C> {
    fn default() -> Self {
        Reg::new(T::default())
    }
}

/// `N` registers of one type, for a unit whose state grows with a
/// count it takes as a const parameter: a priority per source, an
/// occupancy per input. `self.prio[i]` is the `i`-th, a [`Reg`] like
/// any other, and in a lowered body `i` is a number or a loop's
/// variable. The netlist and the trace name them `prio_0` to
/// `prio_{N-1}`. A type of its own rather than `[Reg<T>; N]`, since a
/// unit is `Default` and the standard library has no `Default` for an
/// array of a generic length; see the probe `probe_array_default`
/// (issue 594).
pub struct Regs<T: Copy + 'static, const N: usize, C: Clock = DefaultClock>(
    pub [Reg<T, C>; N],
);

impl<T: Copy + Default + 'static, const N: usize, C: Clock> Default
    for Regs<T, N, C>
{
    fn default() -> Self {
        Regs(std::array::from_fn(|_| Reg::default()))
    }
}

impl<T: Copy + 'static, const N: usize, C: Clock> std::ops::Index<usize>
    for Regs<T, N, C>
{
    type Output = Reg<T, C>;
    fn index(&self, i: usize) -> &Reg<T, C> {
        &self.0[i]
    }
}

/// `N` child units of one type as one field, for a unit of units whose
/// children are a count it takes as a const parameter: the nodes of a
/// lattice, the lanes of a datapath. The children run with
/// [`join_all`] over [`Units::iter_mut`], each given its ends by its
/// index, and the lowering unrolls that join into an instance per
/// child, `name_0` to `name_{N-1}`. A type of its own rather than
/// `[T; N]`, since a unit is `Default` and an array of a generic
/// length has no `Default` (issue 635; see `probe_array_default`).
pub struct Units<T, const N: usize>(pub [T; N]);

impl<T: Default, const N: usize> Default for Units<T, N> {
    fn default() -> Self {
        Units(std::array::from_fn(|_| T::default()))
    }
}

impl<T, const N: usize> Units<T, N> {
    /// Each child, mutably and all at once, in index order, which is
    /// what a join of their runs needs.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.0.iter_mut()
    }
}

impl<T, const N: usize> std::ops::Index<usize> for Units<T, N> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        &self.0[i]
    }
}

/// `N` memories of one shape, `D` words of `T` each, for a unit whose
/// memories are a count it takes as a const parameter: the ways of a
/// set-associative table, each read at the same row in the same cycle
/// (issue 1845). `self.way[i]` is the `i`-th, a [`Mem`] like any other,
/// and in a lowered body `i` is a number or a loop's variable, as for
/// [`Regs`]. The netlist and the trace name them `way_0` to
/// `way_{N-1}`, and a `#[ram_style]` or `#[distributed]` on the field
/// applies to every one.
pub struct Mems<
    T: Copy + 'static,
    const D: usize,
    const N: usize,
    C: Clock = DefaultClock,
>(pub [Mem<T, D, C>; N]);

impl<T: Copy + Default + 'static, const D: usize, const N: usize, C: Clock>
    Default for Mems<T, D, N, C>
{
    fn default() -> Self {
        Mems(std::array::from_fn(|_| Mem::default()))
    }
}

impl<T: Copy + 'static, const D: usize, const N: usize, C: Clock>
    std::ops::Index<usize> for Mems<T, D, N, C>
{
    type Output = Mem<T, D, C>;
    fn index(&self, i: usize) -> &Mem<T, D, C> {
        &self.0[i]
    }
}

/// `N` ends of one kind, each handed out once, by its index: what
/// [`chans`] and [`signals`] give, so that a join of `N` children can
/// give child `i` the ends at `i`, or at a neighbour's index, inside a
/// closure. Taking an end twice is a wiring mistake and panics
/// (issue 635).
pub struct Ends<E, const N: usize>([Option<E>; N]);

/// An array of ends, a unit's array port say, handed out once by index
/// like the ends [`chans`] makes.
impl<E, const N: usize> From<[E; N]> for Ends<E, N> {
    fn from(a: [E; N]) -> Self {
        Ends(a.map(Some))
    }
}

impl<E, const N: usize> Ends<E, N> {
    /// The end at `i`, which is then gone.
    pub fn take(&mut self, i: usize) -> E {
        match self.0.get_mut(i).and_then(Option::take) {
            Some(e) => e,
            None => panic!("end {i} of {N} taken twice, or out of range"),
        }
    }
}

/// `N` channels, as their sending ends and their receiving ends, each
/// handed out once by index.
#[allow(clippy::type_complexity)]
pub fn chans<T: Transaction, C: Clock, const N: usize>(
) -> (Ends<Tx<T, C>, N>, Ends<Rx<T, C>, N>) {
    let mut tx: [Option<Tx<T, C>>; N] = std::array::from_fn(|_| None);
    let mut rx: [Option<Rx<T, C>>; N] = std::array::from_fn(|_| None);
    for i in 0..N {
        let (t, r) = chan::<T, C>();
        tx[i] = Some(t);
        rx[i] = Some(r);
    }
    (Ends(tx), Ends(rx))
}

/// `N` wires, as their driving ends and their reading ends, each
/// handed out once by index.
#[allow(clippy::type_complexity)]
pub fn signals<T: Copy + Default, C: Clock, const N: usize>(
) -> (Ends<Out<T, C>, N>, Ends<In<T, C>, N>) {
    let mut o: [Option<Out<T, C>>; N] = std::array::from_fn(|_| None);
    let mut n: [Option<In<T, C>>; N] = std::array::from_fn(|_| None);
    for i in 0..N {
        let (a, b) = signal::<T, C>();
        o[i] = Some(a);
        n[i] = Some(b);
    }
    (Ends(o), Ends(n))
}

impl<T: Copy + 'static, C: Clock> Reg<T, C> {
    /// A register holding `v` before the first edge: its reset
    /// value, since nothing else sets one.
    ///
    /// A lowered unit's netlist takes this from the unit's `Default`:
    /// the generated `lowered` builds one and reads each register
    /// before any edge, at every depth (issue 890). A run whose instance
    /// is built some other way says its value again with
    /// [`Lowered::init_reg`](crate::netlist::Lowered::init_reg) on the
    /// top, as it says a memory's first words with
    /// [`Lowered::init`](crate::netlist::Lowered::init); without that
    /// the netlist starts the register where `Default` does (issue 359).
    pub fn new(v: impl Into<T>) -> Self {
        let v = v.into();
        let cell: &'static RegCell<T> = Box::leak(Box::new(RegCell {
            cur: Cell::new(v),
            next: Cell::new(None),
            init: v,
            edge: Cell::new((clk_of::<C>(), Edge::Rising)),
        }));
        clock::REGS.with(|r| r.borrow_mut().push(cell));
        Reg(cell, PhantomData)
    }

    /// Read the register: the value latched at the last edge. Plain,
    /// because reading is not waiting; the wait is the edge the process
    /// made before it, `C::rising()`, a channel's `wait`, or `until`.
    pub fn get(&self) -> T {
        self.0.cur.get()
    }

    /// Drive the next value. Plain, and deferred: the register takes it
    /// at the end of the step, so a read after a drive in the same
    /// iteration still sees the value the edge latched, as in hardware.
    pub fn set(&self, v: impl Into<T>) {
        self.0.next.set(Some(v.into()));
        if let Some(e) = clock::EDGE.with(|e| e.get()) {
            self.0.edge.set(e);
        }
        commit_static(self.0);
    }

    /// A predicated drive: a multiplexer on the enable, not a branch.
    pub fn set_if(&self, pred: impl Into<Bit>, v: impl Into<T>) {
        if pred.into().to_bool() {
            self.set(v)
        }
    }
}

// ---------------------------------------------------------------------
// Control flow on a signal

/// The multiplexer. Both arms exist in the hardware; the condition picks.
pub fn mux<T: Copy>(c: impl Into<Bit>, a: T, b: T) -> T {
    if c.into().to_bool() {
        a
    } else {
        b
    }
}

// ---------------------------------------------------------------------
// Units

/// Marker: a struct that is an interface.
pub trait Bus {}

/// A unit. Inputs and outputs are type parameters rather than
/// associated types, so one struct may implement this more than once
/// with different shapes. The simulation calls `run`, and `#[lower]`
/// reads its source; a unit with several processes starts one
/// `async fn` per process and joins them.
#[allow(async_fn_in_trait)]
pub trait Unit<In, Out> {
    /// The unit's behaviour: a loop that waits for an edge, reads,
    /// and drives. It is given its ports and never returns, because
    /// hardware does not stop.
    async fn run(&mut self, inputs: In, outputs: Out);
}

/// A named build. It names the top unit as well as filling it, so it is
/// the whole of what `main` needs. A design with sub-configurations
/// names them as associated types of its own.
pub trait Config {
    /// The unit at the top of this build, which has no ports of its
    /// own: everything it needs is inside it.
    type Top: Unit<(), ()> + Default;
    /// What this build is called, for the netlists and files it
    /// produces.
    const NAME: &'static str;
    /// The top unit, built from its `Default`. A design that needs
    /// anything else overrides this; most do not, because a register's
    /// default is its reset value and a socket's is its implementation.
    fn top() -> Self::Top {
        Default::default()
    }
}

/// Declare a build. Writes the config type, its design-specific
/// configuration impl, and its `Config` impl, so a build is one item.
///
/// ```ignore
/// config! { Fpga: TopConfig for Top<Fpga> {
///     type Filter = SixteenTaps;
///     const CLK_HZ: u64 = 100_000_000;
/// } }
/// ```
///
/// The body is spliced into `impl $design for $name` unchanged, so it is
/// ordinary associated items and the macro never has to parse them.
#[macro_export]
macro_rules! config {
    ($name:ident : $design:ident for $top:ty { $($body:tt)* }) => {
        #[derive(Default)]
        pub struct $name;
        impl $design for $name { $($body)* }
        impl $crate::comp::Config for $name {
            type Top = $top;
            const NAME: &'static str = stringify!($name);
        }
    };
}

/// A memory: `N` words written on the edge of `C` and read by address
/// with no wait, the way a dual-port RAM's read port is asynchronous.
/// The write is a drive, like [`Reg::set`]; the read is a wire. A
/// memory read from another clock domain is legal in the hardware and
/// safe only under a discipline the type system does not check, which
/// is what an asynchronous FIFO's pointers are for.
pub struct Mem<T: Copy, const N: usize, C: Clock = DefaultClock>(
    Rc<MemCell<T>>,
    PhantomData<C>,
);

/// On the heap, so a large memory is not built on the stack.
struct MemCell<T: Copy> {
    words: Vec<Cell<T>>,
    next: Cell<Option<(usize, T)>>,
}

impl<T: Copy> MemCell<T> {
    /// Whether the memory's unit answers the reset in its own body, so
    /// that the run's reset leaves its writes alone (issue 966).
    fn answers_own_reset(&self) -> bool {
        let at = self as *const MemCell<T> as usize;
        clock::OWN_RESET.with(|o| o.borrow().contains(&at))
    }
}

impl<T: Copy> Commit for MemCell<T> {
    fn apply(&self) {
        // A write under reset is dropped, as a register's drive is: a
        // unit held in reset changes nothing, and the netlist puts the
        // write in the branch out of reset (issue 877). The words are
        // kept, since a reset is not a reload. A unit that answers the
        // reset itself has no such branch, so its writes are its body's
        // to make, as its registers' drives are (issue 966).
        if reset() && !self.answers_own_reset() {
            self.next.take();
            return;
        }
        if let Some((a, v)) = self.next.take() {
            self.words[a].set(v)
        }
    }
}

impl<T: Copy + Default + 'static, const N: usize, C: Clock> Default
    for Mem<T, N, C>
{
    fn default() -> Self {
        Mem(
            Rc::new(MemCell {
                words: (0..N).map(|_| Cell::new(T::default())).collect(),
                next: Cell::new(None),
            }),
            PhantomData,
        )
    }
}

/// A second handle on the same memory: what a testbench keeps to read
/// a register file or a data memory while the unit runs.
impl<T: Copy, const N: usize, C: Clock> Clone for Mem<T, N, C> {
    fn clone(&self) -> Self {
        Mem(self.0.clone(), PhantomData)
    }
}

impl<T: Copy + Default + 'static, const N: usize, C: Clock> Mem<T, N, C> {
    /// A memory with its first words given: a program, a table. What
    /// a ROM is at elaboration, and what a testbench loads.
    pub fn with(words: &[T]) -> Self {
        let m = Self::default();
        for (i, w) in words.iter().enumerate().take(N) {
            m.0.words[i].set(*w);
        }
        m
    }
}

/// One word of a memory, addressed: what [`Mem::at`] gives out and a
/// predicated drive lands on, so `when!` and `case!` write a memory as
/// they write a register, `self.m.at(addr) <= value`.
pub struct Slot<T: Copy>(Rc<MemCell<T>>, usize);

impl<T: Copy + 'static> Slot<T> {
    /// Drive the word. Plain and deferred, like a register drive.
    ///
    /// An address past the end is refused here, when the write
    /// happens, as the netlist refuses it: VHDL indexes the array as
    /// written and nvc stops on an index out of range. The runtime
    /// used to wrap it, so a run and Verilator agreed on a word the
    /// hardware never had (issue 556). A predicated write whose
    /// predicate is low never gets here, as the netlist's `if` never
    /// indexes.
    #[track_caller]
    pub fn set(&self, v: impl Into<T>) {
        let n = self.0.words.len();
        assert!(
            self.1 < n,
            "a write to word {} of a memory of {n} words: past the end, \
             which the netlist refuses too (issue 556)",
            self.1
        );
        // One write a step, since the netlist gives a memory one write
        // port, which is what lets it be a RAM. A second used to
        // replace the first with nothing said, so a unit that wrote two
        // words in a cycle ran as if it wrote one (issue 808).
        if let Some((first, _)) = self.0.next.get() {
            panic!(
                "a second write to a memory of {n} words in one step, to \
                 word {} after word {first}: a memory has one write port \
                 (issue 808)",
                self.1
            );
        }
        self.0.next.set(Some((self.1, v.into())));
        commit(self.0.clone());
    }
    /// Drive the word only if the condition holds, which is a write
    /// enable on the memory's port.
    pub fn set_if(&self, pred: impl Into<Bit>, v: impl Into<T>) {
        if pred.into().to_bool() {
            self.set(v)
        }
    }
}

impl<T: Copy + 'static, const N: usize, C: Clock> Mem<T, N, C> {
    /// The word at an address, as a drive's target.
    pub fn at(&self, addr: impl Into<usize>) -> Slot<T> {
        Slot(self.0.clone(), addr.into())
    }
    /// The write port. Plain and deferred, like a register drive; one
    /// write per step, which is what one port is, and a second in the
    /// same step panics rather than replacing the first (issue 808).
    #[track_caller]
    pub fn write(&self, addr: impl Into<usize>, v: impl Into<T>) {
        self.at(addr).set(v)
    }
    /// The read port. Plain, like a wire, and as many reads as a cycle
    /// wants: a register file reads two.
    ///
    /// An address past the end is refused, as the netlist refuses it:
    /// the read is a wire the netlist evaluates whenever its address
    /// changes, used or not, and nvc stops on an index out of range.
    /// The runtime used to wrap it (issue 556).
    #[track_caller]
    pub fn read(&self, addr: impl Into<usize>) -> T {
        let a = addr.into();
        assert!(
            a < N,
            "a read of word {a} of a memory of {N} words: past the end, \
             which the netlist refuses too (issue 556)"
        );
        self.0.words[a].get()
    }
}

// ---------------------------------------------------------------------
// Parallelism

/// One turn of a process's loop, restarted by the reset (issue 1883).
///
/// The netlist of a process of several waits keeps the wait it is at in
/// a register, `at_wait`, and the reset puts that register back to the
/// first wait: a reset is a restart. A Rust future cannot be rewound, so
/// `#[lower]` runs each turn of such a loop through this instead:
/// while the reset is asserted the turn is dropped where it stands and
/// does nothing, and once the reset is released the loop begins a fresh
/// turn, at its first wait, as the netlist's machine does. A turn that
/// the reset never touches runs exactly as it would have.
///
/// A loop of one wait is one clocked block with no such register, and
/// its run already agrees with its netlist under the reset, so it is
/// left as it was written; so is the loop of a unit that declares
/// `rst`, which answers the reset in its own body (issue 878).
pub fn restart_on_reset<F: Future<Output = ()>>(turn: F) -> RestartOnReset<F> {
    RestartOnReset { turn: Some(turn) }
}

/// The future `restart_on_reset` returns.
#[must_use = "a turn does nothing until it is awaited"]
pub struct RestartOnReset<F> {
    turn: Option<F>,
}

impl<F: Future<Output = ()>> Future for RestartOnReset<F> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Safety: the turn is never moved out while pinned, only
        // dropped in place, and `self` is pinned.
        let t = unsafe { self.get_unchecked_mut() };
        if reset() && !clock::OWNED.with(|o| o.get()) {
            // Dropped where it stands: nothing it was about to do
            // happens, as the netlist's state does nothing under reset.
            t.turn = None;
            return Poll::Pending;
        }
        match t.turn.as_mut() {
            // The reset has been and gone: this turn is over, and the
            // loop starts the next at its first wait.
            None => Poll::Ready(()),
            Some(f) => unsafe { Pin::new_unchecked(f) }.poll(cx),
        }
    }
}

/// A process of a unit that declares `rst`, and so answers the reset in its
/// own body: while it is polled, the loops in it do not restart on a reset.
///
/// A process that is a function of its unit is written under a `#[lower]` of
/// its own, which cannot see whether `run` declares `rst`, and always has
/// its loops go through [`restart_on_reset`]. `#[lower]` puts this around
/// the call where the unit does, so nobody writes it by hand (issue 2237).
pub fn own_reset<F: Future<Output = ()>>(process: F) -> OwnReset<F> {
    OwnReset { process }
}

/// The future `own_reset` returns.
#[must_use = "a process does nothing until it is awaited"]
pub struct OwnReset<F> {
    process: F,
}

impl<F: Future<Output = ()>> Future for OwnReset<F> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Puts the mark back when the poll ends, by a panic too, so that no
        // process polled after this one is taken for the unit's.
        struct Back(bool);
        impl Drop for Back {
            fn drop(&mut self) {
                clock::OWNED.with(|o| o.set(self.0));
            }
        }
        let _back = Back(clock::OWNED.with(|o| o.replace(true)));
        // Safety: the process is never moved out, and `self` is pinned.
        let f = unsafe { self.map_unchecked_mut(|t| &mut t.process) };
        f.poll(cx)
    }
}

/// Run two processes concurrently. A unit does not terminate, so this
/// completes only if both do. It is neither `Send` nor `Sync`: its
/// processes belong to the thread that made them (issue 2093).
#[must_use = "a join does nothing until it is awaited"]
pub struct Join2<A, B> {
    a: A,
    b: B,
    da: bool,
    db: bool,
    wa: Process,
    wb: Process,
}

/// Run two processes concurrently, as one. Units are joined with
/// this, and joins nest, so a design of any number of units is one
/// future the executor steps.
pub fn join2<A: Future<Output = ()>, B: Future<Output = ()>>(
    a: A,
    b: B,
) -> Join2<A, B> {
    Join2 {
        a,
        b,
        da: false,
        db: false,
        wa: process(),
        wb: process(),
    }
}

impl<A: Future<Output = ()>, B: Future<Output = ()>> Future for Join2<A, B> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        // Safety: neither field is moved out, and `self` is pinned.
        let t = unsafe { self.get_unchecked_mut() };
        // Each side is a process of its own, so each gets its own edges.
        let (mut ca, mut cb) =
            (Context::from_waker(&t.wa), Context::from_waker(&t.wb));
        if !t.da
            && unsafe { Pin::new_unchecked(&mut t.a) }
                .poll(&mut ca)
                .is_ready()
        {
            t.da = true
        }
        if !t.db
            && unsafe { Pin::new_unchecked(&mut t.b) }
                .poll(&mut cb)
                .is_ready()
        {
            t.db = true
        }
        if t.da && t.db {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// Run every process in an iterator concurrently, for an array of
/// instances. Polls all of them each cycle, because a process loops and
/// a sequential join would never reach the second one. Its future is
/// neither `Send` nor `Sync`: its processes belong to the thread that
/// made them (issue 2093).
pub async fn join_all<F: Future<Output = ()>>(fs: impl IntoIterator<Item = F>) {
    // The processes are made before the futures are boxed, so that the
    // futures, declared after them, are dropped before them: a process
    // made while a future is dropped must not take the number of one
    // whose future is still there (issue 2093).
    let fs: Vec<F> = fs.into_iter().collect();
    let ws: Vec<Process> = fs.iter().map(|_| process()).collect();
    let mut fs: Vec<Pin<Box<F>>> = fs.into_iter().map(Box::pin).collect();
    let mut done = vec![false; fs.len()];
    std::future::poll_fn(|_cx| {
        for (i, f) in fs.iter_mut().enumerate() {
            let mut c = Context::from_waker(&ws[i]);
            if !done[i] && f.as_mut().poll(&mut c).is_ready() {
                done[i] = true
            }
        }
        if done.iter().all(|d| *d) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await
}

/// One process, as it is: what [`join!`](crate::join) makes of its last
/// argument, so that each is a future of nothing, as [`join2`]'s are.
#[doc(hidden)]
pub fn join1<A: Future<Output = ()>>(a: A) -> A {
    a
}

/// `join!(a, b, c, ..).await`: any number of processes at once, one or
/// more, each with its own edges (issue 2236). `join!(a, b, c)` is
/// `join2(a, join2(b, c))`, in the Rust run and in the netlist, and
/// `join!(a)` is `a`. It calls itself once per process, so the compiler's
/// default limit on that, `recursion_limit`, ends it at about 128.
///
/// `parallel!` is the one for several waits of one process.
#[macro_export]
macro_rules! join {
    () => {
        ::core::compile_error!(
            "`join!` joins nothing: give it one process or more"
        )
    };
    ($a:expr $(,)?) => {
        $crate::comp::join1($a)
    };
    ($a:expr, $($rest:expr),+ $(,)?) => {
        $crate::comp::join2($a, $crate::join!($($rest),+))
    };
}

/// Several waits at once. `parallel!(a, b, ..)` takes two to six
/// futures, polls every one each step and completes when all have,
/// with their outputs as a tuple. Two
/// waits inside it share an edge, and the executor knows it: a wait
/// polled inside a group after another wait of the group has crossed
/// the edge is free. The same two waits written one after the other are
/// two edges, because every `.await` is a cycle boundary and a group is
/// the one way to say that two are not.
///
/// `join!`, `join2` and `join_all` are the process-level counterpart: they
/// give each child its own process. `parallel!` stays in one.
#[macro_export]
macro_rules! parallel {
    ($($f:expr),+ $(,)?) => {
        $crate::comp::Join(($($crate::comp::MaybeDone::Pending($f),)+))
    };
}

/// One future inside a [`Join`]: still running, finished with its
/// output held, or its output already taken.
pub enum MaybeDone<F: Future> {
    /// Still running.
    Pending(F),
    /// Finished, with its output waiting to be collected.
    Done(F::Output),
    /// Finished, and its output already collected.
    Taken,
}

impl<F: Future> MaybeDone<F> {
    /// Poll if still pending. Returns whether the output is ready.
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> bool {
        // Safety: the pending future is never moved once polled here.
        let this = unsafe { self.get_unchecked_mut() };
        if let MaybeDone::Pending(f) = this {
            match unsafe { Pin::new_unchecked(f) }.poll(cx) {
                Poll::Ready(v) => *this = MaybeDone::Done(v),
                Poll::Pending => return false,
            }
        }
        true
    }
    fn take(self: Pin<&mut Self>) -> F::Output {
        let this = unsafe { self.get_unchecked_mut() };
        match std::mem::replace(this, MaybeDone::Taken) {
            MaybeDone::Done(v) => v,
            _ => panic!("parallel!: output taken before it was ready"),
        }
    }
}

/// The future `parallel!` builds: a tuple of [`MaybeDone`].
#[must_use = "a group does nothing until it is awaited"]
pub struct Join<T>(pub T);

macro_rules! impl_join {
    ($($F:ident $i:tt),+) => {
        impl<$($F: Future),+> Future for Join<($(MaybeDone<$F>,)+)> {
            type Output = ($($F::Output,)+);
            fn poll(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Self::Output> {
                // Safety: the tuple is never moved out while pinned.
                let t = unsafe { &mut self.get_unchecked_mut().0 };
                let saved = enter_group();
                let mut all = true;
                $( all &= unsafe { Pin::new_unchecked(&mut t.$i) }.poll(cx); )+
                leave_group(saved);
                if all {
                    Poll::Ready((
                        $( unsafe { Pin::new_unchecked(&mut t.$i) }.take(), )+
                    ))
                } else {
                    Poll::Pending
                }
            }
        }
    };
}
impl_join!(A 0, B 1);
impl_join!(A 0, B 1, C 2);
impl_join!(A 0, B 1, C 2, D 3);
impl_join!(A 0, B 1, C 2, D 3, E 4);
impl_join!(A 0, B 1, C 2, D 3, E 4, G 5);

// ---------------------------------------------------------------------
// The clock edge

/// The prototype's time. One poll of the top unit is one tick, and each
/// clock has a rising edge at the ticks its period and phase say and a
/// falling edge half a period later. Every wait is built from [`Tick`]:
/// a rising or falling edge of a named clock, an operator's cycle in
/// the clock its process is in, and the waits built on those, a
/// channel's `wait` and `until`.
///
/// A process waits for an event and then reads state; reads are plain.
/// Every `.await` is a cycle boundary: a process that has crossed an
/// edge at this step cannot cross it again, so a second wait written
/// after a first waits for the next edge. Waits that share one edge are
/// written inside `parallel!`, and that is the one case
/// the executor treats specially: once one wait of the group has
/// crossed the edge at this step, the others in the group are free,
/// each once. Drives are deferred to the end of the step, so a read
/// after a drive still sees what the edge latched. Processes are told
/// apart by their waker, which [`join2`] and [`join_all`] give each
/// child fresh. A process is in the domain of the last edge it crossed;
/// the executor does not check that it stays there, and state of
/// another domain read other than through `ChanCdc` in `txhdl_parts`
/// (issue 1017) is a hazard the prototype
/// runs rather than refuses.
mod clock {
    use std::any::TypeId;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// A clock as the executor sees it.
    #[derive(Clone, Copy, PartialEq)]
    pub struct Clk {
        pub id: TypeId,
        pub period: u64,
        pub phase: u64,
    }
    impl Clk {
        pub fn edge_at(&self, t: u64, e: super::Edge) -> bool {
            let at = match e {
                super::Edge::Rising => self.phase,
                super::Edge::Falling => self.phase + self.period / 2,
            };
            t >= at && (t - at).is_multiple_of(self.period)
        }
    }
    /// What the executor knows of a process: the clock it is in and the
    /// last time step it crossed an edge of it.
    #[derive(Clone, Copy)]
    pub struct Proc {
        pub clk: Clk,
        pub edge: u64,
    }

    /// What the executor keeps of one process: its domain, and the
    /// waits that have completed in it at one time step.
    #[derive(Default)]
    pub struct Slot {
        /// Nothing until the process has crossed an edge.
        pub proc_: Option<Proc>,
        /// The step the waits below completed at; none in a new record.
        done_at: Option<u64>,
        /// The first wait, by address, to complete at `done_at`, kept
        /// here so that a process of one wait a step allocates nothing.
        first: usize,
        /// The others that completed at it, in a group. They are looked
        /// through one by one, a group being a few waits.
        more: Vec<usize>,
        /// How many times the place has been given back, as a waker's
        /// data carries it in its high half: a waker of an earlier
        /// generation names a process that has been dropped.
        gen: usize,
    }

    impl Slot {
        /// Whether `wait` has completed at the step `now`.
        pub fn done(&self, wait: usize, now: u64) -> bool {
            self.done_at == Some(now)
                && (self.first == wait || self.more.contains(&wait))
        }
        /// Note that `wait` completed at `now`. Time only goes
        /// forward, so what an earlier step left is of no more use.
        pub fn complete(&mut self, wait: usize, now: u64) {
            if self.done_at != Some(now) {
                self.done_at = Some(now);
                self.first = wait;
                self.more.clear();
            } else if !self.done(wait, now) {
                self.more.push(wait);
            }
        }
    }

    /// The message a refused call panicked with.
    #[cfg(test)]
    pub fn refusal(f: impl FnOnce()) -> String {
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
            .expect_err("not refused");
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    #[cfg(test)]
    mod slot_tests {
        use super::{
            refusal, salt_of, Clk, Id, Proc, Procs, Slot, GEN_LIMIT, RETIRED,
        };
        use std::any::TypeId;

        /// A place given back is cleared of both what its process
        /// crossed and what it completed, at the step it was given back
        /// in, before the number is handed out again (issue 2093).
        #[test]
        fn a_place_given_back_keeps_neither_edge_nor_wait() {
            let clk = Clk {
                id: TypeId::of::<()>(),
                period: 2,
                phase: 0,
            };
            let mut p = Procs::new();
            let (n, g) = p.take();
            let s = p.slot(Id::Ours(n, g));
            s.proc_ = Some(Proc { clk, edge: 6 });
            s.complete(42, 6);
            s.complete(43, 6);
            p.release(n, g);
            let g = (g + 1) & GEN_LIMIT;
            assert_eq!(p.take(), (n, g), "the number, a generation on");
            let s = p.get(Id::Ours(n, g)).expect("the place is there");
            assert!(s.proc_.is_none(), "the edge was kept");
            assert!(!s.done(42, 6) && !s.done(43, 6), "a wait was kept");
        }

        /// A number given back twice is refused: the second release
        /// names a generation its place has left.
        #[test]
        #[should_panic(expected = "kept after its process was dropped")]
        fn a_number_given_back_twice_is_refused() {
            let mut p = Procs::new();
            let (n, g) = p.take();
            p.release(n, g);
            p.release(n, g);
        }

        /// A place is handed out at every generation once, on a thread
        /// of any salt, and is retired after its last, not handed out
        /// again: a waker of its first generation could otherwise pass
        /// for one of a later process.
        #[test]
        fn a_place_is_retired_after_its_last_generation_whatever_the_salt() {
            for salt in [0, 5, salt_of(4095), GEN_LIMIT - 1, GEN_LIMIT] {
                let mut p = Procs::salted(salt);
                let (n, g) = p.take();
                assert_eq!(g, salt, "a new place starts at the salt");
                let last = salt.wrapping_sub(1) & GEN_LIMIT;
                p.own[n].gen = last.wrapping_sub(1) & GEN_LIMIT;
                p.release(n, last.wrapping_sub(1) & GEN_LIMIT);
                assert_eq!(p.take(), (n, last), "salt {salt}: retired early");
                p.release(n, last);
                let (m, _) = p.take();
                assert_ne!(m, n, "salt {salt}: handed out after its last");
            }
        }

        /// A thread whose salt is near the last generation reuses a
        /// place as any other does: the list does not grow.
        #[test]
        fn a_thread_of_a_high_salt_reuses_its_places() {
            for salt in [salt_of(4095), GEN_LIMIT - 1, GEN_LIMIT] {
                let mut p = Procs::salted(salt);
                let (n, mut g) = p.take();
                for _ in 0..1000 {
                    p.release(n, g);
                    let (m, h) = p.take();
                    assert_eq!(m, n, "salt {salt}: a new place made");
                    g = h;
                }
                assert_eq!(p.places(), n + 1);
            }
        }

        /// A retired place refuses the wakers of its first and its last
        /// process, and a second release of it, as any place refuses a
        /// stale waker, whatever the salt; so does a release that names
        /// the retired mark itself.
        #[test]
        fn a_retired_place_refuses_its_first_and_last_wakers() {
            for salt in [0_usize, 5] {
                let last = salt.wrapping_sub(1) & GEN_LIMIT;
                let retired = || {
                    let mut p = Procs::salted(salt);
                    let (n, _) = p.take();
                    p.own[n].gen = last;
                    p.release(n, last);
                    (p, n)
                };
                for g in [salt, last] {
                    let (p, n) = retired();
                    let m = refusal(|| {
                        p.get(Id::Ours(n, g));
                    });
                    assert!(m.contains("retired"), "get {salt} {g}: {m}");
                    let (mut p, n) = retired();
                    let m = refusal(|| {
                        p.slot(Id::Ours(n, g));
                    });
                    assert!(m.contains("retired"), "slot {salt} {g}: {m}");
                    let (mut p, n) = retired();
                    let m = refusal(|| p.release(n, g));
                    assert!(m.contains("retired"), "release {salt} {g}: {m}");
                }
                // No waker has the mark, so only a release can name it.
                let (mut p, n) = retired();
                let m = refusal(|| p.release(n, RETIRED));
                assert!(
                    m.contains("retired"),
                    "release {salt} of the mark: {m}"
                );
            }
        }

        /// `slot` refuses a stale waker by itself, not only after `get`.
        #[test]
        fn slot_refuses_a_stale_waker() {
            let mut p = Procs::salted(0);
            let (n, g) = p.take();
            p.release(n, g);
            let m = refusal(|| {
                p.slot(Id::Ours(n, g));
            });
            assert!(m.contains("kept after its process was dropped"), "{m}");
        }

        /// The first threads' salts are all different and far apart, so
        /// that a waker moved between two of them is refused until the
        /// two threads' releases of its number differ by that much.
        #[test]
        fn the_threads_salts_are_far_apart() {
            let mut s: Vec<usize> = (0..4096).map(salt_of).collect();
            s.sort_unstable();
            let wrap = s[0] + GEN_LIMIT + 1 - s[4095];
            let gap = s.windows(2).map(|w| w[1] - w[0]).min().unwrap();
            let gap = gap.min(wrap);
            #[cfg(target_pointer_width = "64")]
            assert!(gap >= 700_000, "two of 4,096 salts {gap} apart");
            #[cfg(target_pointer_width = "32")]
            assert!(gap >= 15, "two of 4,096 salts {gap} apart");
            let d = salt_of(0).abs_diff(salt_of(1));
            let near = d.min(GEN_LIMIT + 1 - d);
            assert!(near > GEN_LIMIT / 4, "threads 0 and 1 {near} apart");
        }

        #[test]
        fn a_new_record_has_completed_nothing_even_at_step_0() {
            let mut s = Slot::default();
            assert!(!s.done(0, 0) && !s.done(7, 0));
            s.complete(7, 0);
            assert!(s.done(7, 0));
            assert!(s.more.is_empty(), "the first wait of a step is inline");
            s.complete(8, 0);
            assert!(s.done(7, 0) && s.done(8, 0));
            assert_eq!(s.more, [8]);
            // The next step starts with nothing done, and its first
            // wait leaves nothing of the step before.
            assert!(!s.done(7, 1) && !s.done(8, 1));
            s.complete(9, 1);
            assert!(s.done(9, 1));
            assert!(!s.done(8, 1), "the group of the step before is gone");
            assert!(s.more.is_empty());
        }
    }

    /// A waker of the runtime's own holds its process's number in the
    /// low half of its data and the generation of the number's place in
    /// the high half (issue 2093).
    pub const GEN_SHIFT: u32 = usize::BITS / 2;
    /// The low half: the number. At most this many numbers are handed
    /// out on a thread, to processes alive at once or to places
    /// retired: 2^32 - 1 on a 64-bit host, 65,535 on a 32-bit one.
    pub const NUM_MASK: usize = (1 << GEN_SHIFT) - 1;
    /// The high half: the generation, which counts modulo
    /// `GEN_LIMIT + 1`. A place is handed out once at each generation,
    /// starting at its thread's salt, and is retired when the process
    /// of its last generation is dropped: cleared, marked `RETIRED` and
    /// never handed out again, so that a waker of its first generation
    /// cannot pass for a later process's. That is 2^32 processes of one
    /// place on a 64-bit host and 65,536 on a 32-bit one, on every
    /// thread alike.
    pub const GEN_LIMIT: usize = usize::MAX >> GEN_SHIFT;
    /// The generation of a retired place: past `GEN_LIMIT`, so no
    /// waker has it.
    pub const RETIRED: usize = usize::MAX;
    const _: () = assert!(RETIRED > GEN_LIMIT, "a waker could have RETIRED");
    /// What spreads the threads' salts: the golden ratio as a fraction
    /// of `GEN_LIMIT + 1`, made odd, so that the first `GEN_LIMIT + 1`
    /// threads have salts all different and any first few are far
    /// apart.
    pub const SPREAD: usize =
        ((0x9E37_79B9_7F4A_7C15_u64 >> (64 - GEN_SHIFT)) | 1) as usize;
    /// The threads that have made a process, for their salts.
    pub static THREADS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// The salt of the `t`th thread to make a process: the generation
    /// its places start at. A waker cloned to another thread names the
    /// place of its number there, and is refused unless that place's
    /// generation is the waker's. Each place's generation is its salt
    /// plus the processes it has had, modulo `GEN_LIMIT + 1`, so the
    /// check is best effort: it lets such a clone through exactly when
    /// the two threads' counts of processes of that number differ by the
    /// difference of their salts, modulo `GEN_LIMIT + 1`, and the
    /// distances below are taken that way round the circle. On a 64-bit
    /// host the first two threads' salts are about
    /// 1.6 * 10^9 apart, any two of the first 16 at least 1.4 * 10^8 and
    /// any two of the first 4,096 at least 7.4 * 10^5. On a 32-bit host
    /// they are 25,033, 2,251 and 15, which catches little. A clone used
    /// on the thread it was made on is refused exactly, whatever the
    /// salt.
    pub fn salt_of(t: usize) -> usize {
        t.wrapping_mul(SPREAD) & GEN_LIMIT
    }

    /// Refuse a waker that does not name a live process of this thread:
    /// one kept after its process was dropped, one polled on another
    /// thread than its own (best effort, see `salt_of`), or one whose
    /// number is past this thread's list. In every build: it is one
    /// compare on a place the wait reads anyway. A refused waker panics;
    /// it is a program's fault, and a process taken for another would
    /// go on with the wrong edges.
    #[inline]
    fn alive(s: Option<&Slot>, n: usize, g: usize) {
        match s {
            Some(s) if s.gen == g => {}
            s => refuse(s.map(|s| s.gen), n, g),
        }
    }

    /// The panic of a refused waker, out of the wait's path.
    #[cold]
    #[inline(never)]
    fn refuse(place: Option<usize>, n: usize, g: usize) -> ! {
        match place {
            Some(RETIRED) => panic!(
                "a waker refused: process {n} of generation {g}, its place \
                 here retired"
            ),
            Some(h) => panic!(
                "a waker refused, kept after its process was dropped or \
                 polled on another thread: process {n} of generation {g}, \
                 its place here of generation {h}"
            ),
            None => panic!(
                "a waker refused: process {n} of generation {g} is past \
                 this thread's list, so another thread's"
            ),
        }
    }

    /// What names a process.
    #[derive(Clone, Copy)]
    pub enum Id {
        /// One whose waker `process` made, by the number it gave it and
        /// the generation of that number's place.
        Ours(usize, usize),
        /// One polled with a waker somebody else made, by that waker's
        /// data, which may be any value at all.
        Other(usize),
    }

    /// The processes. `process` numbers its own from 1, and each of
    /// them lies in a list at the place its number gives, so that a
    /// wait finds its process without hashing anything (issue 2089).
    /// A process of the runtime's own gives its number back when it is
    /// dropped, and `take` hands a number given back out again, cleared
    /// and a generation on, before it makes a new one. So the list
    /// reaches the most processes alive at once so far, and the places
    /// retired, not the most ever made, and does not shrink (issue
    /// 2093). The others lie in a map. No process can be in both.
    pub struct Procs {
        own: Vec<Slot>,
        other: BTreeMap<usize, Slot>,
        /// The numbers given back, to be handed out again.
        free: Vec<usize>,
        /// This thread's salt, once it has made a place.
        salt: Option<usize>,
    }

    impl Procs {
        pub const fn new() -> Self {
            Procs {
                own: Vec::new(),
                other: BTreeMap::new(),
                free: Vec::new(),
                salt: None,
            }
        }
        /// A list whose places start at generation `salt`.
        #[cfg(test)]
        pub fn salted(salt: usize) -> Self {
            Procs {
                salt: Some(salt),
                ..Procs::new()
            }
        }
        /// Give process `n` back: its record is cleared, so that the
        /// next process to take the number starts with no edge crossed
        /// and no wait completed, and the number is handed out again.
        /// Its place's generation goes up, so that a waker of the
        /// process kept after this is told from the next process's. `g`
        /// is the process's generation, which must be its place's: a
        /// number given back twice is refused. A place whose next
        /// generation would be its first again is retired instead.
        pub fn release(&mut self, n: usize, g: usize) {
            let first = self.salt.unwrap_or_default();
            let s = match self.own.get_mut(n) {
                Some(s) if s.gen == g && g <= GEN_LIMIT => s,
                s => refuse(s.map(|s| s.gen), n, g),
            };
            let next = (g + 1) & GEN_LIMIT;
            let retire = next == first;
            *s = Slot {
                gen: if retire { RETIRED } else { next },
                ..Slot::default()
            };
            if !retire {
                self.free.push(n);
            }
        }
        /// How many places the list holds.
        #[cfg(test)]
        pub fn places(&self) -> usize {
            self.own.len()
        }
        /// The numbers given back, which must each be there once.
        #[cfg(test)]
        pub fn free(&self) -> Vec<usize> {
            let mut f = self.free.clone();
            f.sort_unstable();
            let n = f.len();
            f.dedup();
            assert_eq!(f.len(), n, "a number given back twice");
            f
        }
        /// What is kept of process `p`, if anything is. One of the
        /// runtime's own always has a place, or is refused; one of
        /// somebody else's has none until a wait completes in it.
        pub fn get(&self, p: Id) -> Option<&Slot> {
            match p {
                Id::Ours(n, g) => {
                    let s = self.own.get(n);
                    alive(s, n, g);
                    s
                }
                Id::Other(data) => self.other.get(&data),
            }
        }
        /// The place for process `p`. `take` made it for one of the
        /// runtime's own; one of somebody else's is made here.
        pub fn slot(&mut self, p: Id) -> &mut Slot {
            match p {
                Id::Ours(n, g) => match self.own.get_mut(n) {
                    Some(s) if s.gen == g => s,
                    s => refuse(s.map(|s| s.gen), n, g),
                },
                Id::Other(data) => self.other.entry(data).or_default(),
            }
        }
        /// A number for a new process, and its place's generation: a
        /// number given back if there is one, else the next new one,
        /// whose place is made now at the thread's salt.
        /// No number past `NUM_MASK` is handed out: `take` refuses
        /// before the next number moves.
        pub fn take(&mut self) -> (usize, usize) {
            if let Some(n) = self.free.pop() {
                return (n, self.own[n].gen);
            }
            let n = NEXT.with(|next| {
                let i = next.get();
                assert!(
                    i <= NUM_MASK,
                    "a process refused: no number is left, {NUM_MASK} \
                     handed out on this thread, to processes alive at \
                     once or to places retired"
                );
                next.set(i + 1);
                i
            });
            let salt = *self.salt.get_or_insert_with(|| {
                salt_of(
                    THREADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                )
            });
            if n >= self.own.len() {
                self.own.resize_with(n + 1, || Slot {
                    gen: salt,
                    ..Slot::default()
                });
            }
            (n, self.own[n].gen)
        }
    }

    thread_local! {
        pub static TIME: Cell<u64> = const { Cell::new(0) };
        pub static NEXT: Cell<usize> = const { Cell::new(1) };
        /// Whether the reset is asserted. One for the design, as the
        /// default clock is one clock for the design; a register takes
        /// its initial value back at the next edge while it is set.
        pub static RESET: Cell<bool> = const { Cell::new(false) };
        /// How many `parallel!` groups are being polled.
        pub static PARALLEL: Cell<u32> = const { Cell::new(0) };
        /// The step at which the innermost group crossed its edge.
        pub static GROUP_EDGE: Cell<Option<u64>> = const { Cell::new(None) };
        /// Per process, its domain and the waits it completed in
        /// this step, so a wait in a group completes once per edge.
        pub static PROCS: RefCell<Procs> =
            const { RefCell::new(Procs::new()) };
        /// Drives scheduled this step, applied when it ends.
        pub static COMMITS: RefCell<Vec<std::rc::Rc<dyn super::Commit>>> =
            RefCell::new(Vec::new());
        pub static COMMITS_STATIC: RefCell<Vec<&'static dyn super::Commit>> =
            RefCell::new(Vec::new());
        /// Every register made, for the reset, which reaches a register
        /// whether or not anything drives it at the edge (issue 727).
        pub static REGS: RefCell<Vec<&'static dyn super::Reset>> =
            RefCell::new(Vec::new());
        /// The registers and memories whose unit answers the reset
        /// itself, by their cells: the reset leaves them to the unit's
        /// body (issues 878 and 966).
        pub static OWN_RESET: RefCell<std::collections::HashSet<usize>> =
            RefCell::new(std::collections::HashSet::new());
        /// Whether the process polled now is one of a unit that answers the
        /// reset itself: `own_reset` (issue 2237).
        pub static OWNED: Cell<bool> = const { Cell::new(false) };
        /// Every channel still held, for the same reason: a reset
        /// empties it whether or not anything sends or takes in the
        /// step (issue 729).
        pub static CHANS: RefCell<Vec<std::rc::Weak<dyn super::Reset>>> =
            RefCell::new(Vec::new());
        /// The clock and edge the process running now last crossed:
        /// what a register it drives latches on.
        pub static EDGE: Cell<Option<(Clk, super::Edge)>> =
            const { Cell::new(None) };
        /// The trace sink, told the step number when a step ends.
        pub static TRACER: RefCell<Option<Box<dyn FnMut(u64)>>> =
            RefCell::new(None);
    }
}

/// Schedule a drive for the end of the step.
fn commit(c: Rc<dyn Commit>) {
    clock::COMMITS.with(|v| v.borrow_mut().push(c))
}
/// A register's drive: its cell lives as long as the program.
fn commit_static(c: &'static dyn Commit) {
    clock::COMMITS_STATIC.with(|v| v.borrow_mut().push(c))
}

/// Enter a `parallel!` group for one poll. Returns what to hand back to
/// `leave_group`.
fn enter_group() -> Option<u64> {
    clock::PARALLEL.with(|p| p.set(p.get() + 1));
    clock::GROUP_EDGE.with(|g| g.replace(None))
}
fn leave_group(saved: Option<u64>) {
    clock::PARALLEL.with(|p| p.set(p.get() - 1));
    clock::GROUP_EDGE.with(|g| g.set(saved));
}

fn clk_of<C: Clock>() -> clock::Clk {
    clock::Clk {
        id: std::any::TypeId::of::<C>(),
        period: C::PERIOD,
        phase: C::PHASE,
    }
}

/// The current time step. For testbenches and traces.
pub fn now() -> u64 {
    clock::TIME.with(|t| t.get())
}

/// A wait for a clock edge: rising or falling, of a named clock, or,
/// for an operator's cycle, the rising edge of whatever clock the
/// process is in.
#[must_use = "a wait does nothing until it is awaited"]
pub struct Tick {
    clk: Option<clock::Clk>,
    edge: Edge,
}

/// One cycle of the process's clock, unconditionally. Operators and
/// `cycles(n)` use this.
pub fn tick() -> Tick {
    Tick {
        clk: None,
        edge: Edge::Rising,
    }
}

/// The next rising edge of clock `C`. The wait a process makes once
/// per iteration before it reads state; `C::rising()` is the same.
pub fn rising<C: Clock>() -> Tick {
    Tick {
        clk: Some(clk_of::<C>()),
        edge: Edge::Rising,
    }
}

/// The next falling edge of clock `C`; `C::falling()` is the same.
pub fn falling<C: Clock>() -> Tick {
    Tick {
        clk: Some(clk_of::<C>()),
        edge: Edge::Falling,
    }
}

/// The next edge, of the kind `edge` makes, at which `cond` holds:
/// `until(C::rising, || ..)` or `until(C::falling, || ..)`. The
/// condition reads state, plainly, and is asked once per edge.
pub async fn until(edge: impl Fn() -> Tick, mut cond: impl FnMut() -> bool) {
    loop {
        edge().await;
        if cond() {
            return;
        }
    }
}

impl Future for Tick {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let p = id_of(cx.waker());
        let key = &*self as *const Tick as usize;
        let now = now();
        // What the process has crossed, and whether this wait has not
        // completed in it at this step.
        let (proc_, fresh) = clock::PROCS.with(|m| match m.borrow().get(p) {
            Some(s) => (s.proc_, !s.done(key, now)),
            None => (None, true),
        });
        // An operator's cycle is in the process's own clock; a process
        // that has crossed no edge yet is in the default clock.
        let clk = self
            .clk
            .or(proc_.map(|q| q.clk))
            .unwrap_or_else(clk_of::<DefaultClock>);
        let crossed = proc_
            .map(|q| q.clk == clk && q.edge == now)
            .unwrap_or(false);
        let grouped = clock::PARALLEL.with(|g| g.get()) > 0;
        if !crossed && clk.edge_at(now, self.edge) {
            clock::PROCS.with(|m| {
                let mut m = m.borrow_mut();
                let s = m.slot(p);
                s.proc_ = Some(clock::Proc { clk, edge: now });
                s.complete(key, now);
            });
            if grouped {
                clock::GROUP_EDGE.with(|g| g.set(Some(now)));
            }
            clock::EDGE.with(|e| e.set(Some((clk, self.edge))));
            return Poll::Ready(());
        }
        // Inside a group whose edge was crossed at this step, the other
        // waits of the group complete at it too, each once.
        let group_here =
            grouped && clock::GROUP_EDGE.with(|g| g.get()) == Some(now);
        if group_here && crossed && fresh {
            clock::PROCS.with(|m| m.borrow_mut().slot(p).complete(key, now));
            clock::EDGE.with(|e| e.set(Some((clk, self.edge))));
            return Poll::Ready(());
        }
        Poll::Pending
    }
}

/// An edge that is a number of clocks after the one the process has just
/// crossed, counted from where this is made and not from where it is
/// awaited. What the value of an operation waits for (issue 2252).
///
/// Its process has to be polled at every edge it is not held at, as the
/// executor polls it, since nothing wakes a process here.
pub(crate) struct After {
    wait: Tick,
    due: u64,
}

impl After {
    /// The edge `clocks` after this one, of the clock and the kind the
    /// process running now last crossed.
    #[track_caller]
    pub(crate) fn clocks(clocks: u64) -> Self {
        let now = now();
        let here = clock::EDGE.with(|e| e.get());
        let Some((clk, edge)) = here.filter(|(c, e)| c.edge_at(now, *e)) else {
            panic!(
                "an operation starts at an edge of a clock: wait for one \
                 before it is called"
            )
        };
        After {
            wait: Tick {
                clk: Some(clk),
                edge,
            },
            due: now + clocks * clk.period,
        }
    }
}

impl Future for After {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let now = now();
        let p = id_of(cx.waker());
        let proc_ =
            clock::PROCS.with(|m| m.borrow().get(p).and_then(|s| s.proc_));
        // A process that has crossed no edge is in no clock yet, so it could
        // be of any.
        let Some(crossed) = proc_ else {
            panic!(
                "the value of an operation is awaited in a process that has \
                 crossed no edge of a clock yet: wait for one first"
            )
        };
        assert!(
            self.wait.clk == Some(crossed.clk),
            "the value of an operation is awaited in another clock than the \
             one it was made in"
        );
        if now < self.due {
            return Poll::Pending;
        }
        // A process that has crossed an edge in this step goes on. One that
        // has not crosses the next there is, this one or a later one, so that
        // it goes on at an edge and a wait after this one is for another.
        // That is so where the value comes now, and where it came while the
        // process was held, as `drive` holds a call.
        if crossed.edge == now {
            // What it does next is at that edge, also where a process of
            // another clock has been polled since it crossed it: a register
            // it drives latches there, and an operation it starts counts from
            // there.
            let edge = if crossed.clk.edge_at(now, Edge::Rising) {
                Edge::Rising
            } else {
                Edge::Falling
            };
            clock::EDGE.with(|e| e.set(Some((crossed.clk, edge))));
            return Poll::Ready(());
        }
        Pin::new(&mut self.wait).poll(cx)
    }
}

/// A process started at this step's edge of `C`: an invocation of a
/// pipeline, whose first wait is then the next edge and not this one.
pub(crate) fn process_in<C: Clock>() -> Process {
    let w = process();
    let p = id_of(&w);
    let clk = clk_of::<C>();
    let proc_ = Some(clock::Proc { clk, edge: now() });
    clock::PROCS.with(|m| m.borrow_mut().slot(p).proc_ = proc_);
    w
}

/// The table of the wakers `process` makes. None of them wakes
/// anything, and the runtime knows its own by this table.
///
/// It is known by its address. It is a `static`, which is one thing in
/// a program, where a `const` could be many; the runtime relies on no
/// linker folding it into another table of the same contents, as
/// folding identical data and code (`--icf=all`) might. Nothing in
/// this tree asks a linker to fold.
static PROCESS: RawWakerVTable =
    RawWakerVTable::new(clone_process, ignore, ignore, ignore);

fn clone_process(data: *const ()) -> RawWaker {
    RawWaker::new(data, &PROCESS)
}

fn ignore(_: *const ()) {}

/// The process a waker names.
fn id_of(w: &Waker) -> clock::Id {
    let data = w.data().addr();
    if std::ptr::eq(w.vtable(), &PROCESS) {
        clock::Id::Ours(data & clock::NUM_MASK, data >> clock::GEN_SHIFT)
    } else {
        clock::Id::Other(data)
    }
}

/// A process of the runtime's own: the waker that names it, held for
/// as long as the process lives. Dropping it gives the number back to
/// be handed out again, cleared and a generation on (issue 2093).
///
/// A clone of the waker kept after this is dropped carries the old
/// generation, and a wait polled with it is refused, in every build. One
/// polled on another thread, whose places start at another generation,
/// is refused too, but only as best effort: `clock::salt_of` says what
/// lets it through. Nothing in the runtime keeps a clone: a waker is
/// lent to a `Context` for one poll, and the waits read its data and
/// table, never storing it.
///
/// It is neither `Send` nor `Sync`: the list it gives its number back
/// to is its thread's, and a drop on another thread would give the
/// number to that thread's list instead. The check below fails to
/// compile if it ever is either.
pub(crate) struct Process(Waker, std::marker::PhantomData<*const ()>);

// A process belongs to the thread that made it, since the list it
// gives its number back to is that thread's: it must be neither
// `Send` nor `Sync`, or a drop on another thread would give the
// number to the wrong list (issue 2093). Each trait below is
// ambiguous for a type that is `Send` (or `Sync`), so that the
// check fails to compile then.
#[allow(dead_code)]
trait AmbiguousIfSend<A> {
    fn some_item() {}
}
impl<T: ?Sized> AmbiguousIfSend<()> for T {}
impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
#[allow(dead_code)]
trait AmbiguousIfSync<A> {
    fn some_item() {}
}
impl<T: ?Sized> AmbiguousIfSync<()> for T {}
impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
const _: fn() = || {
    let _ = <Process as AmbiguousIfSend<_>>::some_item;
    let _ = <Process as AmbiguousIfSync<_>>::some_item;
};

impl std::ops::Deref for Process {
    type Target = Waker;
    fn deref(&self) -> &Waker {
        &self.0
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let clock::Id::Ours(n, g) = id_of(&self.0) {
            // At a thread's end the list may be gone already; then
            // nothing is lost but the place. Nothing in the runtime drops
            // a process while it holds the list, so a borrow refused here
            // is a fault, said in a debug build unless a panic is under
            // way already; the place is kept, not given back uncleared.
            let _ = clock::PROCS.try_with(|m| match m.try_borrow_mut() {
                Ok(mut m) => m.release(n, g),
                Err(_) => debug_assert!(
                    std::thread::panicking(),
                    "process {n} dropped while the list of processes is held"
                ),
            });
        }
    }
}

/// A process: a waker that names it. It never wakes anything, because
/// the executor polls everything every cycle; its data is the process
/// id, a number given back if there is one, else the next new one.
fn process() -> Process {
    let (n, gen) = clock::PROCS.with(|m| m.borrow_mut().take());
    let id = n | gen << clock::GEN_SHIFT;
    let data: *const () = std::ptr::without_provenance(id);
    // Safety: no function of the table reads the data.
    Process(
        unsafe { Waker::from_raw(RawWaker::new(data, &PROCESS)) },
        std::marker::PhantomData,
    )
}

/// How many places the list of processes holds, for the tests.
#[cfg(test)]
pub(crate) fn process_places() -> usize {
    clock::PROCS.with(|m| m.borrow().places())
}

/// The numbers given back, each once, for the tests.
#[cfg(test)]
pub(crate) fn process_free() -> Vec<usize> {
    clock::PROCS.with(|m| m.borrow().free())
}

/// Every number handed out on this thread so far, for the tests.
#[cfg(test)]
pub(crate) fn process_numbers() -> Vec<usize> {
    (1..clock::NEXT.with(|n| n.get())).collect()
}

/// Run `f` on a thread of its own, so that it starts with a list of
/// processes no earlier test has filled, whatever thread the test
/// harness gives the test.
#[cfg(test)]
pub(crate) fn on_a_fresh_thread(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().expect("the test's thread")
}

/// End the step: apply every drive scheduled in it, then advance time.
fn advance() {
    let drives = clock::COMMITS.with(|c| std::mem::take(&mut *c.borrow_mut()));
    for d in drives {
        d.apply()
    }
    let drives =
        clock::COMMITS_STATIC.with(|c| std::mem::take(&mut *c.borrow_mut()));
    for d in drives {
        d.apply()
    }
    // While the reset is asserted, every register whose edge this is
    // goes back, whether or not its process drove it: the netlist's
    // `if (rst)` is in every clocked block, around every enable
    // (issue 727).
    let t = now();
    if reset() {
        clock::REGS.with(|r| r.borrow().iter().for_each(|c| c.reset_at(t)));
        // And every channel empties at its edge, a channel no longer
        // held being forgotten (issue 729).
        clock::CHANS.with(|c| {
            c.borrow_mut().retain(|w| match w.upgrade() {
                Some(c) => {
                    c.reset_at(t);
                    true
                }
                None => false,
            })
        });
    }
    clock::TRACER.with(|tr| {
        if let Some(f) = tr.borrow_mut().as_mut() {
            f(t)
        }
    });
    clock::TIME.with(|t| t.set(t.get() + 1))
}

// ---------------------------------------------------------------------
// Driving a design

/// Run a future for a number of time steps: one poll per step. Returns
/// whether it completed, which a unit never does, because a unit loops.
/// A step is a tick, so with the default clock, of period 2, a cycle
/// is two steps.
pub fn run_for<F: Future<Output = ()>>(f: F, steps: usize) -> bool {
    let mut f = Box::pin(f);
    let w = process();
    let mut cx = Context::from_waker(&w);
    for _ in 0..steps {
        let done = f.as_mut().poll(&mut cx).is_ready();
        advance();
        if done {
            return true;
        }
    }
    false
}

/// One step.
pub fn step<F: Future<Output = ()>>(f: F) -> bool {
    run_for(f, 1)
}

/// One step with no process: the drives made so far commit. What a
/// value-level example calls between a send and a receive, since a
/// channel, like a register, shows a drive at the next edge.
pub fn settle() {
    advance()
}

/// A design being run one time step at a time, so a testbench can look
/// at its wires between steps. Clone the reading ends you want to watch
/// before starting it, because starting it borrows the top. It is
/// neither `Send` nor `Sync`: its process belongs to the thread that made
/// it (issue 2093).
pub struct Running<F: Future<Output = ()>> {
    f: Pin<Box<F>>,
    w: Process,
    done: bool,
}

impl<F: Future<Output = ()>> Running<F> {
    /// Take a design, joined into one future, and hold it ready to
    /// be stepped.
    pub fn new(f: F) -> Self {
        Running {
            f: Box::pin(f),
            w: process(),
            done: false,
        }
    }

    /// Run the current tick, then advance. Returns whether the design
    /// has finished, which a unit never does.
    pub fn step(&mut self) -> bool {
        if self.done {
            return true;
        }
        let mut cx = Context::from_waker(&self.w);
        self.done = self.f.as_mut().poll(&mut cx).is_ready();
        advance();
        self.done
    }

    /// One cycle of the default clock: its period in ticks.
    pub fn cycle(&mut self) -> bool {
        for _ in 0..DefaultClock::PERIOD {
            if self.step() {
                return true;
            }
        }
        false
    }
}

/// Elaborate the design a configuration names and run it for a number
/// of time steps, which is enough for a `main` to reach the design
/// through nothing but the configuration and read its registers with
/// `get` afterwards. The netlist is `#[lower]`'s, written by the
/// unit's `lowered`.
pub fn simulate<C: Config>(steps: usize) -> C::Top {
    let mut top = C::top();
    run_for(top.run((), ()), steps);
    top
}

/// Elaborate and run one step: half a cycle of the default clock.
pub fn elaborate<C: Config>() -> C::Top {
    simulate::<C>(1)
}

// ---------------------------------------------------------------------
// Tracing

/// Waveforms. A signal's name is the field it lives in, the hierarchy
/// is the nesting of units, and a testbench names what it holds when it
/// adds it. `#[derive(Trace)]` on a unit registers every field; the
/// ends of wires and channels and registers know how to register
/// themselves, and plain values register nothing. The sink is
/// FST, which the build's waveforms use, or VCD, which is text; Surfer
/// and GTKWave open both, and `Wave::from_env` takes whichever the
/// environment names, `TXHDL_FST` first.
pub mod trace {
    use super::{clock, now, Clock, In, Mem, Out, Reg, Rx, Tx};
    use crate::types::Value;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::marker::PhantomData;
    use std::rc::Rc;

    /// A place in the hierarchy: a dotted path.
    pub struct Scope(String);

    impl Scope {
        /// The top of a hierarchy, under the name given.
        pub fn new(name: &str) -> Self {
            Scope(name.to_string())
        }
        /// A scope one level in, for a field or a nested unit.
        pub fn child(&self, name: &str) -> Scope {
            Scope(format!("{}.{}", self.0, name))
        }
        /// The dotted path, which is what a waveform shows.
        pub fn path(&self) -> &str {
            &self.0
        }
    }

    /// What a probe is on: state, or one end of a wire or channel. A
    /// netlist needs the kind; a waveform does not.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Kind {
        /// A register: state that latches on an edge.
        Reg,
        /// The driving end of a wire.
        Out,
        /// The reading end of a wire.
        In,
        /// The sending end of a channel.
        Tx,
        /// The receiving end of a channel.
        Rx,
        /// A memory: state with an address, untraced.
        Mem,
        /// A wire kept as a field, for looking at.
        Wire,
        /// A pad, a pin driven from both sides: a port that a unit of
        /// units passes to a foreign module and nothing else reads.
        Pad,
    }

    /// One traced signal: where it is, how wide, what it is, which
    /// shared cell it is on (so the two ends of one wire match), and
    /// how to read it.
    pub struct Probe {
        /// Where it is, as a dotted path through the hierarchy.
        pub path: String,
        /// How many bits it carries.
        pub width: usize,
        /// What it is: state, or one end of a wire or channel.
        pub kind: Kind,
        /// The shared cell it sits on, as an address. Two probes on
        /// one wire share it, which is how the two ends of a wire
        /// are recognised as one net.
        pub cell: usize,
        /// How to read it now, as bits in VCD's alphabet.
        pub sample: Box<dyn Fn() -> String>,
        /// For an enum, its variants by index, so a viewer can name
        /// the value.
        pub names: Option<&'static [&'static str]>,
    }

    thread_local! {
        static PROBES: RefCell<Vec<Probe>> = const { RefCell::new(Vec::new()) };
        /// The memories met while `memories` walks a unit, by path and
        /// cell; `None` the rest of the time, so tracing is unchanged.
        static MEMS: RefCell<Option<Vec<(String, usize)>>> =
            const { RefCell::new(None) };
    }

    /// Every memory under `t`, by its dotted path under `name` and its
    /// cell, as an address. A memory registers no probe, since it is
    /// not traced; this is how the reset finds a unit's own memories
    /// (issue 966). The probes the walk registers are thrown away.
    pub fn memories(name: &str, t: &impl Traceable) -> Vec<(String, usize)> {
        let saved = MEMS.with(|m| m.replace(Some(Vec::new())));
        let _ = collect(name, t);
        MEMS.with(|m| m.replace(saved)).unwrap_or_default()
    }

    /// Trace the reset, for every run and whether or not anything
    /// asserts it.
    ///
    /// The netlist gives a module a port for the reset, and the
    /// testbench generator reads each port's value from the trace by
    /// name, so a trace without it leaves every co-simulation with a
    /// port it cannot drive. A run that never asserts it records a
    /// signal that is low throughout, which is what a testbench then
    /// holds it at.
    fn probe_reset() {
        PROBES.with(|p| {
            let mut p = p.borrow_mut();
            if p.iter().any(|q| q.path == super::RESET_NAME) {
                return;
            }
            p.push(Probe {
                path: super::RESET_NAME.to_string(),
                width: 1,
                kind: Kind::In,
                cell: 0,
                sample: Box::new(|| {
                    if super::reset() {
                        "1".to_string()
                    } else {
                        "0".to_string()
                    }
                }),
                names: None,
            })
        })
    }

    /// Register a signal. What the `Traceable` impls call.
    pub fn probe(
        scope: &Scope,
        width: usize,
        kind: Kind,
        cell: usize,
        sample: Box<dyn Fn() -> String>,
    ) {
        probe_named(scope, width, kind, cell, sample, None)
    }

    /// Register a signal with the names of its values, if it has them.
    pub fn probe_named(
        scope: &Scope,
        width: usize,
        kind: Kind,
        cell: usize,
        sample: Box<dyn Fn() -> String>,
        names: Option<&'static [&'static str]>,
    ) {
        PROBES.with(|p| {
            p.borrow_mut().push(Probe {
                path: scope.0.clone(),
                width,
                kind,
                cell,
                sample,
                names,
            })
        })
    }

    /// Run a walk on an empty registry and hand back what it
    /// registered, leaving whatever was there before. The netlist uses
    /// it.
    pub fn collect(name: &str, t: &impl Traceable) -> Vec<Probe> {
        let saved = PROBES.with(|p| std::mem::take(&mut *p.borrow_mut()));
        t.trace(&Scope::new(name));
        PROBES.with(|p| std::mem::replace(&mut *p.borrow_mut(), saved))
    }

    /// Something with signals to register under a scope.
    pub trait Traceable {
        /// Register every signal this holds, under `scope`. A unit's
        /// derive calls it on each field, one scope further in, so
        /// the hierarchy of a waveform is the nesting of units.
        fn trace(&self, scope: &Scope);
        /// Register it as the field `name` of `scope`. One signal or a
        /// unit is the child of that name; an array of registers is
        /// `name_0` onward beside it (issue 594).
        fn trace_as(&self, scope: &Scope, name: &str) {
            self.trace(&scope.child(name));
        }
    }

    impl<T: Traceable, const N: usize> Traceable for super::Units<T, N> {
        fn trace(&self, scope: &Scope) {
            for (i, u) in self.0.iter().enumerate() {
                u.trace(&scope.child(&i.to_string()));
            }
        }
        fn trace_as(&self, scope: &Scope, name: &str) {
            for (i, u) in self.0.iter().enumerate() {
                u.trace(&scope.child(&format!("{name}_{i}")));
            }
        }
    }

    impl<T: Value + 'static, const N: usize, C: Clock> Traceable
        for super::Regs<T, N, C>
    {
        fn trace(&self, scope: &Scope) {
            for (i, r) in self.0.iter().enumerate() {
                r.trace(&scope.child(&i.to_string()));
            }
        }
        fn trace_as(&self, scope: &Scope, name: &str) {
            for (i, r) in self.0.iter().enumerate() {
                r.trace(&scope.child(&format!("{name}_{i}")));
            }
        }
    }

    /// Each memory says where it is, under its own name, as one
    /// [`Mem`] field does (issue 1845).
    impl<T: Copy + 'static, const D: usize, const N: usize, C: Clock> Traceable
        for super::Mems<T, D, N, C>
    {
        fn trace(&self, scope: &Scope) {
            for (i, m) in self.0.iter().enumerate() {
                m.trace(&scope.child(&i.to_string()));
            }
        }
        fn trace_as(&self, scope: &Scope, name: &str) {
            for (i, m) in self.0.iter().enumerate() {
                m.trace(&scope.child(&format!("{name}_{i}")));
            }
        }
    }

    impl<T: Value + 'static, C: Clock> Traceable for Reg<T, C> {
        fn trace(&self, scope: &Scope) {
            let r = self.0;
            let cell = r as *const super::RegCell<T> as usize;
            let f = Box::new(move || r.cur.get().vcd());
            probe_named(scope, T::WIDTH, Kind::Reg, cell, f, T::names());
            parts(scope, Kind::Reg, cell, move || r.cur.get());
        }
    }

    /// A compound value is also one signal per field, under the value's
    /// name, so a viewer shows a struct as its fields.
    fn parts<T: Value + 'static>(
        scope: &Scope,
        kind: Kind,
        cell: usize,
        get: impl Fn() -> T + Clone + 'static,
    ) {
        for (i, part) in get().parts().into_iter().enumerate() {
            let g = get.clone();
            let f = Box::new(move || g().parts()[i].bits.clone());
            let s = scope.child(part.name);
            probe_named(&s, part.width, kind, cell, f, part.names);
        }
    }
    impl<T: Value + 'static, C: Clock> Traceable for In<T, C> {
        fn trace(&self, scope: &Scope) {
            let c = self.0.clone();
            let cell = Rc::as_ptr(&self.0) as usize;
            let f = Box::new(move || c.get().vcd());
            probe_named(scope, T::WIDTH, Kind::In, cell, f, T::names());
            let c = self.0.clone();
            parts(scope, Kind::In, cell, move || c.get());
        }
    }
    impl<T: Value + 'static, C: Clock> Traceable for Out<T, C> {
        fn trace(&self, scope: &Scope) {
            let c = self.0.clone();
            let cell = Rc::as_ptr(&self.0) as usize;
            let f = Box::new(move || c.get().vcd());
            probe_named(scope, T::WIDTH, Kind::Out, cell, f, T::names());
            let c = self.0.clone();
            parts(scope, Kind::Out, cell, move || c.get());
        }
    }
    /// A pad traces as nothing, since the simulation carries nothing on
    /// it; what is on the pins is the foreign module's business.
    impl<T: Copy + 'static, C: Clock> Traceable for super::Pad<T, C> {
        fn trace(&self, _scope: &Scope) {}
    }
    /// A wire field traces as an output does: a wire, under the unit.
    impl<T: Value + 'static, C: Clock> Traceable for super::Wire<T, C> {
        fn trace(&self, scope: &Scope) {
            let c = self.0.clone();
            let cell = Rc::as_ptr(&self.0) as usize;
            let f = Box::new(move || c.get().vcd());
            probe_named(scope, T::WIDTH, Kind::Out, cell, f, T::names());
            let c = self.0.clone();
            parts(scope, Kind::Out, cell, move || c.get());
        }
    }
    /// A channel is six signals: data, valid and ready, on the
    /// receiver's side and on the sender's.
    #[rustfmt::skip]
    impl<T: Value + super::Transaction + 'static, C: Clock> Traceable
        for Rx<T, C>
    {
        fn trace(&self, scope: &Scope) {
            channel(&self.0, scope, Kind::Rx)
        }
    }
    #[rustfmt::skip]
    impl<T: Value + super::Transaction + 'static, C: Clock> Traceable
        for Tx<T, C>
    {
        fn trace(&self, scope: &Scope) {
            channel(&self.0, scope, Kind::Tx)
        }
    }
    /// A channel is six signals: on the receiver's side the head of
    /// the buffer, `rx_data` and `rx_valid`, and the take, `rx_ready`;
    /// on the sender's side the offer, `tx_data` and `tx_valid`, and
    /// the room, `tx_ready`. Each side is what a lowered unit's port
    /// of that kind sees and drives.
    fn channel<T: Value + Copy + Default + 'static>(
        c: &Rc<super::ChanCell<T>>,
        scope: &Scope,
        kind: Kind,
    ) {
        let cell = Rc::as_ptr(c) as usize;
        let head =
            |c: &Rc<super::ChanCell<T>>| c.head.get().unwrap_or_default();
        let (a, b, d) = (c.clone(), c.clone(), c.clone());
        let rx_data = Box::new(move || head(&a).vcd());
        let rx_valid = Box::new(move || b.head.get().is_some().vcd());
        let rx_ready = Box::new(move || d.taking().vcd());
        let s = scope.child("rx_data");
        probe_named(&s, T::WIDTH, kind, cell, rx_data, T::names());
        probe(&scope.child("rx_valid"), 1, kind, cell, rx_valid);
        probe(&scope.child("rx_ready"), 1, kind, cell, rx_ready);
        let p = c.clone();
        parts(&scope.child("rx_data"), kind, cell, move || head(&p));
        let (a, b, d) = (c.clone(), c.clone(), c.clone());
        let tx_data = Box::new(move || a.offered.get().vcd());
        let tx_valid = Box::new(move || b.offering().vcd());
        let tx_ready = Box::new(move || d.tail.get().is_none().vcd());
        let s = scope.child("tx_data");
        probe_named(&s, T::WIDTH, kind, cell, tx_data, T::names());
        probe(&scope.child("tx_valid"), 1, kind, cell, tx_valid);
        probe(&scope.child("tx_ready"), 1, kind, cell, tx_ready);
        let p = c.clone();
        parts(&scope.child("tx_data"), kind, cell, move || p.offered.get());
    }
    /// A memory is not traced; its ports are. It says where it is only
    /// to `memories`.
    impl<T: Copy, const N: usize, C: Clock> Traceable for Mem<T, N, C> {
        fn trace(&self, scope: &Scope) {
            let cell = std::rc::Rc::as_ptr(&self.0) as *const () as usize;
            MEMS.with(|m| {
                if let Some(found) = m.borrow_mut().as_mut() {
                    found.push((scope.path().to_string(), cell));
                }
            });
        }
    }
    /// Plain values in a unit are constants, and register nothing.
    macro_rules! untraced {
        ($($t:ty),*) => {
            $( impl Traceable for $t {
                fn trace(&self, _: &Scope) {}
            } )*
        };
    }
    untraced!(u8, u16, u32, u64, u128, usize, bool, &'static str);
    untraced!(crate::types::Bit, crate::types::Logic);
    impl<const N: usize, const L: usize> Traceable for crate::types::U<N, L> {
        fn trace(&self, _: &Scope) {}
    }
    impl<T> Traceable for PhantomData<T> {
        fn trace(&self, _: &Scope) {}
    }

    /// A VCD writer. Add what to watch, then `start`; from then on every
    /// tick writes its changes, at the tick's end, when the values the
    /// tick drove have committed. A clock is a level, high from its
    /// rising edge to its falling one.
    pub struct Vcd {
        out: Box<dyn Write>,
        clocks: Vec<(String, fn(u64) -> bool)>,
    }

    impl Vcd {
        /// A writer that will put its VCD on `out`.
        pub fn new(out: impl Write + 'static) -> Self {
            Vcd {
                out: Box::new(out),
                clocks: Vec::new(),
            }
        }
        /// A writer on the file `TXHDL_VCD` names, or none. An example
        /// that prints keeps printing; the document build sets the
        /// variable and takes the file as well.
        pub fn from_env() -> Option<Vcd> {
            let path = std::env::var("TXHDL_VCD").ok()?;
            let f = std::fs::File::create(&path).expect("TXHDL_VCD file");
            Some(Vcd::new(std::io::BufWriter::new(f)))
        }
        /// Trace a clock, as the one-bit signal it is: high from a
        /// rising edge to the falling one.
        pub fn clock<C: Clock>(&mut self) {
            self.clocks.push((C::NAME.to_string(), C::high_at));
        }
        /// Trace something under a name of the testbench's choosing.
        pub fn add(&mut self, name: &str, t: &impl Traceable) {
            t.trace(&Scope::new(name))
        }
        /// Write the header and start recording.
        pub fn start(mut self) {
            probe_reset();
            let probes: Vec<Probe> =
                PROBES.with(|p| std::mem::take(&mut *p.borrow_mut()));
            let ids: Vec<String> =
                (0..self.clocks.len() + probes.len()).map(id).collect();
            let (cids, pids) = ids.split_at(self.clocks.len());
            let (cids, pids) = (cids.to_vec(), pids.to_vec());
            let o = &mut self.out;
            writeln!(o, "$timescale 1ns $end").unwrap();
            writeln!(o, "$scope module clocks $end").unwrap();
            for ((name, _), id) in self.clocks.iter().zip(&cids) {
                writeln!(o, "$var wire 1 {id} {name} $end").unwrap();
            }
            writeln!(o, "$upscope $end").unwrap();
            let mut tree = Node::default();
            for (i, p) in probes.iter().enumerate() {
                tree.insert(&p.path, i);
            }
            tree.write(o, &probes, &pids);
            writeln!(o, "$enddefinitions $end").unwrap();
            // Initial values.
            let mut last: Vec<String> = Vec::new();
            writeln!(o, "$dumpvars").unwrap();
            for id in &cids {
                writeln!(o, "0{id}").unwrap();
            }
            for (p, id) in probes.iter().zip(&pids) {
                let v = (p.sample)();
                write_value(o, p.width, &v, id);
                last.push(v);
            }
            writeln!(o, "$end").unwrap();
            let clocks = std::mem::take(&mut self.clocks);
            let mut clast: Vec<bool> = vec![false; clocks.len()];
            let mut out = self.out;
            clock::TRACER.with(|tr| {
                *tr.borrow_mut() = Some(Box::new(move |t: u64| {
                    // The tick's end: the clocks as they stand and every
                    // value the tick's drives committed.
                    writeln!(out, "#{t}").unwrap();
                    for (i, ((_, high), id)) in
                        clocks.iter().zip(&cids).enumerate()
                    {
                        let h = high(t);
                        if h != clast[i] {
                            writeln!(out, "{}{id}", if h { 1 } else { 0 })
                                .unwrap();
                            clast[i] = h;
                        }
                    }
                    for (i, (p, id)) in probes.iter().zip(&pids).enumerate() {
                        let v = (p.sample)();
                        if v != last[i] {
                            write_value(&mut out, p.width, &v, id);
                            last[i] = v;
                        }
                    }
                }))
            });
            let _ = now;
        }
    }

    /// A trace kept in memory, for a test or a replay that compares a
    /// run against something else: the probes given, sampled at the end
    /// of every step, where and when a VCD samples them (issue 2112).
    /// What a sender drives, `tx_valid` and `tx_data`, and what a
    /// receiver drives, `rx_ready`, are pulses of the step they are
    /// asserted in, and only the trace sink sees them there: a read
    /// after the step has returned is already the next step's. The
    /// buffer's own state, `rx_valid`, `rx_data` and `tx_ready`, is a
    /// level, which a probe read between steps gives as well. It is the
    /// one trace sink, as a waveform is, so it refuses to start while
    /// another is recording, and `stop` ends it as it ends one.
    pub struct Kept(Rc<RefCell<Vec<(u64, Vec<String>)>>>, Vec<String>);

    impl Kept {
        /// The bits the probe at `path` held at the end of step `t`, in
        /// VCD's alphabet, or `None` before that step or for a path no
        /// probe has.
        pub fn at(&self, t: u64, path: &str) -> Option<String> {
            let i = self.1.iter().position(|p| p == path)?;
            let steps = self.0.borrow();
            // The last sample of the step, as a waveform keeps it.
            let (_, row) = steps.iter().rfind(|(s, _)| *s == t)?;
            Some(row[i].clone())
        }
    }

    /// Keep `probes` in memory from now on: every step's end, each
    /// probe's bits. For tests and replays; a run writing a waveform
    /// cannot keep one too, since both are the one trace sink.
    pub fn keep(probes: Vec<Probe>) -> Kept {
        let steps = Rc::new(RefCell::new(Vec::new()));
        let paths = probes.iter().map(|p| p.path.clone()).collect();
        let sink = steps.clone();
        clock::TRACER.with(|tr| {
            assert!(
                tr.borrow().is_none(),
                "a trace is already recording; `stop` it before `keep`"
            );
            *tr.borrow_mut() = Some(Box::new(move |t: u64| {
                if t != u64::MAX {
                    let row = probes.iter().map(|p| (p.sample)()).collect();
                    sink.borrow_mut().push((t, row));
                }
            }))
        });
        Kept(steps, paths)
    }

    /// Stop recording, so the sink is finished and flushed. The sink is
    /// called with `u64::MAX` whatever its format: an FST writes its tail
    /// then, and a VCD writes it as its last time stamp,
    /// `#18446744073709551615`.
    pub fn stop() {
        clock::TRACER.with(|tr| {
            if let Some(f) = tr.borrow_mut().as_mut() {
                f(u64::MAX)
            }
        });
        clock::TRACER.with(|tr| *tr.borrow_mut() = None)
    }

    fn write_value(o: &mut dyn Write, width: usize, v: &str, id: &str) {
        if width == 1 {
            writeln!(o, "{v}{id}").unwrap()
        } else {
            writeln!(o, "b{v} {id}").unwrap()
        }
    }

    /// A VCD identifier: printable ASCII from `!`, base 94.
    fn id(mut i: usize) -> String {
        let mut s = String::new();
        loop {
            s.insert(0, (b'!' + (i % 94) as u8) as char);
            i /= 94;
            if i == 0 {
                return s;
            }
        }
    }

    /// The scope tree, built from dotted paths.
    #[derive(Default)]
    struct Node {
        children: BTreeMap<String, Node>,
        vars: Vec<usize>,
    }

    impl Node {
        fn insert(&mut self, path: &str, i: usize) {
            let mut node = self;
            let parts: Vec<&str> = path.split('.').collect();
            for part in &parts[..parts.len() - 1] {
                node = node.children.entry(part.to_string()).or_default();
            }
            node.vars.push(i);
        }
        fn write(&self, o: &mut dyn Write, probes: &[Probe], ids: &[String]) {
            for &i in &self.vars {
                let leaf = probes[i].path.rsplit('.').next().unwrap();
                writeln!(
                    o,
                    "$var wire {} {} {leaf} $end",
                    probes[i].width, ids[i]
                )
                .unwrap();
            }
            for (name, child) in &self.children {
                writeln!(o, "$scope module {name} $end").unwrap();
                child.write(o, probes, ids);
                writeln!(o, "$upscope $end").unwrap();
            }
        }
    }

    /// An FST writer: the same probes as [`Vcd`], compressed, which the
    /// viewer and the converters read as readily as VCD. `Wave::from_env`
    /// picks it when `TXHDL_FST` names a file. A compound value is one
    /// bit vector, and one signal per field beside it; the format's
    /// string variables are not in the writer used.
    pub struct Fst {
        path: String,
        clocks: Vec<(String, fn(u64) -> bool)>,
    }

    impl Fst {
        /// A writer that will put its FST at `path`.
        pub fn new(path: impl Into<String>) -> Self {
            Fst {
                path: path.into(),
                clocks: Vec::new(),
            }
        }
        /// Draw a clock in the waveform beside the signals, so a
        /// reader can see which edge each change belongs to.
        pub fn clock<C: Clock>(&mut self) {
            self.clocks.push((C::NAME.to_string(), C::high_at));
        }
        /// Watch something, under a name of its own: a unit, a
        /// register, one end of a wire or channel.
        pub fn add(&mut self, name: &str, t: &impl Traceable) {
            t.trace(&Scope::new(name))
        }
        /// Write the header and start recording. `stop` finishes the
        /// file; a process that ends without it loses the tail.
        pub fn start(self) {
            use fst_writer::{
                open_fst, FstFileType, FstInfo, FstScopeType, FstSignalType,
                FstVarDirection, FstVarType,
            };
            probe_reset();
            let probes: Vec<Probe> =
                PROBES.with(|p| std::mem::take(&mut *p.borrow_mut()));
            let info = FstInfo {
                start_time: 0,
                timescale_exponent: -9,
                version: "txhdl".to_string(),
                date: String::new(),
                file_type: FstFileType::Verilog,
            };
            let mut h = open_fst(&self.path, &info).expect("open FST");
            // The names of enum values, beside the file: the format's
            // writer has no enum tables, and a viewer or a drawing can
            // read this instead.
            let names: String = probes
                .iter()
                .filter_map(|p| {
                    p.names.map(|n| format!("{}\t{}\n", p.path, n.join(",")))
                })
                .collect();
            std::fs::write(format!("{}.names", self.path), names)
                .expect("names");
            h.scope("clocks", "", FstScopeType::Module).expect("scope");
            let mut cids = Vec::new();
            for (name, _) in &self.clocks {
                let id = h
                    .var(
                        name,
                        FstSignalType::bit_vec(1),
                        FstVarType::Wire,
                        FstVarDirection::Implicit,
                        None,
                    )
                    .expect("var");
                cids.push(id);
            }
            h.up_scope().expect("upscope");
            let mut tree = Node::default();
            for (i, p) in probes.iter().enumerate() {
                tree.insert(&p.path, i);
            }
            let mut pids = vec![None; probes.len()];
            tree.declare(&mut h, &probes, &mut pids);
            let mut body = h.finish().expect("header");
            body.time_change(0).expect("time");
            let mut last: Vec<String> = Vec::new();
            for (p, id) in probes.iter().zip(&pids) {
                let v = (p.sample)();
                body.signal_change(id.unwrap(), v.as_bytes())
                    .expect("change");
                last.push(v);
            }
            for id in &cids {
                body.signal_change(*id, b"0").expect("change");
            }
            let mut clast = vec![false; self.clocks.len()];
            let clocks = self.clocks;
            let mut body = Some(body);
            // The time table's length, and the last time in it. A table
            // of exactly twelve entries comes out unreadable from the
            // writer used (its issue is filed), so one empty step is
            // added at the end when it would have that many.
            let mut entries: u64 = 1;
            let mut last_t: u64 = 0;
            clock::TRACER.with(|tr| {
                *tr.borrow_mut() = Some(Box::new(move |t: u64| {
                    let Some(b) = body.as_mut() else { return };
                    if t == u64::MAX {
                        if entries == 12 {
                            b.time_change(last_t + 1).expect("time");
                        }
                        body.take().unwrap().finish().expect("finish");
                        return;
                    }
                    // The table already holds time 0, from the
                    // initial values; the first tick adds nothing new.
                    if t != last_t {
                        b.time_change(t).expect("time");
                        entries += 1;
                        last_t = t;
                    }
                    let it = clocks.iter().zip(&cids).enumerate();
                    for (i, ((_, high), id)) in it {
                        let hi = high(t);
                        if hi != clast[i] {
                            let v: &[u8] = if hi { b"1" } else { b"0" };
                            b.signal_change(*id, v).expect("change");
                            clast[i] = hi;
                        }
                    }
                    for (i, (p, id)) in probes.iter().zip(&pids).enumerate() {
                        let v = (p.sample)();
                        if v != last[i] {
                            b.signal_change(id.unwrap(), v.as_bytes())
                                .expect("change");
                            last[i] = v;
                        }
                    }
                }))
            });
        }
    }

    impl Node {
        fn declare<W: std::io::Write + std::io::Seek>(
            &self,
            h: &mut fst_writer::FstHeaderWriter<W>,
            probes: &[Probe],
            ids: &mut [Option<fst_writer::FstSignalId>],
        ) {
            use fst_writer::{
                FstScopeType, FstSignalType, FstVarDirection, FstVarType,
            };
            for &i in &self.vars {
                let leaf = probes[i].path.rsplit('.').next().unwrap();
                let tpe = match probes[i].kind {
                    Kind::Reg => FstVarType::Reg,
                    _ => FstVarType::Wire,
                };
                let id = h
                    .var(
                        leaf,
                        FstSignalType::bit_vec(probes[i].width as u32),
                        tpe,
                        FstVarDirection::Implicit,
                        None,
                    )
                    .expect("var");
                ids[i] = Some(id);
            }
            for (name, child) in &self.children {
                h.scope(name, "", FstScopeType::Module).expect("scope");
                child.declare(h, probes, ids);
                h.up_scope().expect("upscope");
            }
        }
    }

    /// Either sink, chosen by the environment: `TXHDL_FST` names an FST
    /// file, `TXHDL_VCD` a VCD one. An example names what to watch on
    /// whichever it gets, and calls [`stop`] when it is done.
    pub enum Wave {
        /// A VCD, which is text and which any viewer reads.
        Vcd(Vcd),
        /// An FST, which is compressed and much smaller for a long
        /// run.
        Fst(Fst),
    }

    impl Wave {
        /// Whichever sink the environment asks for, or none, in
        /// which case an example runs without writing a waveform.
        pub fn from_env() -> Option<Wave> {
            if let Ok(p) = std::env::var("TXHDL_FST") {
                return Some(Wave::Fst(Fst::new(p)));
            }
            Vcd::from_env().map(Wave::Vcd)
        }
        /// Draw a clock beside the signals.
        pub fn clock<C: Clock>(&mut self) {
            match self {
                Wave::Vcd(v) => v.clock::<C>(),
                Wave::Fst(f) => f.clock::<C>(),
            }
        }
        /// Watch something under a name of its own.
        pub fn add(&mut self, name: &str, t: &impl Traceable) {
            match self {
                Wave::Vcd(v) => v.add(name, t),
                Wave::Fst(f) => f.add(name, t),
            }
        }
        /// Write the header and start recording. Everything to be
        /// watched must be added before this.
        pub fn start(self) {
            match self {
                Wave::Vcd(v) => v.start(),
                Wave::Fst(f) => f.start(),
            }
        }
    }
}

/// A memory refuses an address past its end, as the netlist does
/// (issue 556).
#[cfg(test)]
mod mem_tests {
    use super::{DefaultClock, Mem};
    use crate::types::{Bit, U};

    type M = Mem<U<8>, 4, DefaultClock>;

    #[test]
    #[should_panic(expected = "a read of word 4 of a memory of 4 words")]
    fn a_read_past_the_end_is_refused() {
        M::default().read(4usize);
    }

    #[test]
    #[should_panic(expected = "a write to word 4 of a memory of 4 words")]
    fn a_write_past_the_end_is_refused() {
        M::default().write(4usize, U::<8>::from(1u8));
    }

    /// A predicated write whose predicate is low never indexes, in the
    /// netlist's `if` or here, so its address may be anything.
    #[test]
    fn a_predicated_write_that_does_not_happen_is_not_checked() {
        M::default().at(4usize).set_if(Bit::Zero, U::<8>::from(1u8));
    }

    #[test]
    fn the_last_word_is_in_range() {
        let m =
            M::with(&[U::from(1u8), U::from(2u8), U::from(3u8), U::from(4u8)]);
        assert_eq!(m.read(3usize).raw(), 4);
    }

    /// A second write in one step is refused, since a memory has one
    /// write port; it used to replace the first (issue 808).
    #[test]
    #[should_panic(expected = "a second write to a memory of 4 words in \
                               one step, to word 2 after word 1")]
    fn a_second_write_in_a_step_is_refused() {
        let m = M::default();
        m.write(1usize, U::<8>::from(1u8));
        m.write(2usize, U::<8>::from(2u8));
    }

    /// One write a step, step after step, is what the port does.
    #[test]
    fn a_write_a_step_lands_each_step() {
        let m = M::default();
        for a in 0..4usize {
            m.write(a, U::<8>::from(a as u8 + 10));
            super::settle();
        }
        for a in 0..4usize {
            assert_eq!(m.read(a).raw() as usize, a + 10);
        }
    }
}

/// What the executor keeps of a process: each wait of a group completes
/// once at each edge, and a waker somebody else made names a process of
/// its own, whatever its data (issue 2089).
#[cfg(test)]
mod process_tests {
    use super::{clock, now, process, process_in, rising, settle};
    use super::{join2, join_all, on_a_fresh_thread, run_for};
    use super::{process_free, process_numbers, process_places};
    use super::{Clock, DefaultClock, Process, Running, Tick};
    use std::cell::{Cell, RefCell};
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    const CYCLE: usize = DefaultClock::PERIOD as usize;

    /// The number a waker of the runtime's own names, without the
    /// generation of its place.
    fn number(w: &Waker) -> usize {
        w.data() as usize & clock::NUM_MASK
    }

    /// A waker the runtime did not make, with the data asked for.
    fn own_waker(data: usize) -> Waker {
        fn nop(_: *const ()) {}
        fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VT)
        }
        static VT: RawWakerVTable = RawWakerVTable::new(clone, nop, nop, nop);
        // Safety: no function of the table reads the data.
        unsafe { Waker::from_raw(RawWaker::new(data as *const (), &VT)) }
    }

    /// One poll of a new wait for the rising edge, as process `w`.
    fn poll_new(w: &Waker) -> Poll<()> {
        let mut wait: Tick = rising::<DefaultClock>();
        Pin::new(&mut wait).poll(&mut Context::from_waker(w))
    }

    /// Step until a new wait of `w` completes, and say when. The step it
    /// completed at is still the current one.
    fn next_edge(w: &Waker) -> u64 {
        for _ in 0..2 * CYCLE {
            if poll_new(w).is_ready() {
                return now();
            }
            settle();
        }
        panic!("no edge in two cycles");
    }

    /// A wait that comes round again in the same arm of a group, at the
    /// same address, is not completed a second time at one edge. Every
    /// arm is checked, the first to cross and the ones after it.
    #[test]
    fn each_wait_of_a_group_completes_once_at_each_edge() {
        async fn passes(n: Rc<Cell<u32>>) {
            for _ in 0..5 {
                rising::<DefaultClock>().await;
                n.set(n.get() + 1);
            }
        }
        let n: [Rc<Cell<u32>>; 3] = Default::default();
        let (a, b, c) = (n[0].clone(), n[1].clone(), n[2].clone());
        let mut sim = Running::new(async move {
            crate::parallel!(passes(a), passes(b), passes(c)).await;
        });
        for cycle in 1..=5 {
            sim.cycle();
            let seen = [n[0].get(), n[1].get(), n[2].get()];
            assert_eq!(seen, [cycle; 3], "after cycle {cycle}");
        }
    }

    #[test]
    fn a_waker_of_ones_own_crosses_one_edge_at_a_time() {
        // No number `process` gives out comes near this one.
        let w = own_waker(usize::MAX);
        let first = next_edge(&w);
        assert!(poll_new(&w).is_pending());
        settle();
        let second = next_edge(&w);
        assert_eq!(second - first, CYCLE as u64);
    }

    #[test]
    fn two_wakers_of_ones_own_are_two_processes() {
        let (a, b) = (own_waker(usize::MAX), own_waker(usize::MAX - 1));
        next_edge(&a);
        // `b` has crossed nothing, so this edge is still there for it.
        assert!(poll_new(&b).is_ready());
        assert!(poll_new(&a).is_pending());
        assert!(poll_new(&b).is_pending());
    }

    /// The runtime's numbers pass the data of a waker that has crossed
    /// an edge, within that step: it has still crossed it.
    #[test]
    fn a_number_reached_later_does_not_take_a_waker_s_edge_away() {
        // On a fresh thread, so that no number given back is handed out
        // in place of the new ones this needs.
        on_a_fresh_thread(|| {
            let next = clock::NEXT.with(|n| n.get());
            let mine = own_waker(next + 2);
            next_edge(&mine);
            let theirs: Vec<Process> = (0..4).map(|_| process()).collect();
            assert_eq!(number(&theirs[2]), next + 2);
            assert!(poll_new(&theirs[3]).is_ready());
            assert!(poll_new(&mine).is_pending(), "it crossed one edge twice");
        });
    }

    #[test]
    fn a_clone_of_a_process_s_waker_is_that_process() {
        let theirs = process();
        let copy = theirs.clone();
        next_edge(&theirs);
        // The copy names the same process, which has crossed this edge.
        assert!(poll_new(&copy).is_pending(), "the clone was another");
        settle();
        // And what is crossed through the copy, the process has crossed.
        next_edge(&copy);
        assert!(poll_new(&theirs).is_pending());
    }

    /// A process dropped gives its number back, and the next process
    /// takes it without the edge the one before crossed (issue 2093).
    /// That the completed waits go too is checked on the record itself,
    /// in `slot_tests`.
    #[test]
    fn a_number_given_back_is_handed_out_again_cleared() {
        let first = process();
        let n = number(&first);
        next_edge(&first);
        drop(first);
        let second = process();
        assert_eq!(number(&second), n, "the number is handed out");
        // At the step the first crossed its edge, the second has
        // crossed none, so the edge is still there for it.
        assert!(poll_new(&second).is_ready(), "it kept the old edge");
        assert!(poll_new(&second).is_pending());
    }

    /// Only a dropped process gives its number back: while two are
    /// alive a third is numbered apart from both, and once one of them
    /// is dropped the next takes its number.
    #[test]
    fn a_live_process_keeps_its_number() {
        let a = process();
        let b = process();
        let c = process();
        assert_ne!(number(&a), number(&b));
        assert_ne!(number(&c), number(&a));
        assert_ne!(number(&c), number(&b));
        let b_number = number(&b);
        drop(b);
        let d = process();
        assert_eq!(number(&d), b_number, "the number given back");
        assert_ne!(number(&d), number(&a));
        assert_ne!(number(&d), number(&c));
    }

    /// A clone of a process's waker kept after the process is dropped
    /// names a number that another process may hold by then. Polling a
    /// wait with it is refused, in every build, rather than read or
    /// change the other process's place (issue 2093).
    #[test]
    #[should_panic(expected = "kept after its process was dropped")]
    fn a_waker_kept_after_its_process_is_dropped_is_refused() {
        let first = process();
        let stale = first.clone();
        drop(first);
        let second = process();
        assert_eq!(number(&second), number(&stale), "the number is reused");
        let _ = poll_new(&stale);
    }

    /// A clone polled while its number is given back and not yet
    /// handed out again is refused too, rather than leave its edge or
    /// waits on a place the next process would then take.
    #[test]
    #[should_panic(expected = "kept after its process was dropped")]
    fn a_waker_kept_while_its_number_is_free_is_refused() {
        let first = process();
        let stale = first.clone();
        drop(first);
        next_edge(&stale);
    }

    /// A clone of a process's waker polled on another thread, whose
    /// list has a process of the same number, is refused, not taken for
    /// that thread's process.
    #[test]
    fn a_waker_on_another_thread_is_refused() {
        on_a_fresh_thread(|| {
            let mine = process();
            let clone = (*mine).clone();
            on_a_fresh_thread(move || {
                let theirs = process();
                assert_eq!(number(&theirs), number(&clone));
                let m = clock::refusal(|| {
                    next_edge(&clone);
                });
                assert!(m.contains("polled on another thread"), "{m}");
            });
            drop(mine);
        });
    }

    /// A waker of the runtime's table whose number is past the list is
    /// refused with a message, not an index out of bounds.
    #[test]
    #[should_panic(expected = "past this thread's list")]
    fn a_waker_past_the_list_is_refused() {
        let past = clock::NUM_MASK;
        // Safety: no function of the table reads the data.
        let w = unsafe {
            Waker::from_raw(RawWaker::new(
                std::ptr::without_provenance(past),
                &super::PROCESS,
            ))
        };
        next_edge(&w);
    }

    /// When no number is left to hand out, `process` refuses, and the
    /// next number is as it was.
    #[test]
    fn no_number_past_the_limit_is_handed_out() {
        on_a_fresh_thread(|| {
            let limit = clock::NUM_MASK + 1;
            clock::NEXT.with(|n| n.set(limit));
            let m = clock::refusal(|| drop(process()));
            assert!(m.contains("no number is left"), "{m}");
            assert_eq!(clock::NEXT.with(|n| n.get()), limit);
            clock::NEXT.with(|n| n.set(1));
        });
    }

    /// A process made at a step's edge by `process_in` on a number
    /// given back at that step has crossed that edge, as a new one
    /// would: its first wait is the next edge.
    #[test]
    fn a_number_given_back_is_crossed_anew_in_the_same_step() {
        let first = process();
        let at = next_edge(&first);
        drop(first);
        let second = process_in::<DefaultClock>();
        assert_eq!(now(), at);
        assert!(poll_new(&second).is_pending(), "it took the edge twice");
        assert_eq!(next_edge(&second), at + CYCLE as u64);
    }

    /// `join_all` drops its futures before it gives their processes
    /// back, so that a process made while one of them is dropped does
    /// not take the number of one whose future is still being dropped
    /// (issue 2093).
    #[test]
    fn join_all_gives_its_processes_back_after_its_futures() {
        on_a_fresh_thread(|| {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let made = Rc::new(RefCell::new(Vec::new()));
            struct MakesOneWhenDropped(Rc<RefCell<Vec<usize>>>);
            impl Drop for MakesOneWhenDropped {
                fn drop(&mut self) {
                    let p = process();
                    self.0.borrow_mut().push(number(&p));
                }
            }
            let child = || {
                let (seen, made) = (seen.clone(), made.clone());
                async move {
                    let _guard = MakesOneWhenDropped(made);
                    std::future::poll_fn(|cx: &mut Context<'_>| {
                        seen.borrow_mut().push(number(cx.waker()));
                        Poll::<()>::Pending
                    })
                    .await
                }
            };
            let outer = process();
            let mut all = Box::pin(join_all([child(), child()]));
            assert!(all
                .as_mut()
                .poll(&mut Context::from_waker(&outer))
                .is_pending());
            drop(all);
            let (seen, made) = (seen.borrow(), made.borrow());
            assert_eq!((seen.len(), made.len()), (2, 2));
            for m in made.iter() {
                assert!(!seen.contains(m), "{m} was a child's, still alive");
            }
        });
    }

    /// `join_all`, `run_for` and `Running` give their processes back
    /// when they end: a thousand of each leave a handful of places,
    /// every one given back once (issue 2093).
    #[test]
    fn join_all_run_for_and_running_give_their_processes_back() {
        on_a_fresh_thread(|| {
            let wait = || async { rising::<DefaultClock>().await };
            for _ in 0..1000 {
                run_for(join_all([wait(), wait(), wait()]), 2 * CYCLE);
                let mut sim = Running::new(join2(wait(), wait()));
                sim.cycle();
            }
            let places = process_places();
            assert!(places < 16, "{places} places after 3000 runs");
            assert_eq!(
                process_free(),
                process_numbers(),
                "each given back once"
            );
        });
    }

    #[test]
    fn a_waker_with_a_process_s_number_is_not_that_process() {
        let theirs = process();
        next_edge(&theirs);
        let mine = own_waker(theirs.data() as usize);
        assert!(poll_new(&mine).is_ready(), "it was taken for another");
        assert!(poll_new(&theirs).is_pending());
    }
}

/// An unregistered channel passes a transaction in the step it is
/// offered while its buffer is empty, keeps one it is not taken, and
/// refuses a receiver that looked before its sender ran (issue 1293).
#[cfg(test)]
mod unregistered_tests {
    use super::{chan, chan_unregistered, settle, DefaultClock};
    use crate::types::U;

    type T = U<8>;

    /// The sender first, then the receiver: the receiver sees and takes
    /// the offer in the same step, and nothing is left in the buffer.
    #[test]
    fn an_offer_is_taken_in_the_step_it_is_made() {
        let (tx, rx) = chan_unregistered::<T, DefaultClock>();
        tx.send(T::from(5u8));
        assert_eq!(rx.peek().map(|v| v.raw()), Some(5));
        assert_eq!(rx.recv().map(|v| v.raw()), Some(5));
        assert_eq!(rx.recv(), None, "one take a step");
        settle();
        assert_eq!(rx.peek(), None, "a taken offer is not buffered");
        assert!(tx.ready().to_bool());
    }

    /// An offer the receiver does not take is buffered at the edge, as
    /// a registered channel's is, and is there in the next step.
    #[test]
    fn an_offer_not_taken_is_kept() {
        let (tx, rx) = chan_unregistered::<T, DefaultClock>();
        tx.send(T::from(7u8));
        assert_eq!(rx.peek().map(|v| v.raw()), Some(7));
        settle();
        assert_eq!(rx.peek().map(|v| v.raw()), Some(7));
        tx.send(T::from(8u8));
        assert_eq!(rx.recv().map(|v| v.raw()), Some(7), "the buffer first");
        settle();
        assert_eq!(rx.recv().map(|v| v.raw()), Some(8));
        settle();
        assert_eq!(rx.peek(), None);
    }

    /// The receiver first, finding the channel empty, then the sender:
    /// the netlist would pass the offer in this cycle and the run would
    /// not, so the run stops rather than differ.
    #[test]
    #[should_panic(expected = "was looked at by its receiver before its \
                               sender ran in this step; put the sender \
                               first in the join that runs them")]
    fn a_receiver_before_its_sender_is_refused() {
        let (tx, rx) = chan_unregistered::<T, DefaultClock>();
        assert_eq!(rx.peek(), None);
        tx.send(T::from(1u8));
    }

    /// A registered channel is as it was: an offer is seen the step
    /// after, whichever ran first.
    #[test]
    fn a_registered_channel_is_unchanged() {
        let (tx, rx) = chan::<T, DefaultClock>();
        assert_eq!(rx.peek(), None);
        tx.send(T::from(3u8));
        assert_eq!(rx.peek(), None);
        settle();
        assert_eq!(rx.recv().map(|v| v.raw()), Some(3));
    }
}

/// A trace kept in memory sees a channel's `valid` at the step it is
/// asserted in and low at the next, and holds the data offered with it
/// (issue 2112).
#[cfg(test)]
mod keep_tests {
    use super::trace::{collect, keep, stop};
    use super::{chan, join2, now, Clock, DefaultClock, Running};
    use crate::types::{Bit, U};

    /// A sender offers at the first rising edge and a receiver takes at
    /// the second: the pulses, `tx_valid` and `rx_ready`, are high at
    /// their own edge's step and low at the next, and the buffer's
    /// level, `rx_valid`, is high from the offer to the take. Nothing
    /// is kept once `stop` has ended the trace.
    #[test]
    fn pulses_are_kept_at_their_step_and_levels_hold() {
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let kept = keep(collect("c", &rx));
        let sender = async move {
            DefaultClock::rising().await;
            tx.send(U::<8>::from(7u8));
            loop {
                DefaultClock::rising().await;
            }
        };
        let receiver = async move {
            DefaultClock::rising().await;
            DefaultClock::rising().await;
            let _ = rx.recv_if(Bit::One);
            loop {
                DefaultClock::rising().await;
            }
        };
        let mut sim = Running::new(join2(sender, receiver));
        let first = now();
        // The test's own thread starts its clock at step 0, a rising edge.
        assert_eq!(first % DefaultClock::PERIOD, DefaultClock::PHASE);
        sim.cycle();
        let second = now();
        sim.cycle();
        stop();
        let at = |t: u64, p: &str| kept.at(t, p);
        assert_eq!(at(first, "c.tx_valid").as_deref(), Some("1"));
        assert_eq!(at(first, "c.tx_data").as_deref(), Some("00000111"));
        assert_eq!(at(first + 1, "c.tx_valid").as_deref(), Some("0"));
        assert_eq!(at(first, "c.rx_valid").as_deref(), Some("1"));
        assert_eq!(at(second, "c.rx_ready").as_deref(), Some("1"));
        assert_eq!(at(second + 1, "c.rx_ready").as_deref(), Some("0"));
        assert_eq!(at(second, "c.rx_valid").as_deref(), Some("0"));
        assert_eq!(at(first, "c.nothing"), None);
        sim.cycle();
        assert_eq!(at(second + 2, "c.tx_valid"), None, "kept after stop");
    }

    /// The trace has one sink: `keep` does not take it from another.
    #[test]
    #[should_panic(expected = "a trace is already recording")]
    fn keep_refuses_while_another_trace_records() {
        let (_tx, rx) = chan::<U<8>, DefaultClock>();
        let _first = keep(collect("c", &rx));
        let _second = keep(collect("c", &rx));
    }
}
