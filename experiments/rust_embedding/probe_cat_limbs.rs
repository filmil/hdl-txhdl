// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2210): two hundred bits take two limbs, and the
//! result is asked for as `U<200>`, which has one. `U` refuses it by its
//! own rule, and `cat!` needs none:
//!
//! ```text
//! error[E0080]: evaluation panicked: a U<N> is at most 128 bits wide
//! ```
use txhdl::cat;
use txhdl::types::U;

/// Two hundred bits in one limb.
pub fn narrow(a: U<100>, b: U<100>) -> U<200> {
    cat!(a, b)
}
