//! `chan.press`: presses a `chan.button` as a click on its node body does, for Claude, scripts
//! and tests. A momentary button is held in the [`Buttons`] hub (live, no history); a toggle's
//! press flips its `value` as an edit. It also presses the two buttons of a `chan.tap_tempo`,
//! momentary ones in the same hub. A slider needs no command of its own: `node.set` sets its
//! `value`. `chan.pick` picks an entry of a `chan.dropdown` by its name or its place, as a pick
//! in its menu does; `node.set` on its `value` picks by name too.
//!
//! The controls flagged `show` also appear on the show screen ([`show_controls`]). While show
//! mode locks the project, their values may still change ([`set_in_show`]): from the show
//! screen, `chan.press` and `node.set` alike. Such a change makes no history entry and is not
//! written until show mode ends.

use std::collections::BTreeMap;
use std::sync::Arc;

use penumbra_core::{Error, Name, NodeId, NodePath, ParamPath, Value};
use penumbra_graph::{Network, NodeDef, NodeStatus, NodeTypes, Op};
use penumbra_ops::chan::controls::{
    BUTTON, ButtonId, Buttons, DROPDOWN, Holder, MOMENTARY, SHOW, SLIDER, TAP_BUTTONS, TAP_TEMPO, TOGGLE,
    dropdown_entries, dropdown_pick, slider_value,
};
use penumbra_ops::out::audio_file::AUDIO_FILE_OUT;
use penumbra_ops::out::video::VIDEO_OUT;
use penumbra_project::Session;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::command::{CommandError, Registry, args};
use crate::commands::{edit, engine_commands, outcome, require};
use crate::engine::Engine;

type CmdResult<T> = std::result::Result<T, CommandError>;

pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let mut add = engine_commands(registry, engine);
    add(
        "chan.press",
        "Press a chan.button or a button of a chan.tap_tempo as a click on its node does: {path, button?, \
         down?}. `button` is for chan.tap_tempo only: `tap` (default) or `downbeat` (the button `1`), both \
         momentary. Momentary: without `down` a tap \
         (1 for one frame), `down: true` holds it until `down: false`; no history entry. Toggle: a press \
         flips `value` (an edit), `down: false` does nothing",
        chan_press,
    );
    add(
        "chan.pick",
        "Pick an entry of a chan.dropdown as its menu does: {path, entry}, `entry` its name (case aside) or its \
         place counted from 0. An edit, as `node.set` on its `value`; in show mode a change without history for \
         a dropdown flagged `show`. The reply lists the entries",
        chan_pick,
    );
}

/// The entries of a `chan.dropdown` and the place of the one its `value` picks (`None`: it names
/// none). `bound` gives the value a binding gives it, where there is one.
pub fn dropdown_state(
    types: &NodeTypes,
    node: &NodeDef,
    bound: Option<&Value>,
) -> (Vec<String>, Option<usize>) {
    let text = |name: &str| param(types, node, name).and_then(Value::as_str).unwrap_or_default();
    let (entries, _) = dropdown_entries(text("entries"));
    let value = bound.and_then(Value::as_str).unwrap_or_else(|| text("value"));
    let place = dropdown_pick(&entries, value);
    (entries, place)
}

/// What `node.info` adds for a `chan.dropdown`: its entries, its `value` and the place of the
/// entry it picks (`null` when it names none).
pub fn dropdown_info(e: &Engine, node: &NodeDef) -> Option<Json> {
    if node.kind != DROPDOWN {
        return None;
    }
    let (entries, place) = dropdown_state(e.types(), node, None);
    let value = param(e.types(), node, "value").and_then(Value::as_str).unwrap_or_default();
    Some(json!({"entries": entries, "value": value, "place": place}))
}

fn chan_pick(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        path: NodePath,
        entry: Json,
    }
    let a: A = args(p)?;
    let net = e.session().doc().snapshot();
    let id = require(&net, &a.path)?;
    let Some(node) = net.node(id) else { return Err(format!("no node at {}", a.path).into()) };
    if node.kind != DROPDOWN {
        return Err(format!("{} is a {}, not a {DROPDOWN}", a.path, node.kind).into());
    }
    let (entries, _) = dropdown_state(e.types(), node, None);
    if entries.is_empty() {
        return Err(format!("{} has no entries: set its `entries`, one per line", a.path).into());
    }
    let listed = entries.join(", ");
    let place = match &a.entry {
        Json::String(name) => {
            dropdown_pick(&entries, name).filter(|_| !name.trim().is_empty()).ok_or_else(|| {
                format!("{} has no entry \"{}\"; its entries: {listed}", a.path, name.escape_debug())
            })?
        }
        Json::Number(n) => {
            n.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < entries.len()).ok_or_else(
                || {
                    format!(
                        "{} has entries 0 to {}, so {n} picks none; its entries: {listed}",
                        a.path,
                        entries.len() - 1
                    )
                },
            )?
        }
        _ => return Err("`entry` is the name of an entry or its place, counted from 0".into()),
    };
    if node.is_bound("value") {
        return Err(format!("{}.value is bound: unbind it to pick an entry by hand", a.path).into());
    }
    let name = entries.get(place).cloned().unwrap_or_default();
    let param = ParamPath::new(a.path.clone(), Name::new("value")?)?;
    let ops = [Op::Set { param, value: Value::Text(name.clone()) }];
    let mut reply = if set_in_show(&e.session(), &ops)? {
        json!({"history": SHOW_HISTORY})
    } else {
        outcome(&edit(e, &ops, "")?)
    };
    if let Some(o) = reply.as_object_mut() {
        o.insert("path".into(), json!(a.path.to_string()));
        o.insert("value".into(), json!(name));
        o.insert("place".into(), json!(place));
        o.insert("entries".into(), json!(entries));
    }
    Ok(reply)
}

/// The button's `mode`: momentary or toggle.
pub fn mode_of(e: &Engine, node: &NodeDef) -> &'static str {
    let toggle = e
        .types()
        .desc(BUTTON)
        .and_then(|d| node.param(d, "mode"))
        .and_then(Value::as_str)
        .is_some_and(|m| m == TOGGLE);
    if toggle { TOGGLE } else { MOMENTARY }
}

fn chan_press(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        path: NodePath,
        button: Option<String>,
        down: Option<bool>,
    }
    let a: A = args(p)?;
    let net = e.session().doc().snapshot();
    let id = require(&net, &a.path)?;
    let Some(node) = net.node(id) else { return Err(format!("no node at {}", a.path).into()) };
    let press = |button: ButtonId| {
        let hub: &Buttons = e.buttons();
        match a.down {
            None => hub.tap(button, Holder::Command),
            Some(down) => {
                hub.hold(button, Holder::Command, down);
            }
        }
        hub.view(button)
    };
    if node.kind == TAP_TEMPO {
        let name = a.button.as_deref().unwrap_or(TAP_BUTTONS[0]);
        let Some((place, _)) = (0u8..).zip(TAP_BUTTONS).find(|(_, b)| *b == name) else {
            let all = TAP_BUTTONS.join(", ");
            return Err(
                format!("{} has no button \"{}\"; its buttons: {all}", a.path, name.escape_debug()).into()
            );
        };
        let view = press(ButtonId { node: id, place });
        return Ok(
            json!({"path": a.path.to_string(), "button": name, "held": view.held, "presses": view.presses}),
        );
    }
    if node.kind != BUTTON {
        return Err(format!("{} is a {}, not a {BUTTON} or {TAP_TEMPO}", a.path, node.kind).into());
    }
    if a.button.is_some() {
        return Err(format!("{} has one button: leave `button` out", a.path).into());
    }
    let mode = mode_of(e, node);
    if mode == MOMENTARY {
        let view = press(id.into());
        return Ok(
            json!({"path": a.path.to_string(), "mode": mode, "held": view.held, "presses": view.presses}),
        );
    }
    let on =
        e.types().desc(BUTTON).and_then(|d| node.param(d, "value")).and_then(Value::as_bool).unwrap_or(false);
    if a.down == Some(false) {
        return Ok(json!({"path": a.path.to_string(), "mode": mode, "value": on, "history": "no_change"}));
    }
    if node.is_bound("value") {
        return Err(format!(
            "{}.value is bound to a channel: unbind it to switch the button by hand",
            a.path
        )
        .into());
    }
    let param = ParamPath::new(a.path.clone(), Name::new("value")?)?;
    let ops = [Op::Set { param, value: Value::Bool(!on) }];
    if set_in_show(&e.session(), &ops)? {
        return Ok(json!({"path": a.path.to_string(), "mode": mode, "value": !on, "history": SHOW_HISTORY}));
    }
    let out = edit(e, &ops, "")?;
    let mut reply = outcome(&out);
    if let Some(o) = reply.as_object_mut() {
        o.insert("path".into(), json!(a.path.to_string()));
        o.insert("mode".into(), json!(mode));
        o.insert("value".into(), json!(!on));
    }
    Ok(reply)
}

/// What `node.info` adds for a `chan.button`: its mode, and for a momentary one whether it is
/// held and how often it was pressed. For a `chan.tap_tempo` the same of each of its buttons.
pub fn info(e: &Engine, node: &NodeDef) -> Option<Json> {
    if node.kind == TAP_TEMPO {
        let each = (0u8..).zip(TAP_BUTTONS).map(|(place, name)| {
            (name.to_string(), json!(e.buttons().view(ButtonId { node: node.id, place })))
        });
        return Some(Json::Object(each.collect()));
    }
    if node.kind != BUTTON {
        return None;
    }
    let mode = mode_of(e, node);
    let view = e.buttons().view(node.id);
    Some(json!({"mode": mode, "held": view.held, "presses": view.presses}))
}

/// The `history` of a reply to a change [`set_in_show`] made: none, the change waits for the end
/// of show mode.
pub const SHOW_HISTORY: &str = "none_in_show_mode";

/// A control flagged `show`, as the show screen and `show.status` list it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShowControl {
    #[serde(skip)]
    pub id: NodeId,
    pub path: String,
    pub kind: String,
    /// The name on the show screen: `label`, else the node's name; inside a component the
    /// component's path comes first (`stage/fade`).
    pub label: String,
    /// `momentary` or `toggle` for a button, `None` for a slider or a dropdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<&'static str>,
    /// The channel's value now as the control knows it: 1 or 0 for a button (a momentary one
    /// while held), the slider's value kept between `min` and `max`, the place of a dropdown's
    /// entry (0 while its `value` names none).
    pub value: f64,
    /// A dropdown's entries, and the name of the one its `value` picks (`None`: it names none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// `value` follows a channel, so the control cannot set it.
    pub bound: bool,
}

/// The value of param `name` of `node`, its default when it is not set.
fn param<'a>(types: &'a NodeTypes, node: &'a NodeDef, name: &str) -> Option<&'a Value> {
    types.desc(&node.kind).and_then(|d| node.param(d, name))
}

/// Whether `node` is a `chan.button`, `chan.slider` or `chan.dropdown` flagged `show`.
pub fn on_show_screen(types: &NodeTypes, node: &NodeDef) -> bool {
    (node.kind == BUTTON || node.kind == SLIDER || node.kind == DROPDOWN)
        && param(types, node, SHOW).and_then(Value::as_bool).unwrap_or(false)
}

/// Whether any control in `net` is flagged `show`.
pub fn any_on_show_screen(net: &Network, types: &NodeTypes) -> bool {
    net.nodes().any(|n| on_show_screen(types, n))
}

/// Every control flagged `show`, in components too, in the order the show screen shows them:
/// by position, top to bottom, then left to right. A control inside a component sorts at the
/// component's place, then by its own place in it. `status` (the cook's, when there is one)
/// gives the values of bound params.
pub fn show_controls(
    net: &Network,
    types: &NodeTypes,
    hub: &Buttons,
    status: Option<&BTreeMap<NodeId, NodeStatus>>,
) -> Vec<ShowControl> {
    // Positions from the top level down to the node; an unplaced node sorts last on its level.
    let key = |node: &NodeDef| -> Vec<(f32, f32)> {
        let mut key = Vec::new();
        let mut at = Some(node);
        while let Some(n) = at {
            let [x, y] = n.pos.unwrap_or([f32::MAX, f32::MAX]);
            key.push((y, x));
            at = n.parent.and_then(|p| net.node(p)).map(|p| p.as_ref());
        }
        key.reverse();
        key
    };
    let mut found: Vec<(Vec<(f32, f32)>, ShowControl)> = net
        .nodes()
        .filter(|n| on_show_screen(types, n))
        .filter_map(|n| {
            let path = net.path_of(n.id)?;
            let cooked = status.and_then(|s| s.get(&n.id));
            let param = |name: &str| cooked.and_then(|s| s.bound.get(name)).or_else(|| param(types, n, name));
            let text = |name: &str| param(name).and_then(Value::as_str).unwrap_or_default().trim();
            let float = |name: &str, or: f64| param(name).and_then(Value::as_f64).unwrap_or(or);
            let own = if text("label").is_empty() { n.name.as_str() } else { text("label") };
            let label = match path.parent().filter(|p| !p.is_root()) {
                Some(parent) => format!("{}/{own}", parent.to_string().trim_start_matches('/')),
                None => own.to_string(),
            };
            let mut listed = None;
            let (mode, value) = if n.kind == DROPDOWN {
                let (entries, place) = dropdown_state(types, n, param("value"));
                let entry = place.and_then(|i| entries.get(i).cloned());
                listed = Some((entries, entry));
                (None, place.unwrap_or(0) as f64)
            } else if n.kind == BUTTON {
                let toggle = text("mode") == TOGGLE;
                let on = if toggle {
                    param("value").and_then(Value::as_bool).unwrap_or(false)
                } else {
                    hub.view(n.id).held
                };
                (Some(if toggle { TOGGLE } else { MOMENTARY }), if on { 1.0 } else { 0.0 })
            } else {
                (None, slider_value(float("value", 0.0), float("min", 0.0), float("max", 1.0)))
            };
            let bound = n.is_bound("value") && mode != Some(MOMENTARY);
            let (entries, entry) = match listed {
                Some((entries, entry)) => (Some(entries), entry),
                None => (None, None),
            };
            let control = ShowControl {
                id: n.id,
                path: path.to_string(),
                kind: n.kind.clone(),
                label,
                mode,
                value,
                entries,
                entry,
                bound,
            };
            Some((key(n), control))
        })
        .collect();
    found.sort_by(|(a, ca), (b, cb)| {
        let positions = a.iter().zip(b).find_map(|((ay, ax), (by, bx))| {
            let o = ay.total_cmp(by).then(ax.total_cmp(bx));
            o.is_ne().then_some(o)
        });
        positions.unwrap_or_else(|| a.len().cmp(&b.len())).then_with(|| ca.path.cmp(&cb.path))
    });
    found.into_iter().map(|(_, c)| c).collect()
}

/// The values that may change in show mode, by node path: the `value` of every toggle button,
/// slider and dropdown flagged `show` whose `value` follows no channel. A momentary button has no value
/// to keep (it is held, not set). Show mode keeps these across a crash ([`crate::show_values`]).
pub fn kept_values(net: &Network, types: &NodeTypes) -> BTreeMap<String, Value> {
    net.nodes()
        .filter(|n| on_show_screen(types, n) && !n.is_bound("value"))
        .filter(|n| {
            n.kind == SLIDER
                || n.kind == DROPDOWN
                || param(types, n, "mode").and_then(Value::as_str) == Some(TOGGLE)
        })
        .filter_map(|n| Some((net.path_of(n.id)?.to_string(), param(types, n, "value")?.clone())))
        .collect()
}

/// The recorders whose `record` no channel drives, by path: show mode lets them start and stop.
pub fn show_recorders(net: &Network) -> Vec<(NodePath, NodeId)> {
    let mut found: Vec<_> =
        net.nodes().filter(|n| free_recorder(n)).filter_map(|n| Some((net.path_of(n.id)?, n.id))).collect();
    found.sort();
    found
}

fn free_recorder(node: &NodeDef) -> bool {
    (node.kind == VIDEO_OUT || node.kind == AUDIO_FILE_OUT)
        && !node.binds.keys().any(|k| k.param.as_str() == "record")
}

/// While show mode locks `session`, sets the values `ops` set if each sets the `value` of a
/// toggle button, slider or dropdown flagged `show`, or the `record` of a recorder
/// ([`show_recorders`]): live, without a history entry, written to the file
/// after show mode ends. Returns `Ok(false)` and does nothing when the project is not locked
/// or `ops` change anything else; the caller then edits as usual (and the locked project
/// refuses it).
pub fn set_in_show(session: &Session, ops: &[Op]) -> Result<bool, Error> {
    if !session.locked() || ops.is_empty() {
        return Ok(false);
    }
    let net = session.doc().snapshot();
    let types = session.types();
    let allowed = ops.iter().all(|op| {
        let Op::Set { param: p, .. } = op else { return false };
        let Some(node) = net.resolve(p.node()).and_then(|id| net.node(id)) else { return false };
        match p.param().as_str() {
            "record" => return free_recorder(node),
            "value" => {}
            _ => return false,
        }
        let momentary =
            node.kind == BUTTON && param(types, node, "mode").and_then(Value::as_str) != Some(TOGGLE);
        on_show_screen(types, node) && !momentary
    });
    if !allowed {
        return Ok(false);
    }
    session.edit_locked(ops)?;
    Ok(true)
}
