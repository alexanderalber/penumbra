//! The viewer's frame: where its controls sit, the same for every node, so nothing lies over the
//! picture but handles and the right-click menu.
//!
//! - The **title row** (drawn by the viewer): node, output, size; icons at the right.
//! - The **strip** ([`strip`]) left of the picture: tools, a line, then what shows on the
//!   projector (the grid). In a low viewer it takes a second column, so every tool stays there.
//! - The **row** ([`View::row`]) under the picture: coordinates or a hint, then zoom and fit.
//!   Nothing in it changes the project.
//! - The **block** ([`Block`]) under that: the selected thing. Its first line has the kind, a
//!   dropdown of everything that can be selected and the actions; below come labels and fields
//!   in four fixed columns, two rows.
//!
//! [`places`] divides the viewer by what a node needs ([`Parts`]). The sizes are constants, so
//! the picture stays where it is whatever is selected or said in the row.
//!
//! An editor describes what can be done once, as a list of [`Act`]s: the strip and the block
//! draw them as icons, the right-click menu ([`View::menu`]) as words.

use std::borrow::Cow;

use egui::{Color32, CornerRadius, Pos2, Rect, Response, RichText, Sense, Ui, Vec2, pos2, vec2};
use penumbra_core::GroupId;

use crate::icons::{self, Icon};
use crate::{automation, theme};

// Arrangement: what sits where and how much room it gets.

/// Width of the strip, the gap to the picture included; each further column of a low viewer adds a
/// button and a gap.
const STRIP: f32 = 28.0;
/// Height of the row under the picture.
const ROW: f32 = 24.0;
/// Height of the block, the gap above it included.
const BLOCK: f32 = 88.0;
/// Lowest picture area an editor is usable with: the viewer does not get lower than this and
/// the parts around it.
pub const CANVAS_MIN: f32 = 60.0;
/// The block's columns: the labels' widths, their least in a narrow viewer, the field width below
/// which they start to give way, and the widest the whole grid gets.
const LABELS: [f32; 2] = [54.0, 56.0];
const LABELS_MIN: [f32; 2] = [38.0, 52.0];
const FIELD_ROOMY: f32 = 100.0;
const GRID_MAX: f32 = 560.0;

// Looks: sizes, radii and gaps of the parts. Colours come from `theme` and egui's style.

/// An icon button, its icon and its corner radius.
pub const BUTTON: Vec2 = vec2(24.0, 22.0);
/// The narrowest an icon button of the block gets in a narrow viewer.
pub const BUTTON_MIN: f32 = 18.0;
/// The narrowest dropdown in the block's first line.
const HEAD_MIN: f32 = 50.0;
/// Below this width a dropdown or a number has less room beside its text.
const TIGHT: f32 = 70.0;
const BUTTON_RADIUS: u8 = 4;
const ICON: f32 = 15.0;
/// An icon button in the title row, which is no taller than the other sections' headers.
pub const TITLE_BUTTON: Vec2 = vec2(24.0, 20.0);
/// Between two icon buttons.
pub const BUTTON_GAP: f32 = 2.0;
/// The height a line between two groups of the strip takes.
const STRIP_LINE: f32 = 7.0;
/// The block's corner radius, padding and the gaps above it, under its first line and between
/// its rows.
const BLOCK_RADIUS: u8 = 5;
const BLOCK_PADDING: Vec2 = vec2(8.0, 5.0);
const BLOCK_GAPS: [f32; 3] = [2.0, 4.0, 5.0];
/// Between a field's label and the field before it.
const LABEL_GAP: f32 = 10.0;
/// Between the widgets in a field and in the row.
pub const FIELD_GAP: f32 = 4.0;
/// Height of a field in the block; the width of one number, and the widest of two in a field.
const FIELD: f32 = 20.0;
const NUMBER: f32 = 84.0;
const NUMBER_OF_TWO: f32 = 64.0;
/// Width of the zoom.
const ZOOM_WIDTH: f32 = 56.0;
/// Size of the text in the row.
const LINE_TEXT: f32 = 12.0;
/// Narrowest right-click menu.
const MENU: f32 = 180.0;

/// How far the right button may move between press and release and still be a click.
const CLICK: f32 = 4.0;
/// Zoom range of the canvas, relative to the picture fitting it.
const ZOOM: (f32, f32) = (0.1, 8.0);

/// The parts around the picture a node needs. What it does not need takes no room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    /// The strip's groups, by how many icons each has.
    pub strip: &'static [usize],
    pub row: bool,
    pub block: bool,
}

/// Where the parts lie; one that is not needed is empty.
#[derive(Clone, Copy, Debug)]
pub struct Places {
    pub strip: Rect,
    pub canvas: Rect,
    pub row: Rect,
    pub block: Rect,
}

/// Divides the viewer (below its title row).
pub fn places(area: Rect, parts: Parts) -> Places {
    let want = |on: bool, size: f32| if on { size } else { 0.0 };
    let block = (area.max.y - want(parts.block, BLOCK)).max(area.min.y);
    let row = (block - want(parts.row, ROW)).max(area.min.y);
    let columns = flow(row - area.min.y, parts.strip).last().map_or(0, |s| s.column + 1);
    let more = columns.saturating_sub(1) as f32 * (BUTTON.x + BUTTON_GAP);
    let left = (area.min.x + want(columns > 0, STRIP + more)).min(area.max.x);
    Places {
        strip: Rect::from_min_max(area.min, pos2(left, row)),
        canvas: Rect::from_min_max(pos2(left, area.min.y), pos2(area.max.x, row)),
        row: Rect::from_min_max(pos2(left, row), pos2(area.max.x, block)),
        block: Rect::from_min_max(pos2(area.min.x, block), area.max),
    }
}

/// Where an icon of the strip lies.
struct Spot {
    column: usize,
    top: f32,
    /// A line above it parts its group from the one before.
    line: bool,
}

/// The icons of `groups` from the top down, in as many columns as `height` asks for.
fn flow(height: f32, groups: &[usize]) -> Vec<Spot> {
    let mut spots: Vec<Spot> = Vec::new();
    let (mut column, mut y) = (0, 0.0);
    for n in groups {
        for k in 0..*n {
            let mut line = k == 0 && y > 0.0;
            let mut top = if line { y + STRIP_LINE + BUTTON_GAP } else { y };
            if y > 0.0 && top + BUTTON.y > height {
                (column, top, line) = (column + 1, 0.0, false);
            }
            spots.push(Spot { column, top, line });
            y = top + BUTTON.y + BUTTON_GAP;
        }
    }
    spots
}

/// Something the user can do: an icon in the strip, the block or the title row, a word in the
/// right-click menu. `what` is the editor's own name for it, handed back when it is chosen.
#[derive(Clone, Debug)]
pub struct Act<'a, T> {
    pub what: T,
    /// The automation id after `viewer.` (`viewer.menu.` in the menu).
    id: &'static str,
    icon: Icon,
    word: &'a str,
    tip: Cow<'a, str>,
    key: &'a str,
    enabled: bool,
    on: bool,
}

impl<'a, T: Copy> Act<'a, T> {
    pub fn new(what: T, id: &'static str, icon: Icon, word: &'a str, tip: impl Into<Cow<'a, str>>) -> Self {
        Self { what, id, icon, word, tip: tip.into(), key: "", enabled: true, on: false }
    }

    /// The key that does the same; named in the tooltip and the menu.
    pub fn key(mut self, key: &'a str) -> Self {
        self.key = key;
        self
    }

    /// Whether it can be done now. The icon stays in its place, the menu leaves it out.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Whether it is switched on: the tool in hand, the grid showing.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    fn tooltip(&self) -> String {
        if self.key.is_empty() { self.tip.to_string() } else { format!("{} ({})", self.tip, self.key) }
    }
}

/// `act` as an icon button of `size`; whether it was clicked.
pub fn icon_button<T: Copy>(
    ui: &mut Ui,
    size: Vec2,
    act: &Act<'_, T>,
    auto: &mut automation::Registry,
) -> bool {
    let enabled = act.enabled && ui.is_enabled();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(size, sense);
    auto.add(format!("viewer.{}", act.id), rect, act.word);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, act.on, act.word));
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let fill = match (act.on, enabled && r.hovered()) {
            (true, _) => v.selection.bg_fill,
            (false, true) => v.widgets.hovered.weak_bg_fill,
            (false, false) => Color32::TRANSPARENT,
        };
        let color = if !enabled {
            v.widgets.noninteractive.fg_stroke.color.gamma_multiply(0.45)
        } else if act.on {
            v.selection.stroke.color
        } else if r.hovered() {
            v.strong_text_color()
        } else {
            v.text_color()
        };
        ui.painter().rect_filled(rect, CornerRadius::same(BUTTON_RADIUS), fill);
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(ICON)), act.icon, color);
    }
    let clicked = r.clicked();
    r.on_hover_text(act.tooltip());
    clicked
}

/// The strip left of the picture: `groups` from the top, a line between them; the sizes of the groups
/// are the node's [`Parts::strip`].
pub fn strip<T: Copy>(
    ui: &mut Ui,
    rect: Rect,
    groups: &[&[Act<'_, T>]],
    auto: &mut automation::Registry,
) -> Option<T> {
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("strip").max_rect(rect));
    ui.shrink_clip_rect(rect);
    let sizes: Vec<usize> = groups.iter().map(|g| g.len()).collect();
    let mut chosen = None;
    for (spot, act) in flow(rect.height(), &sizes).into_iter().zip(groups.iter().copied().flatten()) {
        let min = rect.min + vec2(spot.column as f32 * (BUTTON.x + BUTTON_GAP), spot.top);
        if spot.line {
            let y = min.y - BUTTON_GAP - STRIP_LINE / 2.0;
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            ui.painter().hline(min.x + 2.0..=min.x + BUTTON.x - 2.0, y, stroke);
        }
        let place = egui::UiBuilder::new().id_salt(act.id).max_rect(Rect::from_min_size(min, BUTTON));
        if icon_button(&mut ui.new_child(place), BUTTON, act, auto) {
            chosen = Some(act.what);
        }
    }
    chosen
}

/// What the row under the picture says.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// Where the selected thing is: digits under digits.
    Coords(String),
    Hint(String),
    Warning(String),
    Error(String),
}

/// The right button while it is down on the canvas.
#[derive(Clone, Copy, Debug)]
struct Right {
    from: Pos2,
    /// It went beyond [`CLICK`]: this is a pan, also when it comes back.
    moved: bool,
}

/// Canvas zoom (1: the picture fits) and pan in points, and the right-click menu. Each editor
/// has one.
#[derive(Clone, Copy, Debug)]
pub struct View {
    zoom: f32,
    pan: Vec2,
    right: Option<Right>,
    /// Where the menu opened last.
    menu_at: Pos2,
    /// The menu opens in this frame.
    opens: bool,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, pan: Vec2::ZERO, right: None, menu_at: Pos2::ZERO, opens: false }
    }
}

impl View {
    /// Where the picture (`aspect` wide per high) lies in `area` at this zoom and pan.
    pub fn picture(&self, area: Rect, aspect: f32) -> Rect {
        let inner = area.shrink(crate::viewer::INSET);
        let w = inner.width().min(inner.height() * aspect).max(0.0);
        let fitted = vec2(w, w / aspect.max(1e-6));
        Rect::from_center_size(inner.center() + self.pan, fitted * self.zoom)
    }

    fn fit(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    /// The wheel zooms around the pointer, the right or middle button pans. A right click (the
    /// button released within 4 points of where it went down) opens the menu: its place comes
    /// back, for the editor to select what lies there before it calls [`View::menu`].
    pub fn steer(&mut self, ui: &Ui, response: &Response, area: Rect) -> Option<Pos2> {
        use egui::PointerButton::{Middle, Secondary};
        // A click that found no menu to open (the picture was not there yet) opens none later.
        self.opens = false;
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0
                && let Some(at) = response.hover_pos()
            {
                let zoom = (self.zoom * (scroll * 0.002).exp()).clamp(ZOOM.0, ZOOM.1);
                let centre = area.shrink(crate::viewer::INSET).center();
                let picture_centre = centre + self.pan;
                let moved = at + (picture_centre - at) * (zoom / self.zoom);
                self.pan = moved - centre;
                self.zoom = zoom;
            }
        }
        if response.dragged_by(Middle) {
            self.pan += response.drag_delta();
        }
        // The right button is followed here: egui tells clicks from drags by 6 points and by
        // time, so a slow click would open nothing.
        let (pressed, released, down, at, delta) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.button_pressed(Secondary),
                p.button_released(Secondary),
                p.button_down(Secondary),
                p.latest_pos(),
                p.delta(),
            )
        });
        if pressed && response.contains_pointer() {
            let from = ui.input(|i| i.pointer.press_origin()).or(at);
            self.right = from.map(|from| Right { from, moved: false });
        }
        let mut clicked = None;
        if let (Some(right), Some(at)) = (&mut self.right, at) {
            if right.moved {
                self.pan += delta;
            } else if right.from.distance(at) > CLICK {
                right.moved = true;
                self.pan += at - right.from;
            } else if released {
                clicked = Some(right.from);
            }
        }
        if released || !down {
            self.right = None;
        }
        if let Some(at) = clicked {
            self.menu_at = at;
            self.opens = true;
        }
        clicked
    }

    /// The right-click menu of the canvas `response`: those of `acts` that can be done now, as
    /// words with their keys, then fit.
    pub fn menu<T: Copy>(
        &mut self,
        response: &Response,
        acts: &[Act<'_, T>],
        auto: &mut automation::Registry,
    ) -> Option<T> {
        let open = if std::mem::take(&mut self.opens) {
            Some(egui::SetOpenCommand::Bool(true))
        } else {
            response.clicked().then_some(egui::SetOpenCommand::Bool(false))
        };
        let (mut chosen, mut fit) = (None, false);
        egui::Popup::menu(response)
            .id(response.id.with("menu"))
            .open_memory(open)
            .at_position(self.menu_at)
            .show(|ui| {
                ui.set_min_width(MENU);
                let mut item = |ui: &mut Ui, id: &str, word: &str, tip: &str, key: &str, on: bool| {
                    let r = ui.add(egui::Button::new(word).shortcut_text(key).selected(on));
                    auto.add(format!("viewer.menu.{id}"), r.rect, word);
                    let clicked = r.clicked();
                    r.on_hover_text(tip);
                    clicked
                };
                let mut any = false;
                for a in acts.iter().filter(|a| a.enabled) {
                    any = true;
                    if item(ui, a.id, a.word, &a.tip, a.key, a.on) {
                        chosen = Some(a.what);
                    }
                }
                if any {
                    ui.separator();
                }
                fit = item(ui, "fit", "Fit the picture", "Zoom 100 %, centred", "", false);
            });
        if fit {
            self.fit();
        }
        chosen
    }

    /// The row under the picture: `line` at the left, zoom and fit at the right.
    pub fn row(&mut self, ui: &mut Ui, rect: Rect, line: Option<&Line>, auto: &mut automation::Registry) {
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), BUTTON.y));
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("row").max_rect(bar).layout(layout));
        ui.shrink_clip_rect(rect);
        ui.spacing_mut().item_spacing.x = FIELD_GAP;
        let fit = Act::new((), "fit", Icon::Fit, "Fit", "Zoom 100 %, centred");
        if icon_button(&mut ui, BUTTON, &fit, auto) {
            self.fit();
        }
        let mut percent = self.zoom * 100.0;
        let r = ui.add_sized(
            vec2(ZOOM_WIDTH, FIELD),
            egui::DragValue::new(&mut percent)
                .range(ZOOM.0 * 100.0..=ZOOM.1 * 100.0)
                .speed(1.0)
                .suffix(" %")
                .fixed_decimals(0),
        );
        auto.add("viewer.zoom", r.rect, "zoom");
        if r.changed() {
            self.zoom = (percent / 100.0).clamp(ZOOM.0, ZOOM.1);
        }
        r.on_hover_text("Zoom. Mouse wheel over the picture; the right button drags the picture");
        let Some(line) = line else { return };
        let (text, color, mono) = match line {
            Line::Coords(t) => (t, theme::TEXT_WEAK, true),
            Line::Hint(t) => (t, theme::TEXT_WEAK, false),
            Line::Warning(t) => (t, theme::WARNING, false),
            Line::Error(t) => (t, theme::ERROR, false),
        };
        let mut text = RichText::new(text).color(color).size(LINE_TEXT);
        if mono {
            text = text.monospace();
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(crate::viewer::INSET);
            ui.add(egui::Label::new(text).truncate());
        });
    }
}

/// The whole canvas `area` as one thing for the mouse. A press on it ends typing anywhere: the keys
/// belong to the picture from then on.
pub fn canvas(ui: &Ui, area: Rect, id: &str) -> Response {
    let response = ui.interact(area, ui.scope_id().with(id), Sense::click_and_drag());
    if ui.input(|i| i.pointer.any_pressed()) && response.contains_pointer() {
        ui.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
    response
}

/// Whether the primary button is still at work on the canvas in this frame, its release included. A
/// drag that is not is over, whatever became of the release: another frame had it, or the editor was
/// not allowed to edit then.
pub fn held(response: &Response) -> bool {
    response.dragged_by(egui::PointerButton::Primary) || response.drag_stopped()
}

/// Typing into the fields beside a picture. `T` is what an editor selects.
///
/// A field hands its text over when it is drawn without the focus, and the click that took the focus
/// can have selected something else before that. [`Typing::target`] keeps the fields at
/// what was selected for that frame.
#[derive(Debug)]
pub struct Typing<T> {
    /// What the fields belong to, and whether a text was being typed anywhere at the end of the last
    /// frame.
    of: Option<T>,
    typed: bool,
}

impl<T> Default for Typing<T> {
    fn default() -> Self {
        Self { of: None, typed: false }
    }
}

impl<T: Clone> Typing<T> {
    /// What the fields are for in this frame: what is `selected`, or once more what a text was typed
    /// for, as long as that is still `there`.
    pub fn target(&mut self, selected: Option<T>, there: impl Fn(&T) -> bool) -> Option<T> {
        let typed_for = self.of.take().filter(|of| self.typed && there(of));
        self.of = typed_for.or(selected);
        self.of.clone()
    }

    /// Whether the keys of this frame belong to a field or an open list even though nothing has the
    /// focus any more: Escape takes it away before the frame begins. To be asked before a menu is drawn,
    /// which closes by the same Escape.
    pub fn has_keys(&self, ui: &Ui) -> bool {
        egui::Popup::is_any_open(ui.ctx()) || (self.typed && ui.input(|i| i.key_pressed(egui::Key::Escape)))
    }

    /// After the fields.
    pub fn end(&mut self, ui: &Ui) {
        self.typed = ui.ctx().text_edit_focused();
    }
}

/// Whether `key` went down in this frame. Its repeats while it is held count as nothing, and nothing
/// else gets them either.
pub fn pressed_once(i: &mut egui::InputState, modifiers: egui::Modifiers, key: egui::Key) -> bool {
    let down = |e: &egui::Event| {
        matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers: m, .. }
            if *k == key && m.matches_logically(modifiers))
    };
    let first = i.events.iter().any(down);
    i.consume_key(modifiers, key) && first
}

/// The block under the picture: the selected thing.
pub struct Block {
    /// The first line and the two rows of fields.
    head: Rect,
    grid: Rect,
    /// The widths of the labels, of an icon in the first line and of the gap between two.
    labels: [f32; 2],
    icon: f32,
    icon_gap: f32,
    icons: usize,
}

impl Block {
    /// Its background and its title; `icons` is how many actions its first line has.
    pub fn new(ui: &mut Ui, rect: Rect, title: &str, icons: usize) -> Self {
        let plate = rect.with_min_y(rect.min.y + BLOCK_GAPS[0]);
        ui.painter().rect_filled(plate, CornerRadius::same(BLOCK_RADIUS), theme::VIEWER_BLOCK);
        let inner = plate.shrink2(BLOCK_PADDING);
        let head = inner.with_max_y(inner.min.y + BUTTON.y);
        let grid = Rect::from_min_max(
            pos2(inner.min.x, head.max.y + BLOCK_GAPS[1]),
            pos2(inner.max.x.min(inner.min.x + GRID_MAX), inner.max.y),
        );
        let font = egui::TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().strong_text_color();
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(
            head.left_center(),
            egui::Align2::LEFT_CENTER,
            title,
            font,
            color,
        );
        let labels = labels(grid.width());
        // The dropdown keeps its least width; the icons share the rest when that is too little for them.
        let room = head.width() + (BUTTON.x - ICON) / 2.0 - LABELS[0] - HEAD_MIN - FIELD_GAP;
        let n = icons.max(1) as f32;
        let roomy = room >= n * (BUTTON.x + BUTTON_GAP) - BUTTON_GAP;
        let (icon, icon_gap) =
            if roomy { (BUTTON.x, BUTTON_GAP) } else { ((room / n).clamp(BUTTON_MIN, BUTTON.x), 0.0) };
        Self { head, grid, labels, icon, icon_gap, icons }
    }

    /// The width of a field.
    fn field_width(&self) -> f32 {
        field_width(self.grid.width(), self.labels)
    }

    /// Where the actions lie.
    fn actions_rect(&self) -> Rect {
        let width = (self.icons as f32 * (self.icon + self.icon_gap) - self.icon_gap).max(0.0);
        // The strokes of icons at full width, not their buttons, end where the fields do.
        let right = self.head.max.x + (BUTTON.x - ICON) / 2.0;
        Rect::from_min_max(pos2(right - width, self.head.min.y), pos2(right, self.head.max.y))
    }

    fn cell(&self, ui: &mut Ui, rect: Rect, salt: impl std::hash::Hash + std::fmt::Debug) -> Ui {
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout));
        ui.shrink_clip_rect(rect.expand(1.0));
        ui.spacing_mut().item_spacing.x = FIELD_GAP;
        ui
    }

    /// The dropdown after the title, above the first column of fields.
    pub fn head<R>(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        let min = pos2(self.head.min.x + LABELS[0], self.head.min.y);
        // Above the field in the first column, and no further than the icons.
        let end = min.x + field_width(self.grid.width(), LABELS).max(HEAD_MIN);
        let end = if self.icons > 0 { end.min(self.actions_rect().min.x - FIELD_GAP) } else { end };
        let rect = Rect::from_min_max(min, pos2(end.max(min.x), self.head.max.y));
        add(&mut self.cell(ui, rect, "head"))
    }

    /// The actions as icons at the right of the first line, in reading order.
    pub fn actions<T: Copy>(
        &self,
        ui: &mut Ui,
        acts: &[Act<'_, T>],
        auto: &mut automation::Registry,
    ) -> Option<T> {
        let mut ui = self.cell(ui, self.actions_rect(), "actions");
        ui.spacing_mut().item_spacing.x = self.icon_gap;
        let mut chosen = None;
        for act in acts {
            if icon_button(&mut ui, vec2(self.icon, BUTTON.y), act, auto) {
                chosen = Some(act.what);
            }
        }
        chosen
    }

    fn row(&self, row: usize) -> Rect {
        let y = self.grid.min.y + row as f32 * (FIELD + BLOCK_GAPS[2]);
        Rect::from_min_max(pos2(self.grid.min.x, y), pos2(self.grid.max.x, y + FIELD))
    }

    /// A label and its field in `row` and `col` (0 or 1 each).
    pub fn field<R>(
        &self,
        ui: &mut Ui,
        (row, col): (usize, usize),
        label: &str,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let (line, width) = (self.row(row), self.field_width());
        let x = if col == 0 { line.min.x } else { line.min.x + self.labels[0] + width + LABEL_GAP };
        let at = pos2(x, line.center().y);
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.painter().with_clip_rect(self.grid.expand(2.0).intersect(ui.clip_rect())).text(
            at,
            egui::Align2::LEFT_CENTER,
            label,
            font,
            theme::TEXT_WEAK,
        );
        let x = line.min.x + self.labels[0] + if col == 0 { 0.0 } else { width + self.labels[1] };
        let rect = Rect::from_min_size(pos2(x, line.min.y), vec2(width, FIELD));
        add(&mut self.cell(ui, rect, ("field", row, col)))
    }

    /// A hint in place of the fields of `row`, from column `col` on.
    pub fn hint(&self, ui: &mut Ui, (row, col): (usize, usize), text: &str) {
        let mut rect = self.row(row);
        if col > 0 {
            rect.min.x += self.labels[0] + self.field_width() + LABEL_GAP;
        }
        rect.max.x = self.head.max.x.max(rect.min.x);
        let text = RichText::new(text).color(theme::TEXT_WEAK);
        self.cell(ui, rect, ("hint", row, col)).add(egui::Label::new(text).truncate());
    }
}

/// Lets a widget `width` wide be that narrow: egui's own padding and least size would make it wider.
fn tighten(ui: &mut Ui, width: f32) {
    if width < TIGHT {
        let spacing = ui.spacing_mut();
        spacing.button_padding.x = 3.0;
        spacing.interact_size.x = spacing.interact_size.x.min(width);
    }
}

fn field_width(grid: f32, labels: [f32; 2]) -> f32 {
    ((grid - labels[0] - labels[1]) / 2.0).max(0.0)
}

/// The widths of the labels in a grid `grid` wide: in a narrow one they leave room to the fields.
fn labels(grid: f32) -> [f32; 2] {
    let short = 2.0 * (FIELD_ROOMY - field_width(grid, LABELS)).max(0.0);
    let most = LABELS[0] - LABELS_MIN[0] + LABELS[1] - LABELS_MIN[1];
    let share = (short / most).min(1.0);
    let between = |full: f32, least: f32| egui::lerp(full..=least, share);
    [between(LABELS[0], LABELS_MIN[0]), between(LABELS[1], LABELS_MIN[1])]
}

/// A dropdown with the id `viewer.<id>` and its entries `viewer.<id>.<n>` while it is open;
/// `none` shows while nothing is chosen. Returns the entry clicked, also the current one.
#[allow(clippy::too_many_arguments)]
pub fn pick(
    ui: &mut Ui,
    id: &str,
    width: f32,
    current: Option<usize>,
    none: &str,
    names: &[String],
    tip: &str,
    auto: &mut automation::Registry,
) -> Option<usize> {
    let mut chosen = None;
    let text = current.and_then(|i| names.get(i)).map_or(none, String::as_str);
    // In a room of its own: a long name would take all there is, whatever the width, and push out what
    // stands beside it.
    let room = Rect::from_min_size(ui.cursor().min, vec2(width, ui.available_height()));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut own = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(room).layout(layout));
    ui.advance_cursor_after_rect(room);
    let ui = &mut own;
    tighten(ui, width);
    let r = egui::ComboBox::from_id_salt(("viewer", id))
        .selected_text(text)
        .width(width)
        .height(400.0)
        .truncate()
        .show_ui(ui, |ui| {
            for (i, name) in names.iter().enumerate() {
                let r = ui.selectable_label(current == Some(i), name.as_str());
                auto.add(format!("viewer.{id}.{i}"), r.rect, name.as_str());
                if r.clicked() {
                    chosen = Some(i);
                }
            }
        });
    auto.add(format!("viewer.{id}"), r.response.rect, text);
    r.response.on_hover_text(tip);
    chosen
}

/// A number in the block, with the id `viewer.<id>`.
pub struct Number<'a> {
    pub id: &'a str,
    /// None: there is nothing to show, the field is empty and disabled.
    pub value: Option<f64>,
    pub suffix: &'a str,
    pub decimals: usize,
    /// Change per point dragged.
    pub speed: f64,
    pub range: (f64, f64),
    pub tip: &'a str,
}

impl Number<'_> {
    /// Draws it alone in its field. A change comes with the history group of the drag it belongs to
    /// (kept in `drag`), or with none when it was typed: one drag, one undo step.
    pub fn show(
        &self,
        ui: &mut Ui,
        drag: &mut Option<GroupId>,
        new_group: &dyn Fn() -> GroupId,
        auto: &mut automation::Registry,
    ) -> Option<(f64, Option<GroupId>)> {
        self.draw(ui, NUMBER.min(ui.available_width()), drag, new_group, auto)
    }

    fn draw(
        &self,
        ui: &mut Ui,
        width: f32,
        drag: &mut Option<GroupId>,
        new_group: &dyn Fn() -> GroupId,
        auto: &mut automation::Registry,
    ) -> Option<(f64, Option<GroupId>)> {
        let size = vec2(width, FIELD);
        let name = format!("viewer.{}", self.id);
        let Some(before) = self.value else {
            let r = ui.add_enabled(false, egui::Button::new("").min_size(size));
            auto.add(name, r.rect, self.id);
            r.on_disabled_hover_text(self.tip);
            return None;
        };
        let mut value = before;
        let r = ui.add_sized(
            size,
            egui::DragValue::new(&mut value)
                .range(self.range.0..=self.range.1)
                .clamp_existing_to_range(false)
                .speed(self.speed)
                .suffix(self.suffix)
                .fixed_decimals(self.decimals)
                .update_while_editing(false),
        );
        auto.add(name, r.rect, self.id);
        if r.drag_started() {
            *drag = Some(new_group());
        }
        // A field left without a change hands back its rounded text: not an edit.
        let step = 0.5 * 10f64.powi(-(self.decimals as i32));
        let changed =
            r.changed() && value.is_finite() && (r.dragged() || (value - before).abs() > step * 1.001);
        let out = changed.then_some((value, if r.dragged() { *drag } else { None }));
        if r.drag_stopped() {
            *drag = None;
        }
        r.on_hover_text(self.tip);
        out
    }
}

/// Two numbers in one field, "a x b". Both values come back when either was changed, with the
/// history group as from [`Number::show`]; one that shows nothing is 0.
pub fn pair(
    ui: &mut Ui,
    numbers: [Number<'_>; 2],
    drag: &mut Option<GroupId>,
    new_group: &dyn Fn() -> GroupId,
    auto: &mut automation::Registry,
) -> Option<([f64; 2], Option<GroupId>)> {
    const TIMES: f32 = 8.0;
    if ui.available_width() < TIGHT {
        ui.spacing_mut().item_spacing.x = 2.0;
    }
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - TIMES - 2.0 * gap) / 2.0).clamp(10.0, NUMBER_OF_TWO);
    tighten(ui, width);
    let [a, b] = numbers;
    let changed_a = a.draw(ui, width, drag, new_group, auto);
    ui.add_sized(vec2(TIMES, FIELD), egui::Label::new(RichText::new("x").color(theme::TEXT_WEAK)));
    let changed_b = b.draw(ui, width, drag, new_group, auto);
    let group = changed_a.or(changed_b)?.1;
    let value = |changed: Option<(f64, _)>, n: &Number<'_>| changed.map(|c| c.0).or(n.value).unwrap_or(0.0);
    Some(([value(changed_a, &a), value(changed_b, &b)], group))
}

/// The edge of a picture being edited.
pub fn picture_edge(painter: &egui::Painter, picture: Rect) {
    let stroke = egui::Stroke::new(1.0, theme::PICTURE_EDGE);
    painter.rect_stroke(picture, CornerRadius::ZERO, stroke, egui::StrokeKind::Outside);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_tile_the_viewer_and_take_no_room_when_unneeded() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 400.0));
        assert_eq!(places(area, Parts::default()).canvas, area, "a plain picture has all of it");
        let p = places(area, Parts { strip: &[3, 1], row: true, block: true });
        assert_eq!(p.canvas.min, pos2(10.0 + STRIP, 20.0));
        assert_eq!(p.canvas.max.y, p.row.min.y);
        assert_eq!(p.row.max.y, p.block.min.y);
        assert_eq!(p.block.max, area.max);
        // Too low for its parts: nothing negative.
        let low = places(area.with_max_y(60.0), Parts { strip: &[3, 1], row: true, block: true });
        assert!(low.canvas.height() >= 0.0 && low.row.height() >= 0.0, "{low:?}");
    }

    #[test]
    fn the_strip_takes_as_many_columns_as_the_height_asks_for() {
        let columns = |height, groups: &[usize]| {
            let spots = flow(height, groups);
            assert!(height < BUTTON.y || spots.iter().all(|s| s.top + BUTTON.y <= height));
            (spots.last().unwrap().column + 1, spots.iter().filter(|s| s.line).count())
        };
        assert_eq!(columns(103.0, &[3, 1]), (1, 1));
        assert_eq!(columns(102.0, &[3, 1]), (2, 0), "a new column needs no line");
        assert_eq!(columns(CANVAS_MIN, &[3, 1]), (2, 1));
        assert_eq!(columns(CANVAS_MIN, &[4]), (2, 0));
        assert_eq!(columns(10.0, &[3, 1]), (4, 0), "one each at the least");
    }
}
