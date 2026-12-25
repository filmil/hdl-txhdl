// SPDX-License-Identifier: Apache-2.0
//! The Lean model of a parent the macro lowered, not one written by
//! hand (issue 2112): the field a child lives in is in the parent's
//! list of fields with no kind, and the gate must pass that field and
//! only that one. A constant beside the child, or a register of the
//! parent's own, is refused by name.
use std::panic::{catch_unwind, AssertUnwindSafe};
use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
use txhdl::netlist::lean::lean;
use txhdl::netlist::Lowered;
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};

/// A count of ticks, from five.
#[derive(Trace)]
pub struct Ticker {
    pub count: Reg<U<8>>,
}

impl Default for Ticker {
    fn default() -> Self {
        Ticker {
            count: Reg::new(5u8),
        }
    }
}

#[lower]
impl Unit<In<Bit>, Out<U<8>>> for Ticker {
    async fn run(&mut self, tick: In<Bit>, total: Out<U<8>>) {
        loop {
            DefaultClock::rising().await;
            if tick.get().to_bool() {
                self.count.set(self.count + 1);
            }
            total.set(self.count);
        }
    }
}

/// The ticker, one level down.
#[derive(Trace, Default)]
pub struct Shell {
    pub ticker: Ticker,
}

#[lower]
impl Unit<In<Bit>, Out<U<8>>> for Shell {
    async fn run(&mut self, tick: In<Bit>, total: Out<U<8>>) {
        self.ticker.run(tick, total).await;
    }
}

/// The ticker and a constant beside it.
#[derive(Trace, Default)]
pub struct Beside {
    pub ticker: Ticker,
    pub k: U<8>,
}

#[lower]
impl Unit<In<Bit>, Out<U<8>>> for Beside {
    async fn run(&mut self, tick: In<Bit>, total: Out<U<8>>) {
        self.ticker.run(tick, total).await;
    }
}

/// The ticker and a register of the parent's own, unused.
#[derive(Trace, Default)]
pub struct Own {
    pub ticker: Ticker,
    pub r: Reg<U<8>>,
}

#[lower]
impl Unit<In<Bit>, Out<U<8>>> for Own {
    async fn run(&mut self, tick: In<Bit>, total: Out<U<8>>) {
        self.ticker.run(tick, total).await;
    }
}

/// The panic message of the model of `u`, or `None` when it prints.
fn refusal(u: &Lowered) -> Option<String> {
    let r = catch_unwind(AssertUnwindSafe(|| lean(u)));
    r.err().map(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

#[test]
fn a_derived_parent_of_one_child_is_modelled_with_its_child() {
    let net = Shell::lowered("shell");
    assert_eq!(refusal(&net), None);
    let text = lean(&net);
    assert!(text.contains("namespace «ShellTicker»"), "{text}");
    assert!(text.contains("namespace «Shell»"), "{text}");
}

#[test]
fn a_derived_parent_with_a_constant_is_refused_by_its_name() {
    let why = refusal(&Beside::lowered("beside")).expect("refused");
    assert!(
        why.contains("a field `k` that is no child, no register and no memory"),
        "{why}"
    );
}

#[test]
fn a_derived_parent_with_a_register_of_its_own_is_refused_by_its_name() {
    let why = refusal(&Own::lowered("own")).expect("refused");
    assert!(
        why.contains("a register or a memory `r` of its own"),
        "{why}"
    );
}
