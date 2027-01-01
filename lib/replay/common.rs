// SPDX-License-Identifier: Apache-2.0
//! What the runs of this package share: random numbers from a fixed seed.

/// A xorshift generator, so that every build makes the same run.
pub struct Rng(pub u64);

impl Rng {
    /// The next 32 bits.
    pub fn bits(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }

    /// A number below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        self.bits() as usize % n
    }

    /// Whether something happens this time, `eighths` times in eight.
    pub fn now(&mut self, eighths: usize) -> bool {
        self.below(8) < eighths
    }
}
