// SPDX-License-Identifier: Apache-2.0
//! The whole of `ex_mesh`'s lattice replayed in its Lean model (issue
//! 2112), for the ties it holds: each of the six nodes is given its
//! column and row by two constants, `tie(U::from(i % W))` and
//! `tie(U::from(i / W))`, wires of the mesh's that the model passes to
//! the node as literals.
//!
//! Every node sends a request to the next node and a response to the
//! node three on, so that each of the twelve exits is offered one
//! packet, as the replay requires of every sender. Node 0's request for
//! node 1, a packet for column 1 and row 0, goes east out of node 0's
//! request switch and arrives at node 1's request switch, which compares
//! the packet's column with its own, the tie, and sends it out of the
//! lattice by the exit of node 1. A node 1 whose column constant is
//! another, which the BUILD file plants in the model, sends the packet
//! west instead, so that it does not leave by that exit when the run saw
//! it leave, and the replay is rejected.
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

/// The edges replayed: the packet crosses the first switch, the link to
/// the next node and its first switch, and waits at the exit.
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
/// the register. In the order of the nodes, the request switch first.
fn turn_paths(net: &Lowered) -> Vec<&'static str> {
    let mut paths = Vec::new();
    for node in &net.instances {
        for kind in ["req", "rsp"] {
            let sw = node
                .unit
                .instances
                .iter()
                .find(|s| s.unit.name.ends_with(&format!("_{kind}")))
                .expect("a node's switch");
            paths.push(leak(format!("{}.{}.turn", node.name, sw.name)));
        }
    }
    paths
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

    let paths = turn_paths(&net);
    let mut mesh = mesh_ex::M::default();
    let turns: Vec<_> = (0..N)
        .flat_map(|k| [mesh.nodes[k].req.turn, mesh.nodes[k].rsp.turn])
        .collect();
    let init: Vec<(&'static str, u128)> = paths
        .iter()
        .zip(&turns)
        .map(|(p, t)| (*p, t.get().raw()))
        .collect();

    // Every node sends one request, to the next node, and one response,
    // to the node three on, so each of the twelve exits is offered one
    // packet and the replay's rule that every sender offers is met.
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
                    pi_tx[k].send(packet(k, (k + 3) % N, Chan::R));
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

/// Holds the run to what the replay is for: every packet is offered,
/// taken, and leaves by the exit of the node it is for, and by none else
/// than those, one on each of the twelve.
fn covered(cycles: &[Cycle]) {
    let at = |c: &Cycle, n: &str| {
        let mut all = c.inputs.iter().chain(&c.outputs);
        all.find(|(m, _)| *m == n).expect("a port's value").1
    };
    let seen = |n: &str| cycles.iter().any(|c| at(c, n) == 1);
    for k in 0..N {
        for port in ["qx_in", "px_in"] {
            assert!(seen(&format!("{port}_{k}_valid")), "{port}_{k} offered");
            assert!(seen(&format!("{port}_{k}_ready")), "{port}_{k} taken");
        }
        for port in ["qx_out", "px_out"] {
            assert!(
                seen(&format!("{port}_{k}_valid")),
                "no packet left by {port}_{k}"
            );
        }
    }
}
