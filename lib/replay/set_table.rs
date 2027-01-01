// SPDX-License-Identifier: Apache-2.0
//! The set-associative table, [`SetTable`], run with operations back to back
//! and with its answers held up, for its netlists to be held to (issue 2396).
//! In Rust it is held to [`SetTableModel`], the model that the unit's own tests
//! use. The model and this program share `set_of`, the key's set, which is held
//! to three values worked out by hand.
mod common;
use common::Rng;
use std::collections::VecDeque;
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{chan, signal, DefaultClock, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::settable::{
    set_of, SetTable, SetTableModel, TableOp, TableResult, EXISTS, FULL, HIT,
    INSERT, LOOKUP, MISS, REMOVE, UPDATE,
};

const KEY: usize = 16;
const VALUE: usize = 12;
/// Eight sets of four ways.
const ROW_ADDR: usize = 3;
const WAYS: usize = 4;
type Table = SetTable<KEY, VALUE, ROW_ADDR, 8, WAYS>;

/// Clocks of random operations, after the cases by hand and before the end,
/// where what is still owed is answered.
const RANDOM: usize = 4000;
const HAND: usize = 100;
/// Clocks by hand in which no answer is taken, with operations on one set
/// waiting behind it.
const STALL: std::ops::Range<usize> = 24..50;
const END: usize = 40;

fn main() {
    let (ops_tx, ops) = chan::<TableOp<KEY, VALUE>, DefaultClock>();
    let (results, results_rx) = chan::<TableResult<VALUE>, DefaultClock>();
    let (refusals, refused) = signal::<U<32>, DefaultClock>();
    let mut table = Table::default();
    if let Some(mut wave) = Wave::from_env() {
        wave.clock::<DefaultClock>();
        wave.add("ops", &ops);
        wave.add("table", &table);
        wave.add("results", &results_rx);
        wave.add("refusals", &refused);
        wave.start();
    }
    let mut sim = Running::new(table.run(ops, (results, refusals)));

    // The top three bits of the key times 0x9e3779b1, in 32 bits: 0x9e3779b1,
    // 0x3c6ef362 and 0xdaa66d13.
    assert_eq!([1, 2, 3].map(|k| set_of(k, ROW_ADDR)), [4, 1, 6]);

    let mut rng = Rng(0x2396_0003);
    // By hand, one a clock: key 0 in an empty table, whose ways hold zeros.
    // Then each operation on a key reads the set that the one before it
    // writes. Then five keys of one set, of which the last finds it full, as
    // one that is there does not, goes in after one of them has left, and is
    // found.
    let set = set_of(77, ROW_ADDR);
    let same: Vec<u32> = (1000..)
        .filter(|k| set_of(*k, ROW_ADDR) == set)
        .take(5)
        .collect();
    let mut hand: VecDeque<(u32, u32, u32)> = [
        (LOOKUP, 0, 0),
        (UPDATE, 0, 0x111),
        (REMOVE, 0, 0),
        (INSERT, 0, 0x222),
        (LOOKUP, 0, 0),
        (LOOKUP, 77, 0),
        (INSERT, 77, 0xabc),
        (LOOKUP, 77, 0),
        (INSERT, 77, 0x123),
        (UPDATE, 77, 0x456),
        (LOOKUP, 77, 0),
        (REMOVE, 77, 0),
        (LOOKUP, 77, 0),
        (UPDATE, 77, 0x789),
        (REMOVE, 77, 0),
    ]
    .into();
    hand.extend(same.iter().map(|k| (INSERT, *k, k & 0xfff)));
    hand.extend([(INSERT, same[2], 0x333), (LOOKUP, same[2], 0)]);
    hand.extend([(REMOVE, same[1], 0), (INSERT, same[4], 0x5a5)]);
    hand.extend(same.iter().map(|k| (LOOKUP, *k, 0)));
    // The keys of the random operations, more than the table has places.
    let mut keys: Vec<u32> = (0..48).map(|_| rng.bits() & 0xffff).collect();
    keys[0] = 0;

    let mut model = SetTableModel::new(ROW_ADDR, WAYS);
    let mut want = VecDeque::<(u32, u128)>::new();
    let (mut asked, mut seen) = (0, [0usize; 4]);
    for t in 0..HAND + RANDOM + END {
        // How often, in eighths, an operation is sent and an answer is taken.
        let (send, take) = match t {
            _ if STALL.contains(&t) => (8, 0),
            _ if t < HAND => (8, 8),
            _ if t < HAND + RANDOM => {
                [(8, 8), (8, 4), (4, 8), (6, 6)][(t - HAND) / 500 % 4]
            }
            _ => (0, 8),
        };
        if ops_tx.ready().to_bool() && rng.now(send) {
            let next = if t < HAND {
                hand.pop_front()
            } else {
                let op = [LOOKUP, INSERT, INSERT, UPDATE, REMOVE][rng.below(5)];
                let key = keys[rng.below(keys.len())];
                Some((op, key, rng.bits() & 0xfff))
            };
            if let Some((op, key, val)) = next {
                ops_tx.send(TableOp {
                    op: U::from(op),
                    key: U::from(key),
                    val: U::from(val),
                });
                want.push_back(model.apply(op, key, val.into()));
                asked += 1;
            }
        }
        if let Some(got) = results_rx.recv_if(Bit::from_bool(rng.now(take))) {
            let (res, val) = want.pop_front().expect("an answer to nothing");
            let got = (got.res.raw() as u32, got.val.raw());
            assert_eq!(got, (res, val), "clock {t}");
            seen[res as usize] += 1;
        }
        sim.cycle();
    }
    assert!(hand.is_empty(), "a case did not run");
    assert!(want.is_empty(), "an operation was not answered");
    assert_eq!(refused.get().raw(), u128::from(model.refused));
    let [hit, miss, exists, full] =
        [HIT, MISS, EXISTS, FULL].map(|r| seen[r as usize]);
    assert!(hit > 500 && miss > 500, "{hit} hits, {miss} misses");
    assert!(exists > 100 && full > 100, "{exists} there, {full} full");
    println!("{asked} operations: {hit} hits, {miss} misses,");
    println!("{exists} inserts of a key there, {full} into a full set");
    stop();
    txhdl::netlist::write_vhdl_from_env(&Table::lowered("set_table"));
}
