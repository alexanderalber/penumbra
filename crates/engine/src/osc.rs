//! OSC in the engine: the hub's listeners follow the network's `chan.osc_in` nodes (the cook thread
//! calls [`penumbra_ops::osc::wants`] when the network changes), and the **osc thread** turns what
//! arrives into edits:
//!
//! - **Params by address** (on ports whose `chan.osc_in` has `params` on, and from a
//!   `chan.http_in` whose `params` is `all`, or `controls` for the show screen's controls only):
//!   `/scene/speed 0.5` sets `/scene.speed` (an exposed param of a component, or any node's
//!   param by its path; `/n/translate/0 0.5` sets one component; `/n/translate 1 2 3` the
//!   whole vector). Patterns in the address (`/lights/*/dim 0`) match nodes and params with a
//!   step budget. What arrives within one frame becomes one edit. The values are live
//!   control, as in TouchDesigner: they do not enter the history, and undo or redo of other
//!   edits keeps them ([`penumbra_graph::History::live`]). OSC edits pass the gate as the
//!   user's (refused while Claude holds the claim) and are refused on locked nodes and bound
//!   params.
//! - **Learn** (`osc.learn`): the next address with a number binds the param to that address's
//!   channel on the `chan.osc_in` that takes it (or the `chan.http_in`, for a message that came
//!   over HTTP or a WebSocket: the HTTP hub hands its messages to the OSC hub; or the
//!   `chan.midi_in` that reads the device, for a MIDI control moved); one undo step.
//!   A key pressed meanwhile that a `chan.keyboard_in` lists counts too: the param is bound to
//!   that key's gate. So does the 3D mouse while a `chan.spacemouse_in` exists: a button pressed, or an axis pushed past half
//!   way, binds the param to that channel.
//!
//! Commands: `osc.status`, `osc.config`, `osc.learn`, `osc.send`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use penumbra_core::{Name, NodeId, NodePath, ParamKind, ParamPath, ParamSpec, Value, lock};
use penumbra_graph::{Network, NodeDef, NodeTypes, Op};
use penumbra_ops::http::HTTP_IN;
use penumbra_ops::keyboard::{DEFAULT_KEYS, KEYBOARD_IN, Key, Keyboard, parse_keys};
use penumbra_ops::midi::MIDI_IN;
use penumbra_ops::osc::{Filter, OSC_IN, channels_of};
use penumbra_ops::spacemouse::{SPACEMOUSE_IN, heard as spacemouse_heard};
use penumbra_osc::codec::{self, Arg, Message};
use penumbra_osc::hub::{self, Config, Heard, Hub, Incoming, Via};
use penumbra_osc::{Budget, Pattern};
use penumbra_project::{Actor, Session};
use penumbra_spacenav::{BUTTONS, SpaceNav};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::command::{CommandError, Registry, args};
use crate::commands::{engine_commands, no_args};
use crate::engine::Engine;

/// At most one edit per this (about a frame), so a burst becomes one edit.
pub const APPLY_PERIOD: Duration = Duration::from_millis(16);
/// Steps one pattern address may take through the network.
pub const PATTERN_STEPS: u64 = 200_000;
/// Params one message may set.
pub const MAX_TARGETS: usize = 64;
/// Nodes a pattern may visit.
pub const MAX_VISITS: usize = 20_000;
/// Default and longest wait of `osc.learn`.
pub const LEARN_TIMEOUT: Duration = Duration::from_secs(30);

/// What OSC did to params, for `osc.status` and the Helpers window.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ParamStats {
    /// Param values set.
    pub applied: u64,
    /// Messages refused (gate, lock, binding, a value that does not fit).
    pub refused: u64,
    /// Messages whose address names no param (probably meant for the channels).
    pub unmatched: u64,
    pub last_applied: Option<String>,
    pub last_refused: Option<String>,
}

/// An armed learn.
#[derive(Clone, Debug, Serialize)]
pub struct Learning {
    pub param: String,
    #[serde(skip)]
    target: (ParamPath, Option<u8>),
    #[serde(skip)]
    until: Instant,
    /// Seconds left.
    pub remaining: f64,
}

/// How the last learn ended.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Learned {
    pub param: String,
    pub address: Option<String>,
    pub from: Option<String>,
    pub channels: Vec<String>,
    pub error: Option<String>,
}

/// Shared between the osc thread, the commands and the UI.
pub struct OscShared {
    hub: Hub,
    /// Learn also listens to the keys and the 3D mouse.
    keyboard: Keyboard,
    spacenav: SpaceNav,
    /// The 3D mouse's presses when learn was armed.
    spacenav_counts: Mutex<[u64; BUTTONS]>,
    stop: AtomicBool,
    stats: Mutex<ParamStats>,
    learning: Mutex<Option<Learning>>,
    learned: Mutex<Option<Learned>>,
}

impl OscShared {
    pub fn new(hub: Hub, keyboard: Keyboard, spacenav: SpaceNav) -> Self {
        Self {
            hub,
            keyboard,
            spacenav_counts: Mutex::new(spacenav.press_counts()),
            spacenav,
            stop: AtomicBool::new(false),
            stats: Mutex::new(ParamStats::default()),
            learning: Mutex::new(None),
            learned: Mutex::new(None),
        }
    }

    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    pub fn stats(&self) -> ParamStats {
        lock(&self.stats).clone()
    }

    pub fn learning(&self) -> Option<Learning> {
        let now = Instant::now();
        lock(&self.learning).clone().map(|mut l| {
            l.remaining = l.until.saturating_duration_since(now).as_secs_f64();
            l
        })
    }

    pub fn learned(&self) -> Option<Learned> {
        lock(&self.learned).clone()
    }

    /// Arms learn for `param` (`/n.scale`, `/n.translate.0`, or a vector as a whole).
    pub fn learn(&self, session: &Session, param: &str, timeout: Duration) -> Result<(), String> {
        let (path, component) = crate::commands::param_part(param).map_err(|e| e.0)?;
        let net = session.doc().snapshot();
        let types = session.types();
        let target = net.resolve_alias(types, &path).map_err(|e| e.0)?;
        let (_, spec) = param_spec(&net, types, &target)?;
        if spec.bind_components() == 0 {
            return Err(format!("`{}` is {}; channels drive numbers only", spec.name, spec.kind_label()));
        }
        if component.is_some() {
            spec.check_bindable(component).map_err(|e| e.0)?;
        }
        // The outcome of an earlier learn is not this one's: whoever waits for this learn must
        // not take it for an answer, and a second timeout for the same param reads the same.
        *lock(&self.learned) = None;
        *lock(&self.learning) = Some(Learning {
            param: param.to_string(),
            target: (path, component),
            until: Instant::now() + timeout.min(Duration::from_secs(600)),
            remaining: 0.0,
        });
        self.hub.learn(true);
        self.keyboard.learn(true);
        *lock(&self.spacenav_counts) = self.spacenav.press_counts();
        Ok(())
    }

    pub fn cancel_learn(&self) -> bool {
        self.hub.learn(false);
        self.keyboard.learn(false);
        lock(&self.learning).take().is_some()
    }

    /// Stops the osc thread.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.hub.notify();
    }

    /// Lets the next osc thread run (another project opened).
    pub(crate) fn resume(&self) {
        self.stop.store(false, Ordering::Release);
    }
}

/// The osc thread's loop: waits for messages, applies them at most once per [`APPLY_PERIOD`].
pub fn run(session: &Session, shared: &OscShared) {
    while !shared.stop.load(Ordering::Acquire) {
        shared.hub.wait_params(Duration::from_millis(50));
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let started = Instant::now();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            learn_step(session, shared, started);
            let incoming = shared.hub.take_params();
            if !incoming.is_empty() {
                apply(session, shared, &incoming, started);
            }
        }));
        if outcome.is_err() {
            log::error!("OSC: applying messages panicked; continuing");
        }
        let spent = started.elapsed();
        if spent < APPLY_PERIOD {
            std::thread::sleep(APPLY_PERIOD.saturating_sub(spent));
        }
    }
}

/// One param a message sets.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Target {
    pub node: NodeId,
    pub param: ParamPath,
    pub component: Option<u8>,
}

fn param_spec<'a>(
    net: &'a Network,
    types: &'a NodeTypes,
    param: &ParamPath,
) -> Result<(&'a Arc<NodeDef>, std::borrow::Cow<'a, ParamSpec>), String> {
    let id = net.resolve(param.node()).ok_or_else(|| format!("no node at {}", param.node()))?;
    let node = net.node(id).ok_or_else(|| format!("no node at {}", param.node()))?;
    let desc = types.desc(&node.kind).ok_or_else(|| format!("unknown node kind `{}`", node.kind))?;
    // A component's own params count; a shader's are known to its cook only.
    let spec = node.spec(desc, param.param().as_str()).ok_or_else(|| {
        format!("`{}` has no param `{}` (or it is declared by its file)", node.kind, param.param())
    })?;
    Ok((node, spec))
}

/// The params `address` names: `/a/b/c` is param `c` of node `/a/b` (or the alias `c` of
/// component `/a/b`), else component `c` (0 to 3) of param `b` of `/a`. Patterns walk the tree
/// within the budget.
pub fn targets(net: &Network, types: &NodeTypes, address: &str, budget: &mut Budget) -> Vec<Target> {
    let mut out: BTreeSet<Target> = BTreeSet::new();
    let Ok(pattern) = Pattern::compile(address) else { return Vec::new() };
    let depth = pattern.depth();
    // Param as the last part.
    if depth >= 2 {
        for (node, name) in params_at(net, types, &pattern, depth - 1, budget) {
            if let Some(t) = target(net, types, node, &name, None) {
                out.insert(t);
            }
            if out.len() >= MAX_TARGETS {
                break;
            }
        }
    }
    // A component as the last part.
    if depth >= 3 && out.len() < MAX_TARGETS {
        let component = pattern.literal_part(depth - 1).and_then(|c| c.parse::<u8>().ok()).filter(|c| *c < 4);
        if let Some(c) = component {
            for (node, name) in params_at(net, types, &pattern, depth - 2, budget) {
                if let Some(t) = target(net, types, node, &name, Some(c)) {
                    out.insert(t);
                }
                if out.len() >= MAX_TARGETS {
                    break;
                }
            }
        }
    }
    out.into_iter().take(MAX_TARGETS).collect()
}

/// `(node, param name)` for nodes `levels` deep whose path matches the pattern's first parts
/// and params (and exposed aliases) matching part `levels`.
fn params_at(
    net: &Network,
    types: &NodeTypes,
    pattern: &Pattern,
    levels: usize,
    budget: &mut Budget,
) -> Vec<(NodeId, String)> {
    let mut frontier: Vec<Option<NodeId>> = vec![None];
    let mut visits = 0usize;
    for level in 0..levels {
        let mut next = Vec::new();
        for parent in &frontier {
            // A literal part needs no walk over every sibling.
            if let Some(name) = pattern.literal_part(level) {
                let Ok(name) = Name::new(&name) else { return Vec::new() };
                let path = match parent.and_then(|p| net.path_of(p)) {
                    Some(p) => p.child(name),
                    None => NodePath::root().child(name),
                };
                if let Some(id) = path.ok().and_then(|p| net.resolve(&p)) {
                    next.push(Some(id));
                }
                continue;
            }
            for child in net.children(*parent) {
                visits += 1;
                if visits > MAX_VISITS || budget.exhausted() {
                    return Vec::new();
                }
                if pattern.matches_part(level, child.name.as_str(), budget) {
                    next.push(Some(child.id));
                }
            }
        }
        frontier = next;
        if frontier.is_empty() {
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    for id in frontier.into_iter().flatten() {
        let Some(node) = net.node(id) else { continue };
        let Some(desc) = types.desc(&node.kind) else { continue };
        let mut names: Vec<String> = desc.params.iter().map(|p| p.name.as_str().to_string()).collect();
        if let Some(own) = node.declared(desc) {
            names.extend(own.lines.iter().map(|d| d.name().to_string()));
        }
        for name in names {
            if pattern.matches_part(levels, &name, budget) {
                out.push((id, name));
            }
        }
    }
    out
}

fn target(
    net: &Network,
    types: &NodeTypes,
    node: NodeId,
    name: &str,
    component: Option<u8>,
) -> Option<Target> {
    let path = net.path_of(node)?.param(Name::new(name).ok()?).ok()?;
    let resolved = net.resolve_alias(types, &path).ok()?;
    let id = net.resolve(resolved.node())?;
    Some(Target { node: id, param: resolved, component })
}

/// The value `args` give `spec` (whose stored value is `current`).
pub fn value_for(
    spec: &ParamSpec,
    current: &Value,
    component: Option<u8>,
    args: &[Arg],
) -> Result<Value, String> {
    let numbers: Vec<f64> = args.iter().filter_map(Arg::as_f64).collect();
    let text = args.iter().find_map(Arg::as_str);
    let first = || numbers.first().copied().ok_or_else(|| format!("`{}` needs a number", spec.name));
    let e = |e: penumbra_core::Error| e.0;
    if spec.code {
        return Err(format!("`{}` is code; OSC does not set it", spec.name));
    }
    match &spec.kind {
        ParamKind::Bool | ParamKind::Int | ParamKind::Float => {
            spec.bind_value(current, None, first()?).map_err(e)
        }
        ParamKind::Vec(_) | ParamKind::Color => match component {
            Some(c) => spec.bind_value(current, Some(c), first()?).map_err(e),
            None => {
                if numbers.is_empty() {
                    return Err(format!("`{}` needs numbers", spec.name));
                }
                let mut v = current.clone();
                for (c, x) in numbers.iter().take(usize::from(spec.bind_components())).enumerate() {
                    let c = u8::try_from(c).unwrap_or(0);
                    v = spec.bind_value(&v, Some(c), *x).map_err(e)?;
                }
                Ok(v)
            }
        },
        ParamKind::Choice(choices) => match (text, numbers.first()) {
            // Checked here: one word that is no choice would refuse every value of this frame.
            (Some(t), _) => spec.check(&Value::Text(t.to_string())).map_err(e),
            (None, Some(i)) if i.is_finite() && *i >= 0.0 => {
                // `as` saturates; an index past the end is refused below.
                let i = i.round() as usize;
                choices
                    .get(i)
                    .map(|c| Value::Text(c.clone()))
                    .ok_or_else(|| format!("`{}` has {} choices", spec.name, choices.len()))
            }
            _ => Err(format!("`{}` needs a word or an index", spec.name)),
        },
        ParamKind::Text => {
            let t = text.ok_or_else(|| format!("`{}` needs a string", spec.name))?;
            spec.check(&Value::Text(t.to_string())).map_err(e)
        }
        // A name or hex colours as a string, or a place in the list as a number.
        ParamKind::Palette => match (text, numbers.first()) {
            (Some(t), _) => spec.check(&Value::Text(t.to_string())).map_err(e),
            (None, Some(x)) => spec.bind_value(current, None, *x).map_err(e),
            _ => Err(format!("`{}` needs a palette name or a number", spec.name)),
        },
        _ => Err(format!("`{}` is {}; OSC does not set it", spec.name, spec.kind_label())),
    }
}

/// Whether `param` is the `value` of a `chan.slider` or toggle `chan.button` on the show screen:
/// the one param a listener whose `params` is `controls` may set.
fn is_control_value(types: &NodeTypes, node: &NodeDef, param: &ParamPath) -> bool {
    use penumbra_ops::chan::controls::{BUTTON, TOGGLE};
    let toggle =
        || types.desc(BUTTON).and_then(|d| node.param(d, "mode")).and_then(Value::as_str) == Some(TOGGLE);
    param.param().as_str() == "value"
        && crate::buttons::on_show_screen(types, node)
        && (node.kind != BUTTON || toggle())
}

fn refuse(stats: &mut ParamStats, why: String) {
    stats.refused += 1;
    stats.last_refused = Some(why);
}

/// Turns one frame's messages into one edit.
fn apply(session: &Session, shared: &OscShared, incoming: &[Incoming], now: Instant) {
    let net = session.doc().snapshot();
    let types = session.types();
    let mut ops: Vec<Op> = Vec::new();
    let mut set: Vec<String> = Vec::new();
    let mut stats = lock(&shared.stats).clone();
    // Values built so far per param, so two messages for two components of one vector add up.
    let mut pending: std::collections::BTreeMap<ParamPath, Value> = std::collections::BTreeMap::new();
    for m in incoming {
        let mut budget = Budget(PATTERN_STEPS);
        let found = targets(&net, types, &m.address, &mut budget);
        if found.is_empty() {
            stats.unmatched += 1;
            continue;
        }
        for t in found {
            let Some(node) = net.node(t.node) else { continue };
            let label = match t.component {
                Some(c) => format!("{}.{c}", t.param),
                None => t.param.to_string(),
            };
            if m.controls_only && !is_control_value(types, node, &t.param) {
                refuse(
                    &mut stats,
                    format!(
                        "{label} from {}: this listener sets only the value of a control flagged `show`                          (its `params` is `controls`)",
                        m.address
                    ),
                );
                continue;
            }
            if node.locked {
                refuse(&mut stats, format!("{} from {}: the node is locked", label, m.address));
                continue;
            }
            let name = t.param.param().clone();
            let bound = node.binds.keys().any(|p| {
                p.param == name
                    && (t.component.is_none() || p.component.is_none() || p.component == t.component)
            });
            if bound {
                refuse(&mut stats, format!("{label} from {}: bound to a channel", m.address));
                continue;
            }
            let Ok((_, spec)) = param_spec(&net, types, &t.param) else {
                stats.unmatched += 1;
                continue;
            };
            let Some(desc) = types.desc(&node.kind) else { continue };
            let current = pending
                .get(&t.param)
                .cloned()
                .or_else(|| node.param(desc, name.as_str()).cloned())
                .unwrap_or_else(|| spec.default.clone());
            match value_for(&spec, &current, t.component, &m.args) {
                Ok(v) => {
                    pending.insert(t.param.clone(), v);
                    set.push(label);
                }
                Err(e) => refuse(&mut stats, format!("{label} from {}: {e}", m.address)),
            }
        }
    }
    for (param, value) in pending {
        ops.push(Op::Set { param, value });
    }
    if !ops.is_empty() {
        match session.edit_remote(&ops, now) {
            Ok(_) => {
                stats.applied += ops.len() as u64;
                stats.last_applied = Some(set.join(", "));
            }
            Err(e) => refuse(&mut stats, e.0),
        }
    }
    *lock(&shared.stats) = stats;
}

/// Ends a learn that heard something or ran out of time.
fn learn_step(session: &Session, shared: &OscShared, now: Instant) {
    let Some(learning) = lock(&shared.learning).clone() else {
        // Something heard after a cancel is dropped.
        shared.hub.take_heard();
        shared.keyboard.take_heard();
        return;
    };
    let heard = shared.hub.take_heard();
    let finish = |l: Learned| {
        // The outcome first: a learn that is over without one was cancelled.
        *lock(&shared.learned) = Some(l);
        *lock(&shared.learning) = None;
        shared.hub.learn(false);
        shared.keyboard.learn(false);
    };
    if heard.is_none()
        && let Some(key) = shared.keyboard.take_heard()
    {
        let address = format!("key {}", key.name());
        match bind_learned_key(session, &learning, key) {
            Ok((from, channel)) => finish(Learned {
                param: learning.param.clone(),
                address: Some(address),
                from: Some(from),
                channels: vec![channel],
                error: None,
            }),
            // A key no node lists: keep listening, it may have been meant for something else.
            Err(None) => {}
            Err(Some(e)) => finish(Learned {
                param: learning.param.clone(),
                address: Some(address),
                from: None,
                channels: Vec::new(),
                error: Some(e),
            }),
        }
        return;
    }
    if heard.is_none() {
        let counts = *lock(&shared.spacenav_counts);
        if let Some(channel) = spacemouse_heard(&shared.spacenav, counts) {
            let address = format!("3D mouse {channel}");
            match bind_learned_spacemouse(session, &learning, channel) {
                Ok(from) => {
                    finish(Learned {
                        param: learning.param.clone(),
                        address: Some(address),
                        from: Some(from),
                        channels: vec![channel.to_string()],
                        error: None,
                    });
                    return;
                }
                // No node reads the 3D mouse: not meant for this learn.
                Err(None) => {}
                Err(Some(e)) => {
                    finish(Learned {
                        param: learning.param.clone(),
                        address: Some(address),
                        from: None,
                        channels: Vec::new(),
                        error: Some(e),
                    });
                    return;
                }
            }
        }
    }
    let Some(heard) = heard else {
        if now >= learning.until {
            finish(Learned {
                param: learning.param.clone(),
                address: None,
                from: None,
                channels: Vec::new(),
                error: Some("nothing arrived in time".into()),
            });
        }
        return;
    };
    let result = match heard.via {
        Via::Midi => bind_learned_midi(session, &learning, &heard.address),
        Via::Osc | Via::Http => bind_learned(session, &learning, &heard),
    };
    let (from, channels, error) = match result {
        Ok((from, channels)) => (Some(from), channels, None),
        Err(e) => (None, Vec::new(), Some(e)),
    };
    finish(Learned { param: learning.param.clone(), address: Some(heard.address), from, channels, error });
}

/// Binds the learning param to what `heard` names: a channel of the first `chan.osc_in` (or
/// `chan.http_in`, for a message that came over HTTP) by path on that port that keeps the
/// address.
fn bind_learned(
    session: &Session,
    learning: &Learning,
    heard: &Heard,
) -> Result<(String, Vec<String>), String> {
    let (address, port, values) = (heard.address.as_str(), heard.port, heard.values);
    let kind = match heard.via {
        Via::Osc => OSC_IN,
        Via::Http => HTTP_IN,
        Via::Midi => MIDI_IN,
    };
    let net = session.doc().snapshot();
    let types = session.types();
    let desc = types.desc(kind).ok_or_else(|| format!("no {kind} node type"))?;
    let mut nodes: Vec<(NodePath, &Arc<NodeDef>)> = net
        .nodes()
        .filter(|n| n.kind == kind)
        .filter(|n| n.param(desc, "port").and_then(Value::as_i64) == Some(i64::from(port)))
        .filter(|n| {
            Filter::parse(n.param(desc, "addresses").and_then(Value::as_str).unwrap_or("*")).admits(address)
        })
        .filter_map(|n| Some((net.path_of(n.id)?, n)))
        .collect();
    nodes.sort_by(|a, b| a.0.cmp(&b.0));
    let Some((from, _)) = nodes.first() else {
        return Err(format!("no {kind} on port {port} keeps {address} (see its addresses)"));
    };
    let (param, component) = &learning.target;
    let target = net.resolve_alias(types, param).map_err(|e| e.0)?;
    let (_, spec) = param_spec(&net, types, &target)?;
    let channels = channels_of(address, values.max(1));
    let mut ops = Vec::new();
    let mut used = Vec::new();
    let comps = spec.bind_components();
    match (component, comps) {
        (Some(c), _) => {
            let ch = channels.first().ok_or("no channel")?;
            ops.push(bind(param, Some(*c), from, ch)?);
            used.push(ch.clone());
        }
        (None, 1) => {
            let ch = channels.first().ok_or("no channel")?;
            ops.push(bind(param, None, from, ch)?);
            used.push(ch.clone());
        }
        (None, n) => {
            for (c, ch) in channels.iter().take(usize::from(n)).enumerate() {
                ops.push(bind(param, Some(u8::try_from(c).unwrap_or(0)), from, ch)?);
                used.push(ch.clone());
            }
        }
    }
    session
        .edit(Actor::Osc, &ops, None, &format!("learn {} from {address}", learning.param), Instant::now())
        .map_err(|e| e.0)?;
    Ok((from.to_string(), used))
}

/// Binds the learning param to the control a MIDI `address` names (`/midi/<device>/cc/1/7`), on
/// the first `chan.midi_in` (by path) whose `device` takes that device: a note binds its gate.
fn bind_learned_midi(
    session: &Session,
    learning: &Learning,
    address: &str,
) -> Result<(String, Vec<String>), String> {
    let (key, control) =
        penumbra_midi::parse_address(address).ok_or_else(|| format!("{address} is no MIDI control"))?;
    let net = session.doc().snapshot();
    let types = session.types();
    let desc = types.desc(MIDI_IN).ok_or_else(|| format!("no {MIDI_IN} node type"))?;
    let mut nodes: Vec<NodePath> = net
        .nodes()
        .filter(|n| n.kind == MIDI_IN)
        .filter(|n| {
            // The address holds the device's key, so the pattern is compared as a key too.
            let pattern = n.param(desc, "device").and_then(Value::as_str).unwrap_or("").trim();
            pattern.is_empty() || key.contains(&penumbra_midi::device_key(pattern))
        })
        .filter_map(|n| net.path_of(n.id))
        .collect();
    nodes.sort();
    let from = nodes
        .first()
        .ok_or_else(|| format!("no {MIDI_IN} takes the device of {address} (see its device)"))?;
    let channel = control.channel();
    bind_one(session, &net, learning, from, &channel, &format!("MIDI {channel}"))?;
    Ok((from.to_string(), vec![channel]))
}

/// Binds the learning param to `key`'s gate on the first `chan.keyboard_in` (by path) that
/// lists it; `Err(None)` when none does.
fn bind_learned_key(
    session: &Session,
    learning: &Learning,
    key: Key,
) -> Result<(String, String), Option<String>> {
    let net = session.doc().snapshot();
    let types = session.types();
    let desc = types.desc(KEYBOARD_IN).ok_or(None)?;
    let mut nodes: Vec<NodePath> = net
        .nodes()
        .filter(|n| n.kind == KEYBOARD_IN)
        .filter(|n| {
            let text = n.param(desc, "keys").and_then(Value::as_str).unwrap_or(DEFAULT_KEYS);
            parse_keys(text).0.contains(&key)
        })
        .filter_map(|n| net.path_of(n.id))
        .collect();
    nodes.sort();
    let from = nodes.first().ok_or(None)?;
    let channel = key.channel();
    bind_one(session, &net, learning, from, &channel, &format!("key {}", key.name())).map_err(Some)?;
    Ok((from.to_string(), channel))
}

/// Binds the learning param to the 3D mouse's `channel` on the first `chan.spacemouse_in` (by
/// path); `Err(None)` when there is none.
fn bind_learned_spacemouse(
    session: &Session,
    learning: &Learning,
    channel: &str,
) -> Result<String, Option<String>> {
    let net = session.doc().snapshot();
    let mut nodes: Vec<NodePath> =
        net.nodes().filter(|n| n.kind == SPACEMOUSE_IN).filter_map(|n| net.path_of(n.id)).collect();
    nodes.sort();
    let from = nodes.first().ok_or(None)?;
    bind_one(session, &net, learning, from, channel, &format!("3D mouse {channel}")).map_err(Some)?;
    Ok(from.to_string())
}

/// Binds the learning param to one channel of `from`, as one undo step labelled by `what`.
fn bind_one(
    session: &Session,
    net: &Network,
    learning: &Learning,
    from: &NodePath,
    channel: &str,
    what: &str,
) -> Result<(), String> {
    let types = session.types();
    let (param, component) = &learning.target;
    let target = net.resolve_alias(types, param).map_err(|e| e.0)?;
    let (_, spec) = param_spec(net, types, &target)?;
    // One channel for one number: a vector as a whole takes it in its first component.
    let component = component.or(if spec.bind_components() > 1 { Some(0) } else { None });
    let op = bind(param, component, from, channel)?;
    session
        .edit(Actor::Osc, &[op], None, &format!("learn {} from {what}", learning.param), Instant::now())
        .map_err(|e| e.0)?;
    Ok(())
}

fn bind(param: &ParamPath, component: Option<u8>, from: &NodePath, channel: &str) -> Result<Op, String> {
    Ok(Op::Bind {
        param: param.clone(),
        component,
        from: from.clone(),
        channel: Some(Name::new(channel).map_err(|e| e.0)?),
        cell: None,
        format: None,
        from_param: None,
    })
}

// ---------------------------------------------------------------------------------------------
// Commands

type CmdResult<T> = std::result::Result<T, CommandError>;

pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let mut add = engine_commands(registry, engine);
    add(
        "osc.status",
        "OSC listeners (port, bound, packets, drops, sources), senders, recent messages, params set by address, learn",
        osc_status,
    );
    add(
        "osc.config",
        "OSC settings for this run: {enabled?, max_packet?, rate?, burst?, pattern_rate?, max_addresses?}",
        osc_config,
    );
    add(
        "osc.learn",
        "Bind a param to the next OSC address that arrives with a number (also over HTTP or a WebSocket to a chan.http_in; or a MIDI control a chan.midi_in reads; or key a chan.keyboard_in lists, or the 3D mouse's button or axis moved most while a chan.spacemouse_in exists); {param, timeout?, wait?} or {cancel: true}",
        osc_learn,
    );
    add(
        "osc.send",
        "Send one OSC message; {host?, port, address, args?: [numbers, strings, booleans]}",
        osc_send,
    );
}

fn osc_status(e: &Engine, p: &Json) -> CmdResult<Json> {
    no_args(p)?;
    let osc = e.osc();
    let mut status = osc.hub().status();
    // Senders are labelled with their node id; show the path.
    let net = e.session().doc().snapshot();
    for s in &mut status.senders {
        let path = s
            .label
            .rsplit_once('#')
            .and_then(|(_, id)| id.parse::<u64>().ok())
            .and_then(|id| net.path_of(NodeId(id)));
        if let Some(p) = path {
            s.label = p.to_string();
        }
    }
    Ok(json!({
        "enabled": status.enabled,
        "listeners": status.listeners,
        "senders": status.senders,
        "recent": status.recent,
        "queued": status.queued,
        "params": osc.stats(),
        "learning": osc.learning(),
        "learned": osc.learned(),
        "local_ip": hub::local_ip().map(|ip| ip.to_string()),
        "config": osc.hub().config(),
    }))
}

fn osc_config(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        enabled: Option<bool>,
        max_packet: Option<usize>,
        rate: Option<f64>,
        burst: Option<f64>,
        pattern_rate: Option<f64>,
        max_addresses: Option<usize>,
    }
    let a: A = args(p)?;
    let hub = e.osc().hub();
    let mut c: Config = hub.config();
    if let Some(v) = a.enabled {
        c.enabled = v;
    }
    if let Some(v) = a.max_packet {
        c.max_packet = v;
    }
    if let Some(v) = a.rate {
        c.rate = v;
    }
    if let Some(v) = a.burst {
        c.burst = v;
    }
    if let Some(v) = a.pattern_rate {
        c.pattern_rate = v;
    }
    if let Some(v) = a.max_addresses {
        c.max_addresses = v;
    }
    hub.set_config(c);
    Ok(serde_json::to_value(hub.config()).map_err(|e| e.to_string())?)
}

fn osc_learn(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        param: Option<String>,
        timeout: Option<f64>,
        /// Seconds to wait for the outcome.
        wait: Option<f64>,
        #[serde(default)]
        cancel: bool,
    }
    let a: A = args(p)?;
    let osc = e.osc();
    if a.cancel {
        return Ok(json!({"cancelled": osc.cancel_learn()}));
    }
    let param = a.param.ok_or("`param` is missing (or say {cancel: true})")?;
    let secs = |x: Option<f64>, d: f64| x.filter(|x| x.is_finite()).unwrap_or(d).clamp(0.0, 600.0);
    let timeout = Duration::from_secs_f64(secs(a.timeout, LEARN_TIMEOUT.as_secs_f64()).max(0.1));
    osc.learn(&e.session(), &param, timeout)?;
    let wait = Duration::from_secs_f64(secs(a.wait, 0.0));
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        // Over: it heard something, ran out of time or was cancelled.
        if osc.learning().is_none() {
            let Some(l) = osc.learned() else { return Ok(json!({"cancelled": true})) };
            if let Some(err) = l.error.clone() {
                return Err(err.into());
            }
            return Ok(json!({"learned": l}));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(json!({"learning": param, "timeout": timeout.as_secs_f64()}))
}

fn json_arg(v: &Json) -> CmdResult<Arg> {
    Ok(match v {
        Json::Bool(true) => Arg::True,
        Json::Bool(false) => Arg::False,
        Json::Null => Arg::Nil,
        Json::String(s) => Arg::Str(s.clone()),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i32::try_from(i).map(Arg::Int).unwrap_or(Arg::Long(i)),
            // `as`: OSC floats are 32 bits.
            None => Arg::Float(n.as_f64().unwrap_or(0.0) as f32),
        },
        _ => return Err("args are numbers, strings, booleans or null".into()),
    })
}

fn osc_send(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        #[serde(default = "localhost")]
        host: String,
        port: u16,
        address: String,
        #[serde(default)]
        args: Vec<Json>,
    }
    fn localhost() -> String {
        "127.0.0.1".into()
    }
    let a: A = args(p)?;
    if !a.address.starts_with('/') || a.address.contains(char::is_whitespace) {
        return Err("an address starts with / and has no spaces".into());
    }
    let target = hub::target(&a.host, a.port)?;
    let args = a.args.iter().map(json_arg).collect::<CmdResult<Vec<_>>>()?;
    let msg = Message::new(a.address, args);
    let packet = codec::message_packet(&msg);
    let sender = e.osc().hub().sender("osc.send", target).map_err(|e| e.to_string())?;
    sender.send(&packet, 1).map_err(|e| format!("sending to {target}: {e}"))?;
    Ok(json!({"sent": packet.len(), "to": target.to_string()}))
}
