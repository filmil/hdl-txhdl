// SPDX-License-Identifier: Apache-2.0
//! `mux`, `sra` and `lt_signed` in a unit are TxHDL's by whatever road the
//! names come into it, and another function of one of those names is refused
//! (issue 2341), which the probes `probe_own_*` under
//! `experiments/rust_embedding` show. Here each unit stands in a module or a
//! function of its own, runs, and has the netlist of the first.
use txhdl::comp::{chan, DefaultClock, Running, Rx, Tx, Unit};
use txhdl::types::U;

/// A unit that calls all three, by what the names mean where it stands.
macro_rules! unit {
    () => {
        use txhdl::comp::{Clock, DefaultClock, Rx, Tx, Unit};
        use txhdl::types::U;
        #[derive(txhdl::Trace, Default)]
        pub struct Pick {}
        #[txhdl::lower]
        impl Unit for Pick {
            async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
                loop {
                    DefaultClock::rising().await;
                    let x = inp.head();
                    let go = inp.peek().is_some() & out.ready();
                    let _ = inp.recv_if(out.ready());
                    let y = mux(lt_signed(x, !x), sra(x, 2), x);
                    if go.to_bool() {
                        out.send(y);
                    }
                }
            }
        }
    };
}

/// By their names.
mod named {
    use txhdl::comp::mux;
    use txhdl::funcs::{lt_signed, sra};
    unit!();
}

/// By a glob.
mod glob {
    use txhdl::comp::*;
    use txhdl::funcs::*;
    unit!();
}

/// By a file's own prelude, which has them from TxHDL.
mod prelude {
    pub use txhdl::comp::mux;
    pub use txhdl::funcs::{lt_signed, sra};
}
mod reexported {
    use super::prelude::*;
    unit!();
}

/// What a unit gives for each of `xs`.
fn results<F: std::future::Future<Output = ()>>(
    unit: impl FnOnce(Rx<U<8>>, Tx<U<8>>) -> F,
) -> Vec<u64> {
    let (tx, inp) = chan::<U<8>, DefaultClock>();
    let (out, rx) = chan::<U<8>, DefaultClock>();
    let mut sim = Running::new(unit(inp, out));
    let (mut came, mut xs) = (Vec::new(), (0u8..=255).step_by(5));
    for _ in 0..200 {
        came.extend(rx.recv().map(|v| v.raw() as u64));
        if tx.ready().to_bool() {
            if let Some(x) = xs.next() {
                tx.send(U::from(x));
            }
        }
        sim.cycle();
    }
    came
}

/// `x` a quarter, with its sign, where it is less than its complement.
fn expected() -> Vec<u64> {
    (0u8..=255)
        .step_by(5)
        .map(|x| {
            let s = x as i8;
            (if s < !s { (s >> 2) as u8 } else { x }) as u64
        })
        .collect()
}

macro_rules! as_first {
    ($unit:ty, $first:expr) => {
        let mut unit = <$unit>::default();
        assert_eq!(results(|i, o| unit.run(i, o)), expected());
        let net = <$unit>::lowered("pick");
        assert_eq!(net.verilog(), $first.verilog());
        assert_eq!(net.vhdl(), $first.vhdl());
    };
}

#[test]
fn the_names_are_txhdls_by_every_road() {
    let first = named::Pick::lowered("pick");
    as_first!(named::Pick, first);
    as_first!(glob::Pick, first);
    as_first!(reexported::Pick, first);
}

/// A unit in the body of a function, where `super::` does not reach what the
/// function brings in.
#[test]
fn a_unit_in_a_function_sees_the_functions_names() {
    use txhdl::comp::mux;
    use txhdl::funcs::{lt_signed, sra};
    unit!();
    as_first!(Pick, named::Pick::lowered("pick"));
}

/// A closure of that name is the closure in the netlist too, in its block,
/// and what it calls by the name itself is TxHDL's.
mod closure {
    use txhdl::comp::{mux, Clock, DefaultClock, Rx, Tx, Unit};
    use txhdl::types::{Bit, U};
    #[derive(txhdl::Trace, Default)]
    pub struct Turned {}
    #[txhdl::lower]
    impl Unit for Turned {
        async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
            loop {
                DefaultClock::rising().await;
                let x = inp.head();
                let go = inp.peek().is_some() & out.ready();
                let _ = inp.recv_if(out.ready());
                let y = mux(x.bit(1), x, !x);
                if go.to_bool() {
                    let mux = |c: Bit, no: U<8>, yes: U<8>| mux(c, yes, no);
                    out.send(mux(x.bit(0), y, y + 1));
                }
            }
        }
    }
}

#[test]
fn a_closure_of_the_name_is_the_closure() {
    let mut unit = closure::Turned::default();
    let expected: Vec<u64> = (0u8..=255)
        .step_by(5)
        .map(|x| {
            let y = if x & 2 == 2 { x } else { !x };
            (if x & 1 == 1 { y.wrapping_add(1) } else { y }) as u64
        })
        .collect();
    assert_eq!(results(|i, o| unit.run(i, o)), expected);
    let net = closure::Turned::lowered("turned").verilog();
    println!("{net}");
    // The second value, the one with the sum, where the bit is 1.
    let at = net.find("inp_data[0] ? ").expect("a choice by bit 0");
    let choice = net[at..].split(';').next().unwrap();
    let (yes, no) = choice.split_once(" : ").expect("two values");
    assert!(yes.contains('+') && !no.contains('+'), "{choice}");
}

/// A call in a function under `#[lower]` and one in a check.
mod places {
    use txhdl::check;
    use txhdl::comp::{mux, Clock, DefaultClock, Rx, Tx, Unit};
    use txhdl::funcs::lt_signed;
    use txhdl::types::U;
    #[txhdl::lower]
    fn larger(a: U<8>, b: U<8>) -> U<8> {
        mux(lt_signed(a, b), b, a)
    }
    #[derive(txhdl::Trace, Default)]
    pub struct Larger {}
    #[txhdl::lower]
    impl Unit for Larger {
        async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
            loop {
                DefaultClock::rising().await;
                let x = inp.head();
                let go = inp.peek().is_some() & out.ready();
                let _ = inp.recv_if(out.ready());
                check!(mux(x.bit(0), x, x) == x, "either way x");
                let y = larger(x, !x);
                if go.to_bool() {
                    out.send(y);
                }
            }
        }
    }
}

#[test]
fn calls_in_a_lowered_function_and_in_a_check_are_txhdls() {
    let mut unit = places::Larger::default();
    let expected: Vec<u64> = (0u8..=255)
        .step_by(5)
        .map(|x| (x as i8).max(!x as i8) as u8 as u64)
        .collect();
    assert_eq!(results(|i, o| unit.run(i, o)), expected);
    let net = places::Larger::lowered("larger").verilog();
    assert!(net.contains("either way x"), "{net}");
}
