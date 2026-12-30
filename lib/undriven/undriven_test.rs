// SPDX-License-Identifier: Apache-2.0
//! An output that nothing in a unit drives: a plain one that no process sets,
//! the `ready` of a channel that is looked at and never taken from, the
//! `valid` and the `data` of one that nothing is sent on. The Rust run has it
//! at 0, so the netlist holds it there, and says beside it why (issue 2231).
use txhdl::comp::trace::stop;
use txhdl::comp::{signal, DefaultClock, Running, Unit};
use txhdl::netlist::{Lowered, UNDRIVEN};
use txhdl::types::U;
use undriven_units::*;

/// The text of the module `name` in a netlist: each has its children's too.
fn module<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let at = text
        .find(from)
        .unwrap_or_else(|| panic!("no {from} in {text}"));
    text[at..].split(to).next().unwrap()
}

/// The nets that this very module holds at 0, in Verilog and in VHDL, each
/// with its width. It has no other line that says so, and no other driver of
/// one of them by an assignment.
fn held(net: &Lowered, want: &[(&str, usize)]) {
    let (v, h) = (net.verilog(), net.vhdl());
    let name = &net.name;
    let v = module(&v, &format!("module {name}("), "endmodule");
    let h = module(&h, &format!(" of {name} is"), "end architecture;");
    for (n, w) in want {
        let (one, more) = (*w == 1, format!("{w}'h0"));
        let zero = if one { "1'b0" } else { more.as_str() };
        let line = format!("  assign {n} = {zero}; // {UNDRIVEN}\n");
        assert!(v.contains(&line), "no {line} in\n{v}");
        assert_eq!(v.matches(&format!("assign {n} =")).count(), 1, "{v}");
        let zero = if one { "'0'" } else { "(others => '0')" };
        let line = format!("  {n} <= {zero}; -- {UNDRIVEN}\n");
        assert!(h.contains(&line), "no {line} in\n{h}");
        assert_eq!(h.matches(&format!(" {n} <=")).count(), 1, "{h}");
    }
    assert_eq!(v.matches(UNDRIVEN).count(), want.len(), "{v}");
    assert_eq!(h.matches(UNDRIVEN).count(), want.len(), "{h}");
}

#[test]
fn a_channel_that_is_never_taken_from_has_a_low_ready() {
    held(&Look::lowered("look"), &[("inp_ready", 1)]);
}

#[test]
fn a_channel_that_nothing_is_sent_on_has_a_low_valid() {
    let want = [("out_data", 8), ("out_valid", 1)];
    held(&Room::lowered("room"), &want);
}

#[test]
fn an_output_that_nothing_sets_is_low_in_the_run() {
    let (a_out, a) = signal::<U<8>, DefaultClock>();
    let (q_out, _q) = signal::<U<8>, DefaultClock>();
    let (spare_out, spare) = signal::<U<8>, DefaultClock>();
    let mut unit = Unset::default();
    let mut sim = Running::new(unit.run(a, (q_out, spare_out)));
    a_out.set(U::from(5u8));
    sim.cycle();
    sim.cycle();
    stop();
    assert_eq!(spare.get().raw(), 0);
}

#[test]
fn an_output_that_nothing_sets_is_low_in_the_netlist() {
    held(&Unset::lowered("unset"), &[("spare", 8)]);
}

#[test]
fn an_element_that_is_never_taken_from_has_a_low_ready() {
    held(&Some1::lowered("some1"), &[("ins_1_ready", 1)]);
}

#[test]
fn a_field_that_is_never_taken_from_has_a_low_ready() {
    held(&Field::lowered("field"), &[("pair_spare_ready", 1)]);
}

/// The child's own `ready` is held in the child's module, and the parent's
/// output that no child has in the parent's. An output a child drives is not.
#[test]
fn an_output_that_no_child_has_is_low_too() {
    let net = Outer::lowered("outer");
    held(&net, &[("spare", 1)]);
    held(&net.instances[0].unit, &[("inp_ready", 1)]);
}

/// What is driven another way than by a process or a lowered child is not
/// held at 0 as well, which would be a second driver: the ports of a group's
/// fields, and an output of a module from outside.
#[test]
fn what_a_group_or_a_foreign_child_drives_has_no_second_driver() {
    held(&Whole::lowered("whole"), &[]);
    held(&Holds::lowered("holds"), &[]);
}

/// A group, by the unit itself and through a child: whole, where the wire of
/// the port's name is driven once, and taken apart, where a field has no
/// driver and the other has the child.
#[test]
fn a_group_has_one_driver_for_each_field() {
    let net = Carry::lowered("carry");
    held(&net, &[]);
    held(&net.instances[0].unit, &[]);
    held(&Halves::lowered("halves"), &[("q_data", 4)]);
    held(&Idle::lowered("idle"), &[("q", 5)]);
}

#[test]
fn a_channel_that_is_sent_on_is_not_held() {
    held(&Sends::lowered("sends"), &[]);
    let net = Passes::lowered("passes");
    held(&net, &[]);
    held(&net.instances[0].unit, &[]);
}

/// The other side may drive a pad.
#[test]
fn a_pad_is_not_held() {
    held(&Padded::lowered("padded"), &[]);
}

/// The port of a value with no bits is one bit in Verilog.
#[test]
fn a_value_with_no_bits_has_a_zero_that_is_verilog() {
    let v = Empty::lowered("empty").verilog();
    assert!(v.contains("output out_data,"), "{v}");
    assert!(v.contains("  assign out_data = 1'b0;"), "{v}");
}
