// SPDX-License-Identifier: Apache-2.0
//! A function of the file's own that is called `mux` and stands under
//! `#[lower]`: its body is what the netlist has, and the call in the unit is
//! held to be of a lowered function (issue 2341). In a file of its own, as
//! the lowering takes such a function for the name in every unit of the file.
use txhdl::comp::{chan, Clock, DefaultClock, Running, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, Trace};

#[lower]
fn mux(a: U<8>, b: U<8>) -> U<8> {
    a + b
}

#[derive(Trace, Default)]
pub struct Sum {}

#[lower]
impl Unit for Sum {
    async fn run(&mut self, inp: Rx<U<8>>, out: Tx<U<8>>) {
        loop {
            DefaultClock::rising().await;
            let x = inp.head();
            let go = inp.peek().is_some() & out.ready();
            let _ = inp.recv_if(out.ready());
            let y = mux(x, x);
            if go.to_bool() {
                out.send(y);
            }
        }
    }
}

#[test]
fn a_lowered_function_of_the_file_is_that_function() {
    let (tx, inp) = chan::<U<8>, DefaultClock>();
    let (out, rx) = chan::<U<8>, DefaultClock>();
    let mut unit = Sum::default();
    let mut sim = Running::new(unit.run(inp, out));
    tx.send(U::from(5u8));
    let came = (0..8).find_map(|_| {
        sim.cycle();
        rx.recv().map(|v| v.raw())
    });
    assert_eq!(came, Some(10));
    let net = Sum::lowered("sum").verilog();
    assert!(net.contains("inp_data + inp_data"), "{net}");
}
