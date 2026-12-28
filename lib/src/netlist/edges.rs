// SPDX-License-Identifier: Apache-2.0
//! A wire between two units that wait for the two edges of a clock.
//!
//! In the run an output is set to what its process reads at its edge, and
//! holds that until the process comes round again. In the netlist it is a
//! continuous assignment, which moves with the registers it reads. A reader
//! on the edge that the output is set on sees the same in both. One on the
//! other edge does not, if a register changes on the output's own edge: the
//! netlist is then one value ahead of the run (issue 2240). Both agree again
//! where every register that the output reads changes on the reader's edge,
//! since none has moved between the setting and the reading.
//!
//! An output of a process of several waits is no other case: its assignment
//! chooses by `at_wait` between what a wait sets and the output's `_held`
//! register, and both of these change on the process's own edge.
//!
//! A channel is worse off. Its buffer in the netlist is clocked on the rising
//! edge, so it acts half a cycle before a process of the falling edge that
//! is at its other side. It has let a value go when such a process comes to
//! take it, and the value is lost. A sender of the falling edge is right as
//! long as what it sends changes on that edge alone, and is refused with
//! the rest, since that is not looked at.
//!
//! A field that is a `Wire` is set and read as an output is, by processes of
//! one unit, so a process of the other edge that reads it is the same case.
//!
//! None is a netlist that can be made right without another register, so
//! each is refused where the two ends meet. What each unit does with
//! its ports is handed up through the units that hold it, so a pair that is
//! joined some levels up is found there. The fields of a port group that a
//! unit of units splits count as one wire, so a pair on one field may refuse
//! a reader of another.
use super::{body_names, drives_of, Kind, Lowered, Stmt, Target};

/// One edge of a clock.
#[derive(Clone, Copy, PartialEq)]
struct Edge {
    clock: &'static str,
    falling: bool,
}

impl std::fmt::Display for Edge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let edge = if self.falling { "falling" } else { "rising" };
        write!(f, "{edge} edge of `{}`", self.clock)
    }
}

/// What a process does with a port.
#[derive(Clone)]
enum Use {
    /// It sets the wire, from registers that change on these edges and, if
    /// so, from an input, whose own source is not known here.
    Sets { reads: Vec<Edge>, input: bool },
    /// It reads the wire.
    Reads,
    /// It has an end of the channel.
    Channel,
}

/// A process's use of a port of the unit it is in, or of one that this is
/// joined to: the unit, by its path of instances, and the process's edge.
#[derive(Clone)]
struct PortUse {
    port: String,
    unit: String,
    edge: Edge,
    what: Use,
}

impl Lowered {
    /// Whether a process here or in a child waits for a falling edge.
    fn has_falling(&self) -> bool {
        self.procs.iter().any(|p| p.falling)
            || self.instances.iter().any(|i| i.unit.has_falling())
    }

    /// Refuse a wire or a channel between children that the two edges of a
    /// clock make differ between the run and the netlist (issue 2240).
    pub(super) fn refuse_other_edge(&self) {
        if !self.has_falling() {
            return;
        }
        let mut uses = self.joined_uses();
        let own = self.own_uses().into_iter();
        uses.extend(own.filter(|u| self.is_wire_field(&u.port)));
        // A channel that a port of this unit passes on has its buffer
        // further up, and is looked at there.
        let made_here = |c: &str| {
            let mut nets = self.nets.iter();
            nets.any(|(n, k, _, _)| n == c && *k == Kind::Tx)
        };
        for u in &uses {
            match &u.what {
                Use::Channel if u.edge.falling && made_here(&u.port) => panic!(
                    "`{}`: the channel `{}` has an end in `{}`, in a process \
                     that waits for the {}, and a channel's buffer is \
                     clocked on the rising one, so the netlist need not do \
                     what the run does: send and take on the rising edge \
                     (issue 2240)",
                    self.name, u.port, u.unit, u.edge
                ),
                Use::Sets { reads, input } => {
                    for r in uses.iter().filter(|r| {
                        r.port == u.port && matches!(r.what, Use::Reads)
                    }) {
                        self.refuse_pair(u, reads, *input, r);
                    }
                }
                _ => {}
            }
        }
    }

    /// Refuse one reader of a wire, `r`, if what sets it, `s`, is not the
    /// same for it in the run and in the netlist.
    fn refuse_pair(
        &self,
        s: &PortUse,
        reads: &[Edge],
        input: bool,
        r: &PortUse,
    ) {
        // Two clocks are open in the issue.
        if s.edge.clock != r.edge.clock || s.edge == r.edge {
            return;
        }
        let moves = reads.iter().find(|e| **e != r.edge);
        let from = match (input, moves) {
            (true, _) => "an input of its own".to_string(),
            (_, Some(e)) if *e == s.edge => {
                "a register that changes on that edge".to_string()
            }
            (_, Some(e)) => format!("a register that changes on the {e}"),
            _ => return,
        };
        let who = |unit: &str| match unit {
            "" => "a process of the unit".to_string(),
            unit => format!("`{unit}`"),
        };
        panic!(
            "`{}`: the wire `{}` is set by {} on the {}, from {from}, and \
             read by {} on the {}. The netlist would show it the new value \
             there and the run the one before: set the output on the {} too, \
             in a process of its own if need be (issue 2240)",
            self.name,
            s.port,
            who(&s.unit),
            s.edge,
            who(&r.unit),
            r.edge,
            r.edge
        );
    }

    /// The uses of what joins the children, by the net's or the port's name.
    fn joined_uses(&self) -> Vec<PortUse> {
        let mut out = Vec::new();
        for i in &self.instances {
            for u in i.unit.port_uses() {
                for (_, to) in i.conns.iter().filter(|(p, _)| *p == u.port) {
                    let unit = if u.unit.is_empty() {
                        i.name.clone()
                    } else {
                        format!("{}.{}", i.name, u.unit)
                    };
                    // A field of a port group that this unit split is the
                    // group's port (issue 1647).
                    let group = self
                        .groups
                        .iter()
                        .find(|g| g.fields.iter().any(|(f, _)| f == to));
                    out.push(PortUse {
                        port: group.map_or(to, |g| &g.port).clone(),
                        unit,
                        ..u.clone()
                    });
                }
            }
        }
        out
    }

    /// What the processes of this unit, or of its children, do with its
    /// ports. A foreign unit's are not known.
    fn port_uses(&self) -> Vec<PortUse> {
        let mut out = self.joined_uses();
        out.extend(self.own_uses());
        out.retain(|u| self.ports.iter().any(|(p, _, _, _)| *p == u.port));
        out
    }

    /// Whether a field of this name is a `Wire`.
    fn is_wire_field(&self, name: &str) -> bool {
        let mut fields = self.fields.iter();
        fields.any(|(f, k, _, _)| *f == name && *k == Some(Kind::Wire))
    }

    /// What this unit's own processes do with its ports and with its fields
    /// that are wires.
    fn own_uses(&self) -> Vec<PortUse> {
        let kind = |n: &str| {
            let found = self.ports.iter().find(|(p, _, _, _)| p == n);
            found.map(|(_, k, _, _)| *k)
        };
        let mut out = Vec::new();
        // The port that a net of a channel is one of.
        let channel = |n: &str| {
            ["_valid", "_data", "_ready"].iter().find_map(|e| {
                let p = n.strip_suffix(e)?;
                matches!(kind(p), Some(Kind::Tx | Kind::Rx))
                    .then(|| p.to_string())
            })
        };
        let changes = self.changes();
        // The fields that are wires, each with the names it is set from.
        let mut fields = Vec::new();
        for p in &self.procs {
            drives_of(&p.body, &[], &mut fields);
        }
        fields.retain(|(t, _)| self.is_wire_field(t));
        for p in &self.procs {
            let edge = Edge {
                clock: p.clock,
                falling: p.falling,
            };
            let mut add = |port: &str, what: Use| {
                out.push(PortUse {
                    port: port.to_string(),
                    unit: String::new(),
                    edge,
                    what,
                })
            };
            let mut names = Vec::new();
            body_names(&p.body, &mut names);
            // A field that is a wire is read as it is here. What is behind it
            // is read by the process that sets it.
            for n in self.behind_wires(names, &[]) {
                if kind(&n) == Some(Kind::In) || self.is_wire_field(&n) {
                    add(&n, Use::Reads);
                }
                if let Some(c) = channel(&n) {
                    add(&c, Use::Channel);
                }
            }
            let mut drives = Vec::new();
            drives_of(&p.body, &[], &mut drives);
            for (t, names) in drives {
                if kind(&t) != Some(Kind::Out) && !self.is_wire_field(&t) {
                    continue;
                }
                let names = self.behind_wires(names, &fields);
                let input = names
                    .iter()
                    .any(|n| kind(n) == Some(Kind::In) || channel(n).is_some());
                let reads = changes
                    .iter()
                    .filter(|(r, _)| names.contains(r))
                    .map(|(_, e)| *e)
                    .collect();
                add(&t, Use::Sets { reads, input });
            }
        }
        out
    }

    /// Each register and memory that a process drives, with its edge.
    fn changes(&self) -> Vec<(String, Edge)> {
        fn targets(body: &[Stmt], out: &mut Vec<String>) {
            let mut take = |t: &Target| match t {
                Target::Name(n) | Target::Word(n, _) => out.push(n.clone()),
            };
            for st in body {
                match st {
                    Stmt::Drive(t, _) => take(t),
                    Stmt::When(_, a, b) => {
                        a.iter().chain(b).for_each(|(t, _)| take(t))
                    }
                    Stmt::Case(arms) => arms
                        .iter()
                        .flat_map(|(_, ds)| ds)
                        .for_each(|(t, _)| take(t)),
                    Stmt::If(arms, els) => {
                        for ss in arms.iter().map(|(_, ss)| ss).chain([els]) {
                            let mut inner = Vec::new();
                            targets(ss, &mut inner);
                            inner
                                .into_iter()
                                .for_each(|n| take(&Target::Name(n)));
                        }
                    }
                    Stmt::Guard(_) | Stmt::Check(..) => {}
                }
            }
        }
        let mut out = Vec::new();
        for p in &self.procs {
            let mut names = Vec::new();
            targets(&p.body, &mut names);
            let edge = Edge {
                clock: p.clock,
                falling: p.falling,
            };
            for n in names {
                let port = self.ports.iter().any(|(q, _, _, _)| *q == n);
                let wire = port || self.is_wire_field(&n);
                if !wire && !out.contains(&(n.clone(), edge)) {
                    out.push((n, edge));
                }
            }
        }
        out
    }

    /// Some names, and those that the wires among them read, each once:
    /// the unit's `let`s, and `fields`, each a name with what it reads.
    fn behind_wires(
        &self,
        names: Vec<String>,
        fields: &[(String, Vec<String>)],
    ) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut todo = names;
        while let Some(n) = todo.pop() {
            if seen.contains(&n) {
                continue;
            }
            if let Some((_, e)) = self.wires.iter().find(|(w, _)| *w == n) {
                e.names_into(&mut todo);
            }
            for (_, reads) in fields.iter().filter(|(f, _)| *f == n) {
                todo.extend(reads.iter().cloned());
            }
            seen.push(n);
        }
        seen
    }
}
