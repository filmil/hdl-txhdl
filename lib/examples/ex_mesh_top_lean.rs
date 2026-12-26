// SPDX-License-Identifier: Apache-2.0
//! The whole of `ex_mesh`'s lattice replayed in its Lean model (issue
//! 2112), for the ties it holds: each of the six nodes is given its
//! column and row by two constants, `tie(U::from(i % W))` and
//! `tie(U::from(i / W))`, wires of the mesh's that the model passes to
//! the node as literals.
//!
//! Every node sends a request to the next node and a response to the
//! node three on, but for node 0 and node 1, whose responses go to
//! nodes 4 and 3, so that two responses cross a column and each of the
//! twelve exits is offered one packet, as the replay requires of every
//! sender.
//!
//! The BUILD file plants five copies of the model, each changed in the
//! call of one node, and Lean rejects each for the replay's own
//! statement. Two give a node another tie: node 1 the column 2, a
//! constant of two bits, and node 3 the row 0, a constant of one bit.
//! Three swap two data joins inside node 0: the south and east joins of
//! its request switch, and the south and local, and the east and south,
//! joins of its response switch. The BUILD file says on which edge each
//! planted run first differs from the run. The other ten of the twelve
//! constants and the joins of the other five nodes are read in the same
//! way and are not planted.
//!
//! What the replay compares are the mesh's own ports and the register of
//! each of the twelve switches, by path. The channels between the nodes
//! are the mesh's own and no run sees them, so their buffers are stated
//! as they start, as for the lanes' ring. The lattice is `ex_mesh`'s own,
//! its file included as a module.
#[path = "ex_mesh.rs"]
#[allow(dead_code)]
mod mesh_ex;

use txhdl::comp::trace::{collect, keep, stop, Probe};
use txhdl::comp::{
    chan, join2, now, Clock, DefaultClock, Running, Rx, Tx, Unit,
};
use txhdl::netlist::lean::{lean, lean_replay, Cycle};
use txhdl::netlist::Lowered;
use txhdl::types::{Bit, U};
use txhdl_parts::bus::noc::pkt::{Chan, Pkt};

type P = Pkt![X_BITS = 2, Y_BITS = 1, ADDR = 8, DATA = 8, STRB = 1, ID = 2];
const N: usize = 6;
const W: usize = 3;

/// The edges replayed. Each exit is drained at once, so no packet waits
/// there; a packet crosses one to four switches, since some requests go
/// three hops, and each of the twelve must have left by the last edge,
/// which `covered` checks.
const EDGES: usize = 20;

/// The value a probe holds now, as a number.
fn value(probes: &[Probe], path: &str) -> u128 {
    let p = probes.iter().find(|p| p.path == path).expect(path);
    u128::from_str_radix(&(p.sample)(), 2).expect("a probe's bits")
}

/// A name that lives as long as the run.
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// The path of each switch's register `turn` in the mesh's model, as the
/// replay names it: the node's name, a dot, the switch's name, a dot and
/// the register. A node is paired with its index by the `_k` of its name
/// (`nodes_k`), as the ports are, and the paths are in the order of the
/// nodes, the request switch first, whatever the order of the instances.
fn turn_paths(net: &Lowered) -> Vec<&'static str> {
    assert_eq!(net.instances.len(), N, "the mesh's nodes");
    let mut paths: Vec<Option<&'static str>> = vec![None; 2 * N];
    for node in &net.instances {
        let k: usize = node
            .name
            .strip_prefix("nodes_")
            .and_then(|k| k.parse().ok())
            .unwrap_or_else(|| panic!("a node `{}`", node.name));
        assert!(k < N, "a node `{}` beyond the mesh", node.name);
        for (j, kind) in ["req", "rsp"].iter().enumerate() {
            let sw = node
                .unit
                .instances
                .iter()
                .find(|s| s.unit.name.ends_with(&format!("_{kind}")))
                .expect("a node's switch");
            let slot = &mut paths[2 * k + j];
            assert!(slot.is_none(), "node {k} twice");
            *slot = Some(leak(format!("{}.{}.turn", node.name, sw.name)));
        }
    }
    paths
        .into_iter()
        .enumerate()
        .map(|(i, p)| p.unwrap_or_else(|| panic!("no switch {i}")))
        .collect()
}

/// A channel port of the mesh: its name, and whether the mesh receives
/// on it.
fn channel_ports(net: &Lowered) -> Vec<(String, bool)> {
    net.ports
        .iter()
        .filter_map(|(n, k, ..)| match format!("{k:?}").as_str() {
            "Rx" => Some((n.clone(), true)),
            "Tx" => Some((n.clone(), false)),
            _ => None,
        })
        .collect()
}

/// The node that node `k` sends its response to: three on, except that
/// nodes 0 and 1 swap theirs, which sends two responses across a column.
fn response_to(k: usize) -> usize {
    match k {
        0 => 4,
        1 => 3,
        _ => (k + 3) % N,
    }
}

fn chans() -> (Vec<Tx<P>>, Vec<Rx<P>>) {
    (0..N).map(|_| chan::<P, DefaultClock>()).unzip()
}

fn main() {
    let packet = |from: usize, to: usize, chan: Chan| P {
        dx: U::from(to % W),
        dy: U::from(to / W),
        sx: U::from(from % W),
        sy: U::from(from / W),
        chan,
        addr: U::from(from),
        last: Bit::One,
        ..P::default()
    };
    let (qi_tx, qi_rx) = chans();
    let (pi_tx, pi_rx) = chans();
    let (qo_tx, qo_rx) = chans();
    let (po_tx, po_rx) = chans();
    let net = mesh_ex::M::lowered("mesh");
    let ports = channel_ports(&net);
    assert_eq!(ports.len(), 4 * N, "the mesh's channel ports");
    // Each port of the mesh is probed through the end of its channel
    // that is here, under the port's own name.
    let (mut probes, mut kept) = (Vec::new(), Vec::new());
    for (name, _) in &ports {
        let (prefix, k) = name.rsplit_once('_').expect("an indexed port");
        let k: usize = k.parse().expect("an index");
        for out in [&mut probes, &mut kept] {
            out.extend(match prefix {
                "qx_in" => collect(name, &qi_tx[k]),
                "px_in" => collect(name, &pi_tx[k]),
                "qx_out" => collect(name, &qo_rx[k]),
                "px_out" => collect(name, &po_rx[k]),
                _ => panic!("a port `{name}` of the mesh"),
            });
        }
    }
    let kept = keep(kept);
    // What the unit drives is a pulse of the step it is driven in.
    let pulse = |t: u64, path: &str| {
        let bits = kept.at(t, path).expect("a step the trace kept");
        u128::from_str_radix(&bits, 2).expect("a probe's bits")
    };

    // The destinations of the responses are a permutation of the exits,
    // or an exit would be offered none and another two, and `covered`
    // would fail at the end of the run and not here.
    let mut dests: Vec<usize> = (0..N).map(response_to).collect();
    dests.sort_unstable();
    assert_eq!(dests, (0..N).collect::<Vec<_>>(), "responses to each exit");

    let paths = turn_paths(&net);
    let mut mesh = mesh_ex::M::default();
    let turns: Vec<_> = (0..N)
        .flat_map(|k| [mesh.nodes[k].req.turn, mesh.nodes[k].rsp.turn])
        .collect();
    assert_eq!(paths.len(), turns.len(), "a path for each switch");
    let init: Vec<(&'static str, u128)> = paths
        .iter()
        .zip(&turns)
        .map(|(p, t)| (*p, t.get().raw()))
        .collect();

    // Every node sends one request, to the next node, and one response,
    // to the node three on, but for node 0 and node 1, whose responses go
    // to nodes 4 and 3: the response of node 0 goes east out of node 0
    // and the response of node 1 goes west into node 0 and then south.
    // Each exit is still offered one packet, and the replay's rule that
    // every sender offers is met.
    let source = async move {
        let (mut q, mut p) = ([false; N], [false; N]);
        loop {
            DefaultClock::rising().await;
            for k in 0..N {
                if !q[k] && qi_tx[k].ready().to_bool() {
                    qi_tx[k].send(packet(k, (k + 1) % N, Chan::Ar));
                    q[k] = true;
                }
                if !p[k] && pi_tx[k].ready().to_bool() {
                    pi_tx[k].send(packet(k, response_to(k), Chan::R));
                    p[k] = true;
                }
            }
        }
    };
    // Every exit takes what it is offered.
    let sink = async move {
        loop {
            DefaultClock::rising().await;
            for rx in qo_rx.iter().chain(&po_rx) {
                let _ = rx.recv_if(Bit::One);
            }
        }
    };
    let run = mesh.run(
        (
            qi_rx.try_into().ok().expect("N"),
            pi_rx.try_into().ok().expect("N"),
        ),
        (
            qo_tx.try_into().ok().expect("N"),
            po_tx.try_into().ok().expect("N"),
        ),
    );
    let mut sim = Running::new(join2(run, join2(source, sink)));

    // The model's names of a port's parts, from the port's name.
    let part = |name: &str, p: &str| leak(format!("{name}_{p}"));
    let mut cycles: Vec<Cycle> = Vec::with_capacity(EDGES);
    for _ in 0..EDGES {
        let mut inputs = Vec::new();
        for (name, rx) in &ports {
            if *rx {
                inputs.push((
                    part(name, "data"),
                    value(&probes, &format!("{name}.rx_data")),
                ));
                inputs.push((
                    part(name, "valid"),
                    value(&probes, &format!("{name}.rx_valid")),
                ));
            } else {
                inputs.push((
                    part(name, "ready"),
                    value(&probes, &format!("{name}.tx_ready")),
                ));
            }
        }
        // The cycle's first step is its rising edge, where the pulses
        // are read from the trace kept.
        let edge = now();
        sim.cycle();
        let mut outputs = Vec::new();
        for (name, rx) in &ports {
            if *rx {
                outputs.push((
                    part(name, "ready"),
                    pulse(edge, &format!("{name}.rx_ready")),
                ));
            } else {
                outputs.push((
                    part(name, "data"),
                    pulse(edge, &format!("{name}.tx_data")),
                ));
                outputs.push((
                    part(name, "valid"),
                    pulse(edge, &format!("{name}.tx_valid")),
                ));
            }
        }
        cycles.push(Cycle {
            inputs,
            reset: false,
            state: paths
                .iter()
                .zip(&turns)
                .map(|(p, t)| (*p, t.get().raw()))
                .collect(),
            words: vec![],
            outputs,
        });
    }
    stop();
    covered(&cycles);
    print!("{}{}", lean(&net), lean_replay(&net, &init, &[], &cycles));
}

/// The value of a port of the model on one cycle, an input or an output.
fn at(c: &Cycle, n: &str) -> u128 {
    let mut all = c.inputs.iter().chain(&c.outputs);
    all.find(|(m, _)| *m == n).expect("a port's value").1
}

/// The cycles on which a packet moves through `port`: its valid and its
/// ready high together.
fn moves<'a>(cycles: &'a [Cycle], port: &str) -> Vec<&'a Cycle> {
    cycles
        .iter()
        .filter(|c| {
            at(c, &format!("{port}_valid")) == 1
                && at(c, &format!("{port}_ready")) == 1
        })
        .collect()
}

/// Holds the run to what the replay is for: each of the twelve inputs
/// offers one packet and takes it, on one cycle, its valid and its ready
/// high together; and exactly one packet leaves by each of the twelve
/// exits, on one cycle with its valid and its ready, and it is for the
/// node of that exit: the column and the row at the top of the packet are
/// the node's.
fn covered(cycles: &[Cycle]) {
    for k in 0..N {
        for port in ["qx_in", "px_in"] {
            let m = moves(cycles, &format!("{port}_{k}"));
            assert_eq!(m.len(), 1, "{port}_{k} takes one packet");
        }
        for port in ["qx_out", "px_out"] {
            let m = moves(cycles, &format!("{port}_{k}"));
            assert_eq!(m.len(), 1, "{port}_{k}: one packet leaves");
            // The packet's first fields, from its top bit: dx and dy.
            let data = at(m[0], &format!("{port}_{k}_data"));
            let (dx, dy) = ((data >> 58) & 3, (data >> 57) & 1);
            assert_eq!(
                (dx as usize, dy as usize),
                (k % W, k / W),
                "the packet that left {port}_{k} is for another node"
            );
        }
    }
}
