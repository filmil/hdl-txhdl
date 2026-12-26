// SPDX-License-Identifier: Apache-2.0
//! Expected to fail (#2165): a `PerBridge` whose `IDS` is less than
//! `1 << ID`. Its register of outstanding identifiers and its three
//! memories are chosen by a local identifier of `ID` bits, so with
//! `ID = 2` and `IDS = 3` an identifier of 3 would be past their end. The
//! rule is checked where the unit is made, by its `Default`:
//!
//! ```text
//! error[E0080]: evaluation panicked: PerBridge: IDS must be at least 1 << ID
//! ```
use txhdl_parts::bus::noc::bridge::PerBridge;

/// Two identifier bits and three places.
pub fn mismatched() -> PerBridge<0, 1, 2, 2, 32, 32, 4, 2, 3> {
    PerBridge::default()
}
