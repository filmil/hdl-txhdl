// SPDX-License-Identifier: Apache-2.0
//! The model of a node of `ex_mesh`'s lattice, the unit of two switches,
//! a request one and a response one, joined only to the node's own ports
//! (issue 2112).
//!
//! The node is a parent that holds its children's models and calls their
//! steps, so what Lean elaborates here is the composed model. It is not
//! replayed: the switch inside is replayed alone by `ex_mesh_lean`, and
//! the node adds only the joins of its ports.
//!
//! The lattice's six nodes are one unit under six names, so the run
//! lowers the lattice and asserts that each node has the model printed
//! here, once it and its two switches are given the first one's names.
//! Only the names of those units are changed, and the whole text of the
//! model is compared; a node with two joins swapped, planted by the run,
//! has another text.
//! The lattice is `ex_mesh`'s own, its file included as a module.
#[path = "ex_mesh.rs"]
#[allow(dead_code)]
mod mesh_ex;

use txhdl::netlist::lean::lean;
use txhdl::netlist::Lowered;

/// The first of the lattice's six nodes, which the others are held to.
const FIRST: usize = 0;

/// The unit of node `n`, with the names of the node and of its switches
/// as the first node's.
fn as_first(node: &Lowered, n: usize) -> Lowered {
    let mut unit = node.clone();
    let (from, to) = (format!("nodes_{n}_"), format!("nodes_{FIRST}_"));
    unit.name = unit
        .name
        .replace(&format!("nodes_{n}"), &format!("nodes_{FIRST}"));
    for i in &mut unit.instances {
        assert!(
            i.unit.name.contains(&from),
            "the switch {} is not a switch of node {n}",
            i.unit.name
        );
        i.unit.name = i.unit.name.replace(&from, &to);
    }
    unit
}

fn main() {
    let mesh = mesh_ex::M::lowered("mesh");
    let nodes: Vec<&Lowered> = mesh.instances.iter().map(|n| &n.unit).collect();
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    let want: Vec<String> = (0..6).map(|n| format!("mesh_nodes_{n}")).collect();
    assert_eq!(names, want, "the lattice's nodes");
    let model = lean(&as_first(nodes[FIRST], FIRST));
    for (n, node) in nodes.iter().enumerate() {
        let kids: Vec<&str> =
            node.instances.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(kids, ["req", "rsp"], "the switches of node {n}");
        assert!(
            lean(&as_first(node, n)) == model,
            "node {n} has another model than node {FIRST}"
        );
    }
    planted(nodes[3], 3, &model);
    print!("{model}");
}

/// The check has teeth: a node that differs in one join, the first two
/// receiving ports of a switch each joined to the other's channel, has
/// another model, and the comparison above would have said so.
fn planted(node: &Lowered, n: usize, model: &str) {
    let mut bad = node.clone();
    let conns = &mut bad.instances[0].conns;
    let at: Vec<usize> = (0..conns.len())
        .filter(|&k| conns[k].0.ends_with("_in"))
        .collect();
    assert!(at.len() >= 2, "no two receiving ports in {conns:?}");
    let (i, j) = (at[0], at[1]);
    assert_ne!(conns[i].1, conns[j].1, "two ports of one net in {conns:?}");
    let net = conns[i].1.clone();
    conns[i].1 = std::mem::replace(&mut conns[j].1, net);
    assert!(
        lean(&as_first(&bad, n)) != model,
        "a node with two joins swapped has the node's model"
    );
}
