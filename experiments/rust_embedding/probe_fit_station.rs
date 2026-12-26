// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2165): a station whose `L` is not `1 << TB`.
//! `Station2<2, 5, ..>` has tags of two bits, which name four lines, and
//! five lines were asked for, so the register of the cells that hold is
//! wider than the tags can reach. The rule is checked where the station
//! is made, by the `Default` that `station!` writes:
//!
//! ```text
//! error[E0080]: evaluation panicked: Station2: L must be 1 << TB
//! ```
use txhdl::types::U;
use txhdl_parts::station::Station2;

/// Two tag bits and five lines.
pub fn mismatched() -> Station2<2, 5, U<8>, U<16>> {
    Station2::default()
}
