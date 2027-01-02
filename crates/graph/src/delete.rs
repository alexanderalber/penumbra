//! Deleting nodes, on request with their wires healed: a node with exactly one wired input is
//! taken out of its chain, and the nodes that read it read its source instead.
//!
//! A node with several wired inputs leaves a gap, since no input stands for its output more
//! than another. So does a wire the network refuses: another data kind, a loop. A chain deleted
//! in one go is bridged as a whole. A component counts as one node: its inputs are the wires
//! that come in from outside. Bindings to a deleted node go either way.
//!
//! The result is one batch of ops, so it is one undo step.

use std::collections::{BTreeMap, BTreeSet};

use penumbra_core::{Error, NodeId, NodePath};

use crate::network::{Network, Op, Port};
use crate::node::NodeTypes;

/// The ops that delete nodes, and the wires that close the gaps, each as a short phrase
/// (`/noise1 to /out:in`).
#[derive(Clone, Debug, PartialEq)]
pub struct Deletion {
    pub ops: Vec<Op>,
    pub healed: Vec<String>,
    /// For the history.
    pub label: String,
}

/// The ops that delete the nodes at `paths` with everything inside them. With `heal` the gaps
/// close where they can (see the module docs).
pub fn delete(net: &Network, types: &NodeTypes, paths: &[NodePath], heal: bool) -> Result<Deletion, Error> {
    let mut ids = BTreeSet::new();
    for path in paths {
        ids.insert(net.resolve(path).ok_or_else(|| Error::new(format!("no node at {path}")))?);
    }
    // For every node that goes, the outermost deleted node it goes with.
    let mut gone: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for node in net.nodes() {
        let mut at = Some(node.id);
        while let Some(id) = at {
            if ids.contains(&id) {
                gone.insert(node.id, id);
            }
            at = net.node(id).and_then(|n| n.parent);
        }
    }
    let mut ops: Vec<Op> = Vec::new();
    for id in ids.iter().filter(|id| gone.get(id) == Some(id)) {
        ops.extend(net.path_of(*id).map(|path| Op::Delete { path }));
    }
    let label = match ops.as_slice() {
        [one] => one.label(),
        _ => format!("delete {} nodes", ops.len()),
    };
    let mut healed = Vec::new();
    if !heal {
        return Ok(Deletion { ops, healed, label });
    }

    // The wires into each deleted node from outside it.
    let mut incoming: BTreeMap<NodeId, Vec<Port>> = BTreeMap::new();
    for node in net.nodes() {
        let Some(unit) = gone.get(&node.id) else { continue };
        let from_outside = node.inputs.iter().flatten().filter(|p| gone.get(&p.node) != Some(unit));
        incoming.entry(*unit).or_default().extend(from_outside);
    }
    // What stands in for a deleted node's output: up the chain to the first node that stays.
    let source = |mut port: Port| -> Option<Port> {
        let mut seen = BTreeSet::new();
        while let Some(unit) = gone.get(&port.node) {
            if !seen.insert(*unit) {
                return None;
            }
            let [only] = incoming.get(unit)?.as_slice() else { return None };
            port = *only;
        }
        Some(port)
    };

    let mut work = net.apply(types, &ops)?.network;
    for reader in net.nodes().filter(|n| !gone.contains_key(&n.id)) {
        for (slot, port) in reader.inputs.iter().enumerate() {
            let Some(port) = port.filter(|p| gone.contains_key(&p.node)) else { continue };
            // A node that would read itself: what was deleted was the whole of its loop.
            let Some(from_port) = source(port).filter(|p| p.node != reader.id) else { continue };
            let (Some(from), Some(to), Ok(input)) =
                (net.path_of(from_port.node), net.path_of(reader.id), u32::try_from(slot))
            else {
                continue;
            };
            let name = types
                .desc(&reader.kind)
                .and_then(|d| d.inputs.get(slot))
                .map_or_else(|| slot.to_string(), |s| s.name.clone());
            let phrase = format!("{from} to {to}:{name}");
            let op = Op::Connect { from, output: from_port.output, to, input };
            if let Ok(applied) = work.apply(types, std::slice::from_ref(&op)) {
                work = applied.network;
                ops.push(op);
                healed.push(phrase);
            }
        }
    }
    Ok(Deletion { ops, healed, label })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{create, test_types};

    fn p(s: &str) -> NodePath {
        NodePath::parse(s).unwrap()
    }

    fn connect(from: &str, to: &str, input: u32) -> Op {
        Op::Connect { from: p(from), output: 0, to: p(to), input }
    }

    /// The network `ops` make, without the nodes at `paths`, and the wires healed.
    fn healed(ops: &[Op], paths: &[&str]) -> (Network, Vec<String>) {
        let types = test_types();
        let net = Network::new().apply(&types, ops).unwrap().network;
        let paths: Vec<NodePath> = paths.iter().map(|s| p(s)).collect();
        let d = delete(&net, &types, &paths, true).unwrap();
        (net.apply(&types, &d.ops).unwrap().network, d.healed)
    }

    fn source_of(net: &Network, path: &str, input: usize) -> Option<String> {
        let node = net.node(net.resolve(&p(path)).unwrap()).unwrap();
        node.inputs.get(input).copied().flatten().and_then(|s| net.path_of(s.node)).map(|p| p.to_string())
    }

    /// `/a` -> `/x` -> `/y` -> `/sink`, and `/y` into both inputs of `/add`.
    fn chain() -> Vec<Op> {
        vec![
            create("/a", "test.const"),
            create("/x", "test.panic"),
            create("/y", "test.panic"),
            create("/sink", "test.sink"),
            create("/add", "test.add"),
            connect("/a", "/x", 0),
            connect("/x", "/y", 0),
            connect("/y", "/sink", 0),
            connect("/y", "/add", 0),
            connect("/y", "/add", 1),
        ]
    }

    #[test]
    fn every_reader_takes_the_source_over() {
        let (net, healed) = healed(&chain(), &["/y"]);
        assert_eq!(healed, ["/x to /sink:in", "/x to /add:a", "/x to /add:b"]);
        for (path, input) in [("/sink", 0), ("/add", 0), ("/add", 1)] {
            assert_eq!(source_of(&net, path, input).as_deref(), Some("/x"));
        }
    }

    #[test]
    fn a_chain_is_bridged_as_a_whole() {
        for order in [["/x", "/y"], ["/y", "/x"]] {
            let (net, _) = healed(&chain(), &order);
            assert_eq!(source_of(&net, "/sink", 0).as_deref(), Some("/a"));
        }
        // With its source gone too there is nothing to bridge to.
        let (net, healed) = healed(&chain(), &["/a", "/x", "/y"]);
        assert!(healed.is_empty(), "{healed:?}");
        assert_eq!(source_of(&net, "/sink", 0), None);
    }

    #[test]
    fn several_wired_inputs_leave_a_gap() {
        let mut ops = chain();
        ops.extend([create("/end", "test.sink"), connect("/add", "/end", 0)]);
        let (net, healed) = healed(&ops, &["/add"]);
        assert!(healed.is_empty(), "{healed:?}");
        assert_eq!(source_of(&net, "/end", 0), None);
    }

    #[test]
    fn without_heal_the_wires_go() {
        let types = test_types();
        let net = Network::new().apply(&types, &chain()).unwrap().network;
        let d = delete(&net, &types, &[p("/y")], false).unwrap();
        assert_eq!(d.ops, [Op::Delete { path: p("/y") }]);
        assert_eq!(d.label, "delete /y");
        assert!(delete(&net, &types, &[p("/nope")], true).is_err());
    }

    #[test]
    fn a_component_counts_as_one_node() {
        let mut ops = vec![
            create("/a", "test.const"),
            create("/c", "test.group"),
            create("/c/in", "test.in"),
            create("/c/k", "test.const"),
            create("/c/add", "test.add"),
            create("/c/out", "test.out"),
            create("/sink", "test.sink"),
            connect("/a", "/c/in", 0),
            connect("/c/in", "/c/add", 0),
            connect("/c/k", "/c/add", 1),
            connect("/c/add", "/c/out", 0),
            connect("/c/out", "/sink", 0),
        ];
        let (net, _) = healed(&ops, &["/c"]);
        assert_eq!(source_of(&net, "/sink", 0).as_deref(), Some("/a"));
        // Inside, an input node that goes has its source on another level: no wire crosses.
        let (_, none) = healed(&ops, &["/c/in"]);
        assert!(none.is_empty(), "{none:?}");
        // A second wire from outside makes it ambiguous.
        ops.extend([create("/c/in2", "test.in"), connect("/a", "/c/in2", 0)]);
        let (net, _) = healed(&ops, &["/c"]);
        assert_eq!(source_of(&net, "/sink", 0), None);
    }

    #[test]
    fn a_loop_is_not_closed_onto_itself() {
        // `/x` reads `/back`, `/back` reads `/x` a frame later. Without `/x`, `/back` would read
        // itself; without `/back`, `/x` would.
        let ops = [
            create("/back", "test.previous"),
            create("/x", "test.panic"),
            connect("/back", "/x", 0),
            connect("/x", "/back", 0),
        ];
        for path in ["/x", "/back"] {
            let (_, healed) = healed(&ops, &[path]);
            assert!(healed.is_empty(), "{path}: {healed:?}");
        }
        let (_, healed) = healed(&ops, &["/x", "/back"]);
        assert!(healed.is_empty(), "{healed:?}");
    }
}
