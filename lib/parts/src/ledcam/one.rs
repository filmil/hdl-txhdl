// SPDX-License-Identifier: Apache-2.0
//! One line on LED 3, for a design that keeps its other three LEDs
//! (issue 2258).
//!
//! The reader finds the LEDs, their order and their levels by the
//! calibration's pattern on all four. So LEDs 0 to 2 show the pattern too
//! while it runs, and are dark for `CAL_LEAD` symbols before it, since the
//! reader looks for four LEDs that light together. That is 33 symbols in
//! every `EVERY`, and all the rest of the time they show the design's own
//! values. Nothing on them passes for a frame, as nothing there has the
//! frames' check.
use super::{CamCal, CamLine};
use txhdl::comp::{
    chan, signal, tie, Clock, DefaultClock, In, Out, Reg, Rx, Unit,
};
use txhdl::types::{Bit, U};
use txhdl::{join, lower, with, Trace};

/// Takes the stops of the three lines that are not there. The calibration
/// waits until each of the four has room, so somebody has to take them.
#[derive(Trace, Default)]
pub struct NoLines {
    /// The last stop taken. Nothing reads it.
    pub last: Reg<Bit>,
}

#[lower]
impl Unit<(Rx<Bit>, Rx<Bit>, Rx<Bit>), ()> for NoLines {
    async fn run(
        &mut self,
        (stop0, stop1, stop2): (Rx<Bit>, Rx<Bit>, Rx<Bit>),
        _o: (),
    ) {
        loop {
            DefaultClock::rising().await;
            let told = stop0.peek().is_some();
            let to = stop0.recv_if(Bit::One).unwrap_or_default();
            let _ = stop1.recv_if(Bit::One);
            let _ = stop2.recv_if(Bit::One);
            with!(self <= { told ? last: to });
        }
    }
}

// begin{one}
/// One line on LED 3, with the calibration on all four LEDs.
///
/// In: the line's bytes, and what LEDs 0 to 2 show, one for lit; bit 3 of
/// it is not used. Out: the pins. The parameters are those of
/// [`super::LedCam`].
#[derive(Trace, Default)]
pub struct CamOne<
    const SYM: usize,
    const MAX: usize,
    const WAIT: usize,
    const EVERY: usize,
    const POL: usize,
> {
    /// The line on LED 3.
    pub line: CamLine<SYM, MAX, WAIT>,
    /// The calibration and the pins.
    pub cal: CamCal<SYM, EVERY, POL>,
    /// What takes the stops of the other three.
    pub none: NoLines,
}

#[lower]
impl<
        const SYM: usize,
        const MAX: usize,
        const WAIT: usize,
        const EVERY: usize,
        const POL: usize,
    > Unit for CamOne<SYM, MAX, WAIT, EVERY, POL>
{
    async fn run(
        &mut self,
        (bytes, own): (Rx<U<8>>, In<U<4>>),
        pins: Out<U<4>>,
    ) {
        let (stop0_out, stop0) = chan::<Bit, DefaultClock>();
        let (stop1_out, stop1) = chan::<Bit, DefaultClock>();
        let (stop2_out, stop2) = chan::<Bit, DefaultClock>();
        let (stop3_out, stop3) = chan::<Bit, DefaultClock>();
        // The one line answers for all four.
        let (held_out, held0) = signal::<Bit, DefaultClock>();
        let held1 = held0.clone();
        let held2 = held0.clone();
        let held3 = held0.clone();
        let (led_out, led) = signal::<Bit, DefaultClock>();
        join!(
            self.line.run((bytes, stop3), (led_out, held_out)),
            self.cal.run(
                (
                    held0,
                    held1,
                    held2,
                    held3,
                    tie(Bit::Zero),
                    tie(Bit::Zero),
                    tie(Bit::Zero),
                    led,
                    own,
                    tie(U::<4>::from(8u8)),
                    tie(U::<4>::from(7u8)),
                ),
                (stop0_out, stop1_out, stop2_out, stop3_out, pins),
            ),
            self.none.run((stop0, stop1, stop2), ()),
        )
        .await;
    }
}
// end{one}

#[cfg(test)]
mod tests {
    use super::super::read::{Deframer, Event};
    use super::super::{CAL_EACH, CAL_LEAD, CAL_LEN, CAL_OFF, CAL_ON};
    use super::*;
    use txhdl::comp::Running;

    /// LEDs 0 to 2 show the design's own values at every cycle in which the
    /// pattern does not run, up to its two edges; they are dark before it for
    /// its lead, and show it when it runs; the line's bytes come back from
    /// LED 3; and `POL` inverts the pins it names.
    #[test]
    fn the_others_are_the_designs_but_for_the_pattern() {
        const SYM: usize = 3;
        const POL: usize = 0b1010;
        const EVERY: usize = 300;
        let (tx, rx) = chan::<U<8>, DefaultClock>();
        let (own_o, own) = signal::<U<4>, DefaultClock>();
        let (pins_o, pins) = signal::<U<4>, DefaultClock>();
        let mut one = CamOne::<SYM, 8, 20, EVERY, POL>::default();
        let tick = one.line.tick;
        let (state, pos) = (one.cal.state, one.cal.pos);
        let mut sim = Running::new(one.run((rx, own), pins_o));
        let sent: Vec<u8> = (0..200u8).map(|i| i.wrapping_mul(29)).collect();
        let (mut next, mut got) = (0, Vec::<u8>::new());
        let mut deck = Deframer::new();
        let mut cycles = [0usize; 4];
        for c in 0..SYM * 4000 {
            if next < sent.len() && tx.ready().to_bool() {
                tx.send(U::from(sent[next]));
                next += 1;
            }
            // A value that changes at every cycle, so that a cycle's delay
            // would be seen.
            let mine = ((c * 5) >> 1) as u8 & 7;
            own_o.set(U::from(mine));
            let (now, at) = (state.get().raw(), pos.get().raw() as usize);
            sim.cycle();
            let p = pins.get().raw() as u8 ^ POL as u8;
            let want = if now < 2 {
                mine
            } else if now == 3 {
                0
            } else if at < CAL_ON {
                7
            } else if at < CAL_ON + CAL_OFF {
                0
            } else {
                (1 << ((at - CAL_ON - CAL_OFF) / CAL_EACH)) & 7
            };
            assert_eq!(p & 7, want, "cycle {c}, state {now} at {at}");
            cycles[now as usize] += 1;
            if state.get().raw() < 2 && tick.get().raw() as usize == SYM / 2 {
                if let Some(Event::Frame { payload, .. }) = deck.push(p > 7) {
                    got.extend(payload);
                }
            }
        }
        let shown = cycles[2] / (SYM * CAL_LEN);
        assert!(shown >= 3, "{cycles:?}");
        assert!(cycles[3] >= shown * SYM * CAL_LEAD, "{cycles:?}");
        assert!(got.len() > 100, "{} bytes", got.len());
        assert_eq!(got, sent[..got.len()], "the line's bytes");
    }
}
