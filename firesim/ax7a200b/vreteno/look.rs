// SPDX-License-Identifier: Apache-2.0
//! What the host sees of the machine (issue 2229): the bytes that the program
//! printed, whether the hart has halted, and a signature of what it did in
//! every cycle.
//!
//! The host chooses with a word, and the answer is a register, so nothing that
//! the host drives reaches it within the cycle:
//!
//! | bits 15 and 14 | what is shown |
//! |---|---|
//! | 0 | the signature |
//! | 1 | how many bytes came, and in bit 15 whether the hart has halted |
//! | 2 and 3 | the byte whose number is in bits 5 to 0 |
use txhdl::comp::{mux, Clock, DefaultClock, In, Mem, Out, Reg, Unit};
use txhdl::types::{Bit, U};
use txhdl::{cat, lower, select, Trace};
use vreteno32::core::Writeback;

/// The signature's register steps by x^16 + x^12 + x^3 + x + 1, which is
/// primitive.
const POLY: u16 = 0x100b;
/// And begins with every bit set: zero would stay zero in a hart that does
/// nothing, and a cycle too many would not show.
const START: u16 = 0xffff;

/// One step of the signature's register.
#[lower]
fn step(s: U<16>) -> U<16> {
    let up = s << 1u32;
    mux(s.bit(15), up ^ U::<16>::from(POLY), up)
}

/// The signature after a cycle in which the hart retired `ir`, if it was `done`
/// with one, and wrote `val` to `rd`. In other cycles all of them are zero.
/// A step after each word, so that the same bits in another order give another
/// signature. Steps and words can be undone, so one wrong word always shows. If
/// more than one is wrong, and the errors are random, one run in 65,536 is not
/// seen.
#[lower]
fn signed(sig: U<16>, ir: U<32>, done: Bit, rd: U<5>, val: U<32>) -> U<16> {
    let valid = mux(done, U::<16>::from(0x0100u16), U::<16>::from(0u16));
    let s0 = step(sig ^ ir.slice::<0, 16>());
    let s1 = step(s0 ^ ir.slice::<16, 16>());
    let s2 = step(s1 ^ val.slice::<0, 16>());
    let s3 = step(s2 ^ val.slice::<16, 16>());
    step(s3 ^ valid ^ rd.zext::<16>())
}

/// The receiver of the serial line, at four cycles a bit, the signature, and
/// the word that the host looks at. A reset begins the count of the bytes and
/// the signature again. The bytes themselves stay until others come.
#[derive(Trace)]
pub struct Look {
    pub sig: Reg<U<16>>,
    /// The bits of the frame that are still to come, the stop bit among them,
    /// and the cycles until the next is looked at.
    pub bits: Reg<U<4>>,
    pub wait: Reg<U<3>>,
    pub frame: Reg<U<8>>,
    /// The first 64 bytes, and how many came, up to 127.
    pub bytes: Mem<U<8>, 64>,
    pub count: Reg<U<7>>,
    pub halted: Reg<Bit>,
    pub shown: Reg<U<16>>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            sig: Reg::new(U::from(START)),
            bits: Reg::default(),
            wait: Reg::default(),
            frame: Reg::default(),
            bytes: Mem::default(),
            count: Reg::default(),
            halted: Reg::default(),
            shown: Reg::default(),
        }
    }
}

#[lower]
impl Unit for Look {
    async fn run(
        &mut self,
        (a, line, halt, ir, wb): (
            In<U<16>>,
            In<Bit>,
            In<Bit>,
            In<U<32>>,
            In<Writeback>,
        ),
        (z, v): (Out<U<16>>, Out<Bit>),
    ) {
        loop {
            DefaultClock::rising().await;
            let wb = wb.get();
            let old = self.sig.get();
            self.sig.set(signed(old, ir.get(), wb.done, wb.rd, wb.val));
            self.halted.set(halt.get());
            // A start bit is seen in its first cycle. The first bit of the
            // byte comes four cycles later, and is looked at in the middle.
            let idle = self.bits == 0;
            let due = !idle & (self.wait == 0);
            if idle {
                if !line.get() {
                    self.bits.set(9);
                    self.wait.set(5);
                }
            } else if due {
                self.bits.set(self.bits - 1);
                self.wait.set(3);
            } else {
                self.wait.set(self.wait - 1);
            }
            let stop = due & (self.bits == 1);
            if due & !stop {
                self.frame
                    .set(cat!(line.get(), self.frame.get().slice::<1, 7>()));
            }
            // A byte without its stop bit is not counted, so it is missed.
            if stop & line.get().to_bool() {
                self.bytes
                    .at(self.count.get().slice::<0, 6>())
                    .set(self.frame.get());
                self.count.set(self.count + 1);
            }
            let at = a.get().slice::<0, 6>();
            let byte = self.bytes.read(at).zext::<16>();
            let ended = U::<16>::from(0x8000u16);
            let count = self.count.get().zext::<16>()
                ^ mux(self.halted.get(), ended, U::<16>::from(0u16));
            let page = a.get().slice::<14, 2>();
            self.shown.set(select!(page.raw() => {
                0 => self.sig.get(),
                1 => count,
                _ => byte,
            }));
            z.set(self.shown.get());
            v.set(self.halted.get());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The run and the netlist share `signed`, so neither would tell of an
    /// input that it leaves out. Each bit of each input changes the signature,
    /// and a wrong bit at the end of a cycle is not put right by the same bit
    /// at the start of the next.
    #[test]
    fn each_bit_counts() {
        let sign = |sig: u16, ir: u32, done: bool, rd: u8, val: u32| {
            let (sig, ir) = (U::from(sig), U::from(ir));
            let (rd, val) = (U::from(rd), U::from(val));
            signed(sig, ir, Bit::from(done), rd, val).raw() as u16
        };
        for (sig, ir, done, rd, val) in [
            (START, 0, false, 0, 0),
            (0x1234, 0x0050_0093, true, 1, 5),
            (0x8001, 0xffff_ffff, true, 31, 0xffff_ffff),
        ] {
            let right = sign(sig, ir, done, rd, val);
            assert_ne!(right, sign(sig, ir, !done, rd, val), "done");
            for k in 0..32 {
                let bit = 1u32 << k;
                let wrong_ir = sign(sig, ir ^ bit, done, rd, val);
                let wrong_val = sign(sig, ir, done, rd, val ^ bit);
                assert_ne!(right, wrong_ir, "ir {k}");
                assert_ne!(right, wrong_val, "val {k}");
            }
            for k in 0..5 {
                let bit = 1u8 << k;
                let wrong = sign(sig, ir, done, rd ^ bit, val);
                assert_ne!(right, wrong, "rd {k}");
                let next = sign(right, ir, false, 0, 0);
                let undone = sign(wrong, ir ^ u32::from(bit), false, 0, 0);
                assert_ne!(next, undone, "rd {k} and then ir {k}");
            }
        }
    }
}
