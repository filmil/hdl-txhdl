// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2182): a link whose `NIDS` is less than `1 << I`.
//! Identifiers of two bits name four, and three places were asked for in
//! the client's table of them, so an identifier of 3 would index past its
//! end. The rule is checked where the table is made, by `host_end`, which
//! every link type calls:
//!
//! ```text
//! error[E0080]: evaluation panicked: host_end: NIDS must be at least 1 << I
//! ```
//!
//! More places than identifiers is allowed: the links of the arbiter's
//! tests have `NIDS = 32` with `I = 5`, and `ex_cfgflash` has `NIDS = 4`
//! with `I = 2`.
use txhdl_parts::bus::axi::{axi, Link};

/// Two identifier bits and three places.
pub fn mismatched() -> Link<32, 32, 4, 2, 3> {
    axi::<32, 32, 4, 2, 3>()
}
