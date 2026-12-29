//! Several nodes of one kind selected: the param panel shows one of them, and what is set there
//! goes to the others too, as one undo step.

use std::collections::BTreeSet;

use penumbra_core::{Name, NodeId, NodePath, ParamKind, ParamPath, ParamSpec, Value};
use penumbra_graph::{Network, NodeDef, NodeTypes, Op};

use crate::params::{Inputs, vector};

/// What the panel shows for a selection.
pub struct Shown {
    pub node: NodeId,
    /// The other selected nodes, of the same kind and with the same params.
    pub peers: Vec<NodeId>,
}

/// What the panel shows for `selection`, or the text it shows instead.
pub fn shown(net: &Network, types: &NodeTypes, selection: &BTreeSet<NodeId>) -> Result<Shown, String> {
    let nodes: Vec<&NodeDef> = selection.iter().filter_map(|id| net.node(*id).map(|n| &**n)).collect();
    let Some((first, rest)) = nodes.split_first() else {
        return Err("Select a node to edit its parameters.".into());
    };
    let alone = |why: &str| Err(format!("{} nodes selected. {why}", nodes.len()));
    if !rest.is_empty() {
        if rest.iter().any(|n| n.kind != first.kind) {
            return alone("Nodes of one kind can be edited together.");
        }
        if first.kind == penumbra_ops::chan::CONSTANT {
            return alone("The rows of a chan.constant are edited one node at a time.");
        }
        let Some(desc) = types.desc(&first.kind) else { return alone("Their kind is unknown.") };
        // Where a text or a file declares the params, only nodes that share it have the same ones.
        let source = |s: &&ParamSpec| {
            (desc.extra_params && (s.code || matches!(s.kind, ParamKind::File { .. })))
                || (penumbra_graph::declares(desc) && s.name == penumbra_graph::PARAMS)
        };
        for spec in desc.params.iter().filter(source) {
            if rest.iter().any(|n| n.param(desc, &spec.name) != first.param(desc, &spec.name)) {
                return alone(&format!("Their params differ, since their `{}` does.", spec.name));
            }
        }
    }
    Ok(Shown { node: first.id, peers: rest.iter().map(|n| n.id).collect() })
}

/// `path`, which is the node at `from` or lies inside it, at the same place of the node at `to`.
fn moved(path: &NodePath, from: &NodePath, to: &NodePath) -> Option<NodePath> {
    let inside = path.names().strip_prefix(from.names())?;
    NodePath::from_names(to.names().iter().chain(inside).cloned().collect()).ok()
}

/// The value of `name` that `node` stores or falls back to. `like` is the node whose file's
/// params the panel knows: the one shown, or one inside it.
fn stored(input: &Inputs<'_>, node: &NodeDef, like: NodeId, name: &str) -> Option<Value> {
    if let Some(v) = node.params.get(name) {
        return Some(v.clone());
    }
    if let Some(v) = input.types.desc(&node.kind).and_then(|d| node.value(d, name)) {
        return Some(v);
    }
    let declared =
        if like == input.node { input.instance } else { input.inner.get(&like).map(Vec::as_slice) };
    declared?.iter().find(|s| s.name == name).map(|s| s.default.clone())
}

/// `new` for a node that holds `theirs`: of a vector or a colour only the components that differ
/// from `was`, so setting x leaves everybody's y alone.
fn merged(new: &Value, was: Option<&Value>, theirs: Option<&Value>) -> Value {
    let (Some(n), Some(w), Some(t)) =
        (new.components(), was.and_then(Value::components), theirs.and_then(Value::components))
    else {
        return new.clone();
    };
    if n.len() < 2 || n.len() != w.len() || n.len() != t.len() {
        return new.clone();
    }
    let mixed: Vec<f64> =
        n.iter().zip(w).zip(t).map(|((new, was), theirs)| if new == was { *theirs } else { *new }).collect();
    vector(&mixed).unwrap_or_else(|| new.clone())
}

/// `ops`, made for the node shown (or one inside it), followed by the same for its peers.
pub fn spread(input: &Inputs<'_>, ops: Vec<Op>) -> Vec<Op> {
    let Some(shown) = input.net.path_of(input.node) else { return ops };
    let mut out = ops.clone();
    for peer in input.peers.iter().filter_map(|id| input.net.path_of(*id)) {
        let at = |p: &ParamPath| -> Option<(ParamPath, &NodeDef)> {
            let path = moved(p.node(), &shown, &peer)?;
            let node = input.net.node(input.net.resolve(&path)?)?;
            Some((ParamPath::new(path, p.param().clone()).ok()?, node))
        };
        out.extend(ops.iter().filter_map(|op| {
            Some(match op {
                Op::Set { param, value } => {
                    let (to, node) = at(param)?;
                    let like = input.net.node(input.net.resolve(param.node())?)?;
                    let name = param.param().as_str();
                    let was = stored(input, like, like.id, name);
                    let theirs = stored(input, node, like.id, name);
                    Op::Set { param: to, value: merged(value, was.as_ref(), theirs.as_ref()) }
                }
                Op::Reset { param } => Op::Reset { param: at(param)?.0 },
                Op::Bind { param, component, from, channel, cell, format, from_param } => {
                    let (to, node) = at(param)?;
                    let from = moved(from, &shown, &peer).unwrap_or_else(|| from.clone());
                    if input.net.resolve(&from) == Some(node.id) {
                        // A node cannot drive itself.
                        return None;
                    }
                    Op::Bind {
                        param: to,
                        component: *component,
                        from,
                        channel: channel.clone(),
                        cell: cell.clone(),
                        format: format.clone(),
                        from_param: from_param.clone(),
                    }
                }
                Op::Unbind { param, component } => Op::Unbind { param: at(param)?.0, component: *component },
                Op::Lock { path, locked } => Op::Lock { path: moved(path, &shown, &peer)?, locked: *locked },
                _ => return None,
            })
        }));
    }
    out
}

/// How the peers' values of `spec` compare with that of `node` (the one shown, or one inside it).
#[derive(Default)]
pub struct Compared {
    /// Some peer stores a value of its own rather than the default.
    pub any_set: bool,
    /// Every node with its value, when they are not all the same.
    pub differ: Option<String>,
}

pub fn compared(input: &Inputs<'_>, node: &NodeDef, spec: &ParamSpec) -> Compared {
    let mut out = Compared::default();
    if input.peers.is_empty() {
        return out;
    }
    let (Some(shown), Some(path)) = (input.net.path_of(input.node), input.net.path_of(node.id)) else {
        return out;
    };
    let text = |n: &NodeDef| {
        if n.binds.keys().any(|k| k.param.as_str() == spec.name) {
            return "bound".to_string();
        }
        let text = n.params.get(spec.name.as_str()).unwrap_or(&spec.default).to_string();
        if text.chars().count() > 60 { text.chars().take(60).collect::<String>() + "..." } else { text }
    };
    let name = |id: NodeId| input.net.node(id).map(|n| n.name.to_string()).unwrap_or_default();
    let mine = text(node);
    let mut lines = vec![format!("{}: {mine}", name(input.node))];
    let mut differ = false;
    for id in input.peers {
        let there = input.net.path_of(*id).and_then(|p| moved(&path, &shown, &p));
        let Some(n) = there.and_then(|p| input.net.resolve(&p)).and_then(|id| input.net.node(id)) else {
            continue;
        };
        out.any_set |= n.params.contains_key(spec.name.as_str());
        let theirs = text(n);
        differ |= theirs != mine;
        lines.push(format!("{}: {theirs}", name(*id)));
    }
    out.differ = differ.then(|| lines.join("\n"));
    out
}

/// The names of the nodes edited together, the shown one first.
pub fn names(input: &Inputs<'_>) -> String {
    let all = std::iter::once(&input.node).chain(input.peers);
    let names: Vec<&Name> = all.filter_map(|id| Some(&input.net.node(*id)?.name)).collect();
    names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vector_edit_keeps_the_components_not_touched() {
        let v = |x, y| Value::Vec2([x, y]);
        assert_eq!(merged(&v(3.0, 2.0), Some(&v(1.0, 2.0)), Some(&v(7.0, 8.0))), v(3.0, 8.0));
        // A number is taken as it is, also where the others differ.
        let f = Value::Float;
        assert_eq!(merged(&f(3.0), Some(&f(3.0)), Some(&f(7.0))), f(3.0));
        // Without knowing what the others hold, the whole value goes over.
        assert_eq!(merged(&v(3.0, 2.0), Some(&v(1.0, 2.0)), None), v(3.0, 2.0));
    }

    #[test]
    fn a_path_moves_with_what_lies_inside_it() {
        let p = |s: &str| NodePath::parse(s).unwrap();
        assert_eq!(moved(&p("/a"), &p("/a"), &p("/b")), Some(p("/b")));
        assert_eq!(moved(&p("/a/x/y"), &p("/a"), &p("/b")), Some(p("/b/x/y")));
        assert_eq!(moved(&p("/ab"), &p("/a"), &p("/b")), None);
    }
}
