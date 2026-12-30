// SPDX-License-Identifier: Apache-2.0
//! A wait, or a join of processes, that nothing awaits does nothing, and
//! the compiler says so (issue 2325). Each function here drops one future
//! and expects the warning `unused_must_use` for it. An expectation that is
//! not met is an error here, so the file does not compile once one of the
//! futures is dropped in silence.
#![deny(unfulfilled_lint_expectations)]
use txhdl::comp::{
    falling, join2, now, own_reset, restart_on_reset, rising, tick, Clock,
    DefaultClock, Running,
};
use txhdl::{join, parallel};

async fn process() {
    DefaultClock::rising().await;
}

#[expect(unused_must_use)]
fn an_edge_by_its_clock() {
    DefaultClock::rising();
}

#[expect(unused_must_use)]
fn a_falling_edge_by_its_clock() {
    DefaultClock::falling();
}

#[expect(unused_must_use)]
fn a_rising_edge() {
    rising::<DefaultClock>();
}

#[expect(unused_must_use)]
fn a_falling_edge() {
    falling::<DefaultClock>();
}

#[expect(unused_must_use)]
fn a_cycle() {
    tick();
}

#[expect(unused_must_use)]
fn waits_of_one_edge() {
    parallel!(tick(), tick());
}

#[expect(unused_must_use)]
fn two_processes() {
    join2(process(), process());
}

#[expect(unused_must_use)]
fn processes() {
    join!(process(), process(), process());
}

/// It gives the process back as it is, so the warning is the compiler's own
/// for an `async fn`.
#[expect(unused_must_use)]
fn a_join_of_one() {
    join!(process());
}

#[expect(unused_must_use)]
fn a_turn() {
    restart_on_reset(process());
}

#[expect(unused_must_use)]
fn a_process_with_its_own_reset() {
    own_reset(process());
}

/// What the warnings are for: none of these takes a step of the clock.
#[test]
fn what_nobody_awaits_does_nothing() {
    let mut sim = Running::new(async {
        an_edge_by_its_clock();
        a_falling_edge_by_its_clock();
        a_rising_edge();
        a_falling_edge();
        a_cycle();
        waits_of_one_edge();
        two_processes();
        processes();
        a_join_of_one();
        a_turn();
        a_process_with_its_own_reset();
        assert_eq!(now(), 0);
    });
    assert!(sim.step(), "it waits for nothing");
}
