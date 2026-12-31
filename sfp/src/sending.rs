// SPDX-License-Identifier: Apache-2.0
//! What a transmitter is told on its own clock.
use txhdl::comp::{Clock, In, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, with, Trace};

use crate::Line;

// begin{sending}
/// Sets a transmitter's pattern, and has it send one wrong word when asked.
///
/// In, from the board's clock: `pattern` and `invert`; and `fault`, high for
/// one clock of the board's, which is two here. Out, to the transceiver:
/// `prbs`, the pattern to send; `polarity`; and `spoil`, high for one word
/// for each `fault`.
///
/// The two clocks come from one source, so no input is caught in the middle
/// of a change. The first two registers of each are there for the distance.
#[derive(Trace, Default)]
pub struct Sending {
    /// The pattern, one clock on.
    pub pattern1: Reg<U<3>, Line>,
    /// The same, two clocks on.
    pub pattern2: Reg<U<3>, Line>,
    /// Whether to invert, one clock on.
    pub invert1: Reg<Bit, Line>,
    /// The same, two clocks on.
    pub invert2: Reg<Bit, Line>,
    /// The fault, one clock on.
    pub fault1: Reg<Bit, Line>,
    /// The same, two clocks on.
    pub fault2: Reg<Bit, Line>,
    /// The word that is spoilt.
    pub spoils: Reg<Bit, Line>,
}
// end{sending}

// begin{sendingrun}
#[lower]
impl Unit for Sending {
    async fn run(
        &mut self,
        (pattern, invert, fault): (
            In<U<3>, Line>,
            In<Bit, Line>,
            In<Bit, Line>,
        ),
        (prbs, polarity, spoil): (
            Out<U<3>, Line>,
            Out<Bit, Line>,
            Out<Bit, Line>,
        ),
    ) {
        loop {
            Line::rising().await;
            with!(self <= {
                pattern1: pattern.get(),
                pattern2: self.pattern1.get(),
                invert1: invert.get(),
                invert2: self.invert1.get(),
                fault1: fault.get(),
                fault2: self.fault1.get(),
                spoils: self.fault1.get() & !self.fault2.get(),
            });
            prbs.set(self.pattern2.get());
            polarity.set(self.invert2.get());
            spoil.set(self.spoils.get());
        }
    }
}
// end{sendingrun}
