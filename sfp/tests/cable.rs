// SPDX-License-Identifier: Apache-2.0
//! The host's side: scans as the JTAG cable and `BSCANE2` make them, and
//! small things that the tests share.
use sfp::Cable;
use std::future::Future;
use txhdl::comp::{now, signal, Clock, In, Out, Running};
use txhdl::types::Bit;

/// Both ends of two wires, one for each lane.
#[allow(clippy::type_complexity)]
pub fn wires<T: Copy + Default, C: Clock>() -> ([Out<T, C>; 2], [In<T, C>; 2]) {
    let (out0, in0) = signal::<T, C>();
    let (out1, in1) = signal::<T, C>();
    ([out0, out1], [in0, in1])
}

/// A small random source with a fixed seed, xorshift.
pub struct Rng(pub u64);

impl Rng {
    /// The next number below `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % n
    }
}

/// The pins of `BSCANE2`, as a host moves them.
pub struct Host {
    pub sel: Out<Bit, Cable>,
    pub shift: Out<Bit, Cable>,
    pub capture: Out<Bit, Cable>,
    pub update: Out<Bit, Cable>,
    pub tdi: Out<Bit, Cable>,
    pub tdo: In<Bit, Cable>,
}

/// The reading ends of the same, for the unit, and the writing end of `tdo`.
pub struct Port {
    pub sel: In<Bit, Cable>,
    pub shift: In<Bit, Cable>,
    pub capture: In<Bit, Cable>,
    pub update: In<Bit, Cable>,
    pub tdi: In<Bit, Cable>,
    pub tdo: Out<Bit, Cable>,
}

/// Both sides of the cable.
pub fn host() -> (Host, Port) {
    let (sel, sel_in) = signal();
    let (shift, shift_in) = signal();
    let (capture, capture_in) = signal();
    let (update, update_in) = signal();
    let (tdi, tdi_in) = signal();
    let (tdo_out, tdo) = signal();
    (
        Host {
            sel,
            shift,
            capture,
            update,
            tdi,
            tdo,
        },
        Port {
            sel: sel_in,
            shift: shift_in,
            capture: capture_in,
            update: update_in,
            tdi: tdi_in,
            tdo: tdo_out,
        },
    )
}

/// A request that reads `address`.
pub fn read(address: u64) -> u64 {
    address << 32
}

/// A request that writes `value` to `address`.
pub fn write(address: u64, value: u32) -> u64 {
    1 << 36 | address << 32 | u64::from(value)
}

/// Steps `run`, with `each` after every tick, over one rising edge of the
/// cable's clock, and stops half a period after it.
pub fn edge<F: Future<Output = ()>>(
    run: &mut Running<F>,
    each: &mut impl FnMut(),
) {
    let half = Cable::PERIOD / 2;
    while now() % Cable::PERIOD != Cable::PHASE {
        run.step();
        each();
    }
    for _ in 0..half {
        run.step();
        each();
    }
}

impl Host {
    /// One scan of the register, with the clocks that a host needs at least
    /// from the end of one to the start of the next. Gives what came out.
    pub fn scan<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        each: &mut impl FnMut(),
        request: u64,
    ) -> u64 {
        self.sel.set(true);
        self.capture.set(true);
        edge(run, each);
        self.capture.set(false);
        self.shift.set(true);
        let mut got = 0;
        for i in 0..64 {
            self.tdi.set(request >> i & 1 == 1);
            edge(run, each);
            // The pin shows here what was in the register before the edge,
            // which is when a host looks at it.
            if self.tdo.get() == Bit::One {
                got |= 1 << i;
            }
        }
        self.shift.set(false);
        self.update.set(true);
        edge(run, each);
        self.update.set(false);
        edge(run, each);
        got
    }

    /// The word at `address`, which the second scan brings.
    pub fn read<F: Future<Output = ()>>(
        &self,
        run: &mut Running<F>,
        each: &mut impl FnMut(),
        address: u64,
    ) -> u64 {
        self.scan(run, each, read(address));
        self.scan(run, each, read(0))
    }
}
