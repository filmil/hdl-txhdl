// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2210): a number has no width for `cat!` to join:
//!
//! ```text
//! error[E0277]: `{integer}` has no width for `cat!` to join
//! ```
use txhdl::cat;
use txhdl::types::U;

/// Eight bits and a number of no width.
pub fn unsized_operand(a: U<8>) -> U<12> {
    cat!(a, 0)
}
