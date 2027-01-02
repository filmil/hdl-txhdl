// SPDX-License-Identifier: Apache-2.0
//! A model of `verilog_model()` as a program uses it: the program makes the
//! edges, pins of each width keep their value, and two models share nothing.
use two_clocks::TwoClocks;

fn edge_a(m: &mut TwoClocks) {
    for high in [true, false] {
        m.set_clk_a(high);
        m.eval();
    }
}

fn edge_b(m: &mut TwoClocks) {
    for high in [true, false] {
        m.set_clk_b(high);
        m.eval();
    }
}

/// The first edge of a new model is one too.
#[test]
fn each_clock_moves_what_is_on_it() {
    let (mut m, mut other) = (TwoClocks::new(), TwoClocks::new());
    for _ in 0..3 {
        edge_a(&mut m);
    }
    edge_b(&mut m);
    assert_eq!((m.get_count_a(), m.get_count_b()), (3, 1));
    edge_b(&mut other);
    assert_eq!((other.get_count_a(), other.get_count_b()), (0, 1));
    m.set_rst(true);
    edge_a(&mut m);
    assert_eq!((m.get_count_a(), m.get_count_b()), (0, 1));
}

#[test]
fn a_pin_of_each_width_keeps_its_value() {
    let mut m = TwoClocks::new();
    m.eval();
    assert!(!m.get_any());
    m.set_few(0x1f);
    m.set_word(0x89ab_cdef);
    m.set_more(0xab_1234_5678);
    m.set_full(0xfedc_ba98_7654_3210);
    m.set_wide([1, 2, 0x2a]);
    assert!(!m.get_any(), "a pin counts from the next eval");
    m.eval();
    assert!(m.get_any());
    assert_eq!(m.get_few_out(), 0x1f);
    assert_eq!(m.get_word_out(), 0x89ab_cdef);
    assert_eq!(m.get_more_out(), 0xab_1234_5678);
    assert_eq!(m.get_full_out(), 0xfedc_ba98_7654_3210);
    assert_eq!(m.get_wide_out(), [1, 2, 0x2a]);
}

#[test]
fn what_is_above_a_pin_s_width_does_not_come_in() {
    let mut m = TwoClocks::new();
    m.set_few(0xffff_ffe1);
    m.set_more(u64::MAX << 40 | 2);
    m.set_wide([3, 4, 0xffff_ffc5]);
    m.eval();
    assert_eq!(m.get_few_out(), 1);
    assert_eq!(m.get_more_out(), 2);
    assert_eq!(m.get_wide_out(), [3, 4, 5]);
}
