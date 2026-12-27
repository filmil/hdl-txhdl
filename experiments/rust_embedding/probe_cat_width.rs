// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2210): the operands of `cat!` are eight and four
//! bits, and the result is asked for at sixteen. It is refused when it
//! is compiled:
//!
//! ```text
//! error[E0080]: evaluation panicked: cat!: the widths of the operands
//! do not add up to the width of the result
//! ```
use txhdl::cat;
use txhdl::types::U;

/// Twelve bits, asked for as sixteen.
pub fn mismatched(a: U<8>, b: U<4>) -> U<16> {
    cat!(a, b)
}
