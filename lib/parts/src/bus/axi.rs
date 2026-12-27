// SPDX-License-Identifier: Apache-2.0
//! An AXI4 link: five channels, two ends, and a client that never
//! sees a channel.
//!
//! [`axi`] is to AXI what [`chan`] is to one transaction. It makes
//! every wire of a link at once and hands back two ends, a [`Host`]
//! and a [`Per`], and the ports of the two units that sit between
//! them. A client of either end is written as waiting on AXI
//! transactions: the host issues a burst and awaits its answer, the
//! peripheral accepts a whole decoded transaction and answers it.
//! Neither writes an identifier, counts a beat, watches `last`, or
//! names `aw`, `w`, `b`, `ar` or `r`.
//!
//! The layering, from a client down to the wire:
//!
//! ```text
//!     host client        issue / beat / grant / done  transaction level
//!     AxiHost            #[lower], replaceable
//!        aw ar w b r     the AXI4 channels, where a router goes
//!     AxiPer             #[lower], replaceable
//!     peripheral client  req / write data / answer    transaction level
//! ```
//!
//! [`AxiHost`] and [`AxiPer`] are units written in the lowered
//! subset, so each is a netlist as well as a simulation, and each
//! lowers to a module whose ports are the AXI channels a synthesis
//! tool expects. Between them is real AXI, which is where routing
//! attaches. Either may be replaced by a unit of the same ports: the
//! port types are named ([`HostIn`], [`HostOut`], [`PerIn`],
//! [`PerOut`]) so that a design may supply its own.
//!
//! The widths are stated rather than computed, as they are
//! everywhere in this library, because `U<{D / 8}>` needs nightly
//! Rust: `A` is the address width, `D` the data width, `S` the
//! strobe width, which is `D / 8`, `I` the identifier width and
//! `NIDS` the count of identifiers, which is `1 << I`. The structs
//! name them `ADDR`, `DATA`, `STRB`, `ID` and `IDS` and take them by
//! name, `AxiHost![ADDR = 32, DATA = 32, STRB = 4, ID = 2, IDS = 4]`
//! (#1915); the functions and the impls write the letters.
//!
//! [`chan`]: txhdl::comp::chan
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::rc::Rc;
use txhdl::comp::{
    chan, join2, join_all, mux, now, Clock, DefaultClock, Reg, Rx, Tx, Unit,
};
use txhdl::types::{Bit, U};

use txhdl::{lower, named_type_params, with, Trace};
use txhdl::{
    Ports as PortsDerive, Transaction as TransactionDerive,
    Value as ValueDerive,
};

// ---------------------------------------------------------------------
// The values on the wire

/// A response, as AXI4 encodes it.
#[derive(ValueDerive, Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Resp {
    /// The burst was served.
    #[default]
    Okay,
    /// An exclusive access succeeded. Nothing in `bus::axi` makes one;
    /// `bus::exmon::ExMon` does.
    ExOkay,
    /// The peripheral was reached and refused, or failed.
    SlvErr,
    /// No peripheral has this address. The router answers this
    /// itself, since a burst nobody answers leaves its client
    /// waiting for ever.
    DecErr,
}

/// A burst type, as AXI4 encodes it. `Incr` is the usual one and the
/// default, since a burst that is not incrementing is the exception.
#[derive(ValueDerive, Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum BurstKind {
    /// Every beat at the same address: a port read or written
    /// repeatedly rather than a range of memory.
    Fixed,
    /// Each beat one transfer further on. The usual one.
    #[default]
    Incr,
    /// Incrementing, but wrapping at a boundary the burst's length
    /// and size set: how a cache line is fetched critical word
    /// first.
    Wrap,
    /// The fourth encoding, which AXI4 reserves. Nothing should send
    /// it and nothing here does.
    Reserved,
}

// begin{beats}
/// The address phase of a burst: every AXI4 field of `AW`, which are
/// the fields of `AR` under other names, so one struct serves both
/// channels and [`Aw`] and [`Ar`] name it as the channel does.
///
/// `ADDR` is the address width and `ID` the identifier width, both stated
/// rather than computed; see the module's own documentation for why
/// every width in this file is a parameter.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
#[named_type_params(path = crate::bus::axi)]
pub struct Addr<const ADDR: usize, const ID: usize> {
    /// Which burst this is. Answers carry it back, which is what
    /// lets several be in flight and be answered out of order. The
    /// tracker allocates it, so a client never writes one.
    pub id: U<ID>,
    /// The address the burst starts at.
    pub addr: U<ADDR>,
    /// Beats in the burst, less one, as AXI counts them.
    pub len: U<8>,
    /// Bytes per beat, as a power of two: 2 is four bytes. It is the
    /// width of the transfer, which may be narrower than the data
    /// channel but never wider.
    pub size: U<3>,
    /// How the address moves from beat to beat.
    pub burst: BurstKind,
    /// An exclusive or locked access. Nothing in `bus::axi` implements
    /// one; it is carried so that a unit which does, such as
    /// `bus::exmon::ExMon`, can see it.
    pub lock: Bit,
    /// What a cache between here and memory may do with this burst:
    /// buffer it, allocate on it. AXI4's `AxCACHE`. Carried, not
    /// acted on.
    pub cache: U<4>,
    /// Privilege, security and whether this is an instruction fetch,
    /// AXI4's `AxPROT`. A peripheral may refuse on it.
    pub prot: U<3>,
    /// A quality-of-service hint for an interconnect that arbitrates
    /// on it. The router here does not.
    pub qos: U<4>,
    /// Which region of a peripheral that decodes several, AXI4's
    /// `AxREGION`. The router here decodes on the address instead.
    pub region: U<4>,
}

/// The write address channel's beat.
#[named_type_params(path = crate::bus::axi)]
pub type Aw<const ADDR: usize, const ID: usize> = Addr<ADDR, ID>;
/// The read address channel's beat. The same fields.
#[named_type_params(path = crate::bus::axi)]
pub type Ar<const ADDR: usize, const ID: usize> = Addr<ADDR, ID>;
// A struct literal through an alias finds the field order of the
// struct under a const of the alias's name (issue 1541).
#[doc(hidden)]
#[allow(non_upper_case_globals)]
pub const Aw: txhdl::types::Fields = Addr;
#[doc(hidden)]
#[allow(non_upper_case_globals)]
pub const Ar: txhdl::types::Fields = Addr;

/// The write data channel's beat. `DATA` is the data width and `STRB`
/// the strobe width, which is `DATA / 8`.
///
/// It carries no identifier. AXI4 puts one on the address channels
/// and not on this one, so a beat belongs to the oldest address phase
/// that has not finished, and anything standing between a host and a
/// peripheral has to keep them in that order.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
#[named_type_params(path = crate::bus::axi)]
pub struct W<const DATA: usize, const STRB: usize, const LIMBS: usize = 1> {
    /// The word written, in `LIMBS` limbs of 128 bits: one up to 128 bits
    /// wide, two for 256 (issue 1696).
    pub data: U<DATA, LIMBS>,
    /// Which of its bytes are meant, a bit per lane. A byte whose
    /// bit is low is not written, which is how a store narrower than
    /// the bus leaves the rest of the word alone.
    pub strb: U<STRB>,
    /// The last beat of this burst. The only way to know the burst
    /// has ended, since the length was on the address phase.
    pub last: Bit,
}

/// The write response channel's beat: one per write burst, whatever
/// its length. `I` is the identifier width.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
pub struct B<const I: usize> {
    /// The burst this answers.
    pub id: U<I>,
    /// How it went.
    pub resp: Resp,
}

/// The read data channel's beat: one per beat of the burst, each
/// carrying its own response. `DATA` is the data width and `ID` the
/// identifier width.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
#[named_type_params(path = crate::bus::axi)]
pub struct R<const DATA: usize, const ID: usize, const LIMBS: usize = 1> {
    /// The burst this belongs to. Beats of different bursts may be
    /// interleaved, and this is what sorts them out again.
    pub id: U<ID>,
    /// The word read, in `LIMBS` limbs, as a write's is.
    pub data: U<DATA, LIMBS>,
    /// How this beat went. A burst may fail part way through.
    pub resp: Resp,
    /// The last beat of this burst.
    pub last: Bit,
}
// end{beats}

// ---------------------------------------------------------------------
// The transaction level, between a client and its tracker

/// What a host client hands its tracker: an address phase with no
/// identifier, and whether it is a read. The identifier is the
/// tracker's to allocate, which is why the client never writes one.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
pub struct Issue<const A: usize> {
    /// Which address channel this goes out on: high for a read.
    pub read: Bit,
    /// The address the burst starts at.
    pub addr: U<A>,
    /// Beats in the burst, less one, as AXI counts them.
    pub len: U<8>,
    /// Bytes per beat, as a power of two.
    pub size: U<3>,
    /// How the address moves from beat to beat.
    pub burst: BurstKind,
    /// An exclusive or locked access, carried and not acted on.
    pub lock: Bit,
    /// The cacheability hints, AXI4's `AxCACHE`.
    pub cache: U<4>,
    /// Privilege, security and instruction fetch, AXI4's `AxPROT`.
    pub prot: U<3>,
    /// A quality-of-service hint.
    pub qos: U<4>,
    /// The region of a peripheral that decodes several.
    pub region: U<4>,
}

/// The identifier the tracker allocated, told back to the client in
/// the cycle the burst went out. `I` is the identifier width.
///
/// It travels the other way too: the client sends one back when it
/// has taken that burst's answer, which is what frees the identifier
/// for another burst.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
pub struct Grant<const I: usize> {
    /// The identifier granted, or the one being given back.
    pub id: U<I>,
}

/// A write finished: what the tracker makes of a `B` beat. `I` is the
/// identifier width.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
pub struct Done<const I: usize> {
    /// The burst that finished.
    pub id: U<I>,
    /// How it went.
    pub resp: Resp,
}

/// What a peripheral client is given: a whole request, decoded, from
/// whichever address channel carried it.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
#[named_type_params(path = crate::bus::axi)]
pub struct PerReq<const ADDR: usize, const ID: usize> {
    /// Whether this is a read. A peripheral answers a read on its
    /// read beat channel and a write on its answer channel, so this
    /// is the first thing it looks at.
    pub read: Bit,
    /// The burst's identifier, which its answer must carry back.
    pub id: U<ID>,
    /// The address the burst starts at.
    pub addr: U<ADDR>,
    /// Beats in the burst, less one, as AXI counts them.
    pub len: U<8>,
    /// Bytes per beat, as a power of two.
    pub size: U<3>,
    /// How the address moves from beat to beat.
    pub burst: BurstKind,
    /// An exclusive or locked access, carried and not acted on.
    pub lock: Bit,
    /// The cacheability hints, AXI4's `AxCACHE`.
    pub cache: U<4>,
    /// Privilege, security and instruction fetch, AXI4's `AxPROT`.
    pub prot: U<3>,
    /// A quality-of-service hint.
    pub qos: U<4>,
    /// The region of a peripheral that decodes several.
    pub region: U<4>,
}

/// A peripheral client's answer to a write. `I` is the identifier
/// width. A read is answered with beats instead, on the read channel.
#[derive(
    TransactionDerive, ValueDerive, Clone, Copy, Default, Debug, PartialEq,
)]
pub struct Answer<const I: usize> {
    /// The burst being answered.
    pub id: U<I>,
    /// How it went.
    pub resp: Resp,
}

// ---------------------------------------------------------------------
// The two trackers, as hardware

/// The host side of a link, as a unit: the piece that turns a
/// client's issue into an address phase on the right channel, hands
/// out the identifiers so that no client writes one, passes the write
/// beats out, and reports what comes back.
///
/// The identifiers go round robin, one per burst. An identifier is
/// outstanding from its address phase until the client releases it,
/// which the client's end does when it has taken that burst's
/// answer, so an identifier is never handed out again while an
/// answer nobody has read still stands against it. When the
/// identifier whose turn it is is still outstanding, the turn moves on
/// to the next, so a burst waits only while every identifier is out,
/// which is the backpressure that bounds how many transactions are in
/// flight; a client that holds every answer and issues another waits
/// for ever.
/// Written in the lowered subset, so it is a netlist too.
///
/// `ADDR`, `DATA`, `STRB` and `ID` are the link's widths, which [`axi`]
/// states. `IDS` is this unit's own: the width of the register of
/// outstanding identifiers, a bit each. It is `1 << ID` at least, which
/// is checked where the unit is made (issue 2165), and that many
/// identifiers are handed out, so that many bursts may be in flight at
/// once; with more places than that, the places above are never chosen.
/// It is a parameter rather than a computation because `U<{1 << ID}>`
/// needs nightly Rust.
// begin{hostunit}
#[named_type_params(path = crate::bus::axi)]
#[derive(Trace)]
pub struct AxiHost<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
    const IDS: usize,
> {
    /// The identifier whose turn it is: the one the next burst takes.
    /// VHDL reserves `next`, so the netlist calls it `next_rw` (issue
    /// 497).
    pub next: Reg<U<ID>>,
    /// Which identifiers are outstanding, a bit each.
    pub busy: Reg<U<IDS>>,
}

#[lower]
impl<
        const A: usize,
        const D: usize,
        const S: usize,
        const I: usize,
        const NIDS: usize,
    > Unit for AxiHost<A, D, S, I, NIDS>
{
    async fn run(
        &mut self,
        (issue, wbeat, b, r, release): (
            Rx<Issue<A>>,
            Rx<W<D, S>>,
            Rx<B<I>>,
            Rx<R<D, I>>,
            Rx<Grant<I>>,
        ),
        (aw, ar, w, grant, done, rdata): (
            Tx<Aw<A, I>>,
            Tx<Ar<A, I>>,
            Tx<W<D, S>>,
            Tx<Grant<I>>,
            Tx<Done<I>>,
            Tx<R<D, I>>,
        ),
    ) {
        loop {
            DefaultClock::rising().await;
            // The identifier this burst would take, and whether it is
            // free.
            let id = self.next.get();
            let free = !self.busy.get().bit(id.raw() as usize);
            let offered = issue.peek().is_some();
            let head = issue.head();
            let read = head.read;
            let room = mux(read, ar.ready(), aw.ready()) & grant.ready();
            let go = offered & free & room;
            let _ = issue.recv_if(free & room);
            // A write's beats go straight out. AXI4 puts no identifier
            // on W, so the beats belong to the oldest address phase,
            // which is why a client sends a burst's beats before it
            // issues the next one.
            let wr = wbeat.head();
            let wr_go = wbeat.peek().is_some() & w.ready();
            let _ = wbeat.recv_if(w.ready());
            // What comes back: a write response, and read beats.
            let bh = b.head();
            let b_go = b.peek().is_some() & done.ready();
            let _ = b.recv_if(done.ready());
            let rh = r.head();
            let r_go = r.peek().is_some() & rdata.ready();
            let _ = r.recv_if(rdata.ready());
            // An identifier is freed when the client releases it,
            // having taken that burst's answer.
            let rel = release.head();
            let rel_go = release.peek().is_some();
            let _ = release.recv_if(rel_go);
            let one = U::<NIDS>::from(1u8);
            let zero = U::<NIDS>::from(0u8);
            let id_bit = one << (id.raw() as usize);
            let rel_bit = one << (rel.id.raw() as usize);
            let freed = mux(rel_go, rel_bit, zero);
            // The turn moves on when a burst takes the identifier, and
            // also when the identifier is still out, so a burst waits
            // for a free identifier rather than for this one (#184).
            with!(self <= {
                go | !free ? next: id + 1,
                busy: (self.busy.get() | mux(go, id_bit, zero)) & !freed,
            });
            if (go & read).to_bool() {
                ar.send(Ar {
                    id,
                    addr: head.addr,
                    len: head.len,
                    size: head.size,
                    burst: head.burst,
                    lock: head.lock,
                    cache: head.cache,
                    prot: head.prot,
                    qos: head.qos,
                    region: head.region,
                });
            }
            if (go & !read).to_bool() {
                aw.send(Aw {
                    id,
                    addr: head.addr,
                    len: head.len,
                    size: head.size,
                    burst: head.burst,
                    lock: head.lock,
                    cache: head.cache,
                    prot: head.prot,
                    qos: head.qos,
                    region: head.region,
                });
            }
            if go.to_bool() {
                grant.send(Grant { id });
            }
            if wr_go.to_bool() {
                w.send(W {
                    data: wr.data,
                    strb: wr.strb,
                    last: wr.last,
                });
            }
            if b_go.to_bool() {
                done.send(Done {
                    id: bh.id,
                    resp: bh.resp,
                });
            }
            if r_go.to_bool() {
                rdata.send(R {
                    id: rh.id,
                    data: rh.data,
                    resp: rh.resp,
                    last: rh.last,
                });
            }
        }
    }
}

// end{hostunit}

/// What `#[derive(Default)]` wrote, with the rule `IDS >= 1 << ID` checked
/// where the type is made: `busy` is chosen by an identifier of `ID` bits,
/// so with fewer places than that the bit chosen could be past its end
/// (issue 2165). It is outside the excerpt above, which is the unit.
impl<
        const ADDR: usize,
        const DATA: usize,
        const STRB: usize,
        const ID: usize,
        const IDS: usize,
    > Default for AxiHost<ADDR, DATA, STRB, ID, IDS>
{
    fn default() -> Self {
        const {
            assert!(
                ID < usize::BITS as usize && IDS >= 1 << ID,
                "AxiHost: IDS must be at least 1 << ID"
            )
        };
        AxiHost {
            next: Default::default(),
            busy: Default::default(),
        }
    }
}

/// The peripheral side of a link, as a unit: the piece that merges
/// the two address channels into one stream of requests, hands the
/// write beats to the client, and turns the client's answers back
/// into `B` beats and `R` beats.
///
/// It is its two halves joined, [`AxiPerReq`] and [`AxiPerRsp`], which
/// share no state (issue 1291). A design whose client answers over an
/// unregistered channel joins the two apart, the request half before
/// the client and the response half after it, since an unregistered
/// channel's sender runs first.
///
/// `ADDR`, `DATA`, `STRB` and `ID` are the link's widths, which [`axi`]
/// states. There is no `IDS`: this end allocates no identifiers, it answers
/// with the one each burst arrived under.
// begin{perunit}
#[named_type_params(path = crate::bus::axi)]
#[derive(Trace, Default)]
pub struct AxiPer<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    /// The address channels and the write beats, into the client.
    pub req: AxiPerReq<ADDR, DATA, STRB, ID>,
    /// The client's answers, back onto the response channels.
    pub rsp: AxiPerRsp<ADDR, DATA, STRB, ID>,
}

#[lower]
impl<const A: usize, const D: usize, const S: usize, const I: usize> Unit
    for AxiPer<A, D, S, I>
{
    async fn run(
        &mut self,
        (aw, ar, w, ans, rb): (
            Rx<Aw<A, I>>,
            Rx<Ar<A, I>>,
            Rx<W<D, S>>,
            Rx<Answer<I>>,
            Rx<R<D, I>>,
        ),
        (req, wd, b, r): (Tx<PerReq<A, I>>, Tx<W<D, S>>, Tx<B<I>>, Tx<R<D, I>>),
    ) {
        join2(
            self.req.run((aw, ar, w), (req, wd)),
            self.rsp.run((ans, rb), (b, r)),
        )
        .await;
    }
}

/// The request half of [`AxiPer`]: the two address channels merged
/// into one stream of requests, taking turns so that neither starves
/// the other however long one of them streams, and the write beats
/// handed to the client.
#[named_type_params(path = crate::bus::axi)]
#[derive(Trace, Default)]
pub struct AxiPerReq<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    /// Which address channel goes first: zero for the read channel.
    pub rr: Reg<U<1>>,
}

#[lower]
impl<const A: usize, const D: usize, const S: usize, const I: usize> Unit
    for AxiPerReq<A, D, S, I>
{
    async fn run(
        &mut self,
        (aw, ar, w): (Rx<Aw<A, I>>, Rx<Ar<A, I>>, Rx<W<D, S>>),
        (req, wd): (Tx<PerReq<A, I>>, Tx<W<D, S>>),
    ) {
        loop {
            DefaultClock::rising().await;
            // One request out per cycle, the two address channels
            // taking turns so that neither starves the other.
            let ar_off = ar.peek().is_some();
            let aw_off = aw.peek().is_some();
            let room = req.ready();
            let prefer_read = self.rr.get() == 0;
            let take_ar = ar_off & room & (prefer_read | !aw_off);
            let take_aw = aw_off & room & !take_ar;
            let rd = ar.head();
            let wa = aw.head();
            let _ = ar.recv_if(take_ar);
            let _ = aw.recv_if(take_aw);
            with!(self <= {
                take_ar ? rr: U::<1>::from(1u8),
                take_aw ? rr: U::<1>::from(0u8),
            });
            // The write beats, to the client that will answer them.
            let wr = w.head();
            let wr_go = w.peek().is_some() & wd.ready();
            let _ = w.recv_if(wd.ready());
            if (take_ar | take_aw).to_bool() {
                req.send(PerReq {
                    read: take_ar,
                    id: mux(take_ar, rd.id, wa.id),
                    addr: mux(take_ar, rd.addr, wa.addr),
                    len: mux(take_ar, rd.len, wa.len),
                    size: mux(take_ar, rd.size, wa.size),
                    burst: mux(take_ar, rd.burst, wa.burst),
                    lock: mux(take_ar, rd.lock, wa.lock),
                    cache: mux(take_ar, rd.cache, wa.cache),
                    prot: mux(take_ar, rd.prot, wa.prot),
                    qos: mux(take_ar, rd.qos, wa.qos),
                    region: mux(take_ar, rd.region, wa.region),
                });
            }
            if wr_go.to_bool() {
                wd.send(W {
                    data: wr.data,
                    strb: wr.strb,
                    last: wr.last,
                });
            }
        }
    }
}

/// The response half of [`AxiPer`]: the client's answers back onto
/// the response channels, a write's as a `B` beat and a read's as an
/// `R` beat. It keeps nothing, so it is wires and the two hand-offs.
#[named_type_params(path = crate::bus::axi)]
#[derive(Trace, Default)]
pub struct AxiPerRsp<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {}

#[lower]
impl<const A: usize, const D: usize, const S: usize, const I: usize> Unit
    for AxiPerRsp<A, D, S, I>
{
    async fn run(
        &mut self,
        (ans, rb): (Rx<Answer<I>>, Rx<R<D, I>>),
        (b, r): (Tx<B<I>>, Tx<R<D, I>>),
    ) {
        loop {
            DefaultClock::rising().await;
            let ah = ans.head();
            let a_go = ans.peek().is_some() & b.ready();
            let _ = ans.recv_if(b.ready());
            let rh = rb.head();
            let r_go = rb.peek().is_some() & r.ready();
            let _ = rb.recv_if(r.ready());
            if a_go.to_bool() {
                b.send(B {
                    id: ah.id,
                    resp: ah.resp,
                });
            }
            if r_go.to_bool() {
                r.send(R {
                    id: rh.id,
                    data: rh.data,
                    resp: rh.resp,
                    last: rh.last,
                });
            }
        }
    }
}
// end{perunit}

// ---------------------------------------------------------------------
// The link: every channel of it, made at once

/// The ports of a host tracker, what it reads.
#[named_type_params(path = crate::bus::axi)]
pub type HostIn<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Rx<Issue<ADDR>>,
    Rx<W<DATA, STRB>>,
    Rx<B<ID>>,
    Rx<R<DATA, ID>>,
    Rx<Grant<ID>>,
);

/// The ports of a host tracker, what it drives.
#[named_type_params(path = crate::bus::axi)]
pub type HostOut<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Tx<Aw<ADDR, ID>>,
    Tx<Ar<ADDR, ID>>,
    Tx<W<DATA, STRB>>,
    Tx<Grant<ID>>,
    Tx<Done<ID>>,
    Tx<R<DATA, ID>>,
);

/// The ports of a peripheral tracker, what it reads.
///
/// The formatter is told to leave this one alone. Collapsed onto one
/// line, as it would write it, the alias is 82 columns, and the
/// documents set source at 80 and never break a line; that is issue
/// 165.
#[named_type_params(path = crate::bus::axi)]
#[rustfmt::skip]
pub type PerIn<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Rx<Aw<ADDR, ID>>,
    Rx<Ar<ADDR, ID>>,
    Rx<W<DATA, STRB>>,
    Rx<Answer<ID>>,
    Rx<R<DATA, ID>>,
);

/// The ports of a peripheral tracker, what it drives.
#[named_type_params(path = crate::bus::axi)]
pub type PerOut<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Tx<PerReq<ADDR, ID>>,
    Tx<W<DATA, STRB>>,
    Tx<B<ID>>,
    Tx<R<DATA, ID>>,
);

/// The ends a host client holds when it is a unit rather than an
/// async client: what it drives, and what it reads. `Host` is a
/// simulation-side convenience and does not lower, so a client
/// written as hardware holds these instead. In order: the issue
/// channel, the write beats, the release, and then the grant, the
/// write responses and the read beats.
#[named_type_params(path = crate::bus::axi)]
pub type HostClient<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Tx<Issue<ADDR>>,
    Tx<W<DATA, STRB>>,
    Tx<Grant<ID>>,
    Rx<Grant<ID>>,
    Rx<Done<ID>>,
    Rx<R<DATA, ID>>,
);

/// The same for a peripheral client that is a unit: the requests and
/// the write beats it reads, and the answers and read beats it
/// drives.
#[named_type_params(path = crate::bus::axi)]
pub type PerClient<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> = (
    Rx<PerReq<ADDR, ID>>,
    Rx<W<DATA, STRB>>,
    Tx<Answer<ID>>,
    Tx<R<DATA, ID>>,
);

/// What a peripheral unit holds on an AXI4 link, as one port rather
/// than four: `run(&mut self, bus: PerPort<32, 32, 4, 4>, ..)` and
/// `bus.req` in the body. The fields are [`PerClient`]'s, in its
/// order, so `link.per_client.into()` makes one. The netlist names
/// each port for the side and the field, `bus_req_valid`,
/// `bus_r_data`, as [`LitePort`](super::axi_lite::LitePort) does for
/// AXI-Lite (issue 483).
#[named_type_params(path = crate::bus::axi)]
#[derive(PortsDerive)]
pub struct PerPort<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    /// Requests, in: one per burst, reads and writes both.
    pub req: Rx<PerReq<ADDR, ID>>,
    /// Write beats, in.
    pub w: Rx<W<DATA, STRB>>,
    /// Answers to writes, out.
    pub ans: Tx<Answer<ID>>,
    /// Read beats, out.
    pub r: Tx<R<DATA, ID>>,
}

impl<const A: usize, const D: usize, const S: usize, const I: usize>
    From<PerClient<A, D, S, I>> for PerPort<A, D, S, I>
{
    fn from((req, w, ans, r): PerClient<A, D, S, I>) -> Self {
        PerPort { req, w, ans, r }
    }
}

/// A link whose clients are units: the ports of the two trackers, and
/// the channel ends a hardware client holds on each side. [`axi`] is
/// this with the two ends wrapped in [`Host`] and [`Per`].
#[named_type_params(path = crate::bus::axi)]
pub struct UnitLink<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    /// The channel ends a host client that is hardware holds.
    pub host_client: HostClient<ADDR, DATA, STRB, ID>,
    /// The channel ends a peripheral client that is hardware holds.
    pub per_client: PerClient<ADDR, DATA, STRB, ID>,
    /// What the host tracker reads: give it to [`AxiHost::run`].
    pub host_in: HostIn<ADDR, DATA, STRB, ID>,
    /// What the host tracker drives. Its first three are the `aw`,
    /// `ar` and `w` a router takes.
    pub host_out: HostOut<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker reads. Its first three are the
    /// `aw`, `ar` and `w` a router drives.
    pub per_in: PerIn<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker drives. Its last two are the `b`
    /// and `r` a router takes.
    pub per_out: PerOut<ADDR, DATA, STRB, ID>,
}

/// Make a link for clients that are units. Every channel of the link
/// is made here, as [`axi`] makes them, but the two client ends are
/// handed out as the channel ends themselves.
///
/// `A`, `D`, `S` and `I` are the link's widths, as for [`axi`], which
/// states what each means. There is no `NIDS` here because the
/// tracker that allocates identifiers is a separate unit: a design
/// gives that count to [`AxiHost`] when it names its type.
#[allow(clippy::type_complexity)]
pub fn axi_units<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
>() -> UnitLink<A, D, S, I> {
    // The five AXI channels, host to peripheral and back.
    let (aw_tx, aw_rx) = chan::<Aw<A, I>, DefaultClock>();
    let (ar_tx, ar_rx) = chan::<Ar<A, I>, DefaultClock>();
    let (w_tx, w_rx) = chan::<W<D, S>, DefaultClock>();
    let (b_tx, b_rx) = chan::<B<I>, DefaultClock>();
    let (r_tx, r_rx) = chan::<R<D, I>, DefaultClock>();
    // The host client's channels.
    let (issue_tx, issue_rx) = chan::<Issue<A>, DefaultClock>();
    let (wbeat_tx, wbeat_rx) = chan::<W<D, S>, DefaultClock>();
    let (grant_tx, grant_rx) = chan::<Grant<I>, DefaultClock>();
    let (done_tx, done_rx) = chan::<Done<I>, DefaultClock>();
    let (rdata_tx, rdata_rx) = chan::<R<D, I>, DefaultClock>();
    let (release_tx, release_rx) = chan::<Grant<I>, DefaultClock>();
    // The peripheral client's channels.
    let (req_tx, req_rx) = chan::<PerReq<A, I>, DefaultClock>();
    let (wd_tx, wd_rx) = chan::<W<D, S>, DefaultClock>();
    let (ans_tx, ans_rx) = chan::<Answer<I>, DefaultClock>();
    let (rb_tx, rb_rx) = chan::<R<D, I>, DefaultClock>();
    UnitLink {
        host_client: (
            issue_tx, wbeat_tx, release_tx, grant_rx, done_rx, rdata_rx,
        ),
        per_client: (req_rx, wd_rx, ans_tx, rb_tx),
        host_in: (issue_rx, wbeat_rx, b_rx, r_rx, release_rx),
        host_out: (aw_tx, ar_tx, w_tx, grant_tx, done_tx, rdata_tx),
        per_in: (aw_rx, ar_rx, w_rx, ans_rx, rb_rx),
        per_out: (req_tx, wd_tx, b_tx, r_tx),
    }
}

/// A link, as [`axi`] makes it: the two client ends, and the ports of
/// the two units between them. A design joins [`AxiHost`] and
/// [`AxiPer`] on those ports, or a unit of its own with the same
/// ports, which is the seam a design uses to supply its own tracker.
#[named_type_params(path = crate::bus::axi)]
pub struct Link<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
    const IDS: usize,
> {
    /// The end a host client holds.
    pub host: Host<ADDR, DATA, STRB, ID, IDS>,
    /// The end a peripheral client holds.
    pub per: Per<ADDR, DATA, STRB, ID>,
    /// What the host tracker reads: give it to [`AxiHost::run`].
    pub host_in: HostIn<ADDR, DATA, STRB, ID>,
    /// What the host tracker drives. Its first three are the `aw`,
    /// `ar` and `w` a router takes.
    pub host_out: HostOut<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker reads. Its first three are the
    /// `aw`, `ar` and `w` a router drives.
    pub per_in: PerIn<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker drives. Its last two are the `b`
    /// and `r` a router takes.
    pub per_out: PerOut<ADDR, DATA, STRB, ID>,
}

/// Make a link and get its ends, the way [`chan`] makes a channel and
/// gets its two. Every channel of the link is made here: the five AXI
/// channels between the trackers, and the transaction-level channels
/// between each tracker and its client.
///
/// The five parameters are the link's widths, and every type in this
/// module carries the same ones:
///
/// * `A`, the address width in bits.
/// * `D`, the data width in bits.
/// * `S`, the write strobe width: one bit per byte lane, so `D / 8`.
/// * `I`, the identifier width in bits.
/// * `NIDS`, the size of the client's table of identifiers: at least the
///   `1 << I` identifiers there are, which `host_end` checks where the
///   table is made (issue 2182). A larger table only costs unused slots.
///
/// `S` and `NIDS` are stated rather than computed from `D` and `I`
/// because an expression in a const parameter's position, `U<{D /
/// 8}>`, needs nightly Rust. A link whose `S` disagrees with its `D`
/// will not behave.
///
/// [`chan`]: txhdl::comp::chan
#[allow(clippy::type_complexity)]
pub fn axi<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
    const NIDS: usize,
>() -> Link<A, D, S, I, NIDS> {
    let u = axi_units::<A, D, S, I>();
    Link {
        host: host_end(u.host_client),
        per: per_end(u.per_client),
        host_in: u.host_in,
        host_out: u.host_out,
        per_in: u.per_in,
        per_out: u.per_out,
    }
}

/// A link whose host is a simulation client and whose peripheral is a
/// unit: the host end [`axi`] hands out, and the channel ends
/// [`axi_units`] hands a peripheral that is hardware. It is what a test
/// drives a peripheral written in the lowered subset with, from client
/// code rather than from another unit.
#[named_type_params(path = crate::bus::axi)]
pub struct HostLink<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
    const IDS: usize,
> {
    /// The end a host client holds.
    pub host: Host<ADDR, DATA, STRB, ID, IDS>,
    /// The channel ends a peripheral client that is hardware holds.
    pub per_client: PerClient<ADDR, DATA, STRB, ID>,
    /// What the host tracker reads.
    pub host_in: HostIn<ADDR, DATA, STRB, ID>,
    /// What the host tracker drives.
    pub host_out: HostOut<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker reads.
    pub per_in: PerIn<ADDR, DATA, STRB, ID>,
    /// What the peripheral tracker drives.
    pub per_out: PerOut<ADDR, DATA, STRB, ID>,
}

/// Make a link with a simulation host and a peripheral that is a unit.
/// The parameters are [`axi`]'s.
pub fn axi_to_unit<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
    const NIDS: usize,
>() -> HostLink<A, D, S, I, NIDS> {
    let u = axi_units::<A, D, S, I>();
    HostLink {
        host: host_end(u.host_client),
        per_client: u.per_client,
        host_in: u.host_in,
        host_out: u.host_out,
        per_in: u.per_in,
        per_out: u.per_out,
    }
}

/// The host end over a host client's channel ends.
///
/// `axi` uses this to build the client it hands back. It is public as
/// well, because a design whose peripheral is hardware rather than a
/// client takes its channels from `axi_units` and still wants the
/// verbs on the host side; `ex_flashwin` is such a design.
pub fn host_end<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
    const NIDS: usize,
>(
    (issue, wbeat, release, grant, done, rdata): HostClient<A, D, S, I>,
) -> Host<A, D, S, I, NIDS> {
    const {
        assert!(I < usize::BITS as usize, "host_end: I is too wide");
        assert!(NIDS >= 1 << I, "host_end: NIDS must be at least 1 << I");
    };
    Host {
        issue,
        wbeat,
        grant,
        inbox: Rc::new(Inbox {
            done,
            rdata,
            release,
            slots: RefCell::new(vec![Slot::default(); NIDS]),
            freed: RefCell::new(VecDeque::new()),
            drained: Cell::new(u64::MAX),
        }),
    }
}

/// The peripheral end over a peripheral client's channel ends, the
/// mirror of [`host_end`].
///
/// `axi` uses this to build the end it hands back. It is public as
/// well, because a design whose host is hardware takes its channels
/// from `axi_units` and may still want the peripheral answered by a
/// client; the core's architectural tests are such a design (issue
/// 1442).
pub fn per_end<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
>(
    (req, wd, ans, rb): PerClient<A, D, S, I>,
) -> Per<A, D, S, I> {
    Per {
        req,
        wd,
        port: Rc::new(Port::new(ans, rb)),
        gathering: Rc::new(Cell::new(false)),
    }
}

// ---------------------------------------------------------------------
// The host end

/// What a client asks of a read: a burst at an address, with the
/// AXI4 fields it may set. [`Rd::at`] fills the rest with what an
/// ordinary incrementing burst of whole words uses.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rd<const A: usize> {
    /// The address the burst starts at.
    pub addr: U<A>,
    /// Beats in the burst, counted as beats and not as AXI's `len`.
    pub words: usize,
    /// Bytes per beat, as a power of two. Left at zero the host fills
    /// in the width of a word, since that is what every beat here
    /// carries; see `Host::read` and issue 374.
    pub size: U<3>,
    /// How the address moves from beat to beat.
    pub burst: BurstKind,
    /// An exclusive or locked access, carried and not acted on.
    pub lock: Bit,
    /// The cacheability hints, AXI4's `ARCACHE`.
    pub cache: U<4>,
    /// Privilege, security and instruction fetch, AXI4's `ARPROT`.
    pub prot: U<3>,
    /// A quality-of-service hint.
    pub qos: U<4>,
    /// The region of a peripheral that decodes several.
    pub region: U<4>,
}

impl<const A: usize> Rd<A> {
    /// A burst of `words` beats at `addr`, incrementing.
    pub fn at(addr: impl Into<U<A>>, words: usize) -> Self {
        Rd {
            addr: addr.into(),
            words,
            ..Rd::default()
        }
    }
}

/// What a client asks of a write. The burst's length is the slice it
/// is given, so it can never disagree with the beats that follow.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wr<const A: usize> {
    /// The address the burst starts at.
    pub addr: U<A>,
    /// Bytes per beat, as a power of two. Left at zero the host fills
    /// in the width of a word, since that is what every beat here
    /// carries; see `Host::write` and issue 374.
    pub size: U<3>,
    /// How the address moves from beat to beat.
    pub burst: BurstKind,
    /// An exclusive or locked access, carried and not acted on.
    pub lock: Bit,
    /// The cacheability hints, AXI4's `AWCACHE`.
    pub cache: U<4>,
    /// Privilege and security, AXI4's `AWPROT`.
    pub prot: U<3>,
    /// A quality-of-service hint.
    pub qos: U<4>,
    /// The region of a peripheral that decodes several.
    pub region: U<4>,
}

impl<const A: usize> Wr<A> {
    /// A write at `addr`, incrementing.
    pub fn at(addr: impl Into<U<A>>) -> Self {
        Wr {
            addr: addr.into(),
            ..Wr::default()
        }
    }
}

/// An answer to a burst: the response, and the words a read read.
#[derive(Clone, Debug, Default)]
pub struct Reply<const D: usize> {
    /// How the burst went. A read that failed part way through
    /// reports the response of its last beat.
    pub resp: Resp,
    /// The words a read read, in order. Empty for a write.
    pub data: Vec<U<D>>,
}

/// One identifier's answer, as it is gathered.
#[derive(Clone, Default)]
struct Slot<const D: usize> {
    resp: Resp,
    data: Vec<U<D>>,
    finished: bool,
}

/// Where answers land until the client asks for them. A handle's wait
/// drains whatever the tracker offered into this, so an answer that
/// arrives while another burst is being awaited is kept rather than
/// held at the head of a channel: that is what lets a client await
/// its bursts in any order.
struct Inbox<const D: usize, const I: usize> {
    done: Rx<Done<I>>,
    rdata: Rx<R<D, I>>,
    release: Tx<Grant<I>>,
    slots: RefCell<Vec<Slot<D>>>,
    /// Identifiers whose answers have been taken, waiting to be handed
    /// back to the tracker.
    freed: RefCell<VecDeque<U<I>>>,
    drained: Cell<u64>,
}

impl<const D: usize, const I: usize> Inbox<D, I> {
    /// Take what the tracker offers this step, once per step however
    /// many handles ask.
    fn drain(&self) {
        if self.drained.get() == now() {
            return;
        }
        self.drained.set(now());
        let mut s = self.slots.borrow_mut();
        if let Some(d) = self.done.recv() {
            let k = d.id.raw() as usize;
            s[k].resp = d.resp;
            s[k].finished = true;
        }
        if let Some(b) = self.rdata.recv() {
            let k = b.id.raw() as usize;
            s[k].data.push(b.data);
            s[k].resp = b.resp;
            s[k].finished = b.last.to_bool();
        }
        drop(s);
        // Hand back one identifier a cycle, oldest first.
        let head = {
            let q = self.freed.borrow();
            q.front().copied()
        };
        if let Some(id) = head {
            if self.release.ready().to_bool() {
                self.release.send(Grant { id });
                self.freed.borrow_mut().pop_front();
            }
        }
    }

    fn take(&self, id: usize) -> Option<Reply<D>> {
        let mut s = self.slots.borrow_mut();
        if !s[id].finished {
            return None;
        }
        let slot = std::mem::take(&mut s[id]);
        drop(s);
        self.freed.borrow_mut().push_back(U::from(id));
        Some(Reply {
            resp: slot.resp,
            data: slot.data,
        })
    }
}

/// A burst in flight: the identifier the tracker gave it, and the
/// answer to come. Several may be in flight at once and they may be
/// awaited in any order, which is what out of order means here.
#[named_type_params(path = crate::bus::axi)]
pub struct Pending<const DATA: usize, const ID: usize> {
    id: U<ID>,
    inbox: Rc<Inbox<DATA, ID>>,
}

impl<const D: usize, const I: usize> Pending<D, I> {
    /// The identifier the tracker gave this burst. A client needs it
    /// for nothing; it is here to be printed and traced.
    pub fn id(&self) -> U<I> {
        self.id
    }

    /// Wait for this burst's answer. Awaiting several of these inside
    /// `parallel!` is how a client keeps them all moving; awaiting
    /// them one after another in an order of its own works too,
    /// because an answer that arrives early waits in the inbox.
    pub async fn done(self) -> Reply<D> {
        loop {
            DefaultClock::rising().await;
            self.inbox.drain();
            if let Some(r) = self.inbox.take(self.id.raw() as usize) {
                return r;
            }
        }
    }
}

/// The host end of a link: what a client that issues bursts holds.
/// One process issues on it, since a burst's identifier is told back
/// in the cycle the burst goes out.
///
/// The widths are the link's, the same five everywhere in this
/// module: `ADDR` the address width, `DATA` the data width, `STRB` the
/// strobe width, `ID` the identifier width, and `IDS` how many identifiers
/// there are. See [the module's own documentation](self) for what
/// each means and why none of them is computed.
#[named_type_params(path = crate::bus::axi)]
pub struct Host<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
    const IDS: usize,
> {
    issue: Tx<Issue<ADDR>>,
    wbeat: Tx<W<DATA, STRB>>,
    grant: Rx<Grant<ID>>,
    inbox: Rc<Inbox<DATA, ID>>,
}

/// What a burst's `size` should say: what the client asked for, or,
/// where the client said nothing, the width of a word.
///
/// A client writes an address and a slice of words and never a size,
/// so `Wr` and `Rd` left it at `Default`, which is zero, and zero in
/// AXI is one byte a beat. Every beat this host sends is a whole word
/// of `D` bits with every strobe set, and every read expects a word
/// back, so a burst that said zero was describing itself wrongly. A
/// peripheral that acted on it, a DRAM controller say, would place
/// its beats a byte apart; nothing here acted on it, which is why the
/// tree ran for months without noticing. See issue 374.
///
/// A narrow burst cannot be asked for through this interface anyway,
/// since the strobes are not the client's to set, so filling the
/// field in takes nothing away.
fn beat_size<const D: usize>(asked: U<3>) -> U<3> {
    if asked.raw() != 0 {
        return asked;
    }
    U::from((D / 8).trailing_zeros())
}

// begin{hostapi}
impl<
        const A: usize,
        const D: usize,
        const S: usize,
        const I: usize,
        const NIDS: usize,
    > Host<A, D, S, I, NIDS>
{
    /// Issue a read burst. Returns when the burst has gone out and
    /// the tracker has said which identifier it took, which is the
    /// point from which another burst may be issued.
    pub async fn read(&self, rd: Rd<A>) -> Pending<D, I> {
        let len = rd.words.saturating_sub(1) as u8;
        let id = self
            .issue(Issue {
                read: Bit::One,
                addr: rd.addr,
                len: U::from(len),
                size: beat_size::<D>(rd.size),
                burst: rd.burst,
                lock: rd.lock,
                cache: rd.cache,
                prot: rd.prot,
                qos: rd.qos,
                region: rd.region,
            })
            .await;
        Pending {
            id,
            inbox: self.inbox.clone(),
        }
    }

    /// Issue a write burst and send its beats. The burst's length is
    /// `data`, and the last beat is marked as the last, so a client
    /// never writes `len` or `last`. The beats go out before this
    /// returns, which is what keeps two writes in flight in the order
    /// AXI4 requires of the write data channel.
    ///
    /// The first beat goes out in the step the address phase does, and
    /// the identifier is taken while the beats go, so that bursts
    /// written back to back follow each other with no step between
    /// them (issue 1121). A beat may reach the tracker before its
    /// address phase leaves it, which AXI4 allows; the arbiter and the
    /// router pass a beat on only once its address phase has gone
    /// ahead of it.
    pub async fn write(&self, wr: Wr<A>, data: &[U<D>]) -> Pending<D, I> {
        assert!(!data.is_empty(), "a write burst with no beats");
        let len = (data.len() - 1) as u8;
        let iss = Issue {
            read: Bit::Zero,
            addr: wr.addr,
            len: U::from(len),
            size: beat_size::<D>(wr.size),
            burst: wr.burst,
            lock: wr.lock,
            cache: wr.cache,
            prot: wr.prot,
            qos: wr.qos,
            region: wr.region,
        };
        let strb = !U::<S>::from(0u8);
        let (mut issued, mut sent, mut id) = (false, 0, None);
        while !(issued && sent == data.len() && id.is_some()) {
            DefaultClock::rising().await;
            self.inbox.drain();
            if !issued && self.issue.ready().to_bool() {
                self.issue.send(iss);
                issued = true;
            }
            if issued && sent < data.len() && self.wbeat.ready().to_bool() {
                self.wbeat.send(W {
                    data: data[sent],
                    strb,
                    last: Bit::from_bool(sent + 1 == data.len()),
                });
                sent += 1;
            }
            if id.is_none() {
                id = self.grant.recv().map(|g| g.id);
            }
        }
        Pending {
            id: id.expect("the tracker granted the burst"),
            inbox: self.inbox.clone(),
        }
    }

    /// Offer the address phase, then take the identifier the tracker
    /// allocated for it. Answers keep arriving while this waits.
    async fn issue(&self, iss: Issue<A>) -> U<I> {
        loop {
            DefaultClock::rising().await;
            self.inbox.drain();
            if self.issue.ready().to_bool() {
                self.issue.send(iss);
                break;
            }
        }
        loop {
            DefaultClock::rising().await;
            self.inbox.drain();
            if let Some(g) = self.grant.recv() {
                return g.id;
            }
        }
    }
}

// end{hostapi}

// ---------------------------------------------------------------------
// The peripheral end

/// Where a peripheral client's answers go. An accepted transaction
/// holds one of these, so it may be moved to another process and
/// answered there; the channels inside stay unique, so there is still
/// one driver on each.
///
/// Several processes may answer through one port, and a channel takes
/// one transaction a step, so the port remembers the step each channel
/// was last sent on and a second sender in that step waits for the
/// next. Without that, two answers ready in one step were one answer
/// sent (#182).
struct Port<const D: usize, const I: usize> {
    ans: Tx<Answer<I>>,
    rb: Tx<R<D, I>>,
    ans_at: Cell<u64>,
    rb_at: Cell<u64>,
}

impl<const D: usize, const I: usize> Port<D, I> {
    fn new(ans: Tx<Answer<I>>, rb: Tx<R<D, I>>) -> Self {
        Port {
            ans,
            rb,
            ans_at: Cell::new(u64::MAX),
            rb_at: Cell::new(u64::MAX),
        }
    }

    /// Send a write's response if the channel has room and nobody has
    /// sent on it this step; whether it went.
    fn answer(&self, a: Answer<I>) -> bool {
        if self.ans.ready().to_bool() && self.ans_at.get() != now() {
            self.ans_at.set(now());
            self.ans.send(a);
            return true;
        }
        false
    }

    /// Send a read beat on the same terms.
    fn beat(&self, r: R<D, I>) -> bool {
        if self.rb.ready().to_bool() && self.rb_at.get() != now() {
            self.rb_at.set(now());
            self.rb.send(r);
            return true;
        }
        false
    }
}

/// A write, accepted whole: its address phase and every beat of its
/// data. It answers itself, and it may be answered from a process
/// other than the one that accepted it.
#[named_type_params(path = crate::bus::axi)]
pub struct WriteXact<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    req: PerReq<ADDR, ID>,
    data: Vec<U<DATA>>,
    strb: Vec<U<STRB>>,
    port: Rc<Port<DATA, ID>>,
}

/// A read, accepted: its address phase. It answers itself with the
/// words it asked for, and it may be answered from another process.
#[named_type_params(path = crate::bus::axi)]
pub struct ReadXact<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    req: PerReq<ADDR, ID>,
    port: Rc<Port<DATA, ID>>,
}

/// One accepted AXI transaction, decoded. Nothing of the protocol is
/// left in it: the beats of a write are gathered, the identifier is
/// carried, and answering is one call.
pub enum Xact<const A: usize, const D: usize, const S: usize, const I: usize> {
    /// A write, with every beat of its data already gathered. It is
    /// answered with [`WriteXact::ok`] or [`WriteXact::err`].
    Write(WriteXact<A, D, S, I>),
    /// A read, with the count of beats it asks for. It is answered
    /// with [`ReadXact::data`] or [`ReadXact::err`].
    Read(ReadXact<A, D, S, I>),
}

impl<const A: usize, const D: usize, const S: usize, const I: usize>
    Xact<A, D, S, I>
{
    /// The identifier, for a client that wants to hold transactions
    /// in a table of its own. Answering needs no identifier.
    pub fn id(&self) -> U<I> {
        match self {
            Xact::Write(w) => w.req.id,
            Xact::Read(r) => r.req.id,
        }
    }

    /// The address the burst starts at.
    pub fn addr(&self) -> U<A> {
        match self {
            Xact::Write(w) => w.req.addr,
            Xact::Read(r) => r.req.addr,
        }
    }

    /// Beats in the burst, counted as beats.
    pub fn words(&self) -> usize {
        match self {
            Xact::Write(w) => w.data.len(),
            Xact::Read(r) => r.words(),
        }
    }
}

impl<const A: usize, const D: usize, const S: usize, const I: usize>
    WriteXact<A, D, S, I>
{
    /// The burst's identifier, for a client that keeps the
    /// transactions it has accepted in a table of its own. Answering
    /// needs no identifier.
    pub fn id(&self) -> U<I> {
        self.req.id
    }
    /// The address the burst starts at.
    pub fn addr(&self) -> U<A> {
        self.req.addr
    }
    /// The whole burst's data, gathered before this was handed over.
    pub fn data(&self) -> &[U<D>] {
        &self.data
    }
    /// The lane enables, one per beat.
    pub fn strb(&self) -> &[U<S>] {
        &self.strb
    }
    /// The address phase, for the AXI4 fields a client may care
    /// about: `size`, `burst`, `prot` and the rest.
    pub fn req(&self) -> PerReq<A, I> {
        self.req
    }

    /// Answer it: the write took.
    pub async fn ok(self) {
        self.answer(Resp::Okay).await
    }

    /// Answer it with an error.
    pub async fn err(self, resp: Resp) {
        self.answer(resp).await
    }

    async fn answer(self, resp: Resp) {
        let a = Answer {
            id: self.req.id,
            resp,
        };
        loop {
            DefaultClock::rising().await;
            if self.port.answer(a) {
                return;
            }
        }
    }
}

impl<const A: usize, const D: usize, const S: usize, const I: usize>
    ReadXact<A, D, S, I>
{
    /// The burst's identifier, for a client that keeps the
    /// transactions it has accepted in a table of its own. Answering
    /// needs no identifier.
    pub fn id(&self) -> U<I> {
        self.req.id
    }
    /// The address the burst starts at.
    pub fn addr(&self) -> U<A> {
        self.req.addr
    }
    /// Beats asked for, counted as beats and not as AXI's `len`.
    pub fn words(&self) -> usize {
        self.req.len.raw() as usize + 1
    }
    /// The address phase, for the AXI4 fields a client may care about.
    pub fn req(&self) -> PerReq<A, I> {
        self.req
    }

    /// Answer it with the words it asked for. The beats go out one a
    /// cycle and the last is marked as the last, which the client
    /// neither writes nor counts.
    pub async fn data(self, words: &[U<D>]) {
        assert_eq!(
            words.len(),
            self.words(),
            "a read of {} beats answered with {}",
            self.words(),
            words.len()
        );
        self.beats(words, Resp::Okay).await
    }

    /// Answer it with an error, in as many beats as it asked for.
    pub async fn err(self, resp: Resp) {
        let zero = vec![U::<D>::from(0u8); self.words()];
        self.beats(&zero, resp).await
    }

    async fn beats(self, words: &[U<D>], resp: Resp) {
        for (i, d) in words.iter().enumerate() {
            let beat = R {
                id: self.req.id,
                data: *d,
                resp,
                last: Bit::from_bool(i + 1 == words.len()),
            };
            loop {
                DefaultClock::rising().await;
                if self.port.beat(beat) {
                    break;
                }
            }
        }
    }
}

/// The peripheral end of a link: what a client that answers bursts
/// holds. Several processes may share it, each accepting when it is
/// free, which is how a peripheral keeps more than one transaction
/// open at a time.
///
/// `ADDR`, `DATA`, `STRB` and `ID` are the link's widths; see [the
/// module's own documentation](self). A peripheral end has no `IDS`, because it
/// allocates no identifiers: it answers with the one it was given.
#[named_type_params(path = crate::bus::axi)]
pub struct Per<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
> {
    req: Rx<PerReq<ADDR, ID>>,
    wd: Rx<W<DATA, STRB>>,
    port: Rc<Port<DATA, ID>>,
    gathering: Rc<Cell<bool>>,
}

// begin{accept}
impl<const A: usize, const D: usize, const S: usize, const I: usize>
    Per<A, D, S, I>
{
    /// Wait for a whole AXI transaction. A read is ready as soon as
    /// its address phase arrives; a write is ready when its last beat
    /// has, since AXI4 puts no identifier on the write data channel
    /// and the beats belong to the oldest address phase. One accept
    /// gathers at a time, so several processes may share an end
    /// without taking each other's beats.
    pub async fn accept(&self) -> Xact<A, D, S, I> {
        let req = loop {
            DefaultClock::rising().await;
            if !self.gathering.get() {
                if let Some(q) = self.req.recv() {
                    break q;
                }
            }
        };
        if req.read.to_bool() {
            return Xact::Read(ReadXact {
                req,
                port: self.port.clone(),
            });
        }
        self.gathering.set(true);
        let n = req.len.raw() as usize + 1;
        let mut data = Vec::with_capacity(n);
        let mut strb = Vec::with_capacity(n);
        while data.len() < n {
            DefaultClock::rising().await;
            if let Some(w) = self.wd.recv() {
                data.push(w.data);
                strb.push(w.strb);
            }
        }
        self.gathering.set(false);
        Xact::Write(WriteXact {
            req,
            data,
            strb,
            port: self.port.clone(),
        })
    }
}

// end{accept}

/// Transactions a client has accepted and not answered, by
/// identifier: what a client keeps when the process that accepts is
/// not the process that answers.
#[named_type_params(path = crate::bus::axi)]
pub struct Open<
    const ADDR: usize,
    const DATA: usize,
    const STRB: usize,
    const ID: usize,
>(Rc<RefCell<HashMap<u128, Xact<ADDR, DATA, STRB, ID>>>>);

impl<const A: usize, const D: usize, const S: usize, const I: usize> Clone
    for Open<A, D, S, I>
{
    fn clone(&self) -> Self {
        Open(self.0.clone())
    }
}

impl<const A: usize, const D: usize, const S: usize, const I: usize> Default
    for Open<A, D, S, I>
{
    fn default() -> Self {
        Open(Rc::new(RefCell::new(HashMap::new())))
    }
}

impl<const A: usize, const D: usize, const S: usize, const I: usize>
    Open<A, D, S, I>
{
    /// A table with nothing in it.
    pub fn new() -> Self {
        Self::default()
    }
    /// Keep a transaction until its answer is ready.
    pub fn put(&self, x: Xact<A, D, S, I>) {
        self.0.borrow_mut().insert(x.id().raw(), x);
    }
    /// Take back the transaction an answer belongs to.
    pub fn take(&self, id: impl Into<U<I>>) -> Option<Xact<A, D, S, I>> {
        self.0.borrow_mut().remove(&id.into().raw())
    }
    /// How many are open.
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
    /// Whether none are open.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Serve a peripheral end with `slots` processes, each accepting a
/// transaction when it is free and handing it to `f`, whose body
/// answers it; the process accepts the next once `f` has finished.
/// Several are in flight at once and each is answered as it finishes,
/// so the answers leave in the order the work finished and not the
/// order it arrived.
///
/// This is [`txhdl::pipeline::drive`] for a bus: the client writes
/// the body and nothing of the protocol.
// begin{serve}
pub async fn serve<
    const A: usize,
    const D: usize,
    const S: usize,
    const I: usize,
    F,
    Fut,
>(
    per: Per<A, D, S, I>,
    slots: usize,
    f: F,
) where
    F: Fn(Xact<A, D, S, I>) -> Fut,
    Fut: Future<Output = ()>,
{
    let per = Rc::new(per);
    let f = Rc::new(f);
    join_all((0..slots).map(|_| {
        let per = per.clone();
        let f = f.clone();
        async move {
            loop {
                let x = per.accept().await;
                f(x).await;
            }
        }
    }))
    .await
}
// end{serve}

// The macros #[named_type_params] writes for the structs above are
// re-exported beside them (`path = crate::bus::axi`), so they are
// reached by path from anywhere, `sim`'s too (#1915).
#[macro_use]
pub mod sim;

#[cfg(test)]
mod fuzz;

// ---------------------------------------------------------------------
// The link against the rule written with loops

/// A link driven by clients on both ends, checked against a model of
/// what AXI promises: every burst is answered, a read reads what the
/// writes left, the answers may come back in any order, and a
/// transaction may be answered by a process other than the one that
/// accepted it.
#[cfg(test)]
mod tests {
    use super::*;
    use txhdl::comp::{join2, Running};

    /// The link of the tests: sixteen-bit addresses, thirty-two-bit
    /// words, four lanes, two-bit identifiers, four of them.
    type TestHost = AxiHost<16, 32, 4, 2, 4>;
    type TestPer = AxiPer<16, 32, 4, 2>;
    type TestXact = Xact<16, 32, 4, 2>;

    /// A memory the peripheral clients answer from: the model of what
    /// a read must read.
    #[derive(Clone, Default)]
    struct Model(Rc<RefCell<HashMap<u128, u128>>>);

    impl Model {
        fn put(&self, addr: u128, i: usize, v: u128) {
            self.0.borrow_mut().insert(addr + i as u128, v);
        }
        fn words(&self, addr: u128, n: usize) -> Vec<U<32>> {
            (0..n)
                .map(|i| {
                    let m = self.0.borrow();
                    U::from(*m.get(&(addr + i as u128)).unwrap_or(&0) as u32)
                })
                .collect()
        }
    }

    /// Drive a link with the two clients given, for `cycles` cycles.
    fn run(
        host_in: HostIn<16, 32, 4, 2>,
        host_out: HostOut<16, 32, 4, 2>,
        per_in: PerIn<16, 32, 4, 2>,
        per_out: PerOut<16, 32, 4, 2>,
        client: impl Future<Output = ()>,
        server: impl Future<Output = ()>,
        cycles: usize,
    ) {
        let mut h = TestHost::default();
        let mut p = TestPer::default();
        let mut sim = Running::new(join2(
            join2(h.run(host_in, host_out), p.run(per_in, per_out)),
            join2(client, server),
        ));
        for _ in 0..cycles {
            sim.cycle();
        }
    }

    /// A peripheral client that answers one transaction at a time
    /// from `model`, for as long as the run lasts.
    async fn memory(per: Per<16, 32, 4, 2>, model: Model) {
        loop {
            match per.accept().await {
                Xact::Write(w) => {
                    let addr = w.addr().raw();
                    for (i, d) in w.data().iter().enumerate() {
                        model.put(addr, i, d.raw());
                    }
                    w.ok().await;
                }
                Xact::Read(r) => {
                    let words = model.words(r.addr().raw(), r.words());
                    r.data(&words).await;
                }
            }
        }
    }

    #[test]
    fn a_read_reads_what_the_write_wrote() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = out.clone();
        let client = async move {
            let words = [U::from(0x11u32), U::from(0x22u32), U::from(0x33u32)];
            let w = host.write(Wr::at(0x100u32), &words).await;
            let r = host.read(Rd::at(0x100u32, 3)).await;
            let wr = w.done().await;
            let rd = r.done().await;
            o.borrow_mut().push((wr.resp, rd.resp, rd.data));
        };
        run(
            host_in,
            host_out,
            per_in,
            per_out,
            client,
            memory(per, Model::default()),
            80,
        );
        let got = out.borrow();
        assert_eq!(got.len(), 1, "the burst was never answered");
        let (wresp, rresp, data) = &got[0];
        assert_eq!(*wresp, Resp::Okay);
        assert_eq!(*rresp, Resp::Okay);
        let raw: Vec<u128> = data.iter().map(|d| d.raw()).collect();
        assert_eq!(raw, vec![0x11, 0x22, 0x33]);
    }

    /// Three bursts in flight, answered by a peripheral that holds
    /// them open and answers the last one first. The client awaits
    /// them in issue order and still gets each its own answer, which
    /// is what the identifiers are for.
    #[test]
    fn answers_come_back_out_of_order() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let model = Model::default();
        for (i, v) in [0xa0u128, 0xb0, 0xc0].iter().enumerate() {
            model.put(0x200 + i as u128, 0, *v);
        }
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = out.clone();
        let client = async move {
            let r0 = host.read(Rd::at(0x200u32, 1)).await;
            let r1 = host.read(Rd::at(0x201u32, 1)).await;
            let r2 = host.read(Rd::at(0x202u32, 1)).await;
            let ids = (r0.id(), r1.id(), r2.id());
            let a0 = r0.done().await;
            let a1 = r1.done().await;
            let a2 = r2.done().await;
            o.borrow_mut()
                .push((ids, a0.data[0], a1.data[0], a2.data[0]));
        };
        // The order the answers leave in: the third, the first, the
        // second, however they arrived.
        let order = Rc::new(RefCell::new(Vec::new()));
        let seen = order.clone();
        let server = async move {
            let open = Open::<16, 32, 4, 2>::new();
            let mut held: Vec<u128> = Vec::new();
            // Accept all three, then answer them in a shuffled order.
            for _ in 0..3 {
                let x = per.accept().await;
                held.push(x.id().raw());
                open.put(x);
            }
            for k in [2usize, 0, 1] {
                if let Some(Xact::Read(r)) = open.take(U::<2>::new(held[k])) {
                    let words = model.words(r.addr().raw(), r.words());
                    seen.borrow_mut().push(held[k]);
                    r.data(&words).await;
                }
            }
        };
        run(host_in, host_out, per_in, per_out, client, server, 120);
        let got = out.borrow();
        assert_eq!(got.len(), 1, "the bursts were never all answered");
        let ((i0, i1, i2), d0, d1, d2) = &got[0];
        assert_ne!(i0.raw(), i1.raw(), "two bursts took one identifier");
        assert_ne!(i1.raw(), i2.raw(), "two bursts took one identifier");
        assert_eq!((d0.raw(), d1.raw(), d2.raw()), (0xa0, 0xb0, 0xc0));
        assert_eq!(
            *order.borrow(),
            vec![i2.raw(), i0.raw(), i1.raw()],
            "the peripheral did not answer out of order"
        );
    }

    /// A transaction accepted in one process and answered in another,
    /// which is what a peripheral that forwards its work does.
    #[test]
    fn a_transaction_is_answered_by_another_process() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let model = Model::default();
        model.put(0x300, 0, 0x5eed);
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = out.clone();
        let client = async move {
            let r = host.read(Rd::at(0x300u32, 1)).await;
            let a = r.done().await;
            o.borrow_mut().push(a.data[0].raw());
        };
        let open = Open::<16, 32, 4, 2>::new();
        let (taker, giver) = (open.clone(), open.clone());
        let accept = async move {
            loop {
                let x = per.accept().await;
                taker.put(x);
            }
        };
        let answer = async move {
            // A worker that takes its time, then answers whatever is
            // open, from a process that never called accept.
            loop {
                DefaultClock::rising().await;
                let ids: Vec<u128> = giver.0.borrow().keys().copied().collect();
                if let Some(id) = ids.first() {
                    if let Some(Xact::Read(r)) = giver.take(U::<2>::new(*id)) {
                        let words = model.words(r.addr().raw(), r.words());
                        r.data(&words).await;
                    }
                }
            }
        };
        let server = join2(accept, answer);
        run(host_in, host_out, per_in, per_out, client, server, 80);
        assert_eq!(*out.borrow(), vec![0x5eed], "no answer came back");
    }

    /// A soak: bursts of one to four words at pseudorandom addresses,
    /// reads and writes mixed, served by `serve` with four slots, so
    /// several are open at once. Every read must read what the last
    /// write to that address left.
    #[test]
    fn every_burst_is_answered_and_reads_agree_with_writes() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let model = Model::default();
        let shadow = model.clone();
        let out = Rc::new(RefCell::new(Vec::<(u128, Vec<u128>)>::new()));
        let o = out.clone();
        let asked = Rc::new(RefCell::new(Vec::<(u128, Vec<u128>)>::new()));
        let a = asked.clone();
        let client = async move {
            let mut x = 0x2545_f491u32;
            let mut next = 1u32;
            for _ in 0..24 {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let words = (x as usize % 4) + 1;
                let addr = ((x >> 8) % 8) * 4;
                if x & 0x40 == 0 {
                    let vs: Vec<U<32>> =
                        (0..words).map(|i| U::from(next + i as u32)).collect();
                    next += words as u32;
                    // What this write leaves behind, for the check.
                    a.borrow_mut().push((
                        u128::MAX,
                        vs.iter().map(|v| v.raw()).collect(),
                    ));
                    let w = host.write(Wr::at(addr), &vs).await;
                    let r = w.done().await;
                    assert_eq!(r.resp, Resp::Okay, "a write was refused");
                } else {
                    let want: Vec<u128> = shadow
                        .words(addr as u128, words)
                        .iter()
                        .map(|v| v.raw())
                        .collect();
                    let r = host.read(Rd::at(addr, words)).await;
                    let got = r.done().await;
                    assert_eq!(got.resp, Resp::Okay, "a read was refused");
                    o.borrow_mut().push((
                        addr as u128,
                        got.data.iter().map(|v| v.raw()).collect(),
                    ));
                    assert_eq!(
                        got.data.iter().map(|v| v.raw()).collect::<Vec<_>>(),
                        want,
                        "a read of {words} words at {addr:#x} disagreed"
                    );
                }
            }
        };
        let server = serve(per, 4, move |x: TestXact| {
            let model = model.clone();
            async move {
                match x {
                    Xact::Write(w) => {
                        let addr = w.addr().raw();
                        for (i, d) in w.data().iter().enumerate() {
                            model.put(addr, i, d.raw());
                        }
                        w.ok().await;
                    }
                    Xact::Read(r) => {
                        let words = model.words(r.addr().raw(), r.words());
                        r.data(&words).await;
                    }
                }
            }
        });
        run(host_in, host_out, per_in, per_out, client, server, 1200);
        assert!(
            out.borrow().len() >= 6,
            "too few reads completed: {}",
            out.borrow().len()
        );
        assert!(!asked.borrow().is_empty(), "no writes were made at all");
    }

    /// A peripheral client that records what each burst said its beats
    /// were, and answers so the run moves on.
    async fn sizes(per: Per<16, 32, 4, 2>, seen: Rc<RefCell<Vec<u128>>>) {
        loop {
            match per.accept().await {
                Xact::Write(w) => {
                    seen.borrow_mut().push(w.req().size.raw());
                    w.ok().await;
                }
                Xact::Read(r) => {
                    seen.borrow_mut().push(r.req().size.raw());
                    let n = r.words();
                    r.data(&vec![U::<32>::from(0u32); n]).await;
                }
            }
        }
    }

    /// A burst says it carries words, because that is what it carries.
    ///
    /// A client writes an address and a slice of words and never a
    /// size, so `Wr` and `Rd` left it at `Default`, and zero in AXI is
    /// one byte a beat. Every burst in the tree therefore described
    /// itself wrongly, and nothing noticed because nothing here acts
    /// on `size`: a peripheral that did, a DRAM controller say, would
    /// have put the beats a byte apart. That is issue 374.
    #[test]
    fn a_burst_says_it_carries_words() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let client = async move {
            let beats = [U::from(0x11u32), U::from(0x22u32)];
            host.write(Wr::at(0x100u32), &beats).await.done().await;
            host.read(Rd::at(0x100u32, 2)).await.done().await;
        };
        run(
            host_in,
            host_out,
            per_in,
            per_out,
            client,
            sizes(per, seen.clone()),
            120,
        );
        let seen = seen.borrow();
        assert_eq!(seen.len(), 2, "both bursts reached the peripheral");
        // Four bytes a beat on a thirty-two bit link, which is two as
        // a power of two. Zero, the default, would be one byte.
        assert_eq!(seen[0], 2, "the write said words");
        assert_eq!(seen[1], 2, "the read said words");
    }

    /// A client that does mean something other than a word is still
    /// heard, since the host fills the field in only where it was left
    /// empty. Nothing in the tree asks for this, and a narrow beat
    /// cannot be expressed here anyway, the strobes not being the
    /// client's to set; what the test holds is that the host fills a
    /// gap rather than overriding an answer.
    #[test]
    fn a_size_the_client_states_is_left_alone() {
        let Link {
            host,
            per,
            host_in,
            host_out,
            per_in,
            per_out,
        } = axi::<16, 32, 4, 2, 4>();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let client = async move {
            let half = Rd {
                addr: U::from(0x100u32),
                words: 2,
                size: U::from(1u8),
                ..Rd::default()
            };
            host.read(half).await.done().await;
        };
        run(
            host_in,
            host_out,
            per_in,
            per_out,
            client,
            sizes(per, seen.clone()),
            120,
        );
        assert_eq!(seen.borrow()[0], 1, "two bytes, as the client said");
    }
}
