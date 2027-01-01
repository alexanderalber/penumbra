//! The projector's picture with the surfaces over it, and the mouse on it.
//!
//! **Handles on small surfaces.** Two rules keep a surface movable however small it is on screen.
//! Inside the surface a handle only reaches as far as leaves the middle free, by the outline's
//! area and length; outside it reaches [`GRAB`]. And handles that would lie on each other are not
//! there: the middle of an edge from [`ROOM_MIDDLE`] on, the points of a path from [`ROOM_POINT`]
//! on, none at all on a surface smaller than [`ROOM_SURFACE`]. Zooming in brings them back.

use egui::{Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};
use penumbra_ops::surfaces::{self, MAX_POINTS, Surface};

use super::{Do, Drag, Grab, Handle, Scene, Shown, SurfaceEditor, SurfaceInputs, Tool, shift};
use crate::textures::Textures;
use crate::{Action, automation, frame, theme};

/// Grab distance around a corner or point, in points; the other handles have a little less, so a
/// corner wins where they meet.
pub(super) const GRAB: f32 = 10.0;
const GRAB_OTHER: f32 = 8.0;
/// Grab distance around the edge of a path, for adding a point.
const GRAB_EDGE: f32 = 7.0;
/// Shortest edge with a handle in its middle, in points.
const ROOM_MIDDLE: f32 = 34.0;
/// Closest points of a path that both have a handle.
const ROOM_POINT: f32 = 9.0;
/// Smallest surface with handles, by its longer side.
const ROOM_SURFACE: f32 = 16.0;
/// Smallest side of a quad drawn by a drag.
const MIN_QUAD: f32 = 4.0;
/// Radius of a corner's handle and of a Bezier handle, side of the square in an edge's middle.
const DOT: f32 = 6.0;
const DOT_BEND: f32 = 4.0;
pub(super) const SQUARE: f32 = 7.0;
/// Width of an outline, and of a selected one.
const LINE: f32 = 1.2;
const LINE_SELECTED: f32 = 2.5;

pub(super) fn color([r, g, b]: [f32; 3], alpha: u8) -> Color32 {
    let c = |v: f32| (v * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c(r), c(g), c(b), alpha)
}

pub(super) fn fill(held: bool, hovered: bool, color: Color32) -> Color32 {
    match (held, hovered) {
        (true, _) => theme::ACCENT,
        (false, true) => Color32::WHITE,
        (false, false) => color,
    }
}

pub(super) fn dot(painter: &egui::Painter, at: Pos2, radius: f32, fill: Color32) {
    painter.circle(at, radius, fill, Stroke::new(1.5, Color32::BLACK));
}

pub(super) fn square(painter: &egui::Painter, at: Pos2, fill: Color32) {
    let (rect, stroke) = (Rect::from_center_size(at, vec2(SQUARE, SQUARE)), Stroke::new(1.5, Color32::BLACK));
    painter.rect(rect, egui::CornerRadius::ZERO, fill, stroke, egui::StrokeKind::Middle);
}

/// Where the picture lies on screen.
#[derive(Clone, Copy)]
struct OnScreen(Rect);

impl OnScreen {
    fn at(self, p: [f64; 2]) -> Pos2 {
        self.0.min + vec2(p[0] as f32, p[1] as f32) * self.0.size()
    }

    fn from(self, p: Pos2) -> [f64; 2] {
        let d = (p - self.0.min) / self.0.size().max(vec2(1.0, 1.0));
        [f64::from(d.x), f64::from(d.y)]
    }
}

/// The handles of the selected surface.
struct Handles {
    list: Vec<(Handle, Pos2)>,
    /// How far they reach inside the surface.
    inside: f32,
}

impl Handles {
    fn of(s: &Surface, shown: &Shown, held: Option<Handle>, screen: OnScreen) -> Self {
        let outline: Vec<Pos2> = shown.outline.iter().map(|p| screen.at(*p)).collect();
        let (mut area, mut length) = (0.0, 0.0);
        for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
            area += (a.x * b.y - b.x * a.y) / 2.0;
            length += a.distance(*b);
        }
        // Between half the radius of the circle that fits inside (a square) and all of it (a strip).
        let inside = 0.8 * area.abs() / length.max(1.0);
        let size = vec2(shown.bounds[2] as f32, shown.bounds[3] as f32) * screen.0.size();
        let mut list: Vec<(Handle, Pos2)> = Vec::new();
        if size.max_elem() < ROOM_SURFACE {
            return Self { list, inside };
        }
        let mut last: Option<Pos2> = None;
        for (k, p) in s.points.iter().enumerate() {
            let (handle, at) = (Handle::Point(k), screen.at(p.at));
            if s.points.len() <= 4
                || held == Some(handle)
                || last.is_none_or(|l| l.distance(at) >= ROOM_POINT)
            {
                list.push((handle, at));
                last = Some(at);
            }
        }
        for k in 0..s.points.len() {
            let Some([a, c1, c2, b]) = s.controls(k).map(|c| c.map(|p| screen.at(p))) else { continue };
            let edge = a.distance(b);
            if s.is_bent(k) && edge >= ROOM_POINT {
                list.extend([(Handle::Bend(k, 0), c1), (Handle::Bend(k, 1), c2)]);
            }
            if edge >= ROOM_MIDDLE
                && let Some(p) = s.edge_point(k, 0.5)
            {
                list.push((Handle::Middle(k), screen.at(p)));
            }
        }
        Self { list, inside }
    }

    fn hit(&self, at: Pos2, in_surface: bool) -> Option<Handle> {
        let distance = |(h, p): &(Handle, Pos2)| {
            let reach = if matches!(h, Handle::Point(_)) { GRAB } else { GRAB_OTHER };
            let reach = if in_surface { reach.min(self.inside) } else { reach };
            let d = p.distance(at);
            (d <= reach).then_some((*h, d - reach))
        };
        self.list.iter().filter_map(distance).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| h)
    }
}

impl SurfaceEditor {
    /// The picture (`texture`, of `size` pixels; none before the node has cooked) in `area` with the
    /// surfaces over it, or the input of the selected one while its part is chosen. The keys count
    /// while the pointer is in `reach`, the picture and the controls around it.
    #[allow(clippy::too_many_arguments)]
    pub fn canvas(
        &mut self,
        ui: &mut Ui,
        (area, reach): (Rect, Rect),
        texture: Option<egui::TextureId>,
        size: (u32, u32),
        input: &SurfaceInputs<'_>,
        textures: &mut Textures,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let scene = self.follow(input, size);
        self.reach = reach;
        let scene = scene.as_ref();
        self.wants = None;
        if self.part {
            self.part_canvas(ui, area, input, scene, textures, auto, actions);
            return;
        }
        let picture = self.view.picture(area, size.0 as f32 / size.1.max(1) as f32);
        let painter = ui.painter_at(area);
        // Black, as on the projector where no surface is.
        painter.rect_filled(picture, egui::CornerRadius::ZERO, Color32::BLACK);
        if let Some(texture) = texture {
            let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(texture, picture, all, Color32::WHITE);
        }
        frame::picture_edge(&painter, picture);

        let response = self.canvas_response(ui, area);
        let screen = OnScreen(picture);
        let editable = input.can_edit && scene.error.is_none();
        let handles = self.handles(scene, screen);
        if let Some(at) = self.view.steer(ui, &response, area)
            && scene.error.is_none()
            && self.drawing.is_empty()
        {
            self.select_for_menu(at, scene, handles.as_ref(), screen);
        }
        let acts = self.menu_acts(input, scene);
        if let Some(what) = self.view.menu(&response, &acts, auto) {
            self.run(what, input, scene, actions);
        }
        if editable {
            self.interact(ui, &response, handles.as_ref(), input, scene, screen, actions);
            if self.takes_keys(ui, &response) {
                let px = [1.0 / f64::from(size.0.max(1)), 1.0 / f64::from(size.1.max(1))];
                self.keys(ui, input, scene, px, actions);
            }
        }
        if self.tool() != Tool::Select && editable {
            response.clone().on_hover_cursor(egui::CursorIcon::Crosshair);
        }
        self.paint(&painter, area, &response, input, scene, screen, auto);
    }

    /// The whole area takes the mouse, so what lies beside the picture stays in reach. A press on it
    /// ends typing: the keys belong to the picture from then on.
    pub(super) fn canvas_response(&self, ui: &Ui, area: Rect) -> Response {
        let response = ui.interact(area, ui.scope_id().with("surface_editor"), Sense::click_and_drag());
        if ui.input(|i| i.pointer.any_pressed()) && response.contains_pointer() {
            ui.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        response
    }

    /// Whether the keys are the editor's: the pointer is over it, its controls included, and nothing
    /// is being typed.
    pub(super) fn takes_keys(&mut self, ui: &Ui, response: &Response) -> bool {
        let at = ui.input(|i| i.pointer.latest_pos());
        // An open list may reach beyond the viewer: the keys work right after a choice from it.
        let chosen = self.chosen_at.is_some() && self.chosen_at == at;
        let over = chosen || response.hovered() || ui.rect_contains_pointer(self.reach);
        if !over {
            self.nudge = None;
        }
        over && ui.memory(|m| m.focused().is_none_or(|id| id == response.id))
    }

    fn handles(&self, scene: &Scene, screen: OnScreen) -> Option<Handles> {
        let i = self.index().filter(|_| !self.whole && scene.error.is_none())?;
        if self.tool() != Tool::Select {
            return None;
        }
        Some(Handles::of(scene.list.get(i)?, scene.shown.get(i)?, self.handle, screen))
    }

    /// The handle of the selected surface at `at`.
    fn hit_handle(
        &self,
        handles: Option<&Handles>,
        scene: &Scene,
        screen: OnScreen,
        at: Pos2,
    ) -> Option<Handle> {
        let shown = self.index().and_then(|i| scene.shown.get(i))?;
        handles?.hit(at, shown.contains(screen.from(at)))
    }

    /// The edge of the selected surface at `at` and the place along it.
    fn hit_edge(&self, scene: &Scene, screen: OnScreen, at: Pos2) -> Option<(usize, f64)> {
        let s = self.index().filter(|_| !self.whole).and_then(|i| scene.list.get(i))?;
        // Measured on screen, so the distance is in points.
        let size = screen.0.size().round().max(vec2(1.0, 1.0));
        let on = s.nearest_edge(screen.from(at), (size.x as u32, size.y as u32))?;
        (on.distance <= f64::from(GRAB_EDGE)).then_some((on.edge, on.t))
    }

    /// A right click selects what lies under it: a handle or an edge of the selected surface, else
    /// the surface there.
    fn select_for_menu(&mut self, at: Pos2, scene: &Scene, handles: Option<&Handles>, screen: OnScreen) {
        if let Some(handle) = self.hit_handle(handles, scene, screen, at) {
            self.handle = Some(handle);
        } else {
            self.handle = None;
            if self.hit_edge(scene, screen, at).is_none() {
                self.select(&scene.list, scene.hit(screen.from(at)));
            }
        }
        self.spot = self.hit_edge(scene, screen, at);
    }

    #[allow(clippy::too_many_arguments)]
    fn interact(
        &mut self,
        ui: &Ui,
        response: &Response,
        handles: Option<&Handles>,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        screen: OnScreen,
        actions: &mut Vec<Action>,
    ) {
        if self.tool() == Tool::Path {
            self.draw_path(ui, response, input, scene, screen, actions);
            return;
        }
        if let Some(at) = self.drag_starts(ui, response) {
            let p = screen.from(at);
            if self.tool() == Tool::Quad {
                let input_shown = input.next_input(&scene.list, self.index());
                self.start(Grab::Create { input: input_shown }, Vec::new(), at, input);
            } else if let Some(handle) = self.hit_handle(handles, scene, screen, at) {
                self.handle = Some(handle);
                self.start(Grab::Handle(handle), self.which(&scene.list), at, input);
            } else {
                let held = self
                    .index()
                    .filter(|i| self.from_list && scene.shown.get(*i).is_some_and(|s| s.contains(p)));
                let hit = held.or_else(|| scene.hit(p));
                if held.is_none() {
                    self.select(&scene.list, hit);
                }
                self.handle = None;
                if hit.is_some() {
                    self.start(Grab::Body, self.which(&scene.list), at, input);
                }
            }
        }
        self.go_on(ui, response, screen.0, input, actions);
        if self.tool() != Tool::Select {
            return;
        }
        let Some(at) = response.interact_pointer_pos().filter(|_| response.clicked()) else { return };
        let handle = self.hit_handle(handles, scene, screen, at);
        if response.double_clicked() && self.double_click(at, handle, input, scene, screen, actions) {
            return;
        }
        if handle.is_some() {
            (self.handle, self.nudge) = (handle, None);
        } else {
            self.select(&scene.list, scene.hit(screen.from(at)));
        }
    }

    /// A double click on the middle of a bent edge straightens it, on an edge of a path adds a
    /// point, on a surface takes its whole group (and the surface alone again). Whether it was one
    /// of these.
    fn double_click(
        &mut self,
        at: Pos2,
        handle: Option<Handle>,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        screen: OnScreen,
        actions: &mut Vec<Action>,
    ) -> bool {
        let surface = self.index().and_then(|i| scene.list.get(i));
        match handle {
            Some(Handle::Middle(k)) if surface.is_some_and(|s| s.is_bent(k)) => {
                self.handle = handle;
                self.run(Do::Straighten, input, scene, actions);
                return true;
            }
            Some(Handle::Point(_) | Handle::Bend(..)) => return false,
            _ => {}
        }
        if surface.is_some_and(|s| s.kind == surfaces::Kind::Path)
            && let Some(spot) = self.hit_edge(scene, screen, at)
        {
            self.spot = Some(spot);
            self.run(Do::AddPoint, input, scene, actions);
            return true;
        }
        if handle.is_none()
            && surface.is_some_and(|s| s.group.is_some())
            && self.index() == scene.hit(screen.from(at))
        {
            self.run(Do::Whole, input, scene, actions);
            return true;
        }
        false
    }

    /// Where the button went down, in the frame a drag with it registers; the pointer has moved by
    /// then.
    pub(super) fn drag_starts(&self, ui: &Ui, response: &Response) -> Option<Pos2> {
        if !response.drag_started_by(egui::PointerButton::Primary) {
            return None;
        }
        ui.input(|i| i.pointer.press_origin()).or_else(|| response.interact_pointer_pos())
    }

    pub(super) fn start(&mut self, grab: Grab, which: Vec<usize>, from: Pos2, input: &SurfaceInputs<'_>) {
        let original = input.text().to_string();
        let (group, expect) = ((input.new_group)(), original.clone());
        self.nudge = None;
        self.drag = Some(Drag { grab, group, which, original, expect, from, last: from, moved: [0.0; 2] });
    }

    /// Follows the pointer with what is being dragged, until the button is released or the text
    /// changes under it.
    pub(super) fn go_on(
        &mut self,
        ui: &Ui,
        response: &Response,
        picture: Rect,
        input: &SurfaceInputs<'_>,
        actions: &mut Vec<Action>,
    ) {
        let Some(mut drag) = self.drag.take().filter(|d| d.expect == input.text()) else { return };
        // Here rather than with the other keys: Escape ends every drag in egui, so this frame is the
        // last that knows of it.
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.write(input, actions, "drag taken back", Some(drag.group), drag.original);
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let Some(at) = response.interact_pointer_pos()
        {
            let fine = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
            let size = picture.size().max(vec2(1.0, 1.0));
            let d = (at - drag.last) / size;
            drag.last = at;
            drag.moved = [drag.moved[0] + f64::from(d.x) * fine, drag.moved[1] + f64::from(d.y) * fine];
            let (grab, moved) = (drag.grab, drag.moved);
            let mut new = None;
            let (text, label) = match grab {
                Grab::Create { input: shown } => {
                    let screen = OnScreen(picture);
                    let (a, b) = (screen.from(drag.from), screen.from(at));
                    let least = vec2(MIN_QUAD, MIN_QUAD) / size;
                    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
                    let w = (a[0] - b[0]).abs().max(f64::from(least.x));
                    let h = (a[1] - b[1]).abs().max(f64::from(least.y));
                    let quad = Surface::quad(super::NEW_NAME, shown, [x, y, w, h]);
                    let added = surfaces::add(&drag.original, &quad);
                    (added.map(|(text, index)| (new = Some(index), text).1), "new surface")
                }
                _ => {
                    let label = match grab {
                        Grab::Body => "move surface",
                        Grab::Part(_) => "part",
                        _ => "reshape surface",
                    };
                    (surfaces::edit(&drag.original, &drag.which, |s| shift(s, grab, moved)), label)
                }
            };
            match text {
                Ok(text) => {
                    drag.expect.clone_from(&text);
                    self.write(input, actions, label, Some(drag.group), text);
                    if let Some(index) = new {
                        self.whole = false;
                        self.select_new(input, index);
                    }
                }
                Err(e) => {
                    actions.push(Action::Message(e));
                    return;
                }
            }
        }
        if response.drag_stopped() {
            if matches!(drag.grab, Grab::Create { .. }) {
                self.tool = Tool::Select;
            }
        } else {
            self.drag = Some(drag);
        }
    }

    /// The path tool: a press puts a point down, which follows the button until it is released. A
    /// double click, Enter or a click on the first point closes the path, Backspace takes the last
    /// point back, Escape drops the path.
    fn draw_path(
        &mut self,
        ui: &Ui,
        response: &Response,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        screen: OnScreen,
        actions: &mut Vec<Action>,
    ) {
        let (mut close, mut escape) = (false, false);
        if self.takes_keys(ui, response) {
            let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            close = pressed(egui::Key::Enter);
            escape = pressed(egui::Key::Escape);
            if pressed(egui::Key::Backspace) {
                self.drawing.pop();
            }
        }
        if escape {
            // Once for the points, once more for the tool.
            let tool = if self.drawing.is_empty() { Tool::Select } else { Tool::Path };
            self.set_tool(tool);
            return;
        }
        if self.placing {
            if let (Some(at), Some(last)) = (response.interact_pointer_pos(), self.drawing.last_mut()) {
                *last = screen.from(at);
            }
            self.placing = !response.drag_stopped();
        }
        let started = self.drag_starts(ui, response);
        if response.double_clicked() {
            close = true;
        } else if let Some(at) =
            started.or_else(|| response.interact_pointer_pos().filter(|_| response.clicked()))
        {
            let first = self.drawing.first().filter(|_| self.drawing.len() >= 3);
            if first.is_some_and(|f| screen.at(*f).distance(at) <= GRAB_OTHER)
                || self.drawing.len() >= MAX_POINTS
            {
                close = true;
            } else {
                self.drawing.push(screen.from(at));
                self.placing = started.is_some();
            }
        }
        if close && self.drawing.len() >= 3 {
            let shown = input.next_input(&scene.list, self.index());
            let points = std::mem::take(&mut self.drawing);
            self.add(input, &Surface::path(super::NEW_NAME, shown, &points), actions);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        painter: &egui::Painter,
        area: Rect,
        response: &Response,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        screen: OnScreen,
        auto: &mut automation::Registry,
    ) {
        let which = self.which(&scene.list);
        let pointer = response.hover_pos().filter(|_| self.drag.is_none() && scene.error.is_none());
        let handles = self.handles(scene, screen);
        let hovered = pointer.and_then(|p| self.hit_handle(handles.as_ref(), scene, screen, p));
        let under = pointer
            .filter(|_| hovered.is_none() && self.tool() == Tool::Select)
            .and_then(|p| scene.hit(screen.from(p)));
        let dim = if scene.error.is_some() { 0.4 } else { 1.0 };
        let pattern = input.pattern();
        // The selected ones last, so that no neighbour's edge covers theirs.
        let order = (0..scene.list.len()).filter(|i| !which.contains(i)).chain(which.iter().copied());
        for i in order {
            let (Some(s), Some(shown)) = (scene.list.get(i), scene.shown.get(i)) else { continue };
            let [x, y, w, h] = shown.bounds;
            let bounds = Rect::from_two_pos(screen.at([x, y]), screen.at([x + w, y + h]));
            let middle = s.points.iter().fold([0.0; 2], |m, p| [m[0] + p.at[0], m[1] + p.at[1]]);
            let middle = middle.map(|v| v / s.points.len().max(1) as f64);
            let middle = screen.at(if shown.contains(middle) { middle } else { [x + w / 2.0, y + h / 2.0] });
            let rect = Rect::from_center_size(middle, vec2(8.0, 8.0));
            auto.add(format!("viewer.surface.{}", s.name), rect, s.name.as_str());
            if !bounds.expand(LINE_SELECTED).intersects(area) {
                continue;
            }
            let selected = which.contains(&i);
            let alpha = if selected || under == Some(i) { 255 } else { 153 };
            let line = if shown.crossed { theme::ERROR } else { color(shown.color, alpha) };
            let line = Stroke::new(if selected { LINE_SELECTED } else { LINE }, line.gamma_multiply(dim));
            let points: Vec<Pos2> = shown.outline.iter().map(|p| screen.at(*p)).collect();
            if !s.off && !pattern && input.source(s.input).is_none() {
                hatch(painter, &points, bounds, area, color(shown.color, 90).gamma_multiply(dim));
            }
            if s.off {
                dashed(painter, points, line);
            } else {
                painter.add(Shape::closed_line(points, line));
            }
        }
        if let Some(handles) = handles
            && let Some(surface) = self.index().and_then(|i| scene.list.get(i))
        {
            self.paint_handles(painter, &handles, surface, hovered, screen, auto);
        }
        if let Some(first) = self.drawing.first() {
            let mut points: Vec<Pos2> = self.drawing.iter().map(|p| screen.at(*p)).collect();
            points.extend(response.hover_pos().filter(|_| !self.placing));
            painter.add(Shape::line(points, Stroke::new(1.5, theme::ACCENT)));
            for p in self.drawing.iter().skip(1) {
                dot(painter, screen.at(*p), 3.0, theme::ACCENT);
            }
            painter.circle_stroke(screen.at(*first), GRAB_OTHER, Stroke::new(1.5, theme::ACCENT));
            let rect = Rect::from_center_size(screen.at(*first), vec2(SQUARE, SQUARE));
            auto.add("viewer.path.first", rect, "closes the path");
        }
    }

    fn paint_handles(
        &self,
        painter: &egui::Painter,
        handles: &Handles,
        surface: &Surface,
        hovered: Option<Handle>,
        screen: OnScreen,
        auto: &mut automation::Registry,
    ) {
        for (handle, at) in &handles.list {
            if let Handle::Bend(k, j) = handle
                && let Some(end) = surface.controls(*k).and_then(|c| c.get(j * 3).copied())
            {
                painter.line_segment([*at, screen.at(end)], Stroke::new(1.0, Color32::from_white_alpha(112)));
            }
        }
        // The points last, on top as they come first under the mouse.
        for (handle, at) in handles.list.iter().rev() {
            let held = self.handle == Some(*handle);
            let plain = match handle {
                Handle::Bend(..) => Color32::from_gray(232),
                _ => theme::handle(255),
            };
            let fill = fill(held, hovered == Some(*handle), plain);
            let id = match handle {
                Handle::Point(k) => {
                    dot(painter, *at, DOT.min(handles.inside.max(DOT_BEND)), fill);
                    format!("viewer.point.{k}")
                }
                Handle::Middle(k) => {
                    square(painter, *at, fill);
                    format!("viewer.edge.{k}")
                }
                Handle::Bend(k, j) => {
                    dot(painter, *at, DOT_BEND, fill);
                    format!("viewer.bend.{k}.{j}")
                }
            };
            auto.add(id, Rect::from_center_size(*at, vec2(SQUARE, SQUARE)), "handle");
        }
    }
}

/// A closed dashed line of at most a few hundred dashes, however large it is on screen.
fn dashed(painter: &egui::Painter, mut points: Vec<Pos2>, stroke: Stroke) {
    points.extend(points.first().copied());
    let length: f32 = points.iter().zip(points.iter().skip(1)).map(|(a, b)| a.distance(*b)).sum();
    let dash = (length / 400.0).max(5.0);
    painter.extend(Shape::dashed_line(&points, stroke, dash, dash));
}

/// Slanted lines over a surface that has no picture: on the projector it is black, here it shows
/// where it is.
fn hatch(painter: &egui::Painter, outline: &[Pos2], bounds: Rect, area: Rect, color: Color32) {
    let seen = bounds.intersect(area);
    if !seen.is_positive() {
        return;
    }
    let step = ((seen.width() + seen.height()) / 80.0).max(9.0);
    let mut c = ((seen.min.x + seen.min.y) / step).ceil() * step;
    let mut cuts: Vec<f32> = Vec::new();
    while c < seen.max.x + seen.max.y {
        // Where the line x + y = c crosses the outline, by x.
        cuts.clear();
        for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
            let (da, db) = (a.x + a.y - c, b.x + b.y - c);
            if (da > 0.0) != (db > 0.0) {
                cuts.push(a.x + (b.x - a.x) * da / (da - db));
            }
        }
        cuts.sort_by(f32::total_cmp);
        for [from, to] in cuts.as_chunks::<2>().0 {
            painter.line_segment([pos2(*from, c - from), pos2(*to, c - to)], Stroke::new(1.0, color));
        }
        c += step;
    }
}
