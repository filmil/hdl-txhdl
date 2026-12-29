// SPDX-License-Identifier: Apache-2.0
//! What `#[pipeline(mul = 3)]` is to write for this function (issue 2252),
//! written by hand:
//!
//! ```text
//! async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
//!     let p = mul(a, b);
//!     p.await + c
//! }
//! ```
//!
//! A call takes a line of the station at the one wait, `mac_wait0`, and
//! keeps it until its result leaves. The line's number is the call's
//! hidden tag, and it goes through the multiplier with the operands. The
//! results leave in the order of the calls.
use txhdl::comp::{mux, Clock, DefaultClock, Mem, Reg, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace, Transaction, Value};

/// The arguments of a call, which the input channel takes as one value.
#[derive(Transaction, Value, Clone, Copy, Default, Debug)]
pub struct MacIn {
    pub a: U<32>,
    pub b: U<32>,
    pub c: U<64>,
}

/// The pipeline, of `LINES` lines, at most four. A call is on its way for
/// the multiplier's three clocks and leaves in the next, so four lines take
/// a call at every clock, and three take one in three clocks out of four.
///
/// Whether a call is taken depends on registers alone, and not on the
/// output's room in the same clock. So no path goes back through a row of
/// such pipelines; a line that is given back is free one clock later. A
/// result is offered only when the output has room, as in every unit, and a
/// channel's room is a register, so no loop closes there either.
///
/// The multiplier never waits: every product has its cell in the station.
/// Its three stages are registers around a product. Whether they become a
/// multiplier block's own is for the synthesis to say.
#[derive(Trace)]
pub struct Mac<const LINES: usize> {
    /// The line of the next call, and the line whose result leaves next.
    pub tag: Reg<U<2>>,
    pub head: Reg<U<2>>,
    /// The operation `p`: a product, its line and whether there is one, at
    /// each of its stages.
    pub p0_v: Reg<Bit>,
    pub p0_tag: Reg<U<2>>,
    pub p0: Reg<U<64>>,
    pub p1_v: Reg<Bit>,
    pub p1_tag: Reg<U<2>>,
    pub p1: Reg<U<64>>,
    pub p2_v: Reg<Bit>,
    pub p2_tag: Reg<U<2>>,
    pub p2: Reg<U<64>>,
    /// The station: the lines in use, those that hold their `p`, and the
    /// cells.
    pub wait0_busy: Reg<U<LINES>>,
    pub wait0_has_p: Reg<U<LINES>>,
    pub wait0_c: Mem<U<64>, LINES>,
    pub wait0_p: Mem<U<64>, LINES>,
}

/// What `#[derive(Default)]` writes, with the number of lines checked where
/// the type is made: a line's number has two bits.
impl<const LINES: usize> Default for Mac<LINES> {
    fn default() -> Self {
        const { assert!(LINES != 0 && LINES < 5, "Mac: one to four lines") };
        Mac {
            tag: Default::default(),
            head: Default::default(),
            p0_v: Default::default(),
            p0_tag: Default::default(),
            p0: Default::default(),
            p1_v: Default::default(),
            p1_tag: Default::default(),
            p1: Default::default(),
            p2_v: Default::default(),
            p2_tag: Default::default(),
            p2: Default::default(),
            wait0_busy: Default::default(),
            wait0_has_p: Default::default(),
            wait0_c: Default::default(),
            wait0_p: Default::default(),
        }
    }
}

#[lower]
impl<const LINES: usize> Unit for Mac<LINES> {
    async fn run(&mut self, inp: Rx<MacIn>, out: Tx<U<64>>) {
        loop {
            DefaultClock::rising().await;
            let (tag, head) = (self.tag.get(), self.head.get());
            let busy = self.wait0_busy.get();
            let has_p = self.wait0_has_p.get();
            let last = U::<2>::from(LINES - 1);
            let none = U::<LINES>::from(0u8);
            // A call comes in if its line is free.
            let free = !busy.bit(tag.raw() as usize);
            let call = inp.head();
            let take = inp.peek().is_some() & free;
            let _ = inp.recv_if(free);
            // The oldest call's result leaves if its product is in its cell,
            // or comes now, and the output has room.
            let p2_v = self.p2_v.get();
            let p2_tag = self.p2_tag.get();
            let held = has_p.bit(head.raw() as usize);
            let comes = p2_v & (p2_tag == head);
            let send = (held | comes) & out.ready();
            let p = mux(held, self.wait0_p.read(head), self.p2.get());
            let result = p + self.wait0_c.read(head);
            // The lines that are taken, filled and given back.
            let taken =
                mux(take, U::<LINES>::from(1u8) << (tag.raw() as usize), none);
            let filled = mux(
                p2_v,
                U::<LINES>::from(1u8) << (p2_tag.raw() as usize),
                none,
            );
            let given =
                mux(send, U::<LINES>::from(1u8) << (head.raw() as usize), none);
            with!(self <= {
                take ? {
                    wait0_c.at(tag): call.c,
                    tag: mux(tag == last, U::<2>::from(0u8), tag + 1)
                },
                p0_v: take,
                p0_tag: tag,
                p0: call.a.mul::<64>(call.b),
                p1_v: self.p0_v.get(),
                p1_tag: self.p0_tag.get(),
                p1: self.p0.get(),
                p2_v: self.p1_v.get(),
                p2_tag: self.p1_tag.get(),
                p2: self.p1.get(),
                p2_v ? wait0_p.at(p2_tag): self.p2.get(),
                wait0_busy: (busy | taken) & !given,
                wait0_has_p: (has_p | filled) & !given,
                send ? head: mux(head == last, U::<2>::from(0u8), head + 1),
            });
            if send.to_bool() {
                out.send(result);
            }
        }
    }
}
