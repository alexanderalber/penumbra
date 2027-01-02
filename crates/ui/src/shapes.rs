//! Editing a `tex.shapes` in the viewer: the node's picture with every shape outlined in its tag's
//! colour, at the canvas zoom and pan the mapping editor has (wheel, right or middle button).
//!
//! Tools in the strip at the left: **select** (click a shape to select it, drag it to move it,
//! drag a handle on its corners or edges, or a polygon's points, to reshape it; the diamond on
//! the last copy of a repeat sets the spacing), **rect** and **ellipse** (drag a box), **poly**
//! (click the points; a double click, Enter or a click on the first point closes it, Escape
//! cancels). Shift while dragging moves a tenth as far. The block under the picture holds the
//! selected shape: a dropdown of all of them, its tag, repeat (columns x rows), size and spacing,
//! explode (every copy a shape of its own) and delete; a right click on a shape offers the last
//! two in a menu. While the pointer is over the picture, the arrow keys move the selected shape
//! by one surface pixel (Shift: ten) and Delete removes it.
//!
//! Every change rewrites only the shape's own line of the `shapes` text, so comments and the
//! order of the other lines stay.

use egui::{Color32, Pos2, Rect, Stroke, Ui, pos2, vec2};
use penumbra_core::{GroupId, Name, NodeId, ParamPath, Value};
use penumbra_graph::{Network, NodeTypes, Op};
use penumbra_ops::shapes::{self, Geom, Shape};
use penumbra_ops::tex::shapes::SHAPES;

use crate::frame::{self, Act, Block, Line, Number, Places, Typing, View};
use crate::icons::Icon;

/// Screen to surface and surface to screen.
type Convert<'a> = (&'a dyn Fn(Pos2) -> [f64; 2], &'a dyn Fn([f64; 2]) -> Pos2);
use crate::{Action, automation, theme};

/// Grab distance around a handle, in points.
const GRAB: f32 = 8.0;
/// Smallest box a drag creates, in points (a click is not a shape).
const MIN_DRAG: f32 = 3.0;
/// The groups of the strip: the tools.
pub const STRIP: &[usize] = &[Tool::ALL.len()];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Rect,
    Ellipse,
    Poly,
}

impl Tool {
    const ALL: [Tool; 4] = [Tool::Select, Tool::Rect, Tool::Ellipse, Tool::Poly];
}

/// What the strip, the block and the menu offer besides their fields.
#[derive(Clone, Copy)]
enum Do {
    Tool(Tool),
    Explode,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Body,
    Handle(usize),
    Spacing,
    /// A new box from `from` (surface) to the pointer.
    Create,
}

struct Drag {
    grab: Grab,
    group: GroupId,
    index: usize,
    /// The shape as it was and the surface point where the button went down.
    original: Shape,
    from: [f64; 2],
    /// The line the drag expects at `index`: the one it wrote last, or the original's; none for
    /// a new box not written yet. Another line there means the list changed under the drag.
    expect: Option<String>,
}

/// A shape as a line of the shapes text, for comparing what stands at an index.
fn line_of(shape: &Shape) -> String {
    shapes::to_text(std::slice::from_ref(shape))
}

pub struct ShapeEditor {
    node: Option<NodeId>,
    pub tool: Tool,
    selected: Option<usize>,
    drag: Option<Drag>,
    nudge_group: Option<GroupId>,
    /// The history group of a number being dragged.
    field_group: Option<GroupId>,
    /// The shape the fields are for.
    typing: Typing<usize>,
    /// The text as the edits of this frame leave it; the network has them from the next frame on.
    edited: Option<String>,
    view: View,
    /// The points of a polygon being drawn.
    drawing: Vec<[f64; 2]>,
    /// The tag new shapes get (the selected shape's, once one is selected).
    pub tag: String,
}

impl Default for ShapeEditor {
    fn default() -> Self {
        Self {
            node: None,
            tool: Tool::Select,
            selected: None,
            drag: None,
            nudge_group: None,
            field_group: None,
            typing: Typing::default(),
            edited: None,
            view: View::default(),
            drawing: Vec::new(),
            tag: "shape".into(),
        }
    }
}

/// What the editor needs from the app.
pub struct ShapeInputs<'a> {
    pub net: &'a Network,
    pub types: &'a NodeTypes,
    pub node: NodeId,
    pub can_edit: bool,
    pub new_group: &'a dyn Fn() -> GroupId,
}

/// A whole number of the block; `None` leaves its field empty and disabled.
fn whole<'a>(id: &'a str, value: Option<f64>, range: (f64, f64), tip: &'a str) -> Number<'a> {
    Number { id, value, suffix: "", decimals: 0, speed: 0.5, range, tip }
}

/// `shape` with its bounds `size` large, its top left corner where it is; a polygon's points move
/// in proportion.
fn resized(shape: &Shape, size: [f64; 2]) -> Shape {
    let [x, y, w, h] = shape.geom.bounds();
    let mut out = shape.clone();
    match &mut out.geom {
        Geom::Rect(r) | Geom::Ellipse(r) => *r = [x, y, size[0], size[1]],
        Geom::Poly(points) => {
            let scale = |new: f64, old: f64| if old > 1e-9 { new / old } else { 1.0 };
            let (sx, sy) = (scale(size[0], w), scale(size[1], h));
            for p in points.iter_mut() {
                *p = [x + (p[0] - x) * sx, y + (p[1] - y) * sy];
            }
        }
    }
    // Keeps the coordinates in their limits.
    out.move_by([0.0, 0.0]);
    out
}

impl ShapeInputs<'_> {
    fn editable(&self) -> bool {
        self.can_edit && !self.fed_by_table()
    }

    fn text(&self) -> &str {
        let stored = || {
            let node = self.net.node(self.node)?;
            let desc = self.types.desc(&node.kind)?;
            node.param(desc, "shapes")?.as_str()
        };
        stored().unwrap_or_default()
    }

    /// Whether the shapes come from the table input (then they are not edited here).
    fn fed_by_table(&self) -> bool {
        self.net.node(self.node).is_some_and(|n| n.inputs.first().copied().flatten().is_some())
    }

    fn path(&self) -> Option<ParamPath> {
        format!("{}.shapes", self.net.path_of(self.node)?).parse().ok()
    }
}

/// Whether `id` is a `tex.shapes` (the viewer edits its shapes).
pub fn is_shapes(net: &Network, id: NodeId) -> bool {
    net.node(id).is_some_and(|n| n.kind == SHAPES)
}

fn color(tags: &[String], tag: &str, alpha: u8) -> Color32 {
    let [r, g, b] = shapes::tag_color(tags, tag);
    Color32::from_rgba_unmultiplied((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, alpha)
}

impl ShapeEditor {
    /// The text to edit: with the changes made earlier in this frame.
    fn text(&self, input: &ShapeInputs<'_>) -> String {
        self.edited.clone().unwrap_or_else(|| input.text().to_string())
    }

    /// Puts `with` in place of shape `index` (appends past the end).
    fn replace(
        &mut self,
        actions: &mut Vec<Action>,
        input: &ShapeInputs<'_>,
        (index, with): (usize, &[Shape]),
        label: &str,
        group: Option<GroupId>,
    ) {
        let Some(param) = input.path() else { return };
        let text = shapes::replace(&self.text(input), index, with);
        let ops = vec![Op::Set { param, value: Value::Text(text.clone()) }];
        actions.push(Action::Edit { ops, label: label.into(), group });
        self.edited = Some(text);
    }

    /// A node other than the last one starts fresh.
    fn follow(&mut self, input: &ShapeInputs<'_>) {
        if self.node != Some(input.node) {
            *self = ShapeEditor { node: Some(input.node), tag: self.tag.clone(), ..ShapeEditor::default() };
        }
    }

    /// What can be done with the selected shape.
    fn shape_acts(&self, input: &ShapeInputs<'_>, list: &[Shape]) -> [Act<'static, Do>; 2] {
        let shape = self.selected.and_then(|i| list.get(i)).filter(|_| input.editable());
        let explode = "Splits the copies into shapes of their own";
        [
            Act::new(Do::Explode, "explode", Icon::Explode, "Explode", explode)
                .enabled(shape.is_some_and(|s| s.repeat.is_some())),
            Act::new(Do::Delete, "delete", Icon::Remove, "Delete", "Deletes the shape")
                .key("Del")
                .enabled(shape.is_some()),
        ]
    }

    fn run(&mut self, what: Do, input: &ShapeInputs<'_>, list: &[Shape], actions: &mut Vec<Action>) {
        match what {
            Do::Tool(tool) => {
                self.tool = tool;
                self.drawing.clear();
            }
            Do::Explode => {
                if let Some((i, shape)) = self.selected.and_then(|i| Some((i, list.get(i)?))) {
                    self.replace(actions, input, (i, &shape.explode()), "explode", None);
                }
            }
            Do::Delete => {
                if let Some(i) = self.selected {
                    self.delete(i, input, actions);
                }
            }
        }
    }

    fn delete(&mut self, i: usize, input: &ShapeInputs<'_>, actions: &mut Vec<Action>) {
        self.selected = None;
        // The shapes behind it move up: a number typed for one of them has lost its place.
        self.typing = Typing::default();
        self.replace(actions, input, (i, &[]), "delete shape", None);
    }

    /// Everything around the picture. After [`ShapeEditor::canvas`], so it speaks of what was
    /// selected there in this frame.
    pub fn controls(
        &mut self,
        ui: &mut Ui,
        places: &Places,
        raster: (u32, u32),
        input: &ShapeInputs<'_>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        self.follow(input);
        let parsed = shapes::parse(&self.text(input));
        let editable = input.editable();
        let tools = Tool::ALL.map(|tool| {
            let (id, icon, word, tip) = match tool {
                Tool::Select => ("tool.select", Icon::Select, "Select", "Select, move and reshape"),
                Tool::Rect => ("tool.rect", Icon::Rect, "Rectangle", "Rectangle: drag a box"),
                Tool::Ellipse => ("tool.ellipse", Icon::Ellipse, "Ellipse", "Ellipse: drag a box"),
                Tool::Poly => (
                    "tool.poly",
                    Icon::Poly,
                    "Polygon",
                    "Polygon: click the points. A double click, Enter or a click on the first point \
                     closes it, Backspace takes the last one back, Escape drops it",
                ),
            };
            Act::new(Do::Tool(tool), id, icon, word, tip).on(self.tool == tool).enabled(editable)
        });
        let mut chosen = frame::strip(ui, places.strip, &[&tools], auto);

        let raster = [f64::from(raster.0.max(1)), f64::from(raster.1.max(1))];
        let line = self.line(&parsed, input, raster);
        self.view.row(ui, places.row, Some(&line), auto);

        let list = parsed.unwrap_or_default();
        let acts = self.shape_acts(input, &list);
        let block = Block::new(ui, places.block, "Shape", acts.len());
        chosen = block.actions(ui, &acts, auto).or(chosen);
        let names: Vec<String> =
            list.iter().enumerate().map(|(i, s)| format!("{} {} {}", i + 1, s.tag, s.geom.kind())).collect();
        let picked = block.head(ui, |ui| {
            let tip = "The selected shape; also finds one that another covers";
            let width = ui.available_width();
            frame::pick(ui, "pick", width, self.selected, "none", &names, tip, auto)
        });
        if let Some(i) = picked {
            self.selected = Some(i);
            self.tool = Tool::Select;
            self.drawing.clear();
            if let Some(s) = list.get(i) {
                self.tag = s.tag.clone();
            }
        }
        ui.scope(|ui| {
            if !editable {
                ui.disable();
            }
            self.fields(ui, &block, raster, input, &list, auto, actions);
        });
        if let Some(what) = chosen {
            self.run(what, input, &list, actions);
        }
        self.typing.end(ui);
        self.edited = None;
    }

    /// The row under the picture: what is wrong, where the selected shape is, or what to do.
    fn line(&self, parsed: &Result<Vec<Shape>, String>, input: &ShapeInputs<'_>, raster: [f64; 2]) -> Line {
        let list = match parsed {
            Ok(list) => list,
            Err(e) => return Line::Error(e.clone()),
        };
        if input.fed_by_table() {
            return Line::Hint("Shapes come from the table input; edit them there".into());
        }
        if self.tool == Tool::Poly {
            return Line::Hint("Click the points; Enter closes, Escape drops".into());
        }
        if let Some(s) = self.selected.and_then(|i| list.get(i)) {
            let [x, y, _, _] = s.geom.bounds();
            return Line::Coords(format!(
                "{} {}  x {:.0}  y {:.0} px",
                s.tag,
                s.geom.kind(),
                x * raster[0],
                y * raster[1]
            ));
        }
        Line::Hint(match self.tool {
            Tool::Rect | Tool::Ellipse => "Drag a box".into(),
            _ => "Click a shape, or draw one with a tool".into(),
        })
    }

    /// The tag (of the selected shape, or for new ones), and the selected shape's repeat, size
    /// and spacing.
    #[allow(clippy::too_many_arguments)]
    fn fields(
        &mut self,
        ui: &mut Ui,
        block: &Block,
        raster: [f64; 2],
        input: &ShapeInputs<'_>,
        list: &[Shape],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let target = self.typing.target(self.selected, |i| *i < list.len());
        let selected = target.and_then(|i| Some((i, list.get(i)?.clone())));
        block.field(ui, (0, 0), "tag", |ui| {
            let mut tag = selected.as_ref().map_or(self.tag.clone(), |(_, s)| s.tag.clone());
            let width = ui.available_width();
            let r = ui.add(egui::TextEdit::singleline(&mut tag).desired_width(width).hint_text("tag"));
            auto.add("viewer.tag", r.rect, "tag");
            let valid = Name::new(tag.trim()).is_ok();
            if r.changed() && valid {
                let tag = tag.trim().to_string();
                self.tag = tag.clone();
                if let Some((i, mut shape)) = selected.clone() {
                    shape.tag = tag;
                    self.replace(actions, input, (i, &[shape]), "tag", None);
                }
            }
            r.on_hover_text(if valid || tag.is_empty() {
                "Names a group of shapes, for the node's own `tag` and for nodes that read the shapes"
            } else {
                "Letters, digits and _, not starting with a digit"
            });
        });
        let Some((i, shape)) = selected else {
            block.hint(ui, (0, 1), "for new shapes");
            block.hint(ui, (1, 0), "Select a shape to see its size and repeat.");
            return;
        };
        let now = shape.repeat.map_or([1, 1], |r| [r.cols, r.rows]);
        let max = f64::from(shapes::MAX_REPEAT);
        let counts = block.field(ui, (0, 1), "repeat", |ui| {
            let numbers = [
                Number {
                    speed: 0.05,
                    ..whole("repeat.cols", Some(f64::from(now[0])), (1.0, max), "Columns of copies")
                },
                Number {
                    speed: 0.05,
                    ..whole("repeat.rows", Some(f64::from(now[1])), (1.0, max), "Rows of copies")
                },
            ];
            frame::pair(ui, numbers, &mut self.field_group, input.new_group, auto)
        });
        if let Some(([cols, rows], group)) = counts {
            let mut s = shape.clone();
            s.set_repeat(cols.round() as u32, rows.round() as u32);
            if s != shape {
                self.replace(actions, input, (i, &[s]), "repeat", group);
            }
        }
        let [_, _, w, h] = shape.geom.bounds();
        let sizes = block.field(ui, (1, 0), "size", |ui| {
            let numbers = [
                whole(
                    "size.w",
                    Some(w * raster[0]),
                    (1.0, 4.0 * raster[0]),
                    "Width in pixels of the picture",
                ),
                whole(
                    "size.h",
                    Some(h * raster[1]),
                    (1.0, 4.0 * raster[1]),
                    "Height in pixels of the picture",
                ),
            ];
            frame::pair(ui, numbers, &mut self.field_group, input.new_group, auto)
        });
        if let Some(([w, h], group)) = sizes {
            let s = resized(&shape, [w / raster[0], h / raster[1]]);
            self.replace(actions, input, (i, &[s]), "reshape", group);
        }
        // Only along a side that repeats: the other distance says nothing.
        let repeat = shape.repeat;
        let [x, y] = repeat.map_or([0.0, 0.0], |r| r.step);
        let (along_x, along_y) = (repeat.is_some_and(|r| r.cols > 1), repeat.is_some_and(|r| r.rows > 1));
        let range = |size: f64| (-4.0 * size, 4.0 * size);
        let steps = block.field(ui, (1, 1), "every", |ui| {
            let numbers = [
                whole(
                    "every.x",
                    along_x.then_some(x * raster[0]),
                    range(raster[0]),
                    "From column to column, in pixels",
                ),
                whole(
                    "every.y",
                    along_y.then_some(y * raster[1]),
                    range(raster[1]),
                    "From row to row, in pixels",
                ),
            ];
            frame::pair(ui, numbers, &mut self.field_group, input.new_group, auto)
        });
        if let Some(([to_x, to_y], group)) = steps
            && let Some(r) = repeat
        {
            let step =
                [if along_x { to_x / raster[0] } else { x }, if along_y { to_y / raster[1] } else { y }];
            let s = Shape { repeat: Some(shapes::Repeat { step, ..r }), ..shape.clone() };
            self.replace(actions, input, (i, &[s]), "spacing", group);
        }
    }

    /// The picture (`texture`, `aspect` wide per high) in `area` with the shapes over it.
    #[allow(clippy::too_many_arguments)]
    pub fn canvas(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        texture: egui::TextureId,
        aspect: f32,
        raster: (u32, u32),
        input: &ShapeInputs<'_>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        self.follow(input);
        self.edited = None;
        let picture = self.view.picture(area, aspect);
        let painter = ui.painter_at(area);
        theme::checker(&painter, picture.intersect(area), 1.5);
        painter.image(texture, picture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        frame::picture_edge(&painter, picture);
        let to_screen = |p: [f64; 2]| {
            pos2(
                picture.min.x + p[0] as f32 * picture.width(),
                picture.min.y + p[1] as f32 * picture.height(),
            )
        };
        let to_surface = |p: Pos2| {
            [
                f64::from((p.x - picture.min.x) / picture.width().max(1.0)),
                f64::from((p.y - picture.min.y) / picture.height().max(1.0)),
            ]
        };
        let parsed = shapes::parse(input.text());
        let list = parsed.clone().unwrap_or_default();
        if self.selected.is_some_and(|i| i >= list.len()) {
            self.selected = None;
        }
        let tags = shapes::tags(&list);
        let editable = input.editable() && parsed.is_ok();

        let response = frame::canvas(ui, area, "shape_editor");
        if !editable || !frame::held(&response) {
            self.drag = None;
        }
        let menu_at = self.view.steer(ui, &response, area);
        let pointer = response.interact_pointer_pos().or_else(|| response.hover_pos());
        // Hit testing: handles of the selected shape first, then shapes, last drawn on top.
        let handles: Vec<(Grab, Pos2)> = self
            .selected
            .and_then(|i| list.get(i))
            .map(|s| {
                // A box's edge handles only where it is large enough on screen to tell them
                // from the corners.
                let [_, _, w, h] = s.geom.bounds();
                let roomy = !matches!(s.geom, Geom::Poly(_))
                    && w as f32 * picture.width() >= 40.0
                    && h as f32 * picture.height() >= 40.0;
                let mut h: Vec<(Grab, Pos2)> = s
                    .handles()
                    .into_iter()
                    .enumerate()
                    .filter(|(k, _)| matches!(s.geom, Geom::Poly(_)) || *k < 4 || roomy)
                    .map(|(k, p)| (Grab::Handle(k), to_screen(p)))
                    .collect();
                if let Some(a) = s.spacing_anchor() {
                    h.push((Grab::Spacing, to_screen(a)));
                }
                h
            })
            .unwrap_or_default();
        let instances = shapes::instances(&list);
        let hit_handle = |at: Pos2| {
            handles
                .iter()
                .map(|(g, p)| (*g, p.distance(at)))
                .filter(|(_, d)| *d <= GRAB)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(g, _)| g)
        };
        let hit_shape =
            |at: Pos2| instances.iter().rev().find(|i| i.geom.contains(to_surface(at))).map(|i| i.shape);

        if let Some(at) = menu_at
            && editable
            && self.drawing.is_empty()
        {
            // A handle may lie beside its shape.
            let handle = self.selected.filter(|_| hit_handle(at).is_some());
            self.selected = handle.or_else(|| hit_shape(at));
            if let Some(s) = self.selected.and_then(|i| list.get(i)) {
                self.tag = s.tag.clone();
            }
        }
        let typed = self.typing.has_keys(ui);
        let acts = self.shape_acts(input, &list);
        // While a polygon is drawn the menu is not about the shape selected before.
        let acts = acts.map(|a| if self.drawing.is_empty() { a } else { a.enabled(false) });
        if let Some(what) = self.view.menu(&response, &acts, auto) {
            self.run(what, input, &list, actions);
        }

        if editable {
            self.interact(
                ui,
                &response,
                pointer,
                input,
                &list,
                &hit_handle,
                &hit_shape,
                (&to_surface, &to_screen),
                raster,
                typed,
                actions,
            );
        }

        // Outlines, the selected shape's thicker; its copies' too.
        let hovered =
            if self.drag.is_none() && self.tool == Tool::Select { pointer.and_then(hit_shape) } else { None };
        for inst in &instances {
            let selected = self.selected == Some(inst.shape);
            let alpha = if selected || hovered == Some(inst.shape) { 255 } else { 190 };
            let width = if selected { 2.5 } else { 1.5 };
            let mut points: Vec<Pos2> = inst.geom.outline().into_iter().map(to_screen).collect();
            if let Some(first) = points.first().copied() {
                points.push(first);
            }
            painter.add(egui::Shape::line(points, Stroke::new(width, color(&tags, &inst.tag, alpha))));
        }
        for (i, s) in list.iter().enumerate() {
            let [x, y, w, h] = s.geom.bounds();
            let c = to_screen([x + w / 2.0, y + h / 2.0]);
            auto.add(format!("viewer.shape.{i}"), Rect::from_center_size(c, vec2(8.0, 8.0)), s.tag.clone());
        }
        for (grab, p) in handles.iter().copied() {
            let (id, fill) = match grab {
                Grab::Handle(k) => (format!("viewer.handle.{k}"), Color32::WHITE),
                _ => ("viewer.spacing".to_string(), theme::ACCENT),
            };
            let r = Rect::from_center_size(p, vec2(8.0, 8.0));
            if grab == Grab::Spacing {
                let pts =
                    vec![p + vec2(0.0, -6.0), p + vec2(6.0, 0.0), p + vec2(0.0, 6.0), p + vec2(-6.0, 0.0)];
                painter.add(egui::Shape::convex_polygon(pts, fill, Stroke::new(1.5, Color32::BLACK)));
            } else {
                painter.rect(
                    r,
                    egui::CornerRadius::ZERO,
                    fill,
                    Stroke::new(1.5, Color32::BLACK),
                    egui::StrokeKind::Middle,
                );
            }
            auto.add(id, r, "handle");
        }
        // The polygon being drawn, with a line to the pointer.
        if !self.drawing.is_empty() {
            let mut pts: Vec<Pos2> = self.drawing.iter().copied().map(to_screen).collect();
            if let Some(p) = response.hover_pos() {
                pts.push(p);
            }
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, theme::ACCENT)));
            if let Some(first) = self.drawing.first() {
                painter.circle_stroke(to_screen(*first), GRAB, Stroke::new(1.0, theme::ACCENT));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn interact(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        pointer: Option<Pos2>,
        input: &ShapeInputs<'_>,
        list: &[Shape],
        hit_handle: &dyn Fn(Pos2) -> Option<Grab>,
        hit_shape: &dyn Fn(Pos2) -> Option<usize>,
        (to_surface, to_screen): Convert<'_>,
        raster: (u32, u32),
        typed: bool,
        actions: &mut Vec<Action>,
    ) {
        // Where the button went down: by the time a drag registers, the pointer has moved.
        let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
        let typing = typed || ui.memory(|m| m.focused().is_some());
        if self.tool == Tool::Poly {
            self.draw_poly(ui, response, pointer, input, list, (to_surface, to_screen), typing, actions);
            return;
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(at) = origin
        {
            let from = to_surface(at);
            let existing = |grab: Grab, i: usize| Some((grab, i, list.get(i)?.clone()));
            let start = match self.tool {
                Tool::Select => match hit_handle(at) {
                    Some(grab) => self.selected.and_then(|i| existing(grab, i)),
                    None => hit_shape(at).and_then(|i| existing(Grab::Body, i)),
                },
                Tool::Rect | Tool::Ellipse => (list.len() < shapes::MAX_INSTANCES).then(|| {
                    let r = [from[0], from[1], 0.0, 0.0];
                    let geom = if self.tool == Tool::Rect { Geom::Rect(r) } else { Geom::Ellipse(r) };
                    (Grab::Create, list.len(), Shape { tag: self.tag.clone(), geom, repeat: None })
                }),
                Tool::Poly => None,
            };
            match start {
                Some((grab, index, original)) => {
                    self.selected = Some(index);
                    self.tag = original.tag.clone();
                    let expect = (grab != Grab::Create).then(|| line_of(&original));
                    let group = (input.new_group)();
                    self.drag = Some(Drag { grab, group, index, original, from, expect });
                }
                None if self.tool == Tool::Select => self.selected = None,
                None => {}
            }
        }
        // An edit from elsewhere (undo, Claude, the file) moved or removed the shape being
        // dragged: the drag ends rather than write over another shape.
        if self.drag.as_ref().is_some_and(|d| list.get(d.index).map(line_of) != d.expect) {
            self.drag = None;
        }
        let mut moved_to = None;
        if let Some(drag) = &mut self.drag
            && let Some(at) = pointer
            && response.dragged_by(egui::PointerButton::Primary)
        {
            let fine = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
            let p = to_surface(at);
            let d = [(p[0] - drag.from[0]) * fine, (p[1] - drag.from[1]) * fine];
            let mut s = drag.original.clone();
            let label = match drag.grab {
                Grab::Body => {
                    s.move_by(d);
                    "move shape"
                }
                Grab::Handle(k) => {
                    if let Some(h) = drag.original.handles().get(k) {
                        s.set_handle(k, [h[0] + d[0], h[1] + d[1]]);
                    }
                    "reshape"
                }
                Grab::Spacing => {
                    if let Some(a) = drag.original.spacing_anchor() {
                        s.set_spacing_to([a[0] + d[0], a[1] + d[1]]);
                    }
                    "spacing"
                }
                Grab::Create => {
                    let r = shapes::rect_from(drag.from, p);
                    s.geom = match s.geom {
                        Geom::Ellipse(_) => Geom::Ellipse(r),
                        _ => Geom::Rect(r),
                    };
                    "new shape"
                }
            };
            // A box only once the pointer has really moved: a click is not a shape.
            let moved = origin.is_some_and(|o| o.distance(at) >= MIN_DRAG);
            if drag.grab != Grab::Create || moved {
                drag.expect = Some(line_of(&s));
                moved_to = Some((drag.index, s, label, drag.group));
            }
        }
        if let Some((i, s, label, group)) = moved_to {
            self.replace(actions, input, (i, &[s]), label, Some(group));
        }
        if response.drag_stopped() {
            if self.drag.as_ref().is_some_and(|d| d.grab == Grab::Create) {
                self.tool = Tool::Select;
            }
            self.drag = None;
        }
        if response.clicked() && self.tool == Tool::Select {
            self.selected = pointer.and_then(hit_shape);
            if let Some(s) = self.selected.and_then(|i| list.get(i)) {
                self.tag = s.tag.clone();
            }
        }
        // Keys over the picture: arrows nudge by surface pixels, Delete removes.
        if let Some(i) = self.selected
            && response.hovered()
            && !typing
            && let Some(shape) = list.get(i)
        {
            let (dx, dy, delete) = ui.input_mut(|inp| {
                let d = crate::mapping::arrow_nudge(inp);
                let delete = inp.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    || inp.consume_key(egui::Modifiers::NONE, egui::Key::Backspace);
                (d.0, d.1, delete)
            });
            if delete {
                self.delete(i, input, actions);
            } else if dx != 0.0 || dy != 0.0 {
                let group = *self.nudge_group.get_or_insert_with(|| (input.new_group)());
                let mut s = shape.clone();
                s.move_by([dx / f64::from(raster.0.max(1)), dy / f64::from(raster.1.max(1))]);
                self.replace(actions, input, (i, &[s]), "nudge shape", Some(group));
            }
        }
        if !response.hovered() {
            self.nudge_group = None;
        }
    }

    /// The poly tool: clicks add points; a double click, Enter or a click on the first point
    /// closes the polygon, Escape drops it.
    #[allow(clippy::too_many_arguments)]
    fn draw_poly(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        pointer: Option<Pos2>,
        input: &ShapeInputs<'_>,
        list: &[Shape],
        (to_surface, to_screen): Convert<'_>,
        typing: bool,
        actions: &mut Vec<Action>,
    ) {
        let (enter, escape, back) = if response.hovered() && !typing {
            ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace),
                )
            })
        } else {
            (false, false, false)
        };
        if escape {
            self.drawing.clear();
            return;
        }
        if back {
            self.drawing.pop();
        }
        let mut close = enter || response.double_clicked();
        if response.clicked()
            && !response.double_clicked()
            && let Some(at) = pointer
        {
            let p = to_surface(at);
            let near_first = self.drawing.len() >= 3
                && self.drawing.first().is_some_and(|f| to_screen(*f).distance(at) <= GRAB);
            if near_first || self.drawing.len() >= shapes::MAX_POINTS {
                close = true;
            } else {
                self.drawing.push(p);
            }
        }
        if close && self.drawing.len() >= 3 && list.len() < shapes::MAX_INSTANCES {
            let shape = Shape {
                tag: self.tag.clone(),
                geom: Geom::Poly(std::mem::take(&mut self.drawing)),
                repeat: None,
            };
            self.selected = Some(list.len());
            self.tool = Tool::Select;
            self.replace(actions, input, (list.len(), &[shape]), "new shape", None);
        } else if close {
            self.drawing.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drag compares the line it wrote with the line read back from the text: they must be the
    /// same, or every drag would end after its first move.
    #[test]
    fn a_written_shape_reads_back_as_the_same_line() {
        let mut s = Shape { tag: "a".into(), geom: Geom::Rect([0.1, 0.2, 0.3, 0.4]), repeat: None };
        s.move_by([1.0 / 3.0, -2.0 / 7.0]);
        for shape in [s.clone(), Shape { geom: Geom::Ellipse([0.123456789, 0.5, 0.25, 1e-7]), ..s }] {
            let text = shapes::replace("# a comment\n", usize::MAX, std::slice::from_ref(&shape));
            let back = shapes::parse(&text).unwrap();
            assert_eq!(back.len(), 1);
            assert_eq!(line_of(&back[0]), line_of(&shape), "{text}");
        }
    }
}
