// SPDX-License-Identifier: Apache-2.0
//! One switch of `ex_mesh`'s lattice replayed in its Lean model (issue
//! 2112). The lattice's twelve switches, a request and a response one at
//! each of six nodes, are one unit under twelve names, since a node's
//! column and row are inputs; the unit here has the widths `ex_mesh`
//! gives them. Its route compares a zero extension of a part of the
//! packet (`compare_zext`), and its room is a choice under a `&`
//! (`bitwise_cond`).
//!
//! The run is held to reach what those two rows are about: the route's
//! comparisons both ways, the room chosen at each of the five ports, and
//! each input moving a packet. The row changes once, so that one switch
//! routes both north and south.
//!
//! The replay stands for all twelve, so the run also lowers the lattice
//! and asserts that each switch has the model printed here, but for the
//! name.
use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{
    chan, join2, now, signal, Clock, DefaultClock, Running, Unit,
};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::types::{Bit, U};
use txhdl_parts::bus::noc::mesh::Mesh;
use txhdl_parts::bus::noc::pkt::{Chan, Pkt};
use txhdl_parts::bus::noc::switch::Switch;

type P = Pkt![X_BITS = 2, Y_BITS = 1, ADDR = 8, DATA = 8, STRB = 1, ID = 2];
type S = Switch![X_BITS = 2, Y_BITS = 1, ADDR = 8, DATA = 8, STRB = 1, ID = 2];
/// `ex_mesh`'s lattice.
type M = Mesh![
    COLS = 3,
    ROWS = 2,
    NODES = 6,
    X_BITS = 2,
    Y_BITS = 1,
    ADDR = 8,
    DATA = 8,
    STRB = 1,
    ID = 2
];
/// The name of the first of its twelve switches.
const FIRST: &str = "mesh_nodes_0_req";

/// The edges replayed, and the one the switch's row changes at.
const EDGES: usize = 30;
const TURN_ROW: usize = 19;
/// The switch's column.
const COL: u8 = 1;

/// The model's inputs of each receiving port: its data and its valid,
/// and the output that is its ready.
const INS: [(&str, &str, &str); 5] = [
    ("n_in_data", "n_in_valid", "n_in_ready"),
    ("s_in_data", "s_in_valid", "s_in_ready"),
    ("w_in_data", "w_in_valid", "w_in_ready"),
    ("e_in_data", "e_in_valid", "e_in_ready"),
    ("x_in_data", "x_in_valid", "x_in_ready"),
];
/// The same of each sending port.
const OUTS: [(&str, &str, &str); 5] = [
    ("n_out_data", "n_out_valid", "n_out_ready"),
    ("s_out_data", "s_out_valid", "s_out_ready"),
    ("w_out_data", "w_out_valid", "w_out_ready"),
    ("e_out_data", "e_out_valid", "e_out_ready"),
    ("x_out_data", "x_out_valid", "x_out_ready"),
];

/// Where the packets of each input go, a column and a row. The north
/// input's last two wait for the row to change.
const SENDS: [&[(u8, u8)]; 5] = [
    &[
        (1, 0),
        (1, 0),
        (1, 0),
        (1, 1),
        (2, 0),
        (0, 0),
        (1, 0),
        (1, 1),
    ],
    &[(2, 0), (1, 0)],
    &[(1, 0), (2, 1)],
    &[(0, 1), (1, 1)],
    &[(2, 1), (0, 0)],
];
const NORTH_BEFORE: usize = 6;

/// A packet to `to`. It says it came from a column whose high bit, the
/// one below the destination's row, is never that row, so a model that
/// reads the wrong one of the two routes another way.
fn pkt(to: (u8, u8), tag: usize) -> P {
    P {
        dx: U::from(to.0),
        dy: U::from(to.1),
        sx: U::from(if to.1 == 1 { 0u8 } else { 2u8 }),
        chan: Chan::Ar,
        addr: U::from(tag),
        last: Bit::One,
        ..P::default()
    }
}

/// Whether the sink of output `o` takes on edge `k`: the exit's holds
/// off at first, so its channel fills while the others have room.
fn takes(o: usize, k: usize) -> bool {
    if o == 4 {
        k >= 9
    } else {
        k % 3 != 1
    }
}

/// The value a probe holds now, as a number.
fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

fn main() {
    let (col_out, col) = signal::<U<2>, DefaultClock>();
    let (row_out, row) = signal::<U<1>, DefaultClock>();
    let (n_tx, n_in) = chan::<P, DefaultClock>();
    let (s_tx, s_in) = chan::<P, DefaultClock>();
    let (w_tx, w_in) = chan::<P, DefaultClock>();
    let (e_tx, e_in) = chan::<P, DefaultClock>();
    let (x_tx, x_in) = chan::<P, DefaultClock>();
    let (n_out, n_rx) = chan::<P, DefaultClock>();
    let (s_out, s_rx) = chan::<P, DefaultClock>();
    let (w_out, w_rx) = chan::<P, DefaultClock>();
    let (e_out, e_rx) = chan::<P, DefaultClock>();
    let (x_out, x_rx) = chan::<P, DefaultClock>();
    let txs = [n_tx, s_tx, w_tx, e_tx, x_tx];
    let rxs = [n_rx, s_rx, w_rx, e_rx, x_rx];
    let mut probes = Vec::new();
    let mut kept = Vec::new();
    for k in 0..5 {
        probes.extend(collect(&format!("in_{k}"), &txs[k]));
        probes.extend(collect(&format!("out_{k}"), &rxs[k]));
        kept.extend(collect(&format!("in_{k}"), &txs[k]));
        kept.extend(collect(&format!("out_{k}"), &rxs[k]));
    }
    let kept = keep(kept);
    // What the unit drives is a pulse of the step it is driven in.
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };

    let mut unit = S::default();
    let turn = unit.turn;
    let init = vec![("turn", turn.get().raw())];
    let sources = async move {
        let mut sent = [0usize; 5];
        for k in 0.. {
            DefaultClock::rising().await;
            for (i, tx) in txs.iter().enumerate() {
                let due = i != 0 || k >= TURN_ROW || sent[i] < NORTH_BEFORE;
                if let (Some(to), true, true) =
                    (SENDS[i].get(sent[i]), due, tx.ready().to_bool())
                {
                    tx.send(pkt(*to, 16 * i + sent[i]));
                    sent[i] += 1;
                }
            }
        }
    };
    let sinks = async move {
        for k in 0.. {
            DefaultClock::rising().await;
            for (o, rx) in rxs.iter().enumerate() {
                let _ = rx.recv_if(Bit::from_bool(takes(o, k)));
            }
        }
    };
    let run = unit.run(
        (col, row, n_in, s_in, w_in, e_in, x_in),
        (n_out, s_out, w_out, e_out, x_out),
    );
    let mut sim = Running::new(join2(run, join2(sources, sinks)));

    let mut cycles: Vec<Cycle> = Vec::with_capacity(EDGES);
    for k in 0..EDGES {
        let at_row = u8::from(k >= TURN_ROW);
        col_out.set(U::<2>::from(COL));
        row_out.set(U::<1>::from(at_row));
        let mut inputs =
            vec![("col", u128::from(COL)), ("row", u128::from(at_row))];
        for (i, (data, valid, _)) in INS.iter().enumerate() {
            inputs.push((data, value(&probes, &format!("in_{i}.rx_data"))));
            inputs.push((valid, value(&probes, &format!("in_{i}.rx_valid"))));
        }
        for (o, (_, _, ready)) in OUTS.iter().enumerate() {
            inputs.push((ready, value(&probes, &format!("out_{o}.tx_ready"))));
        }
        let edge = now();
        sim.cycle();
        let mut outputs = Vec::new();
        for (i, (_, _, ready)) in INS.iter().enumerate() {
            outputs.push((*ready, pulse(edge, &format!("in_{i}.rx_ready"))));
        }
        for (o, (data, valid, _)) in OUTS.iter().enumerate() {
            outputs.push((*data, pulse(edge, &format!("out_{o}.tx_data"))));
            outputs.push((*valid, pulse(edge, &format!("out_{o}.tx_valid"))));
        }
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: vec![("turn", turn.get().raw())],
            words: vec![],
            outputs,
        });
    }
    stop();
    covered(&cycles);

    let net = S::lowered(FIRST);
    let model = lean(&net);
    same_model(&model);
    print!("{model}{}", lean_replay(&net, &init, &[], &cycles));
}

/// Each of the lattice's twelve switches has the model `text`, once it
/// is given the first one's name.
fn same_model(text: &str) {
    let mesh = M::lowered("mesh");
    let mut names = Vec::new();
    for i in mesh.instances.iter().flat_map(|n| &n.unit.instances) {
        let mut unit = i.unit.clone();
        let name = std::mem::replace(&mut unit.name, FIRST.to_string());
        assert!(lean(&unit) == text, "{name} has another model than {FIRST}");
        names.push(name);
    }
    names.sort();
    let of = |n: u32| ["req", "rsp"].map(|c| format!("mesh_nodes_{n}_{c}"));
    let want: Vec<String> = (0..6).flat_map(of).collect();
    assert_eq!(names, want, "the lattice's switches");
}

/// Holds the run to what the replay is for, on the edges where the
/// north input offers a packet.
fn covered(cycles: &[Cycle]) {
    let of = |c: &Cycle, n: &str| {
        let mut all = c.inputs.iter().chain(&c.outputs);
        all.find(|(m, _)| *m == n).expect("a port's value").1
    };
    // The packet's first fields, from its top bit: dx, dy and sx.
    let bits = |c: &Cycle, lo: usize, len: usize| {
        (of(c, "n_in_data") >> lo) & ((1 << len) - 1)
    };
    let (mut below, mut above) = ([false; 2], [false; 2]);
    let mut room = [[false; 2]; 5];
    let (mut bit_moved, mut branches_swapped) = (false, false);
    for c in cycles.iter().filter(|c| of(c, "n_in_valid") == 1) {
        let (dx, dy) = (bits(c, 58, 2), bits(c, 57, 1));
        let (col, row) = (of(c, "col"), of(c, "row"));
        above[usize::from(dy > row)] = true;
        below[usize::from(dy < row)] = true;
        // The index into `OUTS` of the port the packet leaves by.
        let port = match () {
            _ if dx > col => 3,
            _ if dx < col => 2,
            _ if dy > row => 1,
            _ if dy < row => 0,
            _ => 4,
        };
        room[port][of(c, OUTS[port].2) as usize] = true;
        bit_moved |= dx == col && bits(c, 56, 1) != dy;
        branches_swapped |= matches!(port, 0 | 4)
            && of(c, "n_out_ready") != of(c, "x_out_ready");
    }
    assert_eq!(above, [true; 2], "dy > row was not seen both ways");
    assert_eq!(below, [true; 2], "dy < row was not seen both ways");
    for (o, seen) in room.iter().enumerate() {
        assert!(seen[1], "no room was read at {}", OUTS[o].2);
    }
    assert!(room[4][0], "the exit was never full under a packet for it");
    assert!(bit_moved, "the bit below dy never read otherwise");
    assert!(
        branches_swapped,
        "the last choice's branches never differed"
    );
    for (_, _, ready) in INS {
        assert!(
            cycles.iter().any(|c| of(c, ready) == 1),
            "no packet moved from the input of {ready}"
        );
    }
    for (_, valid, _) in OUTS {
        assert!(
            cycles.iter().any(|c| of(c, valid) == 1),
            "no packet left at {valid}"
        );
    }
}
