//! The controls drawn on the body of a `chan.button`, `chan.slider`, `chan.dropdown` or
//! `chan.tap_tempo` in the editor: what they show, where they sit, how a pointer position becomes a value and what a
//! press does ([`interact`], and [`menu`] for a dropdown's entries). The node editor ([`crate::editor`]) and the show screen both draw and press
//! them through this module; they only place them.
//!
//! The body has two parts: a line with the channel's value on top, the control below it. The
//! top line stays free, so a click on the node's centre (where `ui.click {id: node./b}` lands)
//! still selects the node instead of pressing the button.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Painter, PointerButton, Rect, Response, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use penumbra_core::{Chans, GroupId, NodeId, ParamPath, Value};
use penumbra_graph::{DataKind, NodeDef, NodeStatus, NodeTypes, Op};
use penumbra_ops::chan::controls::{
    BUTTON, ButtonId, DROPDOWN, SLIDER, TAP_BUTTONS, TAP_TEMPO, TOGGLE, dropdown_entries, dropdown_pick,
    slider_value,
};

use crate::{Action, automation, theme};

/// Body height of a node with a control, in graph units: the value line and the control.
pub const BODY: f32 = 46.0;
/// Room left of and above the control inside the body, in graph units.
const PAD: f32 = 8.0;
/// Height of the value line above the control, in graph units.
const LINE: f32 = 18.0;
/// Steps a slider's range is divided into: a drag lands on one of them.
const STEPS: f64 = 1000.0;

/// The faces of a `chan.tap_tempo`'s buttons, in the order of [`TAP_BUTTONS`].
const TAP_FACES: [&str; 2] = ["tap", "1"];
/// The part of the width its first button takes: that one is hit on every beat.
const TAP_SHARE: f32 = 0.64;

/// Whether nodes of `kind` carry a control on their body.
pub fn has_control(kind: &str) -> bool {
    kind == BUTTON || kind == SLIDER || kind == DROPDOWN || kind == TAP_TEMPO
}

/// A control as it stands now.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Button {
        toggle: bool,
        /// Down (momentary) or on (toggle).
        on: bool,
        label: String,
        /// `value` follows a channel, so a click cannot switch it.
        bound: bool,
    },
    Slider {
        value: f64,
        min: f64,
        max: f64,
        bound: bool,
    },
    Dropdown {
        entries: Vec<String>,
        /// The place of the entry `value` names; `None` while it names none.
        place: Option<usize>,
        /// `value` as it stands, for the face while it names no entry.
        value: String,
        bound: bool,
    },
    /// The two buttons of a `chan.tap_tempo`.
    Tempo {
        /// The tempo in use.
        bpm: f64,
        /// The button under the pointer, and the one it holds ([`ButtonId::place`]).
        over: Option<u8>,
        down: Option<u8>,
    },
}

impl Control {
    /// Whether a click or drag on it would be an edit (a toggle, a slider).
    pub fn edits(&self) -> bool {
        !matches!(self, Control::Button { toggle: false, .. } | Control::Tempo { .. })
    }

    pub fn bound(&self) -> bool {
        match self {
            Control::Button { bound, .. }
            | Control::Slider { bound, .. }
            | Control::Dropdown { bound, .. } => *bound,
            // A press counts beside what is bound.
            Control::Tempo { .. } => false,
        }
    }
}

/// The channel a control of `kind` shows, as of the node's last cook: a tempo's `bpm`, else the
/// first.
pub fn live_value(kind: &str, chans: &Chans) -> Option<f64> {
    if kind == TAP_TEMPO {
        return chans.value(Some("bpm"));
    }
    chans.channels().first().map(|c| c.value())
}

/// The buttons of a control that has several, by name, in its rect `r`.
pub fn parts(control: &Control, r: Rect) -> Vec<(&'static str, Rect)> {
    if matches!(control, Control::Tempo { .. }) {
        TAP_BUTTONS.into_iter().zip(tap_rects(r)).collect()
    } else {
        Vec::new()
    }
}

/// The two buttons of a `chan.tap_tempo` in the control's rect `r`. They touch, so no press falls
/// between them.
fn tap_rects(r: Rect) -> [Rect; 2] {
    let (tap, one) = r.split_left_right_at_fraction(TAP_SHARE);
    [tap, one]
}

/// The control of `node`, if its kind has one. `status` gives the values of bound params,
/// `live` the value of its channel at the last cook ([`live_value`]).
pub fn of(
    node: &NodeDef,
    types: &NodeTypes,
    status: Option<&NodeStatus>,
    live: Option<f64>,
) -> Option<Control> {
    let desc = types.desc(&node.kind)?;
    let param = |name: &str| -> Option<&Value> {
        status.and_then(|s| s.bound.get(name)).or_else(|| node.param(desc, name))
    };
    let float = |name: &str, fallback: f64| param(name).and_then(Value::as_f64).unwrap_or(fallback);
    let bound = node.is_bound("value");
    match node.kind.as_str() {
        BUTTON => {
            let toggle = param("mode").and_then(Value::as_str) == Some(TOGGLE);
            let on = if toggle {
                param("value").and_then(Value::as_bool).unwrap_or(false)
            } else {
                live.is_some_and(|v| v > 0.5)
            };
            let label = param("label").and_then(Value::as_str).unwrap_or_default().trim().to_string();
            Some(Control::Button { toggle, on, label, bound: toggle && bound })
        }
        SLIDER => {
            let (min, max) = (float("min", 0.0), float("max", 1.0));
            let value = slider_value(float("value", 0.0), min, max);
            Some(Control::Slider { value, min, max, bound })
        }
        DROPDOWN => {
            let text = |name: &str| param(name).and_then(Value::as_str).unwrap_or_default();
            let (entries, _) = dropdown_entries(text("entries"));
            let value = text("value").trim().to_string();
            let place = dropdown_pick(&entries, &value);
            Some(Control::Dropdown { entries, place, value, bound })
        }
        TAP_TEMPO => {
            Some(Control::Tempo { bpm: live.unwrap_or_else(|| float("bpm", 0.0)), over: None, down: None })
        }
        _ => None,
    }
}

/// Where the control sits in a node's `body` (screen points) at `zoom`: below the value line,
/// clear of the output port on the right (`port_pick`: its pick radius in points).
pub fn rect(body: Rect, zoom: f32, port_pick: f32) -> Rect {
    let right = (port_pick + 3.0).max(PAD * zoom);
    let min = pos2(body.min.x + PAD * zoom, body.min.y + LINE * zoom);
    let max = pos2((body.max.x - right).max(min.x + 1.0), (body.max.y - 5.0 * zoom).max(min.y + 1.0));
    Rect::from_min_max(min, max)
}

/// How much of the pointer's way a fine drag (Shift held) moves a slider: a tenth, as the
/// fine drags of the mapping and shape handles.
pub const FINE: f64 = 0.1;

/// The slider's value for a pointer at `x` over `rect`: the range in [`STEPS`] steps.
#[cfg(test)]
fn slider_at(rect: Rect, x: f32, min: f64, max: f64) -> f64 {
    slider_round(share_at(rect, x), min, max)
}

/// The share of `rect`'s width left of `x`, 0 to 1.
fn share_at(rect: Rect, x: f32) -> f64 {
    f64::from(((x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0))
}

/// Where `value` sits between `min` and `max`, 0 to 1.
fn share_of(value: f64, min: f64, max: f64) -> f64 {
    let span = max - min;
    let t = if span.abs() > 0.0 { (value - min) / span } else { 0.0 };
    if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 }
}

/// The value at share `t` of the range, on one of [`STEPS`] steps.
fn slider_round(t: f64, min: f64, max: f64) -> f64 {
    let v = min + (max - min) * (t * STEPS).round() / STEPS;
    // Two decimals more than a step needs, so 0.437 does not come out as 0.43700000000000006.
    let step = ((max - min).abs() / STEPS).max(1e-12);
    let decimals = (-step.log10()).ceil().clamp(0.0, 12.0) + 2.0;
    let scale = 10f64.powf(decimals);
    let rounded = (v * scale).round() / scale;
    if rounded.is_finite() { rounded } else { v }
}

/// The anchor of a slider drag: the pointer's `x` and the slider's share `t` of its range when
/// the drag started or Shift last went down or up, and whether Shift is held (`fine`). The
/// slider moves from the anchor by the pointer's way, a tenth of it while fine. A drag without
/// Shift starts at the pointer, so the handle follows it as before; a change of Shift sets a
/// new anchor where the slider is, so it does not jump.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grip {
    x: f32,
    t: f64,
    fine: bool,
}

impl Grip {
    /// The anchor of a drag that starts at `x` on a slider at `value`. Without Shift the slider
    /// takes the pointer's place; with Shift it stays where it is.
    pub fn start(rect: Rect, x: f32, value: f64, min: f64, max: f64, fine: bool) -> Grip {
        let t = if fine { share_of(value, min, max) } else { share_at(rect, x) };
        Grip { x, t, fine }
    }

    /// The slider's share of its range with the pointer at `x`.
    pub fn share(&self, rect: Rect, x: f32) -> f64 {
        let factor = if self.fine { FINE } else { 1.0 };
        let t = self.t + f64::from((x - self.x) / rect.width().max(1.0)) * factor;
        if t.is_finite() { t.clamp(0.0, 1.0) } else { self.t }
    }

    /// The anchor for the pointer at `x` with Shift held or not (`fine`): unchanged while Shift
    /// stays as it was, else a new one where the slider is now.
    pub fn with(self, rect: Rect, x: f32, fine: bool) -> Grip {
        if fine == self.fine { self } else { Grip { x, t: self.share(rect, x), fine } }
    }
}

/// Draws the value line and the control. `pressed`: held by the pointer now; `hovered`: the
/// pointer is over it; `active`: a click would do something (not bound, editing allowed).
#[allow(clippy::too_many_arguments)]
pub fn draw(
    painter: &Painter,
    body: Rect,
    control: &Control,
    line: &str,
    pressed: bool,
    hovered: bool,
    active: bool,
    zoom: f32,
    port_pick: f32,
) {
    let r = rect(body, zoom, port_pick);
    let chan = theme::kind_color(DataKind::Chan);
    painter.text(
        pos2(r.center().x, body.min.y + LINE * zoom / 2.0 + zoom),
        Align2::CENTER_CENTER,
        line,
        FontId::monospace(11.0 * zoom),
        theme::TEXT,
    );
    let round = CornerRadius::same((3.0 * zoom).round().clamp(0.0, 255.0) as u8);
    let edge = if hovered && active { theme::TEXT } else { Color32::from_gray(90) };
    match control {
        Control::Button { toggle, on, label, .. } => {
            let text = if !label.is_empty() {
                label.as_str()
            } else if !*toggle {
                "press"
            } else if *on {
                "on"
            } else {
                "off"
            };
            draw_button(painter, r, text, *on || pressed, pressed, hovered, active, zoom);
        }
        Control::Tempo { over, down, .. } => {
            for (place, (text, part)) in (0u8..).zip(TAP_FACES.into_iter().zip(tap_rects(r))) {
                let held = *down == Some(place);
                let over = held || (down.is_none() && *over == Some(place));
                let part = part.shrink2(vec2(zoom, 0.0));
                draw_button(painter, part, text, held, held, over, active, zoom);
            }
        }
        Control::Slider { value, min, max, .. } => {
            let span = max - min;
            let t = if span.abs() > 0.0 { ((value - min) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
            painter.rect_filled(r, round, Color32::from_gray(30));
            let filled = Rect::from_min_max(r.min, pos2(r.min.x + r.width() * t, r.max.y));
            let fill = if active { chan.gamma_multiply(0.75) } else { chan.gamma_multiply(0.4) };
            painter.rect_filled(filled, round, fill);
            let w = 3.0 * zoom.max(0.5);
            let x = (r.min.x + r.width() * t)
                .clamp(r.min.x + w / 2.0, (r.max.x - w / 2.0).max(r.min.x + w / 2.0));
            let handle = Rect::from_center_size(pos2(x, r.center().y), vec2(w, r.height()));
            let grip = if pressed {
                Color32::WHITE
            } else if active {
                theme::TEXT
            } else {
                theme::TEXT_WEAK
            };
            painter.rect_filled(handle, CornerRadius::ZERO, grip);
            painter.rect_stroke(r, round, Stroke::new(1.0, edge), StrokeKind::Inside);
        }
        Control::Dropdown { .. } => {
            let fill = if pressed {
                Color32::from_gray(75)
            } else if hovered && active {
                Color32::from_gray(66)
            } else {
                Color32::from_gray(52)
            };
            painter.rect_filled(r, round, fill);
            painter.rect_stroke(r, round, Stroke::new(1.0, edge), StrokeKind::Inside);
            // The arrow at the right end, the entry's name in the room left of it.
            let arrow = (r.height() * 0.22).min(5.0 * zoom);
            let tip_x = r.max.x - 6.0 * zoom - arrow;
            let c = pos2(tip_x, r.center().y + arrow * 0.35);
            let arrow_color = if active { theme::TEXT } else { theme::TEXT_WEAK };
            painter.add(egui::Shape::convex_polygon(
                vec![pos2(c.x - arrow, c.y - arrow), pos2(c.x + arrow, c.y - arrow), c],
                arrow_color,
                Stroke::NONE,
            ));
            let (text, names_one) = face_text(control);
            let color = match (names_one, active) {
                (false, _) => theme::WARNING,
                (true, true) => theme::TEXT,
                (true, false) => theme::TEXT_WEAK,
            };
            let room = Rect::from_min_max(
                pos2(r.min.x + 6.0 * zoom, r.min.y),
                pos2((tip_x - arrow - 4.0 * zoom).max(r.min.x + 7.0 * zoom), r.max.y),
            );
            let galley = painter.layout_no_wrap(text, FontId::proportional(12.0 * zoom), color);
            let at = pos2(room.min.x, room.center().y - galley.size().y / 2.0);
            painter.with_clip_rect(room.intersect(painter.clip_rect())).galley(at, galley, color);
        }
    }
}

/// Draws one button with `text` on it in `r`; `lit`: down or on.
#[allow(clippy::too_many_arguments)]
fn draw_button(
    painter: &Painter,
    r: Rect,
    text: &str,
    lit: bool,
    pressed: bool,
    hovered: bool,
    active: bool,
    zoom: f32,
) {
    let chan = theme::kind_color(DataKind::Chan);
    let fill = if lit {
        if active { chan } else { chan.gamma_multiply(0.55) }
    } else if hovered && active {
        Color32::from_gray(70)
    } else {
        Color32::from_gray(58)
    };
    let edge = if hovered && active { theme::TEXT } else { Color32::from_gray(90) };
    let round = CornerRadius::same((3.0 * zoom).round().clamp(0.0, 255.0) as u8);
    // Pressed in: one point lower while held.
    let face = if pressed { r.translate(vec2(0.0, zoom)) } else { r };
    painter.rect_filled(face, round, fill);
    painter.rect_stroke(face, round, Stroke::new(1.0, edge), StrokeKind::Inside);
    let color = if lit { Color32::from_gray(15) } else { theme::TEXT };
    painter.text(face.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0 * zoom), color);
}

/// What a dropdown's face shows: the entry picked, and whether `value` names one (else the
/// face shows `value` with a question mark, or that there are no entries).
fn face_text(control: &Control) -> (String, bool) {
    let Control::Dropdown { entries, place, value, .. } = control else { return (String::new(), true) };
    match place.and_then(|i| entries.get(i)) {
        Some(e) => (e.clone(), true),
        None if entries.is_empty() => ("no entries".to_string(), false),
        None => (format!("{value}?"), false),
    }
}

/// The menu of a dropdown's entries, opened by a click on its face (`resp`): picking one sets
/// `param` (the node's `value`) to its name, one undo step. Each entry is listed for automation
/// as `<prefix>.entry.<place>`. Nothing opens unless `active`.
pub fn menu(
    resp: &Response,
    control: &Control,
    param: Option<ParamPath>,
    active: bool,
    prefix: &str,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let Control::Dropdown { entries, place, .. } = control else { return };
    if !active {
        return;
    }
    // Its own id: the node's context menu opens from the same response.
    egui::Popup::menu(resp).id(resp.id.with("entries")).show(|ui| {
        ui.set_min_width(resp.rect.width());
        for (i, entry) in entries.iter().enumerate() {
            let picked = *place == Some(i);
            let r = ui.selectable_label(picked, entry);
            auto.add(format!("{prefix}.entry.{i}"), r.rect, entry.clone());
            if r.clicked() {
                if !picked && let Some(param) = param.clone() {
                    actions.push(Action::edit(vec![Op::Set { param, value: Value::Text(entry.clone()) }]));
                }
                ui.close();
            }
        }
    });
}

/// A press on a control, from the primary button going down on it until it goes up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    pub node: NodeId,
    pub what: Pressed,
}

impl Press {
    /// The momentary button it holds in the engine.
    pub fn button(self) -> Option<ButtonId> {
        let Pressed::Button { place } = self.what else { return None };
        Some(ButtonId { node: self.node, place })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pressed {
    /// A momentary button, held in the engine until the release; `place` says which one of the
    /// node's.
    Button { place: u8 },
    /// A toggle: it switches on the click.
    Toggle,
    /// A slider being dragged: every edit of the drag joins `group`; `value` is the last one set;
    /// `grip` turns the pointer's place into the slider's.
    Slider { group: GroupId, value: f64, grip: Grip },
}

/// What the pointer does to a control this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    /// The primary button is down on it now.
    pub down: bool,
    /// Drawn pressed in: down on it, or a hold or drag that started on it goes on.
    pub pressed: bool,
}

/// One frame of the pointer on `control` of `node`, whose response `resp` covers `rect`. A
/// momentary button is held in the engine ([`Action::PressButton`]); a toggle's click and a
/// slider's drag set `param` (one history group per drag, from `new_group`). `control` shows
/// the new value at once. `press` is the press going on: kept by the caller across frames and
/// ended by [`release`]. Nothing happens unless `active`.
#[allow(clippy::too_many_arguments)]
pub fn interact(
    ui: &Ui,
    resp: &Response,
    rect: Rect,
    node: NodeId,
    control: &mut Control,
    param: Option<ParamPath>,
    active: bool,
    press: &mut Option<Press>,
    new_group: &dyn Fn() -> GroupId,
    actions: &mut Vec<Action>,
) -> Pointer {
    let primary = ui.input(|i| i.pointer.button_down(PointerButton::Primary) && !i.pointer.secondary_down());
    let down = resp.is_pointer_button_down_on() && primary;
    let mine = press.filter(|p| p.node == node).map(|p| p.what);
    // A momentary button counts when it goes down, not on the click.
    let mut momentary = |place: u8, press: &mut Option<Press>| {
        let button = ButtonId { node, place };
        if down && mine.is_none() {
            actions.push(Action::PressButton { button, down: true });
            *press = Some(Press { node, what: Pressed::Button { place } });
        } else if resp.clicked() && mine.is_none() {
            // Pressed and released within one frame: a tap.
            actions.push(Action::PressButton { button, down: true });
            actions.push(Action::PressButton { button, down: false });
        }
    };
    if active {
        match control {
            Control::Button { toggle: false, .. } => momentary(0, press),
            Control::Tempo { over, down: held, .. } => {
                let [tap, _] = tap_rects(rect);
                let at = |p: egui::Pos2| u8::from(p.x >= tap.max.x);
                if let Some(p) = resp.interact_pointer_pos() {
                    momentary(at(p), press);
                }
                *over = resp.hover_pos().map(at);
                *held = press.filter(|p| p.node == node).and_then(Press::button).map(|b| b.place);
            }
            Control::Button { on, .. } => {
                if down && mine.is_none() {
                    *press = Some(Press { node, what: Pressed::Toggle });
                }
                if resp.clicked()
                    && let Some(param) = param
                {
                    actions.push(Action::edit(vec![Op::Set { param, value: Value::Bool(!*on) }]));
                    *on = !*on;
                }
            }
            Control::Slider { value, min, max, .. } => {
                if down && let Some(p) = resp.interact_pointer_pos() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let (group, last, grip) = match mine {
                        Some(Pressed::Slider { group, value, grip }) => {
                            (group, Some(value), grip.with(rect, p.x, fine))
                        }
                        _ => (new_group(), None, Grip::start(rect, p.x, *value, *min, *max, fine)),
                    };
                    let v = slider_round(grip.share(rect, p.x), *min, *max);
                    let changed = match last {
                        Some(last) => last != v,
                        None => *value != v,
                    };
                    if changed && let Some(param) = param {
                        actions.push(Action::Edit {
                            ops: vec![Op::Set { param, value: Value::Float(v) }],
                            label: String::new(),
                            group: Some(group),
                        });
                    }
                    *press = Some(Press { node, what: Pressed::Slider { group, value: v, grip } });
                    *value = v;
                }
            }
            // The menu ([`menu`]) does the picking.
            Control::Dropdown { .. } => {}
        }
    }
    let pressed = down || matches!(mine, Some(Pressed::Button { .. } | Pressed::Slider { .. }));
    Pointer { down, pressed }
}

/// The primary button went up: a momentary button held from a control is let go, a slider's
/// drag ends (its next drag is a new undo step).
pub fn release(ui: &Ui, press: &mut Option<Press>, actions: &mut Vec<Action>) {
    let Some(p) = *press else { return };
    if ui.input(|i| i.pointer.button_down(PointerButton::Primary)) {
        return;
    }
    if let Some(button) = p.button() {
        actions.push(Action::PressButton { button, down: false });
    }
    *press = None;
}

/// The cursor over a control: a hand on a button, arrows on a slider, "not allowed" when a
/// press would do nothing.
pub fn cursor(ui: &Ui, resp: &Response, control: &Control, active: bool) {
    if resp.hovered() {
        let icon = match (control, active) {
            (_, false) => CursorIcon::NotAllowed,
            (Control::Slider { .. }, true) => CursorIcon::ResizeHorizontal,
            (Control::Button { .. } | Control::Dropdown { .. } | Control::Tempo { .. }, true) => {
                CursorIcon::PointingHand
            }
        };
        ui.ctx().set_cursor_icon(icon);
    }
}

/// The value the control's channel shows: 1 or 0 for a button (a momentary one also while
/// `pressed`), the slider's value, the tempo in use.
pub fn shown_value(control: &Control, pressed: bool) -> f64 {
    match control {
        Control::Button { on, toggle, .. } => {
            if *on || (pressed && !*toggle) {
                1.0
            } else {
                0.0
            }
        }
        Control::Slider { value, .. } => *value,
        Control::Dropdown { place, .. } => place.unwrap_or(0) as f64,
        Control::Tempo { bpm, .. } => *bpm,
    }
}

/// The value line's text: the channel's name and value (a lone `value` shows just the number).
/// A button's value is `1` or `0`, a slider's has three decimals, a tempo's one and its unit.
pub fn line(name: &str, control: &Control, value: f64) -> String {
    let v = match control {
        Control::Button { .. } => if value > 0.5 { "1" } else { "0" }.to_string(),
        Control::Slider { .. } => crate::editor::format_value(value),
        Control::Dropdown { .. } => format!("{value:.0}"),
        Control::Tempo { .. } => format!("{value:.1} bpm"),
    };
    if name == "value" { v } else { format!("{name} {v}") }
}

/// The hover text of a control. `show`: on the show screen, where a change makes no history
/// entry.
pub fn tip(control: &Control, can_edit: bool, show: bool) -> String {
    let kept = "Kept without an undo step and saved when show mode ends";
    match control {
        _ if control.bound() => "value follows a channel: unbind it to set it here".to_string(),
        _ if control.edits() && !can_edit => "Claude is editing: wait to set it".to_string(),
        Control::Tempo { .. } => "tap: click it on every beat, the fourth click sets the tempo. \
                                  1: click it on the first beat of a bar"
            .to_string(),
        Control::Button { toggle: false, .. } => "1 while the mouse button is held here".to_string(),
        Control::Button { .. } if show => format!("A click switches between on (1) and off (0). {kept}"),
        Control::Button { .. } => "A click switches between on (1) and off (0)".to_string(),
        Control::Dropdown { place: None, entries, .. } if !entries.is_empty() => {
            "value names no entry: pick one to set it".to_string()
        }
        Control::Dropdown { .. } => {
            let undo = if show { kept } else { "One pick is one undo step" };
            format!(
                "Click to pick an entry. A choice bound to the node takes the entry of the same name. {undo}"
            )
        }
        Control::Slider { min, max, .. } => {
            let undo = if show { kept } else { "One drag is one undo step" };
            format!(
                "Drag to set the value between {} and {}, with Shift held for a fine drag. {undo}",
                crate::editor::format_value(*min),
                crate::editor::format_value(*max)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_positions_become_round_values() {
        let r = Rect::from_min_size(pos2(10.0, 0.0), vec2(100.0, 20.0));
        assert_eq!(slider_at(r, 10.0, 0.0, 1.0), 0.0);
        assert_eq!(slider_at(r, 110.0, 0.0, 1.0), 1.0);
        assert_eq!(slider_at(r, 500.0, 0.0, 1.0), 1.0, "past the end: max");
        assert_eq!(slider_at(r, -50.0, 0.0, 1.0), 0.0);
        assert_eq!(slider_at(r, 53.7, 0.0, 1.0), 0.437);
        assert_eq!(slider_at(r, 60.0, -10.0, 10.0), 0.0);
        assert_eq!(slider_at(r, 60.0, 1.0, 0.0), 0.5, "max below min runs the other way");
    }

    #[test]
    fn a_fine_drag_moves_a_tenth_and_shift_makes_no_jump() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 20.0));
        // Without Shift the slider is under the pointer, as before.
        let g = Grip::start(r, 30.0, 0.9, 0.0, 1.0, false);
        assert_eq!(slider_round(g.share(r, 30.0), 0.0, 1.0), 0.3);
        assert_eq!(slider_round(g.share(r, 70.0), 0.0, 1.0), slider_at(r, 70.0, 0.0, 1.0));
        // Shift goes down at 70: no jump, then a tenth of the way.
        let g = g.with(r, 70.0, true);
        assert_eq!(slider_round(g.share(r, 70.0), 0.0, 1.0), 0.7);
        assert_eq!(slider_round(g.share(r, 90.0), 0.0, 1.0), 0.72);
        // Shift up at 90: no jump back to 0.9, then the full way again from there.
        let g = g.with(r, 90.0, false);
        assert_eq!(slider_round(g.share(r, 90.0), 0.0, 1.0), 0.72);
        assert_eq!(slider_round(g.share(r, 80.0), 0.0, 1.0), 0.62);
        assert_eq!(slider_round(g.share(r, 500.0), 0.0, 1.0), 1.0, "still ends at max");
        // A drag that starts with Shift leaves the slider where it is.
        let g = Grip::start(r, 10.0, 0.437, 0.0, 1.0, true);
        assert_eq!(slider_round(g.share(r, 10.0), 0.0, 1.0), 0.437);
        assert_eq!(slider_round(g.share(r, -1000.0), 0.0, 1.0), 0.0);
        // Over a range of -10 to 10, a fine drag across the whole slider moves by 2.
        let g = Grip::start(r, 0.0, 0.0, -10.0, 10.0, true);
        assert_eq!(slider_round(g.share(r, 100.0), -10.0, 10.0), 2.0);
    }

    #[test]
    fn a_button_shows_one_or_zero_and_a_slider_three_decimals() {
        let button = Control::Button { toggle: false, on: true, label: String::new(), bound: false };
        let slider = Control::Slider { value: 0.25, min: 0.0, max: 1.0, bound: false };
        assert_eq!(line("value", &button, 1.0), "1");
        assert_eq!(line("go", &button, 0.0), "go 0");
        assert_eq!(line("value", &slider, 0.25), "0.250");
        assert_eq!(line("level", &slider, 1.0), "level 1.000");
    }

    #[test]
    fn the_control_leaves_the_value_line_and_the_port_free() {
        let body = Rect::from_min_size(pos2(0.0, 20.0), vec2(150.0, BODY));
        let r = rect(body, 1.0, 11.0);
        assert!(r.min.y >= body.min.y + LINE && r.max.y < body.max.y);
        assert!(r.max.x <= body.max.x - 11.0, "clear of the output port");
        // The node's centre (header 20 plus body) lies above the control.
        let centre_y = (body.max.y + 0.0) / 2.0;
        assert!(!r.contains(pos2(75.0, centre_y)));
    }
}
