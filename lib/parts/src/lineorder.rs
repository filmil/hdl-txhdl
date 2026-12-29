// SPDX-License-Identifier: Apache-2.0
//! The characters of a recovered line, put in the order they were sent.
//!
//! A receiver with four characters a clock finds the borders of the
//! characters by the comma, but not which of the four is the first. The
//! seven-series one puts the comma on character 0 or on character 2, and
//! which of the two it is changes from one start to the next. A
//! [`crate::boardlink::BoardLink`] wants it on character 0. [`LineOrder`]
//! stands between the two, on the line's clock:
//!
//! - It looks for the order: eight good idle beats
//!   ([`crate::boardlink::IDLE`]) in one position, with no bad character
//!   between them and none in the other position, and never `LOST` beats
//!   from one to the next without another.
//! - It gives the beats in that order. In the second position half a beat
//!   is held back and joined to half of the next one.
//! - It says when the order is lost: when no good idle beat came for
//!   `LOST` beats. A link's end puts one after each frame, so [`lost_after`]
//!   gives a time that a line full of the longest frames never takes.
//!
//! While there is no order `line_valid` is low and `search` is high, which
//! is the level that lets the receiver look for commas. It is low while
//! there is order, since a bad character may look like a comma, and the
//! receiver would then move the borders of a line that was good.
//!
//! # What the board's side sees
//!
//! `turn` changes its value with the eighth good idle beat, the one that
//! brings the order, and with every eighth after it while there is order,
//! and nowhere else. So a circuit on another clock sees by it alone that the
//! line is in order and that its clock runs: a line that is lost and a clock
//! that stands still both leave the bit as it is. A level could not say the
//! second, since it stands still too.
//!
//! # The receiver's reset
//!
//! `runs` is low while the receiver is in reset, and until its clock is
//! steady again after it. It clears the order and leaves `turn` alone. Where
//! the clock stands still during a reset, `runs` has to be low for one clock
//! after it goes on. It is on the line's clock, so the design brings it over
//! with two flip-flops of its own.
use crate::boardlink::IDLE;
use txhdl::comp::{mux, Clock, Domain, In, IsDomain, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{cat, lower, with, Trace};

/// The `LOST` for a link whose longest frame takes `clocks` clocks, as
/// [`crate::boardlink::frame_clocks`] counts them: two frames, so that one
/// bad idle beat between them does not lose the line, and at least 64.
/// A link has no frame of more than 255 clocks, and the unit counts to 512.
pub const fn lost_after(clocks: usize) -> usize {
    assert!(clocks <= 256, "a frame takes at most 256 clocks");
    if clocks > 32 {
        2 * clocks
    } else {
        64
    }
}

// begin{unit}
/// The order of the characters on a recovered line of four characters a
/// clock. `Out` of the unit are `(line_data, line_k, line_bad, line_valid)`
/// for a [`crate::boardlink::BoardLink`], then `(search, turn)`.
#[txhdl::named_type_params(
    reuse(::txhdl::comp::named::Domain),
    path = crate::lineorder
)]
#[derive(Trace)]
pub struct LineOrder<const LOST: usize, Domain: Clock> {
    /// The upper half of the beat before, which is the lower half of a
    /// word in the second position: its characters, marks and errors.
    pub held: Reg<U<16>, Domain>,
    /// The marks of `held`.
    pub held_k: Reg<U<2>, Domain>,
    /// The errors of `held`.
    pub held_bad: Reg<U<2>, Domain>,
    /// The first character is on character 2, and not on 0.
    pub high: Reg<Bit, Domain>,
    /// Good idle beats in that position, by eights.
    pub count: Reg<U<3>, Domain>,
    /// The line is in order.
    pub order: Reg<Bit, Domain>,
    /// Beats since the last good idle one.
    pub since: Reg<U<9>, Domain>,
    /// Changes with every eighth good idle beat, the one that brings the
    /// order among them.
    pub turned: Reg<Bit, Domain>,
    /// The word that goes out.
    pub word: Reg<U<32>, Domain>,
    /// The marks of `word`.
    pub marks: Reg<U<4>, Domain>,
    /// A character of `word` was bad.
    pub wrong: Reg<Bit, Domain>,
}
// end{unit}

impl<const LOST: usize, C: Clock> LineOrder<LOST, Domain<C>> {
    /// The limit fits its counter, checked where the unit is built.
    const CHECKED: () = {
        assert!(LOST >= 64, "LOST is at least 64, see lost_after");
        assert!(LOST <= 512, "LOST is at most 512");
    };
}

/// Written out for the check, and since a derived `Default` would ask the
/// clock to be `Default` too.
impl<const LOST: usize, C: Clock> Default for LineOrder<LOST, Domain<C>> {
    fn default() -> Self {
        let () = Self::CHECKED;
        LineOrder {
            held: Reg::default(),
            held_k: Reg::default(),
            held_bad: Reg::default(),
            high: Reg::default(),
            count: Reg::default(),
            order: Reg::default(),
            since: Reg::default(),
            turned: Reg::default(),
            word: Reg::default(),
            marks: Reg::default(),
            wrong: Reg::default(),
        }
    }
}

// begin{run}
#[lower]
impl<const LOST: usize, C: Clock>
    Unit<
        (In<U<32>, C>, In<U<4>, C>, In<U<4>, C>, In<Bit, C>),
        (
            Out<U<32>, C>,
            Out<U<4>, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
        ),
    > for LineOrder<LOST, Domain<C>>
{
    async fn run(
        &mut self,
        (data, k, bad, runs): (
            In<U<32>, C>,
            In<U<4>, C>,
            In<U<4>, C>,
            In<Bit, C>,
        ),
        (line_data, line_k, line_bad, line_valid, search, turn): (
            Out<U<32>, C>,
            Out<U<4>, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
            Out<Bit, C>,
        ),
    ) {
        loop {
            C::rising().await;
            let (data, k, bad, runs) =
                (data.get(), k.get(), bad.get(), runs.get());
            // The word in the second position: half of the beat before,
            // then half of this one.
            let data2 = cat!(data.slice::<0, 16>(), self.held.get());
            let k2 = cat!(k.slice::<0, 2>(), self.held_k.get());
            let bad2 = cat!(bad.slice::<0, 2>(), self.held_bad.get());
            let idle0 = (data == IDLE) & (k == 1) & (bad == 0);
            let idle2 = (data2 == IDLE) & (k2 == 1) & (bad2 == 0);
            let high = self.high.get();
            let order = self.order.get();
            let good = mux(high, idle2, idle0);
            let other = mux(high, idle0, idle2);
            let fault = mux(high, bad2, bad) != 0;
            with!(self <= {
                held: data.slice::<16, 16>(),
                held_k: k.slice::<2, 2>(),
                held_bad: bad.slice::<2, 2>(),
                word: mux(high, data2, data),
                marks: mux(high, k2, k),
                wrong: fault,
            });
            if !runs {
                self.order.set(false);
                self.count.set(0);
                self.since.set(0);
            } else if good {
                self.count.set(self.count + 1);
                self.since.set(0);
                if self.count == 7 {
                    self.order.set(true);
                    self.turned.set(!self.turned.get());
                }
            } else if !order & other {
                self.high.set(!high);
                self.count.set(1);
                self.since.set(0);
            } else if !order & fault {
                self.count.set(0);
                self.since.set(0);
            } else if self.since == (LOST - 1) as u32 {
                self.order.set(false);
                self.count.set(0);
                self.since.set(0);
            } else {
                self.since.set(self.since + 1);
            }
            line_data.set(self.word.get());
            line_k.set(self.marks.get());
            line_bad.set(self.wrong.get());
            line_valid.set(order);
            search.set(!order);
            turn.set(self.turned.get());
        }
    }
}
// end{run}

#[cfg(test)]
mod tests;
