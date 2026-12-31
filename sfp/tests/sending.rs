// SPDX-License-Identifier: Apache-2.0
//! `Sending`: one wrong word for each time it is asked.
use sfp::sending::Sending;
use sfp::{Board, Line};
use txhdl::comp::{signal, Clock, Running, Unit};
use txhdl::types::{Bit, U};

#[test]
fn one_wrong_word_for_each_fault() {
    let (pattern, pattern_in) = signal::<U<3>, Line>();
    let (invert, invert_in) = signal::<Bit, Line>();
    let (fault, fault_in) = signal::<Bit, Line>();
    let (prbs_out, prbs) = signal::<U<3>, Line>();
    let (polarity_out, polarity) = signal::<Bit, Line>();
    let (spoil_out, spoil) = signal::<Bit, Line>();
    let mut unit = Sending::default();
    let mut run = Running::new(unit.run(
        (pattern_in, invert_in, fault_in),
        (prbs_out, polarity_out, spoil_out),
    ));
    pattern.set(4u32);
    invert.set(true);
    // Clocks of the board's for which each fault is high, and low after.
    for (high, low) in [(1, 6), (1, 1), (1, 9), (5, 4)] {
        let mut spoilt = 0;
        for clock in 0..high + low + 4 {
            fault.set(clock < high);
            for _ in 0..Board::PERIOD / Line::PERIOD {
                for _ in 0..Line::PERIOD {
                    run.step();
                }
                spoilt += u32::from(spoil.get() == Bit::One);
            }
        }
        assert_eq!(spoilt, 1, "a fault of {high} clocks");
    }
    assert_eq!(prbs.get().raw(), 4);
    assert_eq!(polarity.get(), Bit::One);
}
