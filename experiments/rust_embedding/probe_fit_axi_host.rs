// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2165): an `AxiHost` whose `IDS` is less than
//! `1 << ID`. Identifiers of two bits name four, and three places were
//! asked for in the register of those outstanding, so an identifier of 3
//! would choose a bit past its end. The rule is checked where the unit is
//! made, by its `Default`:
//!
//! ```text
//! error[E0080]: evaluation panicked: AxiHost: IDS must be at least 1 << ID
//! ```
//!
//! More places than identifiers is allowed: `exmon` builds `IDS = 8` with
//! `ID = 2`, in the tree.
use txhdl_parts::bus::axi::AxiHost;

/// Two identifier bits and three places.
pub fn mismatched() -> AxiHost<32, 32, 4, 2, 3> {
    AxiHost::default()
}
