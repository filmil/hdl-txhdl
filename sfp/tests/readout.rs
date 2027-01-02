// SPDX-License-Identifier: Apache-2.0
//! `Readout`: each address, each setting, and each pulse, through the cable.
use crate::cable::{host, read, wires, write, Host};
use sfp::readout::{Readout, IDENTITY, SETTINGS};
use sfp::Board;
use std::cell::Cell;
use std::future::Future;
use txhdl::comp::{now, signal, Clock, In, Out, Running, Unit};
use txhdl::types::{Bit, U};

/// The pins on the board's side.
pub struct Pins {
    pub up: Out<Bit, Board>,
    pub blocks: [Out<U<48>, Board>; 2],
    pub wrongs: [Out<U<48>, Board>; 2],
    pub states: [Out<U<16>, Board>; 2],
    pub pattern: [In<U<3>, Board>; 2],
    pub invert_tx: [In<Bit, Board>; 2],
    pub invert_rx: [In<Bit, Board>; 2],
    pub near: [In<Bit, Board>; 2],
    pub swing: [In<U<4>, Board>; 2],
    pub hold: [In<Bit, Board>; 2],
    /// `spoil`, `start` and `clear`, each for both lanes.
    pub pulses: [In<Bit, Board>; 6],
    /// Clocks for which each of them was high.
    pub high: [Cell<u32>; 6],
}

/// The unit between the cable and the board's pins.
pub fn readout() -> (Host, Pins, Running<impl Future<Output = ()>>) {
    let (host, port) = host();
    let (up, up_in) = signal();
    let (blocks, blocks_in) = wires();
    let (wrongs, wrongs_in) = wires();
    let (states, states_in) = wires();
    let (pattern_out, pattern) = wires();
    let (invert_tx_out, invert_tx) = wires();
    let (invert_rx_out, invert_rx) = wires();
    let (near_out, near) = wires();
    let (swing_out, swing) = wires();
    let (hold_out, hold) = wires();
    let (spoil_out, [spoil0, spoil1]) = wires();
    let (start_out, [start0, start1]) = wires();
    let (clear_out, [clear0, clear1]) = wires();
    let unit = async move {
        let mut unit = Readout::default();
        unit.run(
            (
                port.sel,
                port.shift,
                port.capture,
                port.update,
                port.tdi,
                up_in,
                blocks_in,
                wrongs_in,
                states_in,
            ),
            (
                port.tdo,
                pattern_out,
                invert_tx_out,
                invert_rx_out,
                near_out,
                swing_out,
                hold_out,
                spoil_out,
                start_out,
                clear_out,
            ),
        )
        .await;
    };
    let pins = Pins {
        up,
        blocks,
        wrongs,
        states,
        pattern,
        invert_tx,
        invert_rx,
        near,
        swing,
        hold,
        pulses: [spoil0, spoil1, start0, start1, clear0, clear1],
        high: Default::default(),
    };
    (host, pins, Running::new(unit))
}

impl Pins {
    /// Counts the clocks of each pulse; called after each tick.
    pub fn count(&self) {
        if now() % Board::PERIOD == Board::PERIOD / 2 {
            for (pulse, high) in self.pulses.iter().zip(&self.high) {
                high.set(high.get() + u32::from(pulse.get() == Bit::One));
            }
        }
    }

    /// The counts since the last time.
    pub fn taken(&self) -> [u32; 6] {
        std::array::from_fn(|i| self.high[i].take())
    }

    /// One lane's settings, put together as the register has them.
    pub fn settings(&self, lane: usize) -> u128 {
        let bit =
            |b: &In<Bit, Board>, at: u32| u128::from(b.get() == Bit::One) << at;
        self.pattern[lane].get().raw()
            | bit(&self.invert_tx[lane], 3)
            | bit(&self.invert_rx[lane], 4)
            | bit(&self.near[lane], 5)
            | self.swing[lane].get().raw() << 6
            | bit(&self.hold[lane], 10)
    }
}

#[test]
fn a_read_takes_two_scans() {
    let (host, pins, mut run) = readout();
    let mut each = || pins.count();
    pins.up.set(true);
    let words = [
        (4, 0x1234_5678_9abc_u64),
        (8, 0xfedc_ba98_7654),
        (5, 0x0000_0000_0001),
        (9, 0x8000_0000_0000),
        (6, 0xa5c3),
        (10, 0x3c5a),
    ];
    pins.blocks[0].set(U::from(words[0].1));
    pins.blocks[1].set(U::from(words[1].1));
    pins.wrongs[0].set(U::from(words[2].1));
    pins.wrongs[1].set(U::from(words[3].1));
    pins.states[0].set(U::from(words[4].1));
    pins.states[1].set(U::from(words[5].1));
    // The first scan gives the identity, and each other the word that the
    // one before it asked for.
    assert_eq!(host.scan(&mut run, &mut each, read(1)), IDENTITY);
    let mut before = 1 << 32 | u64::from(SETTINGS);
    for (address, word) in words {
        let got = host.scan(&mut run, &mut each, read(address));
        assert_eq!(got, before, "before address {address}");
        before = word;
    }
    assert_eq!(host.scan(&mut run, &mut each, read(15)), before);
    assert_eq!(host.scan(&mut run, &mut each, read(0)), 0, "nothing there");
    assert_eq!(host.scan(&mut run, &mut each, read(0)), IDENTITY);
    pins.up.set(false);
    let settings = host.read(&mut run, &mut each, 1);
    assert_eq!(settings, u64::from(SETTINGS), "the PLL is not up");
    assert_eq!(pins.taken(), [0; 6], "a read does nothing else");
}

/// Reads of an address that can be written leave the settings alone.
#[test]
fn a_read_with_a_value_writes_nothing() {
    let (host, pins, mut run) = readout();
    let mut each = || pins.count();
    for address in 0..16 {
        host.scan(&mut run, &mut each, read(address) | 0xffff_ffff);
    }
    assert_eq!(pins.settings(0), 0x0204);
    assert_eq!(pins.settings(1), 0x0204);
    assert_eq!(pins.taken(), [0; 6]);
}

#[test]
fn each_setting_goes_to_its_pin() {
    let (host, pins, mut run) = readout();
    let mut each = || pins.count();
    for bit in 0..32 {
        let value = 1 << bit;
        host.scan(&mut run, &mut each, write(2, value));
        let lanes = pins.settings(0) | pins.settings(1) << 16;
        // The bits from 11 are not in use, and only read back.
        let used = u128::from(value & 0x07ff_07ff);
        assert_eq!(lanes, used, "bit {bit}");
        assert_eq!(pins.taken(), [0, 0, 1, 1, 0, 0], "both start anew");
        let settings = host.read(&mut run, &mut each, 1);
        assert_eq!(settings, u64::from(value));
    }
}

/// The mark says that the counts were cleared, and nothing else sets it.
#[test]
fn only_a_clear_leaves_the_mark() {
    const MARK: u64 = 1 << 33;
    for clear in [1 << 8, 1 << 9, 3 << 8] {
        let (host, pins, mut run) = readout();
        let mut each = || pins.count();
        for request in [
            read(1),
            write(2, SETTINGS),
            write(2, 3 << 8),
            write(2, SETTINGS),
            write(3, !(3 << 8)),
            write(4, 3 << 8),
            read(3) | 3 << 8,
        ] {
            host.scan(&mut run, &mut each, request);
            let word = host.read(&mut run, &mut each, 1);
            assert_eq!(word & MARK, 0, "after {request:#x}");
        }
        host.scan(&mut run, &mut each, write(3, clear));
        for request in [read(0), write(3, 3), write(2, SETTINGS)] {
            let word = host.read(&mut run, &mut each, 1);
            assert_eq!(word, MARK | u64::from(SETTINGS), "{clear:#x}");
            host.scan(&mut run, &mut each, request);
        }
    }
}

#[test]
fn a_pulse_lasts_one_clock() {
    let (host, pins, mut run) = readout();
    let mut each = || pins.count();
    for (i, bit) in [0, 1, 4, 5, 8, 9].into_iter().enumerate() {
        host.scan(&mut run, &mut each, write(3, 1 << bit));
        let mut want = [0; 6];
        want[i] = 1;
        assert_eq!(pins.taken(), want, "bit {bit}");
        // The request stays in its register, and does not act again.
        host.sel.set(false);
        for _ in 0..1000 {
            run.step();
            each();
        }
        assert_eq!(pins.taken(), [0; 6], "bit {bit}, later");
    }
    assert_eq!(pins.settings(0), 0x0204, "no setting has changed");
}

/// Scans of another instruction's register pass by with `sel` low.
#[test]
fn another_instruction_changes_nothing() {
    let (host, pins, mut run) = readout();
    let mut each = || pins.count();
    host.scan(&mut run, &mut each, read(1));
    host.sel.set(false);
    host.capture.set(true);
    host.shift.set(true);
    host.update.set(true);
    host.tdi.set(true);
    for _ in 0..3000 {
        run.step();
        each();
    }
    host.capture.set(false);
    host.shift.set(false);
    host.update.set(false);
    assert_eq!(
        host.scan(&mut run, &mut each, read(0)),
        u64::from(SETTINGS),
        "the word that was asked for before",
    );
    assert_eq!(pins.taken(), [0; 6]);
}
