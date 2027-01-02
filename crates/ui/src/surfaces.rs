//! Editing a `tex.surface_mapper` in the viewer: the projector's picture with every surface
//! outlined in a colour of its own. A surface is one face of the object projected on.
//!
//! Tools in the strip at the left: **select** (click a surface to select it, drag it to move it,
//! drag its corners and points, or the small square in the middle of an edge to bend that edge; a
//! bent edge has two round handles of its own), **quad** (drag a box) and **path** (click the
//! points). The block under the picture holds the selected surface. **Part** shows the surface's input with a box
//! around the section it shows ([`part`]). A right click offers the actions as words.
//!
//! Every change goes through `penumbra_ops::surfaces` and rewrites only the line of the surface
//! it concerns. A text that does not parse is never written over: the last good outlines stay,
//! dimmed, and nothing can be edited until the text is right again.
//!
//! - `surfaces.rs`: the state, what can be done, the keys.
//! - [`canvas`]: the picture with the outlines and handles, and the mouse on it.
//! - [`controls`]: the strip, the row and the block.

mod canvas;
mod controls;
mod part;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Key, Modifiers, Pos2, Rect, Ui};
use penumbra_core::{GroupId, NodeId, ParamPath, Value};
use penumbra_graph::{Data, Network, NodeTypes, Op, Port};
use penumbra_ops::surfaces::{self, Kind, MAX_INPUTS, Order, Surface, Turn};
use penumbra_ops::tex::surface_mapper::{SURFACE_MAPPER, SURFACES};

use crate::Action;
use crate::frame::{Act, Typing, View, pressed_once};
use crate::icons::Icon;
use crate::params::Typed;

/// The groups of the strip: the tools, the grid.
pub const STRIP: &[usize] = &[3, 1];

/// The name new surfaces start from; the next ones count on.
const NEW_NAME: &str = "surface_1";
/// How far a copy lies from what it was copied from, in picture sizes.
const COPY_SHIFT: [f64; 2] = [0.02, 0.02];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Select,
    Quad,
    Path,
}

/// What the strip, the block, the menu and the keys do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Do {
    Tool(Tool),
    Grid,
    Part,
    WholePicture,
    /// Turns or mirrors the picture as one sees it.
    Turn(Turn),
    Hide,
    Order(Order),
    Duplicate,
    /// The surface, whatever point of it is selected.
    Delete,
    AddPoint,
    DeletePoint,
    Straighten,
}

/// A handle of the selected surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    /// A corner or a point.
    Point(usize),
    /// The middle of an edge.
    Middle(usize),
    /// One of the two Bezier handles of a bent edge.
    Bend(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Body,
    Handle(Handle),
    /// A new quad from where the button went down to the pointer.
    Create {
        input: usize,
    },
    /// The box of the part, or one of its corners (0 to 3) and sides (4 to 7).
    Part(Option<usize>),
}

struct Drag {
    grab: Grab,
    group: GroupId,
    /// The surface dragged; none yet while a new one is drawn.
    surface: Option<usize>,
    /// The text when the button went down; every move starts from it.
    original: String,
    /// The text as this drag left it. Another one means someone else changed it.
    expect: String,
    /// Where the button went down and where the pointer was last, on screen.
    from: Pos2,
    last: Pos2,
    /// How far it has moved, in picture sizes; less than the pointer while Shift is held.
    moved: [f64; 2],
}

/// The selected surface. The name finds it again when lines move, the index when it is renamed
/// from elsewhere (an undo).
#[derive(Clone, Debug)]
struct Selected {
    name: String,
    index: usize,
    /// How many surfaces there were.
    of: usize,
}

/// A surface as the canvas needs it, worked out once per text.
struct Shown {
    outline: Vec<[f64; 2]>,
    /// x, y, width, height.
    bounds: [f64; 4],
    color: [f32; 3],
    crossed: bool,
}

/// The last text that parsed, and what is wrong with the present one.
#[derive(Default)]
struct Scene {
    text: String,
    size: (u32, u32),
    list: Vec<Surface>,
    shown: Vec<Shown>,
    error: Option<String>,
}

impl Scene {
    fn new(text: &str, size: (u32, u32), last: &Scene) -> Self {
        let (list, error) = match surfaces::parse(text) {
            Ok(list) => (list, None),
            Err(e) => (last.list.clone(), Some(e)),
        };
        let shown = list
            .iter()
            .zip(surfaces::colors(&list))
            .map(|(s, color)| {
                let outline = s.outline(size);
                let bounds = s.bounds(size);
                Shown { outline, bounds, color, crossed: s.is_crossed() }
            })
            .collect();
        Scene { text: text.to_string(), size, list, shown, error }
    }

    /// The surface at `p`: the topmost visible one, else the topmost hidden one.
    fn hit(&self, p: [f64; 2]) -> Option<usize> {
        let at = |off: bool| {
            self.list
                .iter()
                .zip(&self.shown)
                .enumerate()
                .rev()
                .find_map(|(i, (s, shown))| (s.off == off && shown.contains(p)).then_some(i))
        };
        at(false).or_else(|| at(true))
    }
}

impl Shown {
    fn contains(&self, p: [f64; 2]) -> bool {
        let [x, y, w, h] = self.bounds;
        p[0] >= x && p[0] <= x + w && p[1] >= y && p[1] <= y + h && surfaces::inside(&self.outline, p)
    }
}

/// What the editor needs from the app.
pub struct SurfaceInputs<'a> {
    pub net: &'a Network,
    pub types: &'a NodeTypes,
    pub node: NodeId,
    /// The pictures of the nodes cooked for the viewers.
    pub outputs: &'a BTreeMap<NodeId, Vec<Data>>,
    pub can_edit: bool,
    pub new_group: &'a dyn Fn() -> GroupId,
}

impl SurfaceInputs<'_> {
    fn stored(&self, name: &str) -> Option<&Value> {
        let node = self.net.node(self.node)?;
        node.param(self.types.desc(&node.kind)?, name)
    }

    fn text(&self) -> &str {
        self.stored(SURFACES).and_then(Value::as_str).unwrap_or_default()
    }

    fn pattern(&self) -> bool {
        self.stored("pattern").and_then(Value::as_bool).unwrap_or(false)
    }

    fn path(&self, param: &str) -> Option<ParamPath> {
        format!("{}.{param}", self.net.path_of(self.node)?).parse().ok()
    }

    /// What is wired to `in<i>`.
    fn source(&self, i: usize) -> Option<Port> {
        self.net.node(self.node)?.inputs.get(i).copied().flatten().filter(|_| i < MAX_INPUTS)
    }

    /// The name of the node wired to `in<i>`.
    fn source_name(&self, i: usize) -> Option<&str> {
        Some(self.net.node(self.source(i)?.node)?.name.as_str())
    }

    /// The picture a new surface shows: the first wired one that no surface shows yet, else the
    /// selected surface's.
    fn next_input(&self, list: &[Surface], selected: Option<usize>) -> usize {
        let unused = |i: &usize| self.source(*i).is_some() && !list.iter().any(|s| s.input == *i);
        let like = selected.and_then(|i| list.get(i)).map_or(0, |s| s.input);
        (0..MAX_INPUTS).find(unused).unwrap_or(like)
    }
}

/// Whether `id` is a `tex.surface_mapper` (the viewer edits its surfaces).
pub fn is_surface_mapper(net: &Network, id: NodeId) -> bool {
    net.node(id).is_some_and(|n| n.kind == SURFACE_MAPPER)
}

pub struct SurfaceEditor {
    node: Option<NodeId>,
    tool: Tool,
    selected: Option<Selected>,
    handle: Option<Handle>,
    /// The selection comes from the dropdown, which also finds what others cover: a drag that
    /// starts on it moves it, whatever lies over it.
    from_list: bool,
    /// The part of the selected surface's input is being chosen.
    part: bool,
    drag: Option<Drag>,
    /// The picture and the controls around it: where the keys are the editor's.
    reach: Rect,
    /// Where the pointer was at the last choice from a dropdown.
    chosen_at: Option<Pos2>,
    /// The history group of the nudges in a row and the text the last one left.
    nudge: Option<(GroupId, String)>,
    /// The history group of a number being dragged.
    field_group: Option<GroupId>,
    /// The surface the fields are for, by its name.
    typing: Typing<String>,
    /// A field or an open list has the keys of this frame.
    keys_taken: bool,
    view: View,
    part_view: View,
    /// The points of a path being drawn, and whether the last one still follows the button.
    drawing: Vec<[f64; 2]>,
    placing: bool,
    /// The edge the menu was opened on and the place along it.
    spot: Option<(usize, f64)>,
    /// Whether the last double click did something: a third click belongs to it.
    doubled: bool,
    /// The name being typed, with the surface it is for.
    name: Option<(String, Typed)>,
    scene: Arc<Scene>,
    /// The text as the edits of this frame leave it; the network has them from the next frame on.
    edited: Option<String>,
    /// The text that made a quad a path by taking a corner, and what was selected then: the row says
    /// what became of the picture as long as both stand.
    now_path: Option<(String, Option<Handle>)>,
    /// The input shown for choosing a part, which has to cook for it.
    wants: Option<Port>,
}

impl Default for SurfaceEditor {
    fn default() -> Self {
        Self {
            node: None,
            tool: Tool::Select,
            selected: None,
            handle: None,
            from_list: false,
            part: false,
            drag: None,
            reach: Rect::NOTHING,
            chosen_at: None,
            nudge: None,
            field_group: None,
            typing: Typing::default(),
            keys_taken: false,
            view: View::default(),
            part_view: View::default(),
            drawing: Vec::new(),
            placing: false,
            spot: None,
            doubled: false,
            name: None,
            scene: Arc::default(),
            edited: None,
            now_path: None,
            wants: None,
        }
    }
}

impl SurfaceEditor {
    /// The viewer shows something else: nothing has to cook for the editor.
    pub fn close(&mut self) {
        self.wants = None;
    }

    /// The input to cook for the picture in part mode.
    pub fn wants(&self) -> Option<Port> {
        self.wants
    }

    /// Starts a frame: a node other than the last one starts fresh, the surfaces are read again
    /// when the text has changed, and what is selected is looked up in them.
    fn follow(&mut self, input: &SurfaceInputs<'_>, size: (u32, u32)) -> Arc<Scene> {
        if self.node != Some(input.node) {
            *self = Self { node: Some(input.node), ..Self::default() };
        }
        self.edited = None;
        let text = input.text();
        if self.scene.text != text || self.scene.size != size {
            self.scene = Arc::new(Scene::new(text, size, &self.scene));
        }
        let scene = self.scene.clone();
        if scene.error.is_some() {
            (self.drag, self.nudge) = (None, None);
            return scene;
        }
        let list = &scene.list;
        if let Some(s) = self.selected.take() {
            let by_name = list.iter().position(|o| o.name == s.name);
            let index = by_name.or_else(|| (s.of == list.len()).then_some(s.index));
            self.selected = index.and_then(|i| Self::pick(list, i));
        }
        let surface = self.selected.as_ref().and_then(|s| list.get(s.index));
        self.part &= surface.is_some();
        self.handle = self.handle.filter(|h| {
            surface.is_some_and(|s| match *h {
                Handle::Point(k) | Handle::Middle(k) => k < s.points.len(),
                Handle::Bend(k, _) => s.is_bent(k),
            })
        });
        scene
    }

    fn pick(list: &[Surface], index: usize) -> Option<Selected> {
        list.get(index).map(|s| Selected { name: s.name.clone(), index, of: list.len() })
    }

    /// Selects surface `index` of `list`, or nothing.
    fn select(&mut self, list: &[Surface], index: Option<usize>) {
        if index != self.index() {
            self.part = false;
        }
        self.selected = index.and_then(|i| Self::pick(list, i));
        self.handle = None;
        self.from_list = false;
        self.nudge = None;
    }

    fn index(&self) -> Option<usize> {
        self.selected.as_ref().map(|s| s.index)
    }

    /// The tool in hand. Without a surface there is nothing to select, so a drag draws the first
    /// one.
    fn tool(&self) -> Tool {
        let empty = self.scene.list.is_empty() && self.scene.error.is_none();
        if self.tool == Tool::Select && empty { Tool::Quad } else { self.tool }
    }

    fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.part = false;
        // Only the select tool shows the handles, and the keys act on what is shown.
        if tool != Tool::Select {
            self.handle = None;
        }
        self.drawing.clear();
        self.placing = false;
    }

    /// The text to edit: with the changes made earlier in this frame.
    fn text(&self, input: &SurfaceInputs<'_>) -> String {
        self.edited.clone().unwrap_or_else(|| input.text().to_string())
    }

    /// Writes `text` as an edit, unless it is what stands there.
    fn write(
        &mut self,
        input: &SurfaceInputs<'_>,
        actions: &mut Vec<Action>,
        label: &str,
        group: Option<GroupId>,
        text: String,
    ) {
        if self.text(input) == text {
            return;
        }
        let Some(param) = input.path(SURFACES) else { return };
        let ops = vec![Op::Set { param, value: Value::Text(text.clone()) }];
        actions.push(Action::Edit { ops, label: label.into(), group });
        self.edited = Some(text);
    }

    /// Writes the text `change` makes of the present one; says why when it cannot.
    fn change(
        &mut self,
        input: &SurfaceInputs<'_>,
        actions: &mut Vec<Action>,
        label: &str,
        group: Option<GroupId>,
        change: impl FnOnce(&str) -> Result<String, String>,
    ) -> bool {
        match change(&self.text(input)) {
            Ok(text) => {
                self.write(input, actions, label, group, text);
                true
            }
            Err(e) => {
                actions.push(Action::Message(e));
                false
            }
        }
    }

    /// Selects surface `index` of the text as edited in this frame.
    fn select_new(&mut self, input: &SurfaceInputs<'_>, index: usize) {
        let list = surfaces::parse(&self.text(input)).unwrap_or_default();
        self.select(&list, Some(index));
    }

    /// Adds `surface` in front of the others and selects it.
    fn add(&mut self, input: &SurfaceInputs<'_>, surface: &Surface, actions: &mut Vec<Action>) {
        let mut at = None;
        self.change(input, actions, "new surface", None, |text| {
            let (text, index) = surfaces::add(text, surface)?;
            at = Some(index);
            Ok(text)
        });
        if let Some(index) = at {
            self.select_new(input, index);
        }
        self.set_tool(Tool::Select);
    }

    fn run(&mut self, what: Do, input: &SurfaceInputs<'_>, scene: &Scene, actions: &mut Vec<Action>) {
        let list = &scene.list;
        match what {
            Do::Tool(tool) => self.set_tool(tool),
            Do::Grid => {
                if let Some(param) = input.path("pattern") {
                    let value = Value::Bool(!input.pattern());
                    actions.push(Action::edit(vec![Op::Set { param, value }]));
                }
            }
            Do::Part => {
                let on = !self.part;
                self.set_tool(Tool::Select);
                (self.part, self.handle) = (on, None);
            }
            _ => {
                if let Some((i, surface)) = self.index().and_then(|i| Some((i, list.get(i)?))) {
                    self.run_on(what, (i, surface), input, scene, actions);
                }
            }
        }
        // A nudge after something else is a step of its own.
        self.nudge = None;
    }

    /// What is done to the surface `i`.
    fn run_on(
        &mut self,
        what: Do,
        (i, surface): (usize, &Surface),
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        actions: &mut Vec<Action>,
    ) {
        match what {
            Do::Tool(_) | Do::Grid | Do::Part => {}
            Do::WholePicture => {
                self.change(input, actions, "part", None, |t| {
                    surfaces::edit(t, i, |s| s.part = [0.0, 0.0, 1.0, 1.0])
                });
            }
            Do::Turn(by) => {
                let label = if by.is_mirrored() { "mirror picture" } else { "turn picture" };
                self.change(input, actions, label, None, |t| {
                    surfaces::edit(t, i, |s| s.turn_picture(by, scene.size))
                });
            }
            Do::Hide => {
                let off = !surface.off;
                let label = if off { "hide" } else { "show" };
                self.change(input, actions, label, None, |t| surfaces::edit(t, i, |s| s.off = off));
            }
            Do::Order(order) => {
                self.change(input, actions, "order", None, |t| surfaces::reorder(t, i, order));
            }
            Do::Duplicate => {
                let mut copy = None;
                self.change(input, actions, "duplicate", None, |t| {
                    let (text, new) = surfaces::duplicate(t, i, COPY_SHIFT)?;
                    copy = Some(new);
                    Ok(text)
                });
                if let Some(copy) = copy {
                    self.select_new(input, copy);
                }
            }
            Do::Delete => {
                if self.change(input, actions, "delete surface", None, |t| surfaces::delete(t, i)) {
                    self.select(&scene.list, None);
                }
            }
            Do::AddPoint => {
                let Some((edge, t)) = self.spot.take() else { return };
                let mut new = None;
                self.change(input, actions, "new point", None, |text| {
                    surfaces::edit(text, i, |s| new = s.insert_point(edge, t))
                });
                self.handle = new.map(Handle::Point);
            }
            Do::DeletePoint => {
                let Some(Handle::Point(k)) = self.handle else { return };
                let mut left = None;
                self.change(input, actions, "delete point", None, |text| {
                    surfaces::edit(text, i, |s| {
                        left = s.delete_point(k, scene.size).then_some(s.points.len())
                    })
                });
                if let Some(left) = left {
                    // The next one of the outline, so that Delete again goes on there.
                    self.handle = Some(Handle::Point(if k < left { k } else { 0 }));
                    if surface.kind == Kind::Quad {
                        self.now_path = Some((self.text(input), self.handle));
                    }
                }
            }
            Do::Straighten => {
                let Some(edge) = self.edge(Some(surface)) else { return };
                self.change(input, actions, "straight edge", None, |text| {
                    surfaces::edit(text, i, |s| s.straighten(edge))
                });
                self.handle = None;
            }
        }
    }

    /// The bent edge that is selected or that the menu was opened on.
    fn edge(&self, surface: Option<&Surface>) -> Option<usize> {
        let edge = match self.handle {
            Some(Handle::Middle(k) | Handle::Bend(k, _)) => k,
            Some(Handle::Point(_)) => return None,
            None => self.spot?.0,
        };
        surface.filter(|s| s.is_bent(edge)).map(|_| edge)
    }

    fn can_delete_point(&self, surface: Option<&Surface>) -> bool {
        matches!(self.handle, Some(Handle::Point(_))) && surface.is_some_and(|s| s.points.len() > 3)
    }

    /// What the Delete key does: it takes the selected point, straightens the selected bent edge, and
    /// takes the whole surface when nothing smaller is selected or a shape of three points would lose
    /// one.
    fn on_delete(&self, surface: Option<&Surface>) -> Option<Do> {
        surface.filter(|_| !self.part)?;
        Some(match self.handle {
            Some(Handle::Point(_)) if self.can_delete_point(surface) => Do::DeletePoint,
            Some(Handle::Middle(_) | Handle::Bend(..)) if self.edge(surface).is_some() => Do::Straighten,
            _ => Do::Delete,
        })
    }

    /// The Delete key as the name of `what`'s key, if it does that now.
    fn delete_key(&self, what: Do, surface: Option<&Surface>) -> &'static str {
        if self.on_delete(surface) == Some(what) { "Del" } else { "" }
    }

    /// The actions on the selected surface: those beside its fields (the part, then turn and
    /// mirror), then those in the first line of the block.
    fn acts(
        &self,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
    ) -> ([Act<'static, Do>; 4], [Act<'static, Do>; 5]) {
        let index = self.index();
        let surface = index.and_then(|i| scene.list.get(i));
        let on = input.can_edit && scene.error.is_none() && surface.is_some() && self.drawing.is_empty();
        let front = index.is_some_and(|i| i + 1 >= scene.list.len());
        let back = index == Some(0);
        let hidden = surface.is_some_and(|s| s.off);
        let (eye, show) = if hidden { (Icon::EyeOff, "Show") } else { (Icon::Eye, "Hide") };
        let show_tip = if hidden { "Hidden. Shows it again" } else { "Hides it on the projector" };
        let part = "Chooses the part of the picture this surface shows. Again: back to the surfaces";
        let delete = "Deletes the surface, whatever corner or point of it is selected";
        (
            [
                Act::new(Do::Part, "part", Icon::Crop, "Part of the picture", part)
                    .key("P")
                    .on(self.part)
                    // Back to the surfaces it goes always: that changes nothing in the project.
                    .enabled(on || self.part),
                Act::new(
                    Do::Turn(Turn::CLOCKWISE),
                    "turn",
                    Icon::Turn,
                    "Turn the picture by 90\u{b0}",
                    "Turns the picture on the surface clockwise by 90\u{b0}",
                )
                .key("T")
                .enabled(on),
                Act::new(
                    Do::Turn(Turn::MIRROR_LEFT_RIGHT),
                    "mirror.left_right",
                    Icon::MirrorLeftRight,
                    "Mirror left to right",
                    "Mirrors the picture on the surface left to right",
                )
                .key("M")
                .enabled(on),
                Act::new(
                    Do::Turn(Turn::MIRROR_TOP_BOTTOM),
                    "mirror.top_bottom",
                    Icon::MirrorTopBottom,
                    "Mirror top to bottom",
                    "Mirrors the picture on the surface top to bottom",
                )
                .key("Shift+M")
                .enabled(on),
            ],
            [
                Act::new(Do::Hide, "hide", eye, show, show_tip).key("H").on(on && hidden).enabled(on),
                Act::new(
                    Do::Order(Order::Forward),
                    "forward",
                    Icon::Forward,
                    "Forward",
                    "Further to the front. With Shift to the very front",
                )
                .key("Page Up")
                .enabled(on && !front),
                Act::new(
                    Do::Order(Order::Backward),
                    "backward",
                    Icon::Backward,
                    "Backward",
                    "Further to the back. With Shift to the very back",
                )
                .key("Page Down")
                .enabled(on && !back),
                Act::new(Do::Duplicate, "duplicate", Icon::Duplicate, "Duplicate", "Adds a copy beside it")
                    .key("Ctrl+D")
                    .enabled(on),
                Act::new(Do::Delete, "delete", Icon::Remove, "Delete", delete)
                    .key(self.delete_key(Do::Delete, surface))
                    .enabled(on),
            ],
        )
    }

    /// The right-click menu: what concerns the point or edge clicked, then the surface.
    fn menu_acts(&self, input: &SurfaceInputs<'_>, scene: &Scene) -> Vec<Act<'static, Do>> {
        let surface = self.index().and_then(|i| scene.list.get(i));
        let ([part, turn, across, down], [hide, forward, backward, duplicate, delete]) =
            self.acts(input, scene);
        let on = input.can_edit && scene.error.is_none() && surface.is_some() && self.drawing.is_empty();
        if self.part {
            let whole = surface.is_some_and(|s| s.part != [0.0, 0.0, 1.0, 1.0]);
            let all = Act::new(
                Do::WholePicture,
                "whole_picture",
                Icon::Picture,
                "Show the whole picture",
                "The box back around all of it",
            );
            return vec![all.enabled(on && whole), part];
        }
        let path = surface.is_some_and(|s| s.kind == Kind::Path);
        let on_point = matches!(self.handle, Some(Handle::Point(_)));
        let joins = if path {
            "Joins its edges"
        } else {
            "Joins its edges. The quad becomes a path: its picture fills the box around the shape"
        };
        vec![
            Act::new(Do::AddPoint, "point.add", Icon::Path, "Add a point here", "Splits the edge")
                .key("double click")
                .enabled(on && path && self.spot.is_some() && !on_point),
            Act::new(Do::DeletePoint, "point.delete", Icon::Remove, "Delete the point", joins)
                .key(self.delete_key(Do::DeletePoint, surface))
                .enabled(on && self.can_delete_point(surface)),
            Act::new(Do::Straighten, "straighten", Icon::Rect, "Straighten the edge", "Takes its bend away")
                .key(self.delete_key(Do::Straighten, surface))
                .enabled(on && self.edge(surface).is_some()),
            hide,
            forward,
            backward,
            part,
            turn,
            across,
            down,
            duplicate,
            delete,
        ]
    }

    /// The keys over the picture and its controls. Without the right to edit only those that change
    /// nothing in the project; `on_picture` is whether the pointer is over the picture itself, where
    /// alone Delete counts.
    #[allow(clippy::too_many_arguments)]
    fn keys(
        &mut self,
        ui: &Ui,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        px: [f64; 2],
        on_picture: bool,
        actions: &mut Vec<Action>,
    ) {
        let list = &scene.list;
        let pressed = |m: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(m, key));
        let once = |m: Modifiers, key: Key| ui.input_mut(|i| pressed_once(i, m, key));
        let editable = input.can_edit && scene.error.is_none();
        if self.tool() == Tool::Path && editable {
            return;
        }
        // Left alone when there is nothing to take back, so that a window over the editor can close.
        if self.can_escape() && pressed(Modifiers::NONE, Key::Escape) {
            self.escape(scene);
            return;
        }
        if !editable {
            if self.part && once(Modifiers::NONE, Key::P) {
                self.part = false;
            }
            return;
        }
        // The others wait for the end of a drag.
        if self.drag.is_some() || self.index().is_none() {
            return;
        }
        let (beside, line) = self.acts(input, scene);
        let enabled = |what: Do| beside.iter().chain(&line).any(|a| a.what == what && a.is_enabled());
        let turn = Do::Turn;
        // Shift before none: `consume_key` lets a key without modifiers match with Shift too.
        // One press turns, hides or copies once, however long it is held. The order goes on.
        let keys = [
            (Modifiers::COMMAND, Key::D, Do::Duplicate, Do::Duplicate),
            (Modifiers::NONE, Key::H, Do::Hide, Do::Hide),
            (Modifiers::NONE, Key::P, Do::Part, Do::Part),
            (Modifiers::NONE, Key::T, turn(Turn::CLOCKWISE), turn(Turn::CLOCKWISE)),
            (Modifiers::SHIFT, Key::M, turn(Turn::MIRROR_TOP_BOTTOM), turn(Turn::MIRROR_TOP_BOTTOM)),
            (Modifiers::NONE, Key::M, turn(Turn::MIRROR_LEFT_RIGHT), turn(Turn::MIRROR_LEFT_RIGHT)),
            (Modifiers::SHIFT, Key::PageUp, Do::Order(Order::Front), Do::Order(Order::Forward)),
            (Modifiers::SHIFT, Key::PageDown, Do::Order(Order::Back), Do::Order(Order::Backward)),
            (Modifiers::NONE, Key::PageUp, Do::Order(Order::Forward), Do::Order(Order::Forward)),
            (Modifiers::NONE, Key::PageDown, Do::Order(Order::Backward), Do::Order(Order::Backward)),
        ];
        for (modifiers, key, what, like) in keys {
            let order = matches!(what, Do::Order(_));
            if (if order { pressed(modifiers, key) } else { once(modifiers, key) }) && enabled(like) {
                self.run(what, input, scene, actions);
                return;
            }
        }
        // Taken beside the picture as well, so that nothing else acts on them there.
        let delete = [Key::Delete, Key::Backspace].map(|key| once(Modifiers::NONE, key)).contains(&true);
        if delete && on_picture {
            let surface = self.index().and_then(|i| list.get(i));
            if let Some(what) = self.on_delete(surface) {
                self.run(what, input, scene, actions);
            }
            return;
        }
        let (dx, dy) = ui.input_mut(crate::mapping::arrow_nudge);
        if dx != 0.0 || dy != 0.0 {
            self.nudge(input, scene, [dx * px[0], dy * px[1]], actions);
        }
    }

    /// Whether [`Self::escape`] has something to take back.
    fn can_escape(&self) -> bool {
        !self.drawing.is_empty()
            || self.tool != Tool::Select
            || self.part
            || self.handle.is_some()
            || self.index().is_some()
    }

    /// Escape takes back one thing: the points of a path being drawn, a tool, the part, the handle, the
    /// selection.
    fn escape(&mut self, scene: &Scene) {
        if !self.drawing.is_empty() {
            self.set_tool(Tool::Path);
        } else if self.tool != Tool::Select {
            self.set_tool(Tool::Select);
        } else if self.part {
            self.part = false;
        } else if self.handle.is_some() {
            self.handle = None;
        } else {
            self.select(&scene.list, None);
        }
    }

    /// Moves what is selected by `d` (picture sizes). The nudges in a row are one undo step.
    fn nudge(&mut self, input: &SurfaceInputs<'_>, scene: &Scene, d: [f64; 2], actions: &mut Vec<Action>) {
        let last = self.nudge.take().filter(|(_, text)| text == input.text());
        let group = last.map_or_else(|| (input.new_group)(), |(group, _)| group);
        let grab = match self.handle {
            _ if self.part => Grab::Part(None),
            Some(h) => Grab::Handle(h),
            None => Grab::Body,
        };
        let Some(i) = self.index().filter(|i| *i < scene.list.len()) else { return };
        self.change(input, actions, "nudge", Some(group), |t| surfaces::edit(t, i, |s| shift(s, grab, d)));
        self.nudge = Some((group, self.text(input)));
    }
}

/// Moves what `grab` holds of `s` by `d`.
fn shift(s: &mut Surface, grab: Grab, d: [f64; 2]) {
    let to = |p: [f64; 2]| [p[0] + d[0], p[1] + d[1]];
    match grab {
        Grab::Body => s.move_by(d),
        Grab::Handle(Handle::Point(k)) => {
            if let Some(p) = s.points.get(k) {
                s.set_point(k, to(p.at));
            }
        }
        Grab::Handle(Handle::Middle(k)) => {
            if let Some(p) = s.edge_point(k, 0.5) {
                s.bend_through(k, to(p));
            }
        }
        Grab::Handle(Handle::Bend(k, j)) => {
            if let Some(p) = s.controls(k).and_then(|c| c.get(j + 1).copied()) {
                s.set_handle(k, j, to(p));
            }
        }
        Grab::Part(handle) => s.part = part::moved(s.part, handle, d),
        Grab::Create { .. } => {}
    }
}
