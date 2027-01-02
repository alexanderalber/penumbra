//! The node editor: nodes with live thumbnails, wires coloured by data type, cook time as tint. Own
//! code rather than `egui-snarl`: the network snapshot is the only graph, so there is nothing to
//! keep in sync, and every node, port and wire gets an automation id.
//!
//! Mouse: left-drag a node moves it (with the selection), left-drag on empty space selects by
//! box, right- or middle-drag pans, the wheel zooms, right-click on a node opens its menu, on a
//! wire or binding line one to delete it, on empty space the editor's options; a double-click on
//! empty space (or Tab) the "add node" dialog
//! ([`crate::add_dialog`]), a double-click on a component enters it (on other nodes it does
//! nothing; pinning to the viewer is in the node menu), a double-click on a note edits its text
//! in place. Drag from an output to an input
//! connects; dragging a connected input picks its wire up (drop on nothing to disconnect).
//! Ports are named beside them on nodes with several, and a tooltip says what each holds.
//! Keys: Tab adds a node, Delete deletes, F frames, L arranges ([`crate::arrange`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use egui::emath::GuiRounding as _;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use penumbra_core::{GroupId, Name, NodeId, NodePath, ParamPath, Value};
use penumbra_graph::{Data, DataKind, Network, NodeDesc, NodeStatus, NodeTypes, Op};

use crate::add_dialog::{AddDialog, Outcome};
use crate::automation;
use crate::layout::{Layout, NODE_SIZE, View, ZOOM};
use penumbra_ops::chan::controls::ButtonId;

use crate::node_controls::{self, Control};
use crate::textures::Textures;
use crate::wires::{self, Ends, Route, flatten, wire_points};
use crate::{Action, theme};

const HEADER: f32 = 20.0;
/// Below this zoom a node's header has no text, badges or `?`.
const HEADER_TEXT_ZOOM: f32 = 0.35;
const PORT_R: f32 = 5.0;
/// Pick radius of a port, in points.
const PORT_PICK: f32 = 11.0;
/// Text size in a note, in graph units: larger than a node's name, since a note is there to be read.
/// Tuned for Inter so existing fixed-height notes do not clip their last line.
const NOTE_TEXT: f32 = 14.5;

/// The keys that turn show mode on (Ctrl+Shift+L), beside the entry in the canvas menu.
pub const SHOW_MODE_KEYS: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT), Key::L);

/// The tooltip lines of a component with `count` nodes in error inside it, `first` the first
/// of them in path order: that node's path and error, and how many more there are.
fn error_inside_lines(input: &Inputs<'_>, first: NodeId, count: usize) -> String {
    let at = input.net.path_of(first).map_or_else(String::new, |p| p.to_string());
    let error = input.status.get(&first).and_then(|s| s.error.as_deref()).unwrap_or_default();
    let mut text = format!("\nerror from {at} inside: {}", error.trim_end());
    match count {
        0 | 1 => {}
        2 => text.push_str("\nand 1 more node inside with an error"),
        n => text.push_str(&format!("\nand {} more nodes inside with an error", n - 1)),
    }
    text
}

/// What the editor needs from the app each frame.
pub struct Inputs<'a> {
    pub net: &'a Network,
    pub types: &'a NodeTypes,
    pub status: &'a std::collections::BTreeMap<NodeId, NodeStatus>,
    /// Each component with nodes in error inside it, at any depth (`ViewFrame::errors_inside`).
    pub errors_inside: &'a std::collections::BTreeMap<NodeId, Vec<NodeId>>,
    pub outputs: &'a std::collections::BTreeMap<NodeId, Vec<Data>>,
    /// The nodes whose picture is drawn (up to date, see `ViewFrame::pictures`); others show
    /// none rather than an outdated one.
    pub pictures: &'a BTreeSet<NodeId>,
    pub thumbnail_mode: penumbra_graph::ThumbnailMode,
    /// Cook passes between two thumbnail cooks of a node (`ViewFrame::thumbnail_every`).
    pub thumbnail_every: u32,
    /// The show clock's frame rate, to name thumbnail rates in Hz.
    pub fps: f64,
    /// The bar under a single channel's value (`EditorOptions::chan_bars`).
    pub chan_bars: bool,
    /// Every binding as a line (`EditorOptions::binding_lines`), not only those of the
    /// selected or hovered nodes.
    pub binding_lines: bool,
    /// The viewer's node and output, drawn behind the network (`EditorOptions::viewer_background`).
    pub backdrop: Option<(NodeId, u32)>,
    pub can_edit: bool,
    pub viewer: Option<NodeId>,
    /// Output slot shown in the viewer, so the Eclipse viewer wire originates from that port.
    pub viewer_output: u32,
    /// Nodes to outline: touched by the change-log entry under the pointer.
    pub highlight: &'a BTreeSet<NodeId>,
    /// Nodes touched by recent edits from Claude or the file, with the time of the edit.
    pub recent: &'a HashMap<NodeId, Instant>,
    pub now: Instant,
    /// Names of the component files on offer in the add dialog.
    pub library: &'a [crate::add_dialog::Offered],
    /// A fresh history group: one slider drag on a node body is one undo step.
    pub new_group: &'a dyn Fn() -> GroupId,
}

enum Drag {
    None,
    Nodes,
    /// A wire from an output; `detached` is the input it was picked up from.
    FromOutput {
        from: (NodeId, u32),
        detached: Option<(NodeId, u32)>,
    },
    /// A wire from an unconnected input, looking for an output.
    FromInput {
        to: (NodeId, u32),
    },
    Box {
        start: Pos2,
    },
}

pub struct Editor {
    /// Changed only through [`Editor::select`].
    selection: BTreeSet<NodeId>,
    drag: Drag,
    add_menu: Option<AddDialog>,
    /// Radial family wheel (`Hold A` or `Shift+Tab`), opening the add dialog on the picked tab.
    wheel: Option<crate::wheel::FamilyWheel>,
    /// The tab the add dialog showed last, by its key.
    add_tab: String,
    /// The library shelf the add dialog showed last.
    add_shelf: crate::add_dialog::ShelfChoice,
    /// Nodes whose thumbnail the user paused: never cooked for, shown only while current.
    pub paused: BTreeSet<NodeId>,
    frame_request: bool,
    /// The canvas rect of the last frame, for `ui.arrange` and framing from outside.
    pub canvas: Rect,
    /// Output port position of the node currently shown in the Viewer (for the Eclipse viewer wire).
    pub viewer_port: Option<Pos2>,
    /// The node under the pointer in the last frame, whose binding lines show.
    hovered: Option<NodeId>,
    /// The node the add dialog replaces ("Replace node..." in the node menu) instead of adding.
    replacing: Option<NodeId>,
    /// The wire or binding line under the pointer in the last frame, drawn brighter.
    hovered_wire: Option<WireKey>,
    /// The wire the open context menu is about; `None`: the editor's options.
    menu_wire: Option<WireKey>,
    /// The wires of the level shown, routed in graph units, kept while nothing moves.
    routes: RouteCache,
    /// The control on a node body the primary button went down on, until it goes up.
    body_press: Option<node_controls::Press>,
    /// The note whose size is being dragged.
    resize: Option<NoteResize>,
    /// The note whose text is being written on the canvas.
    note_edit: Option<NoteEdit>,
}

/// Writing a note's text in place: the text so far, whether the text field has had the focus,
/// frames without it before that, and whether the note was drawn this frame.
struct NoteEdit {
    node: NodeId,
    text: String,
    had_focus: bool,
    waited: u32,
    shown: bool,
}

/// A drag of a note's resize handle: one history group, the size it started from, how far the
/// pointer moved (graph units) and the size last sent.
struct NoteResize {
    node: NodeId,
    group: GroupId,
    start: Vec2,
    moved: Vec2,
    sent: Vec2,
}

/// A node's body control as drawn this frame: the control, held by the pointer, hovered.
struct Shown {
    control: Control,
    line: String,
    pressed: bool,
    hovered: bool,
    active: bool,
}

/// Routes for one arrangement of wires and nodes, recomputed when either changes. While nodes
/// are dragged, the wires they move are routed each on its own (quick). Once they rest, those
/// are routed with care, keeping off the other wires; on a large level that takes a few hundred
/// milliseconds, so it runs on a thread of its own and the quick routes stand in meanwhile.
/// A wire whose ends stayed put keeps its route, so moving a node leaves the wires of others
/// where they were; it is routed anew only when a moved node now lies across it.
#[derive(Default)]
struct RouteCache {
    key: Option<RouteKey>,
    routes: Vec<Route>,
    /// The careful routing running, for the arrangement in its key.
    pending: Option<(RouteKey, std::sync::mpsc::Receiver<Vec<Route>>)>,
    /// The last careful routes, with their wires and nodes: what unchanged wires keep.
    base: Option<(Vec<Ends>, Vec<Rect>, Vec<Route>)>,
}

/// Wires, nodes and whether the routes are quick ones.
type RouteKey = (Vec<Ends>, Vec<Rect>, bool);

impl RouteCache {
    fn get(&mut self, ctx: &egui::Context, wires: &[Ends], nodes: &[Rect], quick: bool) -> &[Route] {
        let same = |k: &RouteKey| k.0.as_slice() == wires && k.1.as_slice() == nodes;
        // A careful result that arrived, if it is still for what is shown.
        if let Some((key, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(routes) => {
                    if !quick && same(key) {
                        self.routes = routes;
                        self.key = Some((wires.to_vec(), nodes.to_vec(), false));
                        self.base = Some((wires.to_vec(), nodes.to_vec(), self.routes.clone()));
                    }
                    self.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        match self.key.as_ref().filter(|k| same(k)) {
            // Careful routes for this arrangement are the best there is; quick ones are what
            // a drag wants.
            Some((_, _, false)) => return &self.routes,
            Some(_) if quick => return &self.routes,
            Some(_) => {}
            None => {
                let keep = self.keep(wires, nodes);
                self.routes = wires
                    .iter()
                    .zip(keep)
                    .map(|(w, kept)| {
                        kept.unwrap_or_else(|| wires::wire_route(w.a, w.b, w.from, w.to, nodes, 1.0))
                    })
                    .collect();
                self.key = Some((wires.to_vec(), nodes.to_vec(), true));
                if quick {
                    return &self.routes;
                }
            }
        }
        // The quick routes stand in; a careful run starts unless one is under way (one at a
        // time: a stale run finishes, and the next frame starts the one for now).
        if self.pending.is_none() {
            let keep = self.keep(wires, nodes);
            let (tx, rx) = std::sync::mpsc::channel();
            let (w, n, k) = (wires.to_vec(), nodes.to_vec(), keep.clone());
            let repaint = ctx.clone();
            let started = std::thread::Builder::new().name("wire routes".into()).spawn(move || {
                let routes = wires::route_around(&w, &n, &k);
                // The editor may be gone; then nobody waits for the routes.
                let _ = tx.send(routes);
                repaint.request_repaint();
            });
            match started {
                Ok(_) => self.pending = Some(((wires.to_vec(), nodes.to_vec(), false), rx)),
                Err(e) => {
                    log::warn!("routing wires on a thread: {e}; routing here");
                    self.routes = wires::route_around(wires, nodes, &keep);
                    self.key = Some((wires.to_vec(), nodes.to_vec(), false));
                    self.base = Some((wires.to_vec(), nodes.to_vec(), self.routes.clone()));
                }
            }
        }
        &self.routes
    }

    /// For each wire, the careful route it keeps: one with the same ends was routed with care,
    /// and no node that moved or came since lies across it.
    fn keep(&self, wires: &[Ends], nodes: &[Rect]) -> Vec<Option<Route>> {
        let Some((was_wires, was_nodes, routes)) = &self.base else {
            return vec![None; wires.len()];
        };
        let moved: Vec<Rect> = nodes.iter().filter(|r| !was_nodes.contains(r)).copied().collect();
        wires
            .iter()
            .map(|w| {
                let i = was_wires.iter().position(|was| was == w)?;
                let route = routes.get(i)?;
                (!wires::runs_through(route, &moved)).then(|| route.clone())
            })
            .collect()
    }
}

/// A line on the canvas that a right-click can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WireKey {
    /// The wire into this input (node and slot).
    Input((NodeId, u32)),
    /// The binding lines from a source to a reader (as shown on this level).
    Binding((NodeId, NodeId)),
}

/// Pick distance of a wire, in points at zoom 1.
const WIRE_PICK: f32 = 5.0;

/// One port on screen. A component's ports stand for its input and output nodes: `target` is
/// the node and slot a wire really connects to.
struct PortGeo {
    pos: Pos2,
    /// The same place in graph units.
    at: Pos2,
    kind: DataKind,
    target: (NodeId, u32),
    name: String,
    /// What the port holds or wants, from the node type; empty for a component's ports.
    doc: String,
    /// Reads its source's previous result (dashed wire).
    previous: bool,
}

/// One node's geometry on screen.
struct Geo {
    id: NodeId,
    rect: Rect,
    /// The same rect in graph units.
    graph: Rect,
    inputs: Vec<PortGeo>,
    outputs: Vec<PortGeo>,
    comp: bool,
    /// A note ([`penumbra_ops::note`]): sized by its params, drawn as text, no obstacle for wires.
    note: bool,
}

fn find_port(geos: &[Geo], is_input: bool, target: (NodeId, u32)) -> Option<&PortGeo> {
    geos.iter()
        .flat_map(|g| if is_input { g.inputs.iter() } else { g.outputs.iter() })
        .find(|p| p.target == target)
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            selection: BTreeSet::new(),
            drag: Drag::None,
            add_menu: None,
            wheel: None,
            add_tab: "tex".into(),
            add_shelf: Default::default(),
            paused: BTreeSet::new(),
            frame_request: true,
            canvas: Rect::NOTHING,
            viewer_port: None,
            hovered: None,
            replacing: None,
            hovered_wire: None,
            menu_wire: None,
            routes: RouteCache::default(),
            body_press: None,
            resize: None,
            note_edit: None,
        }
    }
}

fn to_screen(canvas: Rect, view: View, p: Pos2) -> Pos2 {
    canvas.min + (p.to_vec2() - view.origin) * view.zoom
}

fn to_graph(canvas: Rect, view: View, p: Pos2) -> Pos2 {
    ((p - canvas.min) / view.zoom + view.origin).to_pos2()
}

/// Body height of a node in graph units: a 16:9 picture for textures and for the plot of a node
/// with many samples per channel ([`NodeDesc::sampled`]), a value line otherwise, tall enough for
/// its ports (`ports`: the most shown on one side; a run of inputs shows only some).
fn body_height(desc: Option<&NodeDesc>, ports: usize) -> f32 {
    let Some(d) = desc else { return 28.0 };
    let ports = ports as f32;
    let content = if node_controls::has_control(&d.kind) {
        node_controls::BODY
    } else if d.sampled
        || d.outputs.first().is_some_and(|o| matches!(o.kind, DataKind::Tex | DataKind::Geo | DataKind::Mat))
    {
        NODE_SIZE.x * 9.0 / 16.0
    } else if d.container {
        56.0
    } else {
        28.0
    };
    content.max(ports * 16.0 + 8.0)
}

fn port_y(top: f32, height: f32, i: usize, n: usize) -> f32 {
    top + height * (i as f32 + 1.0) / (n as f32 + 1.0)
}

/// A free node name for `kind` among the children of `level`: `noise1`, `noise2`, ...
/// (`time_machine1` for `tex.time_machine`).
pub fn fresh_name(net: &Network, level: Option<NodeId>, kind: &str) -> String {
    let base: String = kind
        .rsplit('.')
        .next()
        .unwrap_or(kind)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let base = match base.as_str() {
        "" => "node".to_string(),
        // `comp.base` makes `group1` (`comp1` reads like a composite).
        "base" => "group".to_string(),
        _ => base,
    };
    let taken: BTreeSet<&str> = net.children(level).map(|n| n.name.as_str()).collect();
    (1..).map(|i| format!("{base}{i}")).find(|n| !taken.contains(n.as_str())).unwrap_or(base)
}

/// How tidy `level` looks as laid out in `layout`, with the wires routed as the editor draws
/// them (see [`wires::Measure`]).
pub(crate) fn measure(
    net: &Network,
    types: &NodeTypes,
    level: Option<NodeId>,
    layout: &Layout,
) -> wires::Measure {
    let placed = Placed::new(net, types, level, layout, Rect::from_min_size(Pos2::ZERO, Vec2::ZERO));
    let mut ends = Vec::new();
    for to in &placed.geos {
        for port_in in &to.inputs {
            let (reader, slot) = port_in.target;
            let Some(source) = net.node(reader).and_then(|n| n.inputs.get(slot as usize).copied().flatten())
            else {
                continue;
            };
            let Some((from, out)) = placed
                .out_at
                .get(&(source.node, source.output))
                .and_then(|(gi, oi)| Some((placed.geos.get(*gi)?, placed.geos.get(*gi)?.outputs.get(*oi)?)))
            else {
                continue;
            };
            ends.push(Ends { a: out.at, b: port_in.at, from: from.graph, to: to.graph, source: out.target });
        }
    }
    let rects: Vec<Rect> = placed.geos.iter().filter(|g| !g.note).map(|g| g.graph).collect();
    wires::measure(&rects, &ends)
}

/// The path of `level` (`/` for the top).
pub fn level_path(net: &Network, level: Option<NodeId>) -> NodePath {
    level.and_then(|l| net.path_of(l)).unwrap_or_else(NodePath::root)
}

/// The ports of a node on screen: its declared ones, or for a component its input and output
/// nodes. `reads` is what the node reads unwired ([`Layout::reads`]), `writes` the outputs of a
/// run of outputs it makes ([`Layout::made`]).
fn ports_of(
    net: &Network,
    types: &NodeTypes,
    node: &penumbra_graph::NodeDef,
    reads: u64,
    writes: u64,
) -> (Vec<PortGeo>, Vec<PortGeo>) {
    let Some(d) = types.desc(&node.kind) else { return (Vec::new(), Vec::new()) };
    let port = |pos, kind, target, name: &str, doc: &str, previous| PortGeo {
        pos,
        at: pos,
        kind,
        target,
        name: name.to_string(),
        doc: doc.to_string(),
        previous,
    };
    if d.container {
        let (ins, outs) = net.comp_ports(types, node.id);
        let side = |ids: Vec<NodeId>| -> Vec<PortGeo> {
            ids.into_iter()
                .filter_map(|p| {
                    let n = net.node(p)?;
                    let kind = types.desc(&n.kind)?.inputs.first()?.kind;
                    Some(port(Pos2::ZERO, kind, (p, 0), n.name.as_str(), "", false))
                })
                .collect()
        };
        return (side(ins), side(outs));
    }
    // Of a run of inputs, the wired slots (and those the node reads unwired) and one free slot
    // after them.
    let ins = d
        .shown_inputs(|i| node.inputs.get(i).is_some_and(Option::is_some) || penumbra_graph::reads(reads, i))
        .into_iter()
        .filter_map(|i| {
            let s = d.inputs.get(i)?;
            Some(port(Pos2::ZERO, s.kind, (node.id, i as u32), &s.name, &s.doc, s.previous))
        })
        .collect();
    // Of a run of outputs, those the node makes and those wired.
    let used = if d.output_runs.is_empty() { 0 } else { writes | net.wired_outputs(node.id) };
    let outs = d
        .shown_outputs(|o| penumbra_graph::writes(used, o))
        .into_iter()
        .filter_map(|o| {
            let s = d.outputs.get(o)?;
            Some(port(Pos2::ZERO, s.kind, (node.id, o as u32), &s.name, &s.doc, false))
        })
        .collect();
    (ins, outs)
}

/// A node's height and the heights of its input and output ports below its top, in graph units,
/// each port by the node and slot it really is (see [`ports_of`]).
#[allow(clippy::type_complexity)]
pub(crate) fn node_ports(
    net: &Network,
    types: &NodeTypes,
    layout: &Layout,
    node: &penumbra_graph::NodeDef,
) -> (f32, Vec<((NodeId, u32), f32)>, Vec<((NodeId, u32), f32)>) {
    let (ins, outs) = ports_of(net, types, node, layout.reads(node.id), layout.made(node.id));
    let body = body_height(types.desc(&node.kind), ins.len().max(outs.len()));
    let side = |ports: Vec<PortGeo>| {
        let n = ports.len();
        ports.into_iter().enumerate().map(|(i, p)| (p.target, port_y(HEADER, body, i, n))).collect()
    };
    (HEADER + body, side(ins), side(outs))
}

/// A port under the pointer: (input?, node, slot, kind).
type PortHit = (bool, NodeId, u32, DataKind);

/// The nodes of the level shown, placed on the canvas, with what wires and stubs look up.
struct Placed<'a> {
    net: &'a Network,
    level: Option<NodeId>,
    /// The path of `level`, which stubs name nodes outside from.
    here: NodePath,
    view: View,
    canvas: Rect,
    /// Every node on this level, in network order.
    geos: Vec<Geo>,
    geo_of: HashMap<NodeId, usize>,
    /// Where each output shown on this level sits, by the node and slot it really is.
    out_at: HashMap<(NodeId, u32), (usize, usize)>,
}

/// Bindings by where they show.
struct Bindings {
    /// (source, reader), both on this level (or inside a component on it).
    pairs: BTreeSet<(NodeId, NodeId)>,
    /// The pairs whose bindings all read a table cell: drawn from the table output.
    cells: BTreeSet<(NodeId, NodeId)>,
    /// (source outside, reader): a stub above the reader.
    from_outside: BTreeSet<(NodeId, NodeId)>,
    /// Of those, the pairs whose bindings all follow params of the reader's component (the
    /// source), with the params followed: the stub says `parent.preset`.
    follows: BTreeMap<(NodeId, NodeId), Vec<Name>>,
    /// The readers outside by their source: a stub below the source.
    to_outside: BTreeMap<NodeId, BTreeSet<NodeId>>,
}

impl<'a> Placed<'a> {
    fn new(
        net: &'a Network,
        types: &NodeTypes,
        level: Option<NodeId>,
        layout: &Layout,
        canvas: Rect,
    ) -> Self {
        let view = layout.view;
        let mut geos: Vec<Geo> = Vec::new();
        for node in net.children(level) {
            let Some(p) = layout.get(node.id) else { continue };
            let desc = types.desc(&node.kind);
            let (mut ins, mut outs) = ports_of(net, types, node, layout.reads(node.id), layout.made(node.id));
            let note = penumbra_ops::note::size(node);
            let size = note.map_or_else(
                || vec2(NODE_SIZE.x, HEADER + body_height(desc, ins.len().max(outs.len()))),
                |[w, h]| vec2(w, h),
            );
            let rect = Rect::from_min_size(to_screen(canvas, view, p), size * view.zoom);
            let graph = Rect::from_min_size(p, size);
            let body_top = rect.min.y + HEADER * view.zoom;
            let body_h = rect.max.y - body_top;
            let (n_in, n_out) = (ins.len(), outs.len());
            let body = size.y - HEADER;
            for (i, port) in ins.iter_mut().enumerate() {
                port.pos = pos2(rect.min.x, port_y(body_top, body_h, i, n_in));
                port.at = pos2(graph.min.x, port_y(graph.min.y + HEADER, body, i, n_in));
            }
            for (i, port) in outs.iter_mut().enumerate() {
                port.pos = pos2(rect.max.x, port_y(body_top, body_h, i, n_out));
                port.at = pos2(graph.max.x, port_y(graph.min.y + HEADER, body, i, n_out));
            }
            let comp = desc.is_some_and(|d| d.container);
            geos.push(Geo {
                id: node.id,
                rect,
                graph,
                inputs: ins,
                outputs: outs,
                comp,
                note: note.is_some(),
            });
        }
        let geo_of = geos.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
        let out_at = geos
            .iter()
            .enumerate()
            .flat_map(|(gi, g)| g.outputs.iter().enumerate().map(move |(oi, o)| (o.target, (gi, oi))))
            .collect();
        Self { net, level, here: level_path(net, level), view, canvas, geos, geo_of, out_at }
    }

    fn geo(&self, id: NodeId) -> Option<&Geo> {
        self.geo_of.get(&id).and_then(|i| self.geos.get(*i))
    }

    /// The node on this level that `id` is or sits in; `None` for nodes outside it.
    fn shown(&self, id: NodeId) -> Option<NodeId> {
        let mut current = id;
        for _ in 0..=NodePath::MAX_DEPTH {
            let node = self.net.node(current)?;
            if node.parent == self.level {
                return Some(current);
            }
            current = node.parent?;
        }
        None
    }

    /// How a stub names a node outside: as the project file would, from this level.
    fn stub_text(&self, ids: &[NodeId]) -> String {
        let first = ids.first().and_then(|id| self.net.path_of(*id)).map(|p| self.here.write_ref(&p));
        match (first, ids.len()) {
            (None, _) => String::new(),
            (Some(t), 0 | 1) => t,
            (Some(t), n) => format!("{t} +{}", n - 1),
        }
    }

    fn stub_font(&self) -> FontId {
        FontId::proportional(11.0 * self.view.zoom.clamp(0.6, 1.2))
    }

    /// The readers outside this level of each output shown on it.
    fn outside_readers(&self) -> BTreeMap<(NodeId, u32), Vec<NodeId>> {
        let mut outside_readers: BTreeMap<(NodeId, u32), Vec<NodeId>> = BTreeMap::new();
        for n in self.net.nodes() {
            for src in n.inputs.iter().flatten() {
                if self.shown(n.id).is_none() && self.shown(src.node).is_some() {
                    outside_readers.entry((src.node, src.output)).or_default().push(n.id);
                }
            }
        }
        outside_readers
    }

    /// The bindings that touch this level. A binding into or out of a component shows on the
    /// component.
    fn bindings(&self) -> Bindings {
        let mut b = Bindings {
            pairs: BTreeSet::new(),
            cells: BTreeSet::new(),
            from_outside: BTreeSet::new(),
            follows: BTreeMap::new(),
            to_outside: BTreeMap::new(),
        };
        let mut other_outside = BTreeSet::new();
        let mut chans = BTreeSet::new();
        for node in self.net.nodes().filter(|n| !n.binds.is_empty()) {
            let Some(reader) = self.shown(node.id) else {
                for bind in node.binds.values() {
                    if let Some(src) = self.shown(bind.node) {
                        b.to_outside.entry(src).or_default().insert(node.id);
                    }
                }
                continue;
            };
            for bind in node.binds.values() {
                match self.shown(bind.node) {
                    Some(src) if src != reader => {
                        b.pairs.insert((src, reader));
                        if bind.cell.is_some() {
                            b.cells.insert((src, reader));
                        } else {
                            chans.insert((src, reader));
                        }
                    }
                    Some(_) => {}
                    None => {
                        b.from_outside.insert((bind.node, reader));
                        match &bind.param {
                            Some(p) if node.parent == Some(bind.node) => {
                                b.follows.entry((bind.node, reader)).or_default().push(p.clone());
                            }
                            _ => {
                                other_outside.insert((bind.node, reader));
                            }
                        }
                    }
                }
            }
        }
        b.cells.retain(|pair| !chans.contains(pair));
        b.follows.retain(|pair, _| !other_outside.contains(pair));
        b
    }
}

impl Editor {
    /// The output a wire is being dragged from, if any (the param panel binds a chan wire
    /// dropped onto a param).
    pub fn wire_source(&self) -> Option<(NodeId, u32)> {
        match self.drag {
            Drag::FromOutput { from, .. } => Some(from),
            _ => None,
        }
    }

    /// The selected nodes.
    pub fn selection(&self) -> &BTreeSet<NodeId> {
        &self.selection
    }

    /// Selects `nodes` instead of what was selected: the one way the selection changes, from
    /// the editor itself, the app and the `ui.*` commands alike.
    pub fn select(&mut self, nodes: impl IntoIterator<Item = NodeId>) {
        self.selection = nodes.into_iter().collect();
    }

    /// Frames all nodes on the next frame.
    pub fn frame_all(&mut self) {
        self.frame_request = true;
    }

    /// Shows the inside of component `level` (`None`: the top level); the selection goes, the
    /// view comes back as it was left, a level not seen before is framed.
    pub fn enter(&mut self, level: Option<NodeId>, layout: &mut Layout, now: Instant) {
        if level == layout.level() {
            return;
        }
        self.select([]);
        self.add_menu = None;
        self.replacing = None;
        self.drag = Drag::None;
        if !layout.enter(level, now) {
            self.frame_request = true;
        }
    }

    /// The breadcrumb above the canvas: the top level and each component down to the one
    /// shown, each a button that goes there.
    fn breadcrumb(
        &mut self,
        ui: &mut Ui,
        net: &Network,
        canvas: Rect,
        layout: &mut Layout,
        auto: &mut automation::Registry,
        now: Instant,
    ) {
        let Some(level) = layout.level() else { return };
        let mut chain: Vec<NodeId> = vec![level];
        while let Some(parent) = chain.last().and_then(|id| net.node(*id)).and_then(|n| n.parent) {
            if chain.len() > NodePath::MAX_DEPTH {
                break;
            }
            chain.push(parent);
        }
        chain.reverse();
        let mut steps: Vec<(Option<NodeId>, String)> = vec![(None, "top".to_string())];
        steps.extend(chain.iter().filter_map(|id| Some((Some(*id), net.node(*id)?.name.to_string()))));
        let font = FontId::proportional(13.0);
        let mut x = canvas.min.x + 8.0;
        let y = canvas.min.y + 8.0;
        let painter = ui.painter_at(canvas);
        let mut go: Option<Option<NodeId>> = None;
        let count = steps.len();
        for (i, (target, text)) in steps.into_iter().enumerate() {
            let last = i + 1 == count;
            let galley = painter.layout_no_wrap(text.clone(), font.clone(), theme::TEXT);
            let rect = Rect::from_min_size(pos2(x, y), galley.size() + vec2(12.0, 6.0));
            let r = ui.interact(rect, ui.scope_id().with(("crumb", i)), Sense::click());
            let fill = if last {
                theme::family_color("comp").gamma_multiply(0.8)
            } else if r.hovered() {
                Color32::from_gray(70)
            } else {
                Color32::from_black_alpha(170)
            };
            painter.rect_filled(rect, CornerRadius::same(3), fill);
            painter.galley(rect.min + vec2(6.0, 3.0), galley, theme::TEXT);
            let path = target.and_then(|t| net.path_of(t)).map_or("/".to_string(), |p| p.to_string());
            auto.add(format!("crumb.{path}"), rect, text);
            if r.clicked() && !last {
                go = Some(target);
            }
            x = rect.max.x + 4.0;
            if !last {
                painter.text(
                    pos2(x, rect.center().y),
                    Align2::LEFT_CENTER,
                    ">",
                    font.clone(),
                    theme::TEXT_WEAK,
                );
                x += 12.0;
            }
        }
        if let Some(target) = go {
            self.enter(target, layout, now);
        }
    }

    /// The visible nodes with outputs: (thumbnails to cook, paused ones).
    fn visible(
        &self,
        net: &Network,
        types: &NodeTypes,
        layout: &Layout,
        canvas: Rect,
    ) -> (Vec<NodeId>, Vec<NodeId>) {
        let view = layout.view;
        net.children(layout.level())
            .filter(|n| types.desc(&n.kind).is_some_and(|d| !d.outputs.is_empty()))
            .filter(|n| {
                layout.get(n.id).is_some_and(|p| {
                    let r = Rect::from_min_size(to_screen(canvas, view, p), NODE_SIZE * view.zoom);
                    r.intersects(canvas)
                })
            })
            .map(|n| n.id)
            .partition(|id| !self.paused.contains(id))
    }

    /// Draws the editor into `ui` and handles its input. Returns the visible nodes whose
    /// thumbnails it wants cooked and the visible paused ones.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        layout: &mut Layout,
        textures: &mut Textures,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
        background: Color32,
    ) -> (Vec<NodeId>, Vec<NodeId>) {
        let net = input.net;
        let (canvas, canvas_resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.canvas = canvas;
        auto.add("canvas", canvas, "node editor");
        self.follow_network(net, canvas, layout, input.now);
        self.pan_and_zoom(ui, &canvas_resp, canvas, layout, input.now);
        let view = layout.view;
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, CornerRadius::ZERO, background);
        if let Some(key) = input.backdrop {
            draw_backdrop(&painter, canvas, key, input, textures);
        }
        draw_grid(&painter, canvas, view);

        let placed = Placed::new(net, input.types, layout.level(), layout, canvas);
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let outside_readers = placed.outside_readers();
        // Wires, bindings and references, under the nodes.
        let mut lines = self.draw_wires(&painter, input, &placed);
        draw_outside_readers(&painter, &placed, &outside_readers);
        lines.extend(draw_bindings(
            &painter,
            input,
            &placed,
            &self.selection,
            self.hovered,
            self.hovered_wire,
        ));
        draw_references(&painter, input, &placed);

        let geos = &placed.geos;
        let on_top = pointer.filter(|p| uncovered(ui, *p));
        let (clicked_node, hovered_port) =
            self.nodes(ui, &painter, geos, canvas, input, layout, textures, auto, actions, on_top);
        self.draw_ports(&painter, geos, hovered_port, view.zoom);
        if canvas_resp.hovered() || self.hovered.is_some() {
            self.port_tooltip(ui, geos, hovered_port);
        }
        // Nodes and ports lie on top of wires and win the pointer.
        self.hovered_wire = None;
        if canvas_resp.hovered()
            && self.hovered.is_none()
            && hovered_port.is_none()
            && matches!(self.drag, Drag::None)
            && let Some(q) = pointer
        {
            let pick = WIRE_PICK * view.zoom.clamp(0.6, 1.5);
            self.hovered_wire = lines
                .iter()
                .map(|(key, points)| (distance_to_line(q, points), *key))
                .filter(|(d, _)| *d <= pick)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, key)| key);
        }
        let node_rects: Vec<Rect> = geos.iter().map(|g| g.rect).collect();
        register_lines(net, &lines, &node_rects, auto);
        self.start_port_drag(ui, canvas, net, geos, input.can_edit);
        self.draw_dragged_wire(&painter, geos, pointer, view.zoom);
        let released = ui.input(|i| i.pointer.primary_released());
        if released {
            self.finish_wire(net, input.types, geos, pointer, actions);
        }
        self.end_body_press(ui, actions);

        // Empty canvas: box selection, clicks, menus.
        self.box_select(ui, &painter, &canvas_resp, geos, pointer, released);
        self.canvas_clicks(&canvas_resp, canvas, view, clicked_node, input, layout, auto, actions);
        if released || !ui.input(|i| i.pointer.any_down()) {
            // The whole drag is one edit, made as it ends.
            if matches!(self.drag, Drag::Nodes)
                && let Some(ops) = layout.end_move(net)
            {
                let label = crate::layout::move_label(&ops);
                actions.push(Action::Edit { ops, label, group: None });
            }
            self.drag = Drag::None;
        }
        if hovered_port.is_some() && input.can_edit {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }

        self.viewer_port = input.viewer.and_then(|id| {
            let g = geos.iter().find(|g| g.id == id)?;
            let p = g
                .outputs
                .iter()
                .find(|o| o.target == (id, input.viewer_output))
                .or_else(|| g.outputs.first())
                .map(|o| o.pos)
                .unwrap_or_else(|| pos2(g.rect.right(), g.rect.center().y));
            canvas.contains(p).then_some(p)
        });
        self.keys(ui, input, canvas, layout, actions);
        self.breadcrumb(ui, net, canvas, layout, auto, input.now);
        self.family_wheel(ui, input, auto);
        self.add_menu(ui, input, layout.level(), auto, actions);
        self.visible(net, input.types, layout, canvas)
    }

    /// Keeps up with the network: back to the top when the component shown went away (deleted,
    /// dissolved, undone), the layout synced, the selection and paused thumbnails without nodes
    /// that are gone, and a requested framing done once the canvas has a size.
    fn follow_network(&mut self, net: &Network, canvas: Rect, layout: &mut Layout, now: Instant) {
        if layout.level().is_some_and(|l| net.node(l).is_none()) {
            self.enter(None, layout, now);
        }
        let shown = layout.view;
        layout.visible = Some(Rect::from_min_size(shown.origin.to_pos2(), canvas.size() / shown.zoom));
        layout.sync(net);
        let level = layout.level();
        let kept: Vec<NodeId> = self
            .selection
            .iter()
            .copied()
            .filter(|id| net.node(*id).is_some_and(|n| n.parent == level))
            .collect();
        if kept.len() != self.selection.len() {
            self.select(kept);
        }
        self.paused.retain(|id| net.node(*id).is_some());

        if self.frame_request && canvas.width() > 10.0 {
            self.frame_request = false;
            if let Some(b) = layout.bounds() {
                let margin = 40.0;
                let zoom = ((canvas.width() - margin * 2.0) / b.width())
                    .min((canvas.height() - margin * 2.0) / b.height())
                    .clamp(0.25, 1.25);
                let origin = b.center().to_vec2() - canvas.size() / zoom / 2.0;
                layout.set_view(View { origin, zoom }, now);
            }
        }
    }

    /// The wires into the inputs on this level, routed around the nodes. A wire from outside
    /// the component shown (an input node's source) is a stub from the left with the source's
    /// path. The wire being picked up from an input is left out.
    /// Returns each wire's line on screen, for picking.
    fn draw_wires(
        &mut self,
        painter: &egui::Painter,
        input: &Inputs<'_>,
        placed: &Placed<'_>,
    ) -> Vec<(WireKey, Vec<Pos2>)> {
        let (net, geos, zoom) = (placed.net, &placed.geos, placed.view.zoom);
        let mut lines: Vec<(WireKey, Vec<Pos2>)> = Vec::new();
        // (wire, colour, reads the previous frame, drawn hot), routed together below.
        let mut shown: Vec<(WireKey, Color32, bool, bool)> = Vec::new();
        let mut ends: Vec<Ends> = Vec::new();
        for to in geos {
            for port_in in &to.inputs {
                let (reader, slot) = port_in.target;
                let Some(source) =
                    net.node(reader).and_then(|n| n.inputs.get(slot as usize).copied().flatten())
                else {
                    continue;
                };
                if let Drag::FromOutput { detached: Some(d), .. } = self.drag
                    && d == port_in.target
                {
                    continue;
                }
                let b = port_in.pos;
                let key = WireKey::Input(port_in.target);
                let lit = self.hovered_wire == Some(key);
                let Some((from, out)) = placed
                    .out_at
                    .get(&(source.node, source.output))
                    .and_then(|(gi, oi)| Some((geos.get(*gi)?, geos.get(*gi)?.outputs.get(*oi)?)))
                else {
                    let a = b - vec2(36.0 * zoom, 0.0);
                    let color = theme::kind_color(port_in.kind);
                    let points = flatten(&[wire_points(a, b, zoom)]);
                    wire(painter, &points, color, zoom, lit);
                    lines.push((key, points));
                    if zoom > 0.45 {
                        let text = placed.stub_text(&[source.node]);
                        painter.text(
                            a - vec2(3.0, 0.0),
                            Align2::RIGHT_CENTER,
                            text,
                            placed.stub_font(),
                            theme::TEXT_WEAK,
                        );
                    }
                    continue;
                };
                let hot = input.highlight.contains(&reader) && input.highlight.contains(&source.node);
                shown.push((key, theme::kind_color(out.kind), port_in.previous, hot || lit));
                ends.push(Ends {
                    a: out.at,
                    b: port_in.at,
                    from: from.graph,
                    to: to.graph,
                    source: out.target,
                });
            }
        }
        // Notes lie under the wires: a wire may cross one rather than go around.
        let rects: Vec<Rect> = geos.iter().filter(|g| !g.note).map(|g| g.graph).collect();
        let quick = matches!(self.drag, Drag::Nodes);
        let routes = self.routes.get(painter.ctx(), &ends, &rects, quick);
        for (&(key, color, previous, hot), route) in shown.iter().zip(routes) {
            let on_screen: Route =
                route.iter().map(|s| s.map(|p| to_screen(placed.canvas, placed.view, p))).collect();
            let points = flatten(&on_screen);
            if previous {
                // Last frame's result, usually wired back from the end of a loop: dashed.
                wire_previous(painter, &points, color, zoom, hot);
            } else {
                wire(painter, &points, color, zoom, hot);
            }
            lines.push((key, points));
        }
        lines
    }

    /// The nodes on this level that reach into the canvas: their interaction, their drawing
    /// and the automation ids of them and their ports. Returns whether a node was clicked and
    /// the port under the pointer.
    #[allow(clippy::too_many_arguments)]
    fn nodes(
        &mut self,
        ui: &mut Ui,
        painter: &egui::Painter,
        geos: &[Geo],
        canvas: Rect,
        input: &Inputs<'_>,
        layout: &mut Layout,
        textures: &mut Textures,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
        pointer: Option<Pos2>,
    ) -> (bool, Option<PortHit>) {
        let net = input.net;
        let mut clicked_node = false;
        let mut hovered_port: Option<PortHit> = None;
        self.hovered = None;
        if let Some(e) = self.note_edit.as_mut() {
            e.shown = false;
        }
        // Notes first: a node lying on a note is drawn over it and takes the pointer.
        for g in geos.iter().filter(|g| g.note).chain(geos.iter().filter(|g| !g.note)) {
            if !g.rect.expand(PORT_PICK).intersects(canvas) {
                continue;
            }
            let Some(node) = net.node(g.id) else { continue };
            let path = net.path_of(g.id).map(|p| p.to_string()).unwrap_or_default();
            let resp = ui.interact(g.rect, ui.scope_id().with(("node", g.id)), Sense::click_and_drag());
            auto.add(format!("node.{path}"), g.rect, node.kind.clone());
            if g.note {
                let handle = self.note_resize(ui, g, input, &path, auto, actions);
                self.node_interaction(ui, &resp, None, g.id, input, layout, auto, actions, &mut clicked_node);
                let editing = self.note_edit.as_ref().is_some_and(|e| e.node == g.id);
                self.draw_note(ui, painter, g, input, node, resp.hovered() || handle);
                if editing {
                    self.edit_note(ui, g, input, &path, auto, actions);
                } else if resp.double_clicked() && input.can_edit {
                    // One note at a time: the one written in before gets its text now.
                    self.commit_note(input, actions);
                    self.note_edit = Some(NoteEdit {
                        node: g.id,
                        text: penumbra_ops::note::text(node).to_string(),
                        had_focus: false,
                        waited: 0,
                        shown: true,
                    });
                    self.edit_note(ui, g, input, &path, auto, actions);
                }
                continue;
            }
            if resp.hovered() {
                self.hovered = Some(g.id);
            }
            // The `?` in the header, on top of the node: a click on it opens the documentation
            // instead of selecting (a drag from it still moves the node).
            let zoom = g.rect.width() / NODE_SIZE.x;
            if zoom > HEADER_TEXT_ZOOM {
                let rect = help_rect(g.rect, zoom);
                let help = ui
                    .interact(rect, ui.scope_id().with(("help", g.id)), Sense::click())
                    .on_hover_text(format!("Documentation of {} in the browser", node.kind));
                auto.add(format!("help.{path}"), rect, format!("documentation of {}", node.kind));
                if help.clicked() {
                    actions.push(Action::Help(node.kind.clone()));
                }
            }
            let control = self.body_control(ui, g, input, &path, auto, actions);
            if control.as_ref().is_some_and(|(r, _)| r.hovered()) {
                self.hovered = Some(g.id);
            }
            let menu_too = control.as_ref().map(|(r, _)| r);
            self.node_interaction(ui, &resp, menu_too, g.id, input, layout, auto, actions, &mut clicked_node);
            let on_port = pointer.is_some_and(|q| {
                g.inputs.iter().chain(&g.outputs).any(|port| q.distance(port.pos) <= PORT_PICK)
            });
            let shown = control.map(|(_, s)| s);
            self.draw_node(ui, painter, g, input, textures, &path, &resp, on_port, shown.as_ref());
            for (i, port) in g.inputs.iter().enumerate() {
                let r = Rect::from_center_size(port.pos, Vec2::splat(PORT_PICK * 2.0));
                auto.add(format!("port.in.{path}.{i}"), r, format!("{:?}", port.kind));
                if pointer.is_some_and(|q| q.distance(port.pos) <= PORT_PICK) {
                    hovered_port = Some((true, port.target.0, port.target.1, port.kind));
                }
            }
            for (o, port) in g.outputs.iter().enumerate() {
                let r = Rect::from_center_size(port.pos, Vec2::splat(PORT_PICK * 2.0));
                auto.add(format!("port.out.{path}.{o}"), r, format!("{:?}", port.kind));
                if pointer.is_some_and(|q| q.distance(port.pos) <= PORT_PICK) {
                    hovered_port = Some((false, port.target.0, port.target.1, port.kind));
                }
            }
        }
        // A note written in that is no longer drawn (deleted, scrolled away, another level)
        // keeps what was written.
        if self.note_edit.as_ref().is_some_and(|e| !e.shown) {
            self.commit_note(input, actions);
        }
        (clicked_node, hovered_port)
    }

    /// How much taller than note `g` (in points) its text is while it is written in: the box
    /// grows downwards by that much, so the last line stays in sight. Its `height` stays.
    fn note_overflow(&self, ui: &Ui, g: &Geo) -> f32 {
        let Some(edit) = self.note_edit.as_ref().filter(|e| e.node == g.id) else { return 0.0 };
        let zoom = (g.rect.width() / g.graph.width().max(1.0)).max(0.01);
        let inner = g.rect.shrink(8.0 * zoom);
        let size = NOTE_TEXT * zoom;
        let mut job = note_edit_job(&edit.text, size);
        job.wrap.max_width = inner.width().max(1.0);
        let need = ui.painter().layout_job(job).size().y + size;
        (need - inner.height()).max(0.0)
    }

    /// The text field over a note being written in, in the note's font and size, so the text
    /// does not jump. Escape or a click elsewhere ends it ([`Self::commit_note`]). The editor's
    /// keys stay off while it has the focus.
    fn edit_note(
        &mut self,
        ui: &mut Ui,
        g: &Geo,
        input: &Inputs<'_>,
        path: &str,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let grow = self.note_overflow(ui, g);
        let Some(edit) = self.note_edit.as_mut() else { return };
        edit.shown = true;
        let zoom = (g.rect.width() / g.graph.width().max(1.0)).max(0.01);
        let inner = g.rect.shrink(8.0 * zoom);
        if inner.width() <= 1.0 || inner.height() <= 1.0 {
            return;
        }
        let size = NOTE_TEXT * zoom;
        let inner = Rect { max: pos2(inner.max.x, inner.max.y + grow), ..inner };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        child.set_clip_rect(inner.intersect(ui.clip_rect()).intersect(self.canvas));
        let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = note_edit_job(text.as_str(), size);
            job.wrap.max_width = wrap;
            ui.painter().layout_job(job)
        };
        let out = egui::TextEdit::multiline(&mut edit.text)
            .id(ui.scope_id().with(("note_edit", g.id)))
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(FontId::proportional(size))
            .text_color(theme::TEXT)
            .desired_width(inner.width())
            .desired_rows(1)
            .min_size(inner.size())
            .lock_focus(true)
            .layouter(&mut layouter)
            .show(&mut child);
        let r = out.response;
        auto.add(format!("note_text.{path}"), r.rect, "note text");
        if r.has_focus() {
            edit.had_focus = true;
        } else if !edit.had_focus && edit.waited < 3 {
            edit.waited += 1;
            r.request_focus();
        } else {
            self.commit_note(input, actions);
        }
    }

    /// Ends writing in a note: its new text as one edit, none when it did not change.
    fn commit_note(&mut self, input: &Inputs<'_>, actions: &mut Vec<Action>) {
        let Some(edit) = self.note_edit.take() else { return };
        let Some(node) = input.net.node(edit.node) else { return };
        if penumbra_ops::note::text(node) == edit.text {
            return;
        }
        if let Some(param) = net_param(input, edit.node, penumbra_ops::note::TEXT) {
            actions.push(Action::Edit {
                ops: vec![Op::Set { param, value: Value::Text(edit.text) }],
                label: String::new(),
                group: None,
            });
        }
    }

    /// Ports draw over nodes; the one under the pointer and compatible targets light up.
    fn draw_ports(&self, painter: &egui::Painter, geos: &[Geo], hovered_port: Option<PortHit>, zoom: f32) {
        let dragging_kind = match self.drag {
            Drag::FromOutput { from, .. } => find_port(geos, false, from).map(|o| (true, o.kind)),
            Drag::FromInput { to } => find_port(geos, true, to).map(|o| (false, o.kind)),
            _ => None,
        };
        for g in geos {
            for (is_input, ports) in [(true, &g.inputs), (false, &g.outputs)] {
                for port in ports {
                    let hovered = hovered_port.is_some_and(|h| h.0 == is_input && (h.1, h.2) == port.target);
                    let target = dragging_kind
                        .is_some_and(|(wants_input, k)| wants_input == is_input && k == port.kind);
                    let r = PORT_R * zoom.clamp(0.6, 1.4) * if hovered || target { 1.4 } else { 1.0 };
                    painter.circle_filled(port.pos, r + 2.0 * zoom.clamp(0.6, 1.4), theme::BG_USER);
                    painter.circle_filled(port.pos, r, theme::kind_color(port.kind));
                }
            }
            self.port_labels(painter, g, hovered_port, zoom);
        }
    }

    /// The port under the pointer: its name, data kind and what it holds or wants. Not while a
    /// wire or node is dragged, where it would cover the targets.
    fn port_tooltip(&self, ui: &Ui, geos: &[Geo], hovered: Option<PortHit>) {
        let Some((is_input, node, slot, kind)) = hovered else { return };
        if !matches!(self.drag, Drag::None) {
            return;
        }
        let Some(port) = geos
            .iter()
            .flat_map(|g| if is_input { g.inputs.iter() } else { g.outputs.iter() })
            .find(|p| p.target == (node, slot))
        else {
            return;
        };
        let side = if is_input { "input" } else { "output" };
        let mut text = format!("{side} {} ({})", port.name, theme::kind_name(kind));
        if port.previous {
            text.push_str(", sees the previous frame");
        }
        if !port.doc.is_empty() {
            text.push('\n');
            text.push_str(&port.doc);
        }
        let id = ui.scope_id().with(("port_tip", is_input, node, slot));
        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), id, egui::PopupAnchor::Pointer)
            .show(|ui| ui.label(text));
    }

    /// Port drags start where the pointer pressed, before node drags see it. Pressing a
    /// connected input picks its wire up.
    fn start_port_drag(&mut self, ui: &Ui, canvas: Rect, net: &Network, geos: &[Geo], can_edit: bool) {
        let pressed_at = ui.input(|i| {
            if i.pointer.button_pressed(PointerButton::Primary) { i.pointer.press_origin() } else { None }
        });
        if let Some(at) = pressed_at
            && canvas.contains(at)
            && uncovered(ui, at)
            && let Some(port) = nearest_port(geos, at)
            && can_edit
        {
            let (is_input, id, index) = port;
            self.drag = if is_input {
                match net.node(id).and_then(|n| n.inputs.get(index as usize).copied().flatten()) {
                    Some(src) => {
                        Drag::FromOutput { from: (src.node, src.output), detached: Some((id, index)) }
                    }
                    None => Drag::FromInput { to: (id, index) },
                }
            } else {
                Drag::FromOutput { from: (id, index), detached: None }
            };
        }
    }

    /// The wire being dragged, from its port to the pointer.
    fn draw_dragged_wire(&self, painter: &egui::Painter, geos: &[Geo], pointer: Option<Pos2>, zoom: f32) {
        let Some(q) = pointer else { return };
        match self.drag {
            Drag::FromOutput { from, .. } => {
                if let Some(o) = find_port(geos, false, from) {
                    let color = theme::kind_color(o.kind);
                    wire(painter, &flatten(&[wire_points(o.pos, q, zoom)]), color, zoom, true);
                }
            }
            Drag::FromInput { to } => {
                if let Some(i) = find_port(geos, true, to) {
                    let color = theme::kind_color(i.kind);
                    wire(painter, &flatten(&[wire_points(q, i.pos, zoom)]), color, zoom, true);
                }
            }
            _ => {}
        }
    }

    /// Selecting by a box dragged on empty canvas; Shift or Ctrl adds to the selection.
    fn box_select(
        &mut self,
        ui: &Ui,
        painter: &egui::Painter,
        resp: &egui::Response,
        geos: &[Geo],
        pointer: Option<Pos2>,
        released: bool,
    ) {
        if resp.drag_started_by(PointerButton::Primary)
            && matches!(self.drag, Drag::None)
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.drag = Drag::Box { start: p };
        }
        if let Drag::Box { start } = self.drag
            && let Some(q) = pointer
        {
            let r = Rect::from_two_pos(start, q);
            painter.rect(
                r,
                CornerRadius::same(2),
                theme::ACCENT.gamma_multiply(0.12),
                Stroke::new(1.0, theme::ACCENT),
                StrokeKind::Inside,
            );
            if released {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                let kept = if add { self.selection.clone() } else { BTreeSet::new() };
                // A note only when the box holds all of it: notes are large and lie behind nodes.
                let boxed = geos
                    .iter()
                    .filter(|g| if g.note { r.contains_rect(g.rect) } else { r.intersects(g.rect) })
                    .map(|g| g.id);
                self.select(kept.into_iter().chain(boxed));
                self.drag = Drag::None;
            }
        }
    }

    /// Clicks on empty canvas: a click clears the selection, a double-click opens the add
    /// dialog, a right-click the editor's options.
    #[allow(clippy::too_many_arguments)]
    fn canvas_clicks(
        &mut self,
        resp: &egui::Response,
        canvas: Rect,
        view: View,
        clicked_node: bool,
        input: &Inputs<'_>,
        layout: &mut Layout,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        if resp.clicked() && !clicked_node {
            self.select([]);
        }
        // A fast double-click right after another click counts as a triple in egui.
        let double = resp.double_clicked() || resp.triple_clicked();
        if double
            && let Some(p) = resp.interact_pointer_pos()
            && input.can_edit
        {
            self.open_add_menu(input, p, to_graph(canvas, view, p));
        }
        // A right-click on a wire: what can be done to it; on empty space: the editor's options.
        if resp.secondary_clicked() {
            self.menu_wire = self.hovered_wire;
        }
        let mut arrange = false;
        let selected = self.selection.len();
        let menu_wire = self.menu_wire;
        resp.context_menu(|ui| match menu_wire {
            Some(key) => wire_menu(ui, input, key, auto, actions),
            None => arrange = options_menu(ui, input, layout, auto, actions, selected),
        });
        if arrange {
            self.arrange(input, layout, actions);
        }
    }

    /// Arranges the selection when it holds two nodes or more, else everything shown (and frames
    /// it), as one edit.
    fn arrange(&mut self, input: &Inputs<'_>, layout: &Layout, actions: &mut Vec<Action>) {
        let only = (self.selection.len() > 1).then_some(&self.selection);
        let to = crate::arrange::level(input.net, input.types, layout, layout.level(), only);
        let ops = crate::layout::place_ops(input.net, &to);
        if !ops.is_empty() {
            actions.push(Action::Edit { ops, label: "arrange".into(), group: None });
        }
        if only.is_none() {
            self.frame_all();
        }
    }

    fn open_add_menu(&mut self, input: &Inputs<'_>, screen: Pos2, at: Pos2) {
        // The tab of the selected node's kind, else the one used last.
        let tab = match self.selection.iter().collect::<Vec<_>>().as_slice() {
            [only] => input.net.node(**only).map_or_else(|| self.add_tab.clone(), |n| n.kind.clone()),
            _ => self.add_tab.clone(),
        };
        self.open_add_menu_tab(screen, at, &tab);
    }

    fn open_add_menu_tab(&mut self, screen: Pos2, at: Pos2, tab: &str) {
        let mut dialog = AddDialog::new(screen, at, tab);
        dialog.shelf.clone_from(&self.add_shelf);
        self.add_menu = Some(dialog);
        self.replacing = None;
    }

    fn pan_and_zoom(
        &mut self,
        ui: &Ui,
        resp: &egui::Response,
        canvas: Rect,
        layout: &mut Layout,
        now: Instant,
    ) {
        let mut view = layout.view;
        if resp.dragged_by(PointerButton::Secondary) || resp.dragged_by(PointerButton::Middle) {
            view.origin -= resp.drag_delta() / view.zoom;
        }
        if let Some(p) = ui.input(|i| i.pointer.hover_pos())
            && canvas.contains(p)
            && ui.ui_contains_pointer()
        {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let factor = pinch * (scroll * 0.0015).exp();
            if (factor - 1.0).abs() > 1e-4 {
                let before = to_graph(canvas, view, p);
                view.zoom = (view.zoom * factor).clamp(ZOOM.0, ZOOM.1);
                // Keep the graph point under the pointer in place.
                view.origin = before.to_vec2() - (p - canvas.min) / view.zoom;
            }
        }
        layout.set_view(view, now);
    }

    /// The control on the body of a `chan.button`, `chan.slider`, `chan.dropdown` or
    /// `chan.tap_tempo` ([`node_controls`]). It lies on top of the node: a press there holds the button, moves
    /// the slider or opens the dropdown's menu, and neither selects nor moves the node. A
    /// momentary press is live state in the engine; a toggle's click, a slider's drag and a
    /// dropdown's pick are edits, one undo step each. Returns the control's response
    /// and what to draw.
    fn body_control(
        &mut self,
        ui: &Ui,
        g: &Geo,
        input: &Inputs<'_>,
        path: &str,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) -> Option<(egui::Response, Shown)> {
        let node = input.net.node(g.id)?;
        if !node_controls::has_control(&node.kind) {
            return None;
        }
        let zoom = g.rect.width() / NODE_SIZE.x;
        if zoom <= 0.4 {
            return None;
        }
        let chans =
            input.outputs.get(&g.id).and_then(|o| o.first()).and_then(|d| d.get::<penumbra_core::Chans>());
        let live = chans.and_then(|c| node_controls::live_value(&node.kind, c));
        let mut control = node_controls::of(node, input.types, input.status.get(&g.id), live)?;
        let body = Rect::from_min_max(pos2(g.rect.min.x, g.rect.min.y + HEADER * zoom), g.rect.max);
        let rect = node_controls::rect(body, zoom, control_margin(ui.painter(), g, zoom));
        let resp = ui.interact(rect, ui.scope_id().with(("control", g.id)), Sense::click_and_drag());
        auto.add(format!("control.{path}"), rect, node.kind.clone());
        for (name, part) in node_controls::parts(&control, rect) {
            auto.add(format!("control.{path}.{name}"), part, node.kind.clone());
        }
        let active = !control.bound() && (input.can_edit || !control.edits());
        let param = net_param(input, g.id, "value");
        node_controls::menu(
            &resp,
            &control,
            param.clone(),
            active,
            &format!("control.{path}"),
            auto,
            actions,
        );
        let pointer = node_controls::interact(
            ui,
            &resp,
            rect,
            g.id,
            &mut control,
            param,
            active,
            &mut self.body_press,
            input.new_group,
            actions,
        );
        let pressed = pointer.pressed;
        let name = input
            .types
            .desc(&node.kind)
            .and_then(|d| node.param(d, "name"))
            .and_then(Value::as_str)
            .unwrap_or("value");
        let line = node_controls::line(name, &control, node_controls::shown_value(&control, pressed));
        let hovered = resp.hovered() || pressed;
        node_controls::cursor(ui, &resp, &control, active);
        let resp = if pointer.down {
            resp
        } else {
            resp.on_hover_text(node_controls::tip(&control, input.can_edit, false))
        };
        Some((resp, Shown { control, line, pressed, hovered, active }))
    }

    /// Lets go of whatever the pointer holds on the canvas, for when the editor stops being drawn
    /// while the button may still be down (show mode begins): a drag of nodes, wires or a box
    /// ends without an edit, and the momentary button pressed on a node body is returned, to be
    /// let go in the engine.
    pub fn let_go(&mut self, layout: &mut Layout) -> Option<ButtonId> {
        self.drag = Drag::None;
        layout.cancel_move();
        self.body_press.take()?.button()
    }

    /// The primary button went up: a momentary button held from a node body is let go, a
    /// slider's drag ends (its next drag is a new undo step).
    fn end_body_press(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        node_controls::release(ui, &mut self.body_press, actions);
    }

    #[allow(clippy::too_many_arguments)]
    fn node_interaction(
        &mut self,
        ui: &Ui,
        resp: &egui::Response,
        control: Option<&egui::Response>,
        id: NodeId,
        input: &Inputs<'_>,
        layout: &mut Layout,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
        clicked_node: &mut bool,
    ) {
        // A press on a port has already started a wire drag (see `start_port_drag`), so this only
        // starts for presses elsewhere on the node.
        // Moving is an edit: not while Claude edits.
        if resp.drag_started_by(PointerButton::Primary) && matches!(self.drag, Drag::None) && input.can_edit {
            if !self.selection.contains(&id) {
                self.select([id]);
            }
            self.drag = Drag::Nodes;
            layout.begin_move(self.selection.iter().copied());
        }
        if resp.dragged_by(PointerButton::Primary) && matches!(self.drag, Drag::Nodes) {
            layout.drag_by(resp.drag_delta() / layout.view.zoom);
        }
        if resp.clicked() {
            *clicked_node = true;
            let toggle = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            if toggle {
                let mut toggled = self.selection.clone();
                if !toggled.remove(&id) {
                    toggled.insert(id);
                }
                self.select(toggled);
            } else {
                self.select([id]);
            }
        }
        let net = input.net;
        let is_comp = net.node(id).and_then(|n| input.types.desc(&n.kind)).is_some_and(|d| d.container);
        let is_note = net.node(id).is_some_and(|n| penumbra_ops::note::is_note(n));
        // A double-click enters a component and does nothing on other nodes (pinning by
        // double-click happened by accident; it stays in the node menu).
        if resp.double_clicked() && is_comp {
            self.enter(Some(id), layout, input.now);
        }
        // The node's menu opens from its body control too: a right-click there is no press.
        let mut menu = |ui: &mut Ui| {
            let Some(node) = net.node(id) else { return };
            let path = net.path_of(id);
            if is_comp {
                if ui.button("Enter (I)").clicked() {
                    self.enter(Some(id), layout, input.now);
                    ui.close();
                }
            } else if !is_note && ui.button("View (pin to viewer)").clicked() {
                actions.push(Action::Pin(Some(id)));
                ui.close();
            }
            // Thumbnail and lock are about outputs; a component has none of its own.
            let has_outputs = input.types.desc(&node.kind).is_some_and(|d| !d.outputs.is_empty());
            let paused = self.paused.contains(&id);
            let label = if paused { "Resume thumbnail" } else { "Pause thumbnail" };
            let tip =
                "No cooking for this thumbnail. The picture shows only while the node is up to date anyway";
            if has_outputs && ui.button(label).on_hover_text(tip).clicked() {
                if !self.paused.remove(&id) {
                    self.paused.insert(id);
                }
                ui.close();
            }
            ui.add_enabled_ui(input.can_edit, |ui| {
                if let Some(path) = path {
                    let lock = if node.locked { "Unlock" } else { "Lock (hold the output)" };
                    if has_outputs && ui.button(lock).clicked() {
                        actions
                            .push(Action::edit(vec![Op::Lock { path: path.clone(), locked: !node.locked }]));
                        ui.close();
                    }
                    if !is_comp && !is_note {
                        let tip =
                            "Swap this node for another kind. Params, wires and bindings that fit the new kind stay";
                        let r = ui.button("Replace node...").on_hover_text(tip);
                        auto.add("menu.replace", r.rect, "Replace node...");
                        if r.clicked() {
                            self.replacing = Some(id);
                            let mut dialog = AddDialog::new(resp.rect.left_top(), Pos2::ZERO, &node.kind);
                            dialog.title = Some(format!("replace {} with", node.name));
                            dialog.shelf.clone_from(&self.add_shelf);
                            self.add_menu = Some(dialog);
                            ui.close();
                        }
                    }
                    if ui.button("Delete").clicked() {
                        actions.push(Action::edit(vec![Op::Delete { path }]));
                        ui.close();
                    }
                }
                ui.separator();
                let group: Vec<NodeId> = if self.selection.contains(&id) {
                    self.selection.iter().copied().collect()
                } else {
                    vec![id]
                };
                if ui.button("Cut (Ctrl+X)").clicked() {
                    actions.push(Action::Cut(group.clone()));
                    ui.close();
                }
                if ui.button("Group into a component (Ctrl+G)").clicked() {
                    actions.push(Action::Group(group));
                    ui.close();
                }
                if is_comp && ui.button("Dissolve the component").clicked() {
                    actions.push(Action::Dissolve(id));
                    ui.close();
                }
            });
            let copy: Vec<NodeId> = if self.selection.contains(&id) {
                self.selection.iter().copied().collect()
            } else {
                vec![id]
            };
            if ui.button("Copy (Ctrl+C)").clicked() {
                actions.push(Action::Copy(copy));
                ui.close();
            }
            if is_comp {
                let tip = "Save this component to the library. Add it to any project from the add dialog's library tab";
                if ui.button("Save to the library").on_hover_text(tip).clicked() {
                    actions.push(Action::SaveComponent(id));
                    ui.close();
                }
            }
        };
        resp.context_menu(&mut menu);
        if let Some(c) = control {
            c.context_menu(&mut menu);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_node(
        &mut self,
        ui: &Ui,
        painter: &egui::Painter,
        g: &Geo,
        input: &Inputs<'_>,
        textures: &mut Textures,
        path: &str,
        resp: &egui::Response,
        on_port: bool,
        control: Option<&Shown>,
    ) {
        let Some(node) = input.net.node(g.id) else { return };
        let zoom = (g.rect.width() / NODE_SIZE.x).max(0.01);
        let status = input.status.get(&g.id);
        let load = status.map_or(0.0, |s| s.stats.load());
        let family = node.kind.split('.').next().unwrap_or("");
        let radius = CornerRadius::same((16.0 * zoom).round().clamp(3.0, 255.0) as u8);
        let header = Rect::from_min_max(g.rect.min, pos2(g.rect.max.x, g.rect.min.y + HEADER * zoom));
        let body_rect = Rect::from_min_max(pos2(g.rect.min.x, header.max.y), g.rect.max);
        let top = CornerRadius { nw: radius.nw, ne: radius.ne, sw: 0, se: 0 };
        let accent = theme::family_accent(family);
        // Unified Eclipse node card with subtle pastel header wash and crisp 1.5px family border.
        painter.rect_filled(g.rect, radius, theme::load_tint(load));
        painter.rect_filled(header, top, accent.gamma_multiply(0.11));
        painter.rect_stroke(
            g.rect,
            radius,
            Stroke::new((1.5 * zoom).clamp(0.85, 2.0), accent.gamma_multiply(0.92)),
            StrokeKind::Inside,
        );

        // Content: a thumbnail for textures, the value for channels.
        let shown = input.pictures.contains(&g.id).then(|| input.outputs.get(&g.id)).flatten();
        let has_outputs = input.types.desc(&node.kind).is_some_and(|d| !d.outputs.is_empty());
        if let Some(c) = control {
            node_controls::draw(
                painter,
                body_rect,
                &c.control,
                &c.line,
                c.pressed,
                c.hovered,
                c.active,
                zoom,
                control_margin(painter, g, zoom),
            );
        }
        let shown = if control.is_some() { None } else { shown };
        if shown.is_none()
            && control.is_none()
            && has_outputs
            && input.thumbnail_mode != penumbra_graph::ThumbnailMode::Never
            && zoom > 0.45
        {
            // No picture rather than an outdated one.
            painter.text(
                body_rect.center(),
                Align2::CENTER_CENTER,
                "not cooked",
                FontId::proportional(11.0 * zoom),
                theme::TEXT_WEAK,
            );
        }
        if let Some(first) = shown.and_then(|o| o.first()) {
            match first.kind() {
                DataKind::Tex => {
                    if let Some(tex) = first.get::<penumbra_gpu::Tex>()
                        && let Some(tid) = textures.show((g.id, 0), tex)
                    {
                        let area = body_rect.shrink(2.0 * zoom);
                        let aspect = tex.width() as f32 / tex.height().max(1) as f32;
                        let fit = fit_rect(area, aspect).round_to_pixels(painter.pixels_per_point());
                        theme::checker(painter, fit, zoom);
                        painter.image(
                            tid,
                            fit,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
                DataKind::Chan => {
                    if let Some(chans) = first.get::<penumbra_core::Chans>()
                        && zoom > 0.4
                    {
                        let after_labels = input_labels_width(painter, g, zoom);
                        if chans.window() > 1 {
                            crate::plot::body(painter, body_rect, chans, zoom, after_labels);
                        } else {
                            chan_body(painter, body_rect, chans, zoom, input.chan_bars, after_labels);
                        }
                    }
                }
                DataKind::Audio => {
                    // The newest block as a curve.
                    if let Some(chans) = first.get::<penumbra_core::Chans>()
                        && zoom > 0.4
                    {
                        let after_labels = input_labels_width(painter, g, zoom);
                        crate::plot::body(painter, body_rect, chans, zoom, after_labels);
                    }
                }
                DataKind::Table => {
                    if let Some(table) = first.get::<penumbra_core::Table>()
                        && zoom > 0.4
                    {
                        table_body(painter, body_rect, table, zoom);
                    }
                }
                DataKind::Geo | DataKind::Mat => {
                    // The geometry's or material's picture, as a texture's thumbnail.
                    if let Some(tex) = crate::viewer::preview_of(first)
                        && let Some(tid) = textures.show((g.id, 0), tex)
                    {
                        let area = body_rect.shrink(2.0 * zoom);
                        let aspect = tex.width() as f32 / tex.height().max(1) as f32;
                        let fit = fit_rect(area, aspect).round_to_pixels(painter.pixels_per_point());
                        theme::checker(painter, fit, zoom);
                        painter.image(
                            tid,
                            fit,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
                DataKind::Light => {
                    if let Some(lights) = first.get::<penumbra_gpu::Lights>()
                        && zoom > 0.4
                    {
                        light_body(painter, body_rect, lights, !g.inputs.is_empty(), zoom);
                    }
                }
                DataKind::Vol | DataKind::Bodies | DataKind::Pts => {
                    if let Some(lines) = crate::viewer::summary_lines(first)
                        && zoom > 0.4
                    {
                        let after_labels = input_labels_width(painter, g, zoom);
                        body_lines(painter, body_rect, &lines, zoom, after_labels);
                    }
                }
                DataKind::View => {
                    if let Some(v) = first.get::<penumbra_ops::view::Viewpoint>()
                        && zoom > 0.4
                    {
                        let after_labels = input_labels_width(painter, g, zoom);
                        body_lines(painter, body_rect, &crate::viewer::view_lines(v), zoom, after_labels);
                    }
                }
            }
        }

        // A component: what it holds, and a double border that sets it apart.
        if g.comp {
            let inside = input.net.children(Some(g.id)).count();
            if zoom > 0.45 {
                let ports = g.inputs.len() + g.outputs.len();
                let text = if inside == ports {
                    "empty: double-click to enter".to_string()
                } else {
                    format!("{} nodes", inside - ports.min(inside))
                };
                // At the bottom, clear of the port names beside the ports.
                painter.text(
                    pos2(body_rect.center().x, body_rect.max.y - 6.0 * zoom),
                    Align2::CENTER_BOTTOM,
                    text,
                    FontId::proportional(11.0 * zoom),
                    theme::TEXT_WEAK,
                );
            }
            let border =
                Stroke::new(1.5 * zoom.clamp(0.6, 1.4), theme::family_color(family).gamma_multiply(1.6));
            painter.rect_stroke(g.rect, radius, border, StrokeKind::Inside);
            painter.rect_stroke(g.rect.shrink(4.0 * zoom), radius, border, StrokeKind::Inside);
        }

        // Header text, badges.
        if zoom > HEADER_TEXT_ZOOM {
            let name = node.name.as_str();
            let name_rect = painter.text(
                pos2(header.min.x + 6.0 * zoom, header.center().y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(13.0 * zoom),
                Color32::WHITE,
            );
            let short = node.kind.split('.').nth(1).unwrap_or(&node.kind);
            let help = help_rect(g.rect, zoom);
            let over_help = ui.rect_contains_pointer(help);
            painter.text(
                help.center(),
                Align2::CENTER_CENTER,
                "?",
                FontId::proportional(12.0 * zoom),
                Color32::from_white_alpha(if over_help { 255 } else { 120 }),
            );
            let mut right = help.min.x - 2.0 * zoom;
            let error = status.and_then(|s| s.error.as_deref());
            let warning = status.and_then(|s| s.warning.as_deref());
            // A component warns for the params inside that follow it and cannot.
            let followers_warn =
                g.comp && !penumbra_graph::follow::problems(input.net, input.status, g.id).is_empty();
            // A component is in error when a node inside it is, at any depth: a shader that does
            // not compile three levels down otherwise shows only as a wrong picture.
            let failing_inside = g.comp && input.errors_inside.contains_key(&g.id);
            if error.is_some() || failing_inside || warning.is_some() || followers_warn {
                let c = if error.is_some() || failing_inside { theme::ERROR } else { theme::WARNING };
                let center = pos2(right - 6.0 * zoom, header.center().y);
                painter.circle_filled(center, 6.5 * zoom, c);
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    "!",
                    FontId::proportional(11.0 * zoom),
                    Color32::BLACK,
                );
                right -= 16.0 * zoom;
            }
            if node.locked {
                theme::lock_glyph(painter, pos2(right - 5.0 * zoom, header.center().y), zoom);
                right -= 14.0 * zoom;
            }
            if self.paused.contains(&g.id) {
                painter.text(
                    pos2(right, header.center().y),
                    Align2::RIGHT_CENTER,
                    "||",
                    FontId::monospace(10.0 * zoom),
                    theme::TEXT_WEAK,
                );
                right -= 14.0 * zoom;
            }
            // The kind only where it keeps a gap to the name: a long name ran into it
            // (`projector1projector`).
            let kind = painter.layout_no_wrap(short.to_string(), FontId::proportional(11.0 * zoom), accent);
            let left = right - kind.size().x;
            if left >= name_rect.max.x + 6.0 * zoom {
                painter.galley(pos2(left, header.center().y - kind.size().y / 2.0), kind, Color32::WHITE);
            }
        }
        if let Some(s) = status
            && let Some(penumbra_graph::JobStatus::Running { progress }) = s.job
        {
            let r = Rect::from_min_size(
                pos2(body_rect.min.x, body_rect.max.y - 3.0 * zoom),
                vec2(body_rect.width() * progress.unwrap_or(0.5).clamp(0.0, 1.0), 3.0 * zoom),
            );
            painter.rect_filled(r, CornerRadius::ZERO, theme::ACCENT);
        }

        self.outline(ui, painter, g, input, g.rect, radius);

        // Over a port, the port's own tooltip shows instead (see `port_tooltip`).
        if resp.hovered() && matches!(self.drag, Drag::None) && !on_port {
            let mut tip = format!("{path}  ({})", node.kind);
            if let Some(s) = status {
                tip.push_str(&format!(
                    "\ncook {:.2} ms average, {:.0}% of a frame",
                    s.stats.average.as_secs_f64() * 1000.0,
                    load * 100.0
                ));
                if s.gpu_bytes > 0 {
                    tip.push_str(&format!("\nvideo memory {}", crate::memory::bytes(s.gpu_bytes)));
                }
                if let Some(e) = &s.error {
                    tip.push_str(&format!("\nerror: {e}"));
                }
                if let Some(w) = &s.warning {
                    tip.push_str(&format!("\nwarning: {w}"));
                }
            }
            if g.comp {
                for (id, w) in penumbra_graph::follow::problems(input.net, input.status, g.id) {
                    let at = input.net.node(id).map_or_else(String::new, |n| n.name.to_string());
                    tip.push_str(&format!("\nwarning from {at} inside: {w}"));
                }
                if let Some(inside) = input.errors_inside.get(&g.id)
                    && let Some(first) = inside.first()
                {
                    tip.push_str(&error_inside_lines(input, *first, inside.len()));
                }
            }
            let outputs = input.outputs.get(&g.id).into_iter().flatten();
            for chans in outputs.filter_map(|d| d.get::<penumbra_core::Chans>()) {
                tip.push_str(&channel_lines(chans));
            }
            resp.clone().on_hover_text_at_pointer(tip);
        }
    }

    /// The outline of node `g`: selection, change-log highlight, recent outside edits, errors.
    fn outline(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        g: &Geo,
        input: &Inputs<'_>,
        rect: Rect,
        radius: CornerRadius,
    ) {
        let status = input.status.get(&g.id);
        let selected = self.selection.contains(&g.id);
        let recent = input.recent.get(&g.id).map(|t| input.now.saturating_duration_since(*t).as_secs_f32());
        let zoom = (g.rect.width() / NODE_SIZE.x).clamp(0.4, 2.0);
        if selected {
            // Soft Eclipse green corona (stroked outside so the node thumbnail stays untinted)
            // + crisp outer accent ring.
            for (width, alpha) in [(10.0, 0.06), (6.0, 0.12), (3.5, 0.22)] {
                painter.rect_stroke(
                    rect,
                    radius,
                    Stroke::new(width * zoom, theme::ACCENT.gamma_multiply(alpha)),
                    StrokeKind::Outside,
                );
            }
            let ring = rect.expand(2.5 * zoom);
            let cr = CornerRadius::same(radius.nw.saturating_add((2.5 * zoom).round() as u8));
            painter.rect_stroke(ring, cr, Stroke::new(2.2, theme::ACCENT), StrokeKind::Outside);
        } else if input.highlight.contains(&g.id) {
            painter.rect_stroke(rect, radius, Stroke::new(2.0, theme::CLAUDE), StrokeKind::Outside);
        } else if let Some(age) = recent.filter(|a| *a < theme::RECENT_SECONDS) {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(2.0, theme::CLAUDE.gamma_multiply(1.0 - age / theme::RECENT_SECONDS)),
                StrokeKind::Outside,
            );
        } else if status.is_some_and(|s| s.error.is_some()) || input.errors_inside.contains_key(&g.id) {
            painter.rect_stroke(rect, radius, Stroke::new(1.5, theme::ERROR), StrokeKind::Outside);
        } else if input.viewer == Some(g.id) {
            let ring = rect.expand(2.0 * zoom);
            let cr = CornerRadius::same(radius.nw.saturating_add((2.0 * zoom).round() as u8));
            painter.rect_stroke(ring, cr, Stroke::new(1.5, theme::TEXT), StrokeKind::Outside);
        }
        if recent.is_some_and(|a| a < theme::RECENT_SECONDS) {
            ui.ctx().request_repaint();
        }
    }

    /// The handle at the lower right corner of note `g`: dragging it sets the note's `width`
    /// and `height`, the whole drag one undo step. Returns whether the pointer is on it or
    /// dragging it.
    fn note_resize(
        &mut self,
        ui: &Ui,
        g: &Geo,
        input: &Inputs<'_>,
        path: &str,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) -> bool {
        use penumbra_ops::note::{HEIGHT, MAX_SIZE, MIN_SIZE, WIDTH};
        let zoom = (g.rect.width() / g.graph.width().max(1.0)).max(0.01);
        let side = (14.0 * zoom).clamp(8.0, 20.0);
        let rect = Rect::from_min_max(g.rect.max - vec2(side, side), g.rect.max);
        let resp = ui.interact(rect, ui.scope_id().with(("note_size", g.id)), Sense::drag());
        auto.add(format!("resize.{path}"), rect, "note size");
        let hot = resp.hovered() || resp.dragged();
        if !input.can_edit {
            return hot;
        }
        if hot {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
        }
        if resp.drag_started_by(PointerButton::Primary) {
            self.resize = Some(NoteResize {
                node: g.id,
                group: (input.new_group)(),
                start: g.graph.size(),
                moved: Vec2::ZERO,
                sent: g.graph.size(),
            });
        }
        if resp.dragged_by(PointerButton::Primary)
            && let Some(r) = self.resize.as_mut().filter(|r| r.node == g.id)
        {
            r.moved += resp.drag_delta() / zoom;
            let (min, max) = (Vec2::splat(MIN_SIZE as f32), Vec2::splat(MAX_SIZE as f32));
            let size = (r.start + r.moved).round().clamp(min, max);
            if size != r.sent
                && let (Some(w), Some(h)) = (net_param(input, g.id, WIDTH), net_param(input, g.id, HEIGHT))
            {
                actions.push(Action::Edit {
                    ops: vec![
                        Op::Set { param: w, value: Value::Int(size.x as i64) },
                        Op::Set { param: h, value: Value::Int(size.y as i64) },
                    ],
                    label: String::new(),
                    group: Some(r.group),
                });
                r.sent = size;
            }
        }
        if resp.drag_stopped() {
            self.resize = None;
        }
        hot
    }

    /// Draws note `g`: a box with its text, headings and bullets set apart, cut off at the box.
    /// `hot`: the pointer is on it, so the resize handle shows.
    fn draw_note(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        g: &Geo,
        input: &Inputs<'_>,
        node: &penumbra_graph::NodeDef,
        hot: bool,
    ) {
        use egui::text::{LayoutJob, TextFormat};
        use penumbra_ops::note::{Line, spans, text_lines};
        let zoom = (g.rect.width() / g.graph.width().max(1.0)).max(0.01);
        let radius = CornerRadius::same((4.0 * zoom).round().clamp(0.0, 255.0) as u8);
        // While written in, the box grows to the text (see `note_overflow`).
        let editing = self.note_edit.as_ref().is_some_and(|e| e.node == g.id);
        let grow = self.note_overflow(ui, g);
        let rect = Rect { max: pos2(g.rect.max.x, g.rect.max.y + grow), ..g.rect };
        painter.rect_filled(rect, radius, theme::NOTE_FILL);
        painter.rect_stroke(rect, radius, Stroke::new(1.0, theme::NOTE_EDGE), StrokeKind::Inside);
        let inner = g.rect.shrink(8.0 * zoom);
        let size = NOTE_TEXT * zoom;
        // Below about 4 points the text is a grey smear; the box alone says a note is there.
        // While the note is written in, its text field draws the text.
        if !editing && size >= 4.0 && inner.width() > 0.0 && inner.height() > 0.0 {
            let text = penumbra_ops::note::text(node);
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner.width();
            let plain =
                TextFormat { font_id: FontId::proportional(size), color: theme::TEXT, ..Default::default() };
            let heading = TextFormat {
                font_id: FontId::proportional(size * 1.35),
                color: Color32::WHITE,
                ..Default::default()
            };
            if text.trim().is_empty() {
                let hint = "Empty note. Double-click it to write";
                job.append(hint, 0.0, TextFormat { color: theme::TEXT_WEAK, ..plain.clone() });
            } else {
                for (i, line) in text_lines(text).into_iter().enumerate() {
                    let (line, format, bullet) = match line {
                        Line::Heading(t) => (t, heading.clone(), false),
                        Line::Bullet(t) => (t, plain.clone(), true),
                        Line::Plain(t) => (t, plain.clone(), false),
                    };
                    if i > 0 {
                        job.append("\n", 0.0, format.clone());
                    }
                    if bullet {
                        job.append("\u{2022} ", 0.0, format.clone());
                    }
                    for (piece, name) in spans(line) {
                        let color = if name { theme::NOTE_NAME } else { format.color };
                        job.append(piece, 0.0, TextFormat { color, ..format.clone() });
                    }
                }
            }
            let galley = painter.layout_job(job);
            painter.with_clip_rect(inner.intersect(painter.clip_rect())).galley(
                inner.min,
                galley,
                theme::TEXT,
            );
        }
        if hot && input.can_edit {
            // Two short diagonal lines in the corner: the resize handle.
            let scale = zoom.clamp(0.6, 1.4);
            let c = g.rect.max - vec2(3.0, 3.0) * scale;
            let stroke = Stroke::new(1.2, theme::TEXT_WEAK);
            for d in [6.0, 11.0] {
                painter.line_segment([c - vec2(d * scale, 0.0), c - vec2(0.0, d * scale)], stroke);
            }
        }
        self.outline(ui, painter, g, input, rect, radius);
    }

    /// Names next to the ports, inside the node's edge: always for the inputs and for the outputs
    /// of a node with several of them (which one is which, `tex.render`'s `data` is no picture to
    /// look at), and for the port under the pointer.
    fn port_labels(&self, painter: &egui::Painter, g: &Geo, hovered: Option<PortHit>, zoom: f32) {
        let (font, gap) = port_label_style(zoom);
        let label = |p: Pos2, text: &str, is_input: bool| {
            let galley = painter.layout_no_wrap(text.to_string(), font.clone(), theme::TEXT);
            let size = galley.size();
            let min = if is_input {
                pos2(p.x + gap, p.y - size.y / 2.0)
            } else {
                pos2(p.x - gap - size.x, p.y - size.y / 2.0)
            };
            let rect = Rect::from_min_size(min, size).expand2(vec2(5.0, 2.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(14, 16, 18, 195),
            );
            painter.galley(min, galley, theme::TEXT);
        };
        let always = input_labels_shown(g, zoom);
        for port in &g.inputs {
            let is_hovered = hovered.is_some_and(|h| h.0 && (h.1, h.2) == port.target);
            if !(always || is_hovered) {
                continue;
            }
            let text = if port.previous && is_hovered {
                format!("{} (last frame)", port.name)
            } else {
                port.name.clone()
            };
            label(port.pos, &text, true);
        }
        let several = (g.outputs.len() > 1 || g.comp) && zoom >= 0.6;
        for port in &g.outputs {
            let is_hovered = hovered.is_some_and(|h| !h.0 && (h.1, h.2) == port.target);
            if is_hovered || several {
                label(port.pos, &port.name, false);
            }
        }
    }

    /// Ends a wire drag: connect, reconnect or disconnect.
    fn finish_wire(
        &mut self,
        net: &Network,
        types: &NodeTypes,
        geos: &[Geo],
        pointer: Option<Pos2>,
        actions: &mut Vec<Action>,
    ) {
        let target = pointer.and_then(|p| nearest_port(geos, p));
        let path = |id: NodeId| net.path_of(id);
        let out_kind = |id: NodeId, o: u32| {
            net.node(id)
                .and_then(|n| types.desc(&n.kind))
                .and_then(|d| d.outputs.get(o as usize))
                .map(|s| s.kind)
        };
        let in_kind = |id: NodeId, i: u32| {
            net.node(id)
                .and_then(|n| types.desc(&n.kind))
                .and_then(|d| d.inputs.get(i as usize))
                .map(|s| s.kind)
        };
        let mut ops: Vec<Op> = Vec::new();
        match self.drag {
            Drag::FromOutput { from, detached } => {
                let onto = target.filter(|t| t.0).map(|t| (t.1, t.2));
                if onto == detached && onto.is_some() {
                    return;
                }
                if let Some((node, input)) = detached
                    && let Some(to) = path(node)
                {
                    ops.push(Op::Disconnect { to, input });
                }
                if let Some((node, input)) = onto
                    && in_kind(node, input) == out_kind(from.0, from.1)
                    && let (Some(from_path), Some(to)) = (path(from.0), path(node))
                {
                    ops.push(Op::Connect { from: from_path, output: from.1, to, input });
                }
            }
            Drag::FromInput { to } => {
                if let Some((false, node, output)) = target
                    && out_kind(node, output) == in_kind(to.0, to.1)
                    && let (Some(from), Some(to_path)) = (path(node), path(to.0))
                {
                    ops.push(Op::Connect { from, output, to: to_path, input: to.1 });
                }
            }
            _ => return,
        }
        self.drag = Drag::None;
        if !ops.is_empty() {
            actions.push(Action::edit(ops));
        }
    }

    fn keys(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        canvas: Rect,
        layout: &mut Layout,
        actions: &mut Vec<Action>,
    ) {
        if ui.ctx().text_edit_focused() || self.add_menu.is_some() || self.wheel.is_some() {
            return;
        }
        // Keys go to the pane under the pointer, as in TouchDesigner.
        let Some(pointer) = ui.input(|i| i.pointer.hover_pos()).filter(|p| canvas.contains(*p)) else {
            return;
        };
        // Consume Shift+Tab before plain Tab because egui's Modifiers::NONE ignores extra Shift.
        let (delete, frame, wheel_toggle, add, wheel_hold, all, arrange) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace),
                i.consume_key(Modifiers::NONE, Key::F),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::A),
                i.consume_key(Modifiers::COMMAND, Key::A),
                i.consume_key(Modifiers::NONE, Key::L),
            )
        });
        if arrange {
            self.arrange(input, layout, actions);
        }
        // Components: Ctrl+G groups the selection, I goes into the selected component, U up
        // (TouchDesigner's keys).
        let (group, enter, up) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::G),
                i.consume_key(Modifiers::NONE, Key::I),
                i.consume_key(Modifiers::NONE, Key::U),
            )
        });
        // R starts the selection over, or every stateful node of the level shown (not an edit,
        // so also while Claude edits).
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::R)) {
            let ids: Vec<NodeId> = if self.selection.is_empty() {
                input
                    .net
                    .children(layout.level())
                    .filter(|n| input.types.desc(&n.kind).is_some_and(|d| d.stateful || d.container))
                    .map(|n| n.id)
                    .collect()
            } else {
                self.selection.iter().copied().collect()
            };
            if ids.is_empty() {
                actions.push(Action::Message("nothing to reset here".into()));
            } else {
                actions.push(Action::Reset(ids));
            }
        }
        if group && input.can_edit && !self.selection.is_empty() {
            actions.push(Action::Group(self.selection.iter().copied().collect()));
        }
        // Ctrl+C, Ctrl+X and Ctrl+V arrive as events of their own, the paste with the system
        // clipboard's text.
        let clipboard: Vec<egui::Event> = ui.input(|i| {
            i.events
                .iter()
                .filter(|e| matches!(e, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)))
                .cloned()
                .collect()
        });
        for event in clipboard {
            let selected: Vec<NodeId> = self.selection.iter().copied().collect();
            match event {
                egui::Event::Copy if !selected.is_empty() => actions.push(Action::Copy(selected)),
                egui::Event::Cut if input.can_edit && !selected.is_empty() => {
                    actions.push(Action::Cut(selected))
                }
                egui::Event::Paste(text) if input.can_edit => actions.push(Action::Paste {
                    text: Some(text),
                    level: layout.level(),
                    at: to_graph(canvas, layout.view, pointer),
                }),
                _ => {}
            }
        }
        if enter
            && let [only] = self.selection.iter().copied().collect::<Vec<_>>().as_slice()
            && input.net.node(*only).and_then(|n| input.types.desc(&n.kind)).is_some_and(|d| d.container)
        {
            self.enter(Some(*only), layout, input.now);
        }
        if up && let Some(level) = layout.level() {
            let parent = input.net.node(level).and_then(|n| n.parent);
            self.enter(parent, layout, input.now);
            // Coming out, the component just left is selected.
            self.select([level]);
        }
        if delete && input.can_edit && !self.selection.is_empty() {
            let ops: Vec<Op> = self
                .selection
                .iter()
                .filter_map(|id| input.net.path_of(*id))
                .map(|path| Op::Delete { path })
                .collect();
            actions.push(Action::edit(ops));
        }
        if frame {
            self.frame_all();
        }
        if add {
            // Tab also moves keyboard focus; here it means "add a node" and nothing else.
            ui.ctx().memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            if input.can_edit {
                self.open_add_menu(input, pointer, to_graph(canvas, layout.view, pointer));
            }
        }
        if (wheel_toggle || wheel_hold) && input.can_edit {
            ui.ctx().memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            let hold_key = wheel_hold.then_some(Key::A);
            let at = to_graph(canvas, layout.view, pointer);
            self.wheel =
                Some(crate::wheel::FamilyWheel::open(pointer, at, hold_key, ui.ctx().content_rect()));
        }
        if all {
            self.select(input.net.children(layout.level()).map(|n| n.id));
        }
    }

    fn family_wheel(&mut self, ui: &Ui, input: &Inputs<'_>, auto: &mut automation::Registry) {
        let Some(wheel) = self.wheel.as_ref() else { return };
        if !input.can_edit {
            self.wheel = None;
            return;
        }
        match wheel.show(ui, auto) {
            crate::wheel::WheelOutcome::Open => {}
            crate::wheel::WheelOutcome::Close => self.wheel = None,
            crate::wheel::WheelOutcome::Pick { tab, screen, at } => {
                self.wheel = None;
                match tab {
                    Some(t) => self.open_add_menu_tab(screen, at, t),
                    None => self.open_add_menu(input, screen, at),
                }
            }
        }
    }

    fn add_menu(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        level: Option<NodeId>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(menu) = self.add_menu.as_mut() else { return };
        menu.in_component = !level_path(input.net, level).is_root();
        let outcome = menu.show(ui, input.types, input.library, auto);
        self.add_tab.clone_from(&menu.tab);
        self.add_shelf.clone_from(&menu.shelf);
        let at = menu.at;
        let replacing = self.replacing;
        match outcome {
            Outcome::Open => return,
            Outcome::Remove(name) => {
                actions.push(Action::RemoveComponent(name));
                return;
            }
            Outcome::Close => {}
            Outcome::Chosen(kind) if replacing.is_some() => match replacing {
                Some(_) if kind.starts_with(crate::add_dialog::LIBRARY_MARK) => {
                    actions.push(Action::Message(
                        "a component cannot replace a node; delete the node and add the component".into(),
                    ))
                }
                Some(node) => actions.push(Action::Replace { node, kind }),
                None => {}
            },
            Outcome::Chosen(kind) if kind.starts_with(crate::add_dialog::LIBRARY_MARK) => {
                let name = kind.trim_start_matches(crate::add_dialog::LIBRARY_MARK).to_string();
                actions.push(Action::AddComponent { name, level, at });
            }
            Outcome::Chosen(kind) => {
                let name = fresh_name(input.net, level, &kind);
                if let Ok(name) = name.parse()
                    && let Ok(path) = level_path(input.net, level).child(name)
                {
                    let mut ops = vec![Op::Create { path: path.clone(), kind, params: Default::default() }];
                    // A single selected node with a matching output feeds the new node, which
                    // then goes right of it (placed by the layout); otherwise at the pointer.
                    if let [only] = self.selection.iter().copied().collect::<Vec<_>>().as_slice()
                        && let Some(connect) = auto_connect(input, *only, &path, ops.first())
                    {
                        ops.push(connect);
                    } else if let Ok(pos) = penumbra_graph::check_pos([at.x, at.y]) {
                        ops.push(Op::Place { path, pos: Some(pos) });
                    }
                    actions.push(Action::Edit { ops, label: String::new(), group: None });
                }
            }
        }
        self.add_menu = None;
        self.replacing = None;
    }
}

/// A connection from `source`'s first output to the new node's first input of the same kind.
fn auto_connect(input: &Inputs<'_>, source: NodeId, new: &NodePath, create: Option<&Op>) -> Option<Op> {
    let Some(Op::Create { kind, .. }) = create else { return None };
    let src = input.net.node(source)?;
    let out = input.types.desc(&src.kind)?.outputs.first()?.kind;
    let index = input.types.desc(kind)?.inputs.iter().position(|i| i.kind == out)?;
    Some(Op::Connect {
        from: input.net.path_of(source)?,
        output: 0,
        to: new.clone(),
        input: u32::try_from(index).ok()?,
    })
}

/// The port within pick distance of `p`: `(is_input, node, index)`.
/// The path of param `name` of node `id`, for an edit.
/// The text of a note being written in, laid out as [`Editor::draw_note`] draws it, so it does not
/// jump: the same size, a `# ` line larger and brighter, names in backticks in their colour. The
/// markup stays visible, since the text field edits it.
fn note_edit_job(text: &str, size: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let plain = TextFormat { font_id: FontId::proportional(size), color: theme::TEXT, ..Default::default() };
    let heading = TextFormat {
        font_id: FontId::proportional(size * 1.35),
        color: Color32::WHITE,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    for line in text.split_inclusive('\n') {
        let format = if line.starts_with("# ") { heading.clone() } else { plain.clone() };
        let body = line.trim_end_matches(['\n', '\r']);
        let mut rest = body;
        while let Some(open) = rest.find('`') {
            let Some(len) = rest[open + 1..].find('`') else { break };
            let end = open + len + 2;
            job.append(&rest[..open], 0.0, format.clone());
            job.append(&rest[open..end], 0.0, TextFormat { color: theme::NOTE_NAME, ..format.clone() });
            rest = &rest[end..];
        }
        job.append(rest, 0.0, format.clone());
        job.append(&line[body.len()..], 0.0, format);
    }
    job
}

fn net_param(input: &Inputs<'_>, id: NodeId, name: &str) -> Option<ParamPath> {
    let path = input.net.path_of(id)?;
    ParamPath::new(path, penumbra_core::Name::new(name).ok()?).ok()
}

/// Whether nothing lies over the canvas at `p`, such as the add dialog or a menu. Ports are found
/// by their distance to the pointer, so egui does not keep it from the ones that are covered.
fn uncovered(ui: &Ui, p: Pos2) -> bool {
    ui.ctx().layer_id_at(p) == Some(ui.layer_id())
}

fn nearest_port(geos: &[Geo], p: Pos2) -> Option<(bool, NodeId, u32)> {
    let mut best: Option<(f32, (bool, NodeId, u32))> = None;
    for g in geos {
        for (is_input, ports) in [(true, &g.inputs), (false, &g.outputs)] {
            for port in ports {
                let d = port.pos.distance(p);
                if d <= PORT_PICK && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, (is_input, port.target.0, port.target.1)));
                }
            }
        }
    }
    best.map(|(_, port)| port)
}

fn fit_rect(area: Rect, aspect: f32) -> Rect {
    if !(aspect.is_finite() && aspect > 0.0) {
        return area;
    }
    let w = area.width().min(area.height() * aspect);
    let h = w / aspect;
    Rect::from_center_size(area.center(), vec2(w, h))
}

/// What a right-click on a wire offers: deleting the connection; on a binding line, removing
/// each of the bindings it stands for. Closes when the wire is gone meanwhile.
fn wire_menu(
    ui: &mut Ui,
    input: &Inputs<'_>,
    key: WireKey,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let net = input.net;
    match key {
        WireKey::Input((node, slot)) => {
            let source = net.node(node).and_then(|n| n.inputs.get(slot as usize).copied().flatten());
            let (Some(to), Some(_)) = (net.path_of(node), source) else {
                ui.close();
                return;
            };
            ui.add_enabled_ui(input.can_edit, |ui| {
                let r = ui.button("Delete connection");
                auto.add("wire.delete", r.rect, "Delete connection");
                if r.clicked() {
                    actions.push(Action::edit(vec![Op::Disconnect { to, input: slot }]));
                    ui.close();
                }
            });
        }
        WireKey::Binding((src, reader)) => {
            let unbinds = binding_unbinds(net, src, reader);
            if unbinds.is_empty() {
                ui.close();
                return;
            }
            ui.add_enabled_ui(input.can_edit, |ui| {
                for (i, op) in unbinds.iter().enumerate() {
                    let Op::Unbind { param, component } = op else { continue };
                    let text = match component {
                        Some(c) => format!("Remove binding {param}.{c}"),
                        None => format!("Remove binding {param}"),
                    };
                    let r = ui.button(&text);
                    auto.add(format!("wire.unbind.{i}"), r.rect, text);
                    if r.clicked() {
                        actions.push(Action::edit(vec![op.clone()]));
                        ui.close();
                    }
                }
                if unbinds.len() > 1 {
                    let r = ui.button(format!("Remove all {} bindings", unbinds.len()));
                    auto.add("wire.unbind_all", r.rect, "Remove all bindings");
                    if r.clicked() {
                        actions.push(Action::edit(unbinds.clone()));
                        ui.close();
                    }
                }
            });
        }
    }
}

/// The unbind ops for every binding a line from `src` to `reader` stands for: those of `reader`
/// (or of nodes inside it) that read `src` (or a node inside it).
fn binding_unbinds(net: &Network, src: NodeId, reader: NodeId) -> Vec<Op> {
    let within = |id: NodeId, top: NodeId| {
        let mut current = Some(id);
        for _ in 0..=NodePath::MAX_DEPTH {
            match current {
                Some(c) if c == top => return true,
                Some(c) => current = net.node(c).and_then(|n| n.parent),
                None => return false,
            }
        }
        false
    };
    let mut ops = Vec::new();
    for node in net.nodes().filter(|n| within(n.id, reader)) {
        let Some(path) = net.path_of(node.id) else { continue };
        for (part, bind) in &node.binds {
            if within(bind.node, src)
                && let Ok(param) = penumbra_core::ParamPath::new(path.clone(), part.param.clone())
            {
                ops.push(Op::Unbind { param, component: part.component });
            }
        }
    }
    ops
}

/// The editor's options, from a right-click on empty space; returns whether "Arrange" was
/// clicked.
fn options_menu(
    ui: &mut Ui,
    input: &Inputs<'_>,
    layout: &mut Layout,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
    selected: usize,
) -> bool {
    use penumbra_graph::ThumbnailMode;
    let label = if selected > 1 { "Arrange selection" } else { "Arrange" };
    let r = ui.button(format!("{label}  (L)")).on_hover_text(
        "Moves the nodes so wires cross less and run straight. A note goes along with the nodes it lies on or next to, and no node ends up under it. With two or more nodes selected, only the selection moves; else every node shown. Ctrl+Z puts them back",
    );
    auto.add("options.arrange", r.rect, label);
    let arrange = r.clicked();
    if arrange {
        ui.close();
    }
    ui.separator();
    let mut options = layout.options;
    let r = ui
        .checkbox(&mut options.chan_bars, "Channel bars")
        .on_hover_text("A bar under each single-channel value: green, red while the value is negative");
    auto.add("options.chan_bars", r.rect, "Channel bars");
    let r = ui
        .checkbox(&mut options.viewer_background, "Viewer as background")
        .on_hover_text("The viewer's picture behind the network, dimmed so nodes and wires stay readable");
    auto.add("options.viewer_background", r.rect, "Viewer as background");
    let r = ui.checkbox(&mut options.binding_lines, "All binding lines").on_hover_text(
        "On: a line for every binding. Off: a short stub on the driven node; the line shows only while the source or the driven node is selected or under the pointer",
    );
    auto.add("options.binding_lines", r.rect, "All binding lines");
    layout.set_options(options, input.now);
    ui.separator();
    let r = ui.button("Helpers").on_hover_text(
        "Displays, output windows, what paces the show clock, resolution, state, OSC, HTTP, audio, show-machine checks",
    );
    auto.add("options.helpers", r.rect, "Helpers");
    if r.clicked() {
        actions.push(Action::OpenHelpers);
        ui.close();
    }
    // Show mode lives here, away from the status bar: a button beside Play was hit by accident.
    let keys = egui::RichText::new(ui.ctx().format_shortcut(&SHOW_MODE_KEYS)).color(theme::TEXT_WEAK);
    let r = ui.add(egui::Button::new("Show mode").shortcut_text(keys)).on_hover_text(
        "Locks the project for a performance: no edits, nothing written or reloaded, a restart by itself after a crash. Unlock takes two clicks on the show screen",
    );
    auto.add("options.show_mode", r.rect, "Show mode");
    if r.clicked() {
        actions.push(Action::Show(true));
        ui.close();
    }
    ui.separator();
    ui.label(egui::RichText::new("Thumbnails").color(theme::TEXT_WEAK));
    let current = input.thumbnail_mode;
    for mode in ThumbnailMode::ALL {
        let tip = match mode {
            ThumbnailMode::Always => "every visible node shows a live picture",
            ThumbnailMode::WhenFree => {
                "thumbnails never cause a cook; a node shows its picture only while the node is \
                 up to date anyway (cooking for an output or the viewer, or nothing changed)"
            }
            ThumbnailMode::Never => "no thumbnails",
        };
        let r = ui.radio(mode == current, mode.name()).on_hover_text(tip);
        auto.add(format!("thumbnails.{}", mode.name().replace(' ', "_")), r.rect, mode.name());
        if r.clicked() {
            if mode != current {
                thumbnails(actions, Some(mode), None);
            }
            ui.close();
        }
    }
    // How often a live thumbnail cooks: every frame (the default) is smooth, every 6th spares the
    // GPU in large networks.
    ui.add_enabled_ui(current == ThumbnailMode::Always, |ui| {
        ui.label(egui::RichText::new("Thumbnail rate").color(theme::TEXT_WEAK));
        for every in THUMBNAIL_EVERY {
            let hz = input.fps / f64::from(every);
            let label = if every == 1 { format!("{hz:.0} Hz, every frame") } else { format!("{hz:.0} Hz") };
            let r = ui.radio(every == input.thumbnail_every, label).on_hover_text(if every == 1 {
                "a live thumbnail cooks every frame".to_string()
            } else {
                format!("a live thumbnail cooks once in {every} frames at most")
            });
            auto.add(format!("thumbnails.every_{every}"), r.rect, format!("{hz:.0} Hz"));
            if r.clicked() {
                if every != input.thumbnail_every {
                    thumbnails(actions, None, Some(every));
                }
                ui.close();
            }
        }
    });
    arrange
}

/// Sets the project's thumbnail mode or rate, as `cook.thumbnails` does.
fn thumbnails(actions: &mut Vec<Action>, mode: Option<penumbra_graph::ThumbnailMode>, every: Option<u32>) {
    match penumbra_engine::commands::thumbnail_ops(mode, every) {
        Ok(ops) => actions.push(Action::Edit { ops, label: "thumbnails".into(), group: None }),
        Err(e) => actions.push(Action::Message(e.0)),
    }
}

/// The thumbnail rates the options menu offers, as frames between two cooks of a node.
const THUMBNAIL_EVERY: [u32; 4] = [1, 2, 3, 6];

/// How bright the viewer's picture behind the network is drawn: dimmed, or bright pictures
/// would swallow the wires.
const BACKDROP_TINT: Color32 = Color32::from_gray(150);

/// The viewer's picture (a texture, a geometry's or material's preview) behind the network,
/// as large as fits the canvas. Draws nothing for other data or before the first cook.
fn draw_backdrop(
    painter: &egui::Painter,
    canvas: Rect,
    (id, output): (NodeId, u32),
    input: &Inputs<'_>,
    textures: &mut Textures,
) {
    let Some(outputs) = input.outputs.get(&id) else { return };
    let Some(data) = outputs.get(output as usize).or_else(|| outputs.first()) else { return };
    let tex = match data.kind() {
        DataKind::Tex => data.get::<penumbra_gpu::Tex>(),
        _ => crate::viewer::preview_of(data),
    };
    // The viewer's key: the same picture shares one display copy.
    let Some(tex) = tex else { return };
    let Some(tid) = textures.show((id, output), tex) else { return };
    let aspect = tex.width() as f32 / tex.height().max(1) as f32;
    let fit = fit_rect(canvas, aspect).round_to_pixels(painter.pixels_per_point());
    painter.image(tid, fit, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), BACKDROP_TINT);
}

/// How many lines of 12 graph units fit into `body` below a margin of 4. Counted in graph
/// units with some slack: in screen points the height of 28 (two lines exactly) came out just
/// below or above two at different zoom levels, and the second line came and went while
/// zooming.
fn lines_fit(body: Rect, zoom: f32) -> usize {
    ((body.height() / zoom.max(1e-3) - 4.0) / 12.0 + 0.01).floor().max(1.0) as usize
}

/// The font of port labels and their distance from the port at `zoom`.
fn port_label_style(zoom: f32) -> (FontId, f32) {
    (FontId::proportional(11.0 * zoom.clamp(0.6, 1.4)), (PORT_R + 4.0) * zoom.clamp(0.6, 1.4))
}

/// Whether the inputs of `g` are named whether hovered or not: a node with several, and a
/// component, whose ports are named by their nodes.
fn input_labels_shown(g: &Geo, zoom: f32) -> bool {
    (g.inputs.len() > 1 || g.comp) && zoom >= 0.6
}

/// Room a control on the body of `g` leaves at the right edge, in screen points: the output
/// port, or the output labels where they are shown (a dropdown names its two outputs).
fn control_margin(painter: &egui::Painter, g: &Geo, zoom: f32) -> f32 {
    if !((g.outputs.len() > 1 || g.comp) && zoom >= 0.6) {
        return PORT_PICK;
    }
    let (font, gap) = port_label_style(zoom);
    let widest = g
        .outputs
        .iter()
        .map(|p| painter.layout_no_wrap(p.name.clone(), font.clone(), theme::TEXT_WEAK).size().x)
        .fold(0.0f32, f32::max);
    PORT_PICK.max(gap + widest + 3.0)
}

/// How far the input labels of `g` reach into its body from the left edge, in screen points; 0
/// when they are not shown.
fn input_labels_width(painter: &egui::Painter, g: &Geo, zoom: f32) -> f32 {
    if !input_labels_shown(g, zoom) {
        return 0.0;
    }
    let (font, gap) = port_label_style(zoom);
    let widest = g
        .inputs
        .iter()
        .map(|p| painter.layout_no_wrap(p.name.clone(), font.clone(), theme::TEXT_WEAK).size().x)
        .fold(0.0f32, f32::max);
    gap + widest + 3.0
}

/// Lines of text in a node's body, from its top: past the input labels (`text_left` points in
/// from the left edge), each cut short with an ellipsis where it would run past the body.
fn body_lines(painter: &egui::Painter, body: Rect, lines: &[String], zoom: f32, text_left: f32) {
    let left = body.min.x + text_left.max(4.0 * zoom);
    let width = body.max.x - 4.0 * zoom - left;
    if width < 12.0 * zoom {
        return;
    }
    for (i, line) in lines.iter().take(lines_fit(body, zoom)).enumerate() {
        let mut job = egui::text::LayoutJob::simple_singleline(
            line.clone(),
            FontId::proportional(10.0 * zoom),
            theme::TEXT,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let galley = painter.layout_job(job);
        painter.galley(pos2(left, body.min.y + (3.0 + 12.0 * i as f32) * zoom), galley, theme::TEXT);
    }
}

/// A chan node's body with one sample per channel: one channel as its value with a bar (red
/// while negative), several as a short list. Channels with many samples get a plot instead
/// ([`crate::plot::body`]). The text starts `text_left` points in from the left edge, past the
/// input labels.
fn chan_body(
    painter: &egui::Painter,
    body: Rect,
    chans: &penumbra_core::Chans,
    zoom: f32,
    bars: bool,
    text_left: f32,
) {
    let channels = chans.channels();
    // The part of the body clear of the input labels.
    let clear =
        Rect::from_min_max(pos2((body.min.x + text_left.max(0.0)).min(body.max.x), body.min.y), body.max);
    if let [only] = channels {
        let v = only.value();
        if bars {
            let bar = Rect::from_min_size(
                pos2(body.min.x + 8.0 * zoom, body.max.y - 7.0 * zoom),
                vec2((body.width() - 16.0 * zoom) * (v.abs().min(1.0) as f32), 3.0 * zoom),
            );
            let color = if v < 0.0 { theme::NEGATIVE } else { theme::kind_color(DataKind::Chan) };
            painter.rect_filled(bar, CornerRadius::ZERO, color);
        }
        let text = if only.name.as_str() == "value" {
            format_value(v)
        } else {
            format!("{} {}", only.name, format_value(v))
        };
        painter.text(
            pos2(clear.center().x, body.min.y + 11.0 * zoom),
            Align2::CENTER_CENTER,
            text,
            FontId::monospace(12.0 * zoom),
            theme::TEXT,
        );
        return;
    }
    let line = 12.0 * zoom;
    let fit = lines_fit(body, zoom);
    let more = channels.len().saturating_sub(fit);
    let shown = if more > 0 { fit.saturating_sub(1) } else { fit };
    for (i, c) in channels.iter().take(shown).enumerate() {
        painter.text(
            pos2(clear.min.x + 6.0 * zoom, body.min.y + 3.0 * zoom + i as f32 * line),
            Align2::LEFT_TOP,
            format!("{} {}", c.name, format_value(c.value())),
            FontId::monospace(10.0 * zoom),
            theme::channel_color(i),
        );
    }
    let footer = if channels.is_empty() {
        "no channels".to_string()
    } else if more > 0 {
        format!("+{} more", more + 1)
    } else {
        String::new()
    };
    if !footer.is_empty() {
        painter.text(
            pos2(clear.min.x + 6.0 * zoom, body.min.y + 3.0 * zoom + shown as f32 * line),
            Align2::LEFT_TOP,
            footer,
            FontId::monospace(10.0 * zoom),
            theme::TEXT_WEAK,
        );
    }
}

/// Most channels a node's tooltip names; it counts the rest.
const TIP_CHANNELS: usize = 16;

/// The tooltip lines for one chan output: each channel's name and value now. The body leaves
/// some names out (a lone `value`, all but the first on a plot); here they can be read.
fn channel_lines(chans: &penumbra_core::Chans) -> String {
    let channels = chans.channels();
    let mut text = match channels.len() {
        0 => return "\nno channels".to_string(),
        1 => "\n1 channel".to_string(),
        n => format!("\n{n} channels"),
    };
    if chans.window() > 1 {
        text.push_str(&format!(", {} samples at {} per second", chans.len(), format_value(chans.rate())));
    }
    for c in channels.iter().take(TIP_CHANNELS) {
        text.push_str(&format!("\n  {}  {}", c.name, format_value(c.value())));
    }
    if channels.len() > TIP_CHANNELS {
        text.push_str(&format!("\n  +{} more", channels.len() - TIP_CHANNELS));
    }
    text
}

/// A table node's body: its first rows, cells separated by spaces.
fn table_body(painter: &egui::Painter, body: Rect, table: &penumbra_core::Table, zoom: f32) {
    let line = 12.0 * zoom;
    let fit = lines_fit(body, zoom);
    let max_chars = ((body.width() - 8.0 * zoom) / (6.0 * zoom)).max(1.0) as usize;
    for (i, row) in table.rows().iter().take(fit).enumerate() {
        let cells: Vec<_> = row.iter().map(|c| format_cell(c)).collect();
        let text: String =
            cells.join("  ").chars().take(max_chars).map(|c| if c.is_control() { ' ' } else { c }).collect();
        painter.text(
            pos2(body.min.x + 4.0 * zoom, body.min.y + 3.0 * zoom + i as f32 * line),
            Align2::LEFT_TOP,
            text,
            FontId::monospace(10.0 * zoom),
            theme::TEXT,
        );
    }
    if table.num_rows() == 0 {
        painter.text(
            body.center(),
            Align2::CENTER_CENTER,
            "empty",
            FontId::proportional(11.0 * zoom),
            theme::TEXT_WEAK,
        );
    }
}

/// A swatch of each light's colour and what kind it is; only how many beside input ports
/// (`ports`), whose names take the left side.
fn light_body(painter: &egui::Painter, body: Rect, lights: &penumbra_gpu::Lights, ports: bool, zoom: f32) {
    if ports {
        let n = lights.0.len();
        painter.text(
            pos2(body.max.x - 8.0 * zoom, body.center().y),
            Align2::RIGHT_CENTER,
            format!("{n} light{}", if n == 1 { "" } else { "s" }),
            FontId::proportional(10.0 * zoom),
            theme::TEXT,
        );
        return;
    }
    let line = 12.0 * zoom;
    let fit = lines_fit(body, zoom);
    let shown = if lights.0.len() > fit { fit.saturating_sub(1) } else { fit };
    for (i, l) in lights.0.iter().take(shown).enumerate() {
        let y = body.min.y + 3.0 * zoom + i as f32 * line;
        let swatch =
            Rect::from_min_size(pos2(body.min.x + 4.0 * zoom, y + 1.0 * zoom), vec2(10.0, 10.0) * zoom);
        painter.rect_filled(swatch, CornerRadius::same(2), crate::viewer::light_swatch(l));
        painter.text(
            pos2(swatch.max.x + 4.0 * zoom, y),
            Align2::LEFT_TOP,
            crate::viewer::light_name(l),
            FontId::proportional(10.0 * zoom),
            theme::TEXT,
        );
    }
    if lights.0.len() > shown {
        painter.text(
            pos2(body.min.x + 4.0 * zoom, body.min.y + 3.0 * zoom + shown as f32 * line),
            Align2::LEFT_TOP,
            format!("{} more", lights.0.len() - shown),
            FontId::proportional(10.0 * zoom),
            theme::TEXT_WEAK,
        );
    }
}

pub fn format_value(v: f64) -> String {
    if !v.is_finite() {
        return format!("{v}");
    }
    if v.abs() >= 1000.0 { format!("{v:.1}") } else { format!("{v:.3}") }
}

/// A table cell as the UI shows it: a number with a fraction or an exponent to four significant
/// digits, keeping every digit before the point. Whole numbers and text stay as they are, since
/// they may be counts or names. The table itself keeps the exact number.
pub fn format_cell(cell: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let text = cell.trim();
    let Some(v) = text.parse::<f64>().ok().filter(|v| v.is_finite()) else {
        return Cow::Borrowed(cell);
    };
    if v == 0.0 {
        return if text.starts_with('-') { Cow::Borrowed("0") } else { Cow::Borrowed(cell) };
    }
    if !text.contains(['.', 'e', 'E']) {
        return Cow::Borrowed(cell);
    }
    let magnitude = v.abs().log10().floor();
    let short = if (-4.0..15.0).contains(&magnitude) {
        let decimals = (3.0 - magnitude).max(0.0) as usize;
        let fixed = format!("{v:.decimals$}");
        if fixed.contains('.') {
            fixed.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            fixed
        }
    } else {
        format!("{v:.3e}")
    };
    if short.len() < text.len() { Cow::Owned(short) } else { Cow::Borrowed(cell) }
}

fn wire(painter: &egui::Painter, points: &[Pos2], color: Color32, zoom: f32, hot: bool) {
    let width = if hot { 3.0 } else { 2.0 } * zoom.clamp(0.5, 1.5);
    let stroke = Stroke::new(width, if hot { color } else { color.gamma_multiply(0.8) });
    painter.add(Shape::line(points.to_vec(), stroke));
}

/// A wire into an input that reads the previous frame (`InputSpec::previous`).
fn wire_previous(painter: &egui::Painter, points: &[Pos2], color: Color32, zoom: f32, hot: bool) {
    let width = if hot { 3.0 } else { 2.0 } * zoom.clamp(0.5, 1.5);
    let stroke = Stroke::new(width, if hot { color } else { color.gamma_multiply(0.8) });
    painter.extend(Shape::dashed_line(points, stroke, 7.0 * zoom, 5.0 * zoom));
}

/// The distance from `p` to the nearest point of a line through `points`.
fn distance_to_line(p: Pos2, points: &[Pos2]) -> f32 {
    let segment = |a: Pos2, b: Pos2| {
        let ab = b - a;
        let len2 = ab.length_sq();
        let t = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
        p.distance(a + ab * t)
    };
    match points {
        [] => f32::INFINITY,
        [only] => p.distance(*only),
        _ => points
            .windows(2)
            .filter_map(|w| Some(segment(*w.first()?, *w.get(1)?)))
            .fold(f32::INFINITY, f32::min),
    }
}

/// The point at `t` (0 to 1) of the way along a line through `points`.
fn along(points: &[Pos2], t: f32) -> Option<Pos2> {
    let pairs = || points.windows(2).filter_map(|w| Some((*w.first()?, *w.get(1)?)));
    let mut left = pairs().map(|(a, b)| a.distance(b)).sum::<f32>() * t;
    for (a, b) in pairs() {
        let d = a.distance(b);
        if d >= left && d > 0.0 {
            return Some(a + (b - a) * (left / d));
        }
        left -= d;
    }
    points.first().copied()
}

/// Automation ids for the wires (`wire./reader.slot`) and binding lines (`binding./src>/reader`):
/// a small rect on each line where a click picks it, near its middle and off the nodes.
fn register_lines(
    net: &Network,
    lines: &[(WireKey, Vec<Pos2>)],
    nodes: &[Rect],
    auto: &mut automation::Registry,
) {
    const SPOTS: [f32; 9] = [0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8, 0.1, 0.9];
    for (key, points) in lines {
        let free = |p: &Pos2| !nodes.iter().any(|r| r.expand(PORT_PICK).contains(*p));
        let Some(mid) = SPOTS.iter().filter_map(|t| along(points, *t)).find(free) else { continue };
        let rect = Rect::from_center_size(mid, Vec2::splat(6.0));
        let id = match key {
            WireKey::Input((node, slot)) => net.path_of(*node).map(|p| format!("wire.{p}.{slot}")),
            WireKey::Binding((src, reader)) => {
                net.path_of(*src).zip(net.path_of(*reader)).map(|(s, r)| format!("binding.{s}>{r}"))
            }
        };
        if let Some(id) = id {
            auto.add(id, rect, "wire");
        }
    }
}

/// Outputs read outside the component shown (an output node's readers): a stub to the right
/// with the first reader's path.
fn draw_outside_readers(
    painter: &egui::Painter,
    placed: &Placed<'_>,
    outside_readers: &BTreeMap<(NodeId, u32), Vec<NodeId>>,
) {
    let zoom = placed.view.zoom;
    for g in &placed.geos {
        for port in &g.outputs {
            let Some(readers) = outside_readers.get(&port.target) else { continue };
            let a = port.pos;
            let b = a + vec2(36.0 * zoom, 0.0);
            wire(painter, &flatten(&[wire_points(a, b, zoom)]), theme::kind_color(port.kind), zoom, false);
            if zoom > 0.45 {
                let text = placed.stub_text(readers);
                painter.text(
                    b + vec2(3.0, 0.0),
                    Align2::LEFT_CENTER,
                    text,
                    placed.stub_font(),
                    theme::TEXT_WEAK,
                );
            }
        }
    }
}

/// A dashed line as bindings and node references draw it.
fn dashed(painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32, zoom: f32) {
    let width = 1.5 * zoom.clamp(0.5, 1.5);
    painter.extend(egui::Shape::dashed_line(&[a, b], Stroke::new(width, color), 6.0 * zoom, 4.0 * zoom));
}

/// The stub above a node following params of its component: `parent.preset` for one,
/// `parent: 3 params` for more.
fn follow_stub_text(names: &[Name]) -> String {
    let mut names: Vec<&str> = names.iter().map(Name::as_str).collect();
    names.sort_unstable();
    names.dedup();
    let parent = penumbra_graph::follow::PARENT;
    match names.as_slice() {
        [] => parent.to_string(),
        [one] => format!("{parent}.{one}"),
        more => format!("{parent}: {} params", more.len()),
    }
}

/// Bindings: a dashed line from the source's first chan output to the top of the node whose
/// param it drives, one per pair of nodes. Unless every line is asked for, only the lines of the
/// selected nodes and the one under the pointer are drawn: one channel often drives many nodes,
/// and its fan of lines would cover the network. The others are a short stub on the node they
/// drive. One from outside the component shown is a stub above the node, with the source's path;
/// one to a node outside a stub below the source, with the reader's path.
fn draw_bindings(
    painter: &egui::Painter,
    input: &Inputs<'_>,
    placed: &Placed<'_>,
    selection: &BTreeSet<NodeId>,
    hovered: Option<NodeId>,
    hovered_line: Option<WireKey>,
) -> Vec<(WireKey, Vec<Pos2>)> {
    let zoom = placed.view.zoom;
    let bindings = placed.bindings();
    let mut lines: Vec<(WireKey, Vec<Pos2>)> = Vec::new();
    for (src, readers) in &bindings.to_outside {
        let Some(from) = placed.geo(*src) else { continue };
        // Out of the bottom (bindings into a node come in at the top), clear of the
        // neighbours to the right.
        let a = from.rect.center_bottom();
        let b = a + vec2(0.0, 28.0 * zoom);
        let color = theme::kind_color(DataKind::Chan).gamma_multiply(0.7);
        dashed(painter, a, b, color, zoom);
        painter.circle_filled(a, 3.0 * zoom, color);
        if zoom > 0.45 {
            let readers: Vec<NodeId> = readers.iter().copied().collect();
            let text = placed.stub_text(&readers);
            painter.text(b + vec2(0.0, 2.0), Align2::CENTER_TOP, text, placed.stub_font(), theme::TEXT_WEAK);
        }
    }
    for (src, reader) in &bindings.from_outside {
        let Some(to) = placed.geo(*reader) else { continue };
        let b = pos2(to.rect.center().x, to.rect.min.y);
        let a = b - vec2(0.0, 28.0 * zoom);
        // A node following its component's params says so as its param rows do: `parent.x`,
        // in the components' colour.
        let follows = bindings.follows.get(&(*src, *reader));
        let color = match follows {
            Some(_) => theme::COMPONENT.gamma_multiply(0.8),
            None => theme::kind_color(DataKind::Chan).gamma_multiply(0.7),
        };
        dashed(painter, a, b, color, zoom);
        painter.circle_filled(b, 3.0 * zoom, color);
        if zoom > 0.45 {
            let (text, text_color) = match follows {
                Some(names) => (follow_stub_text(names), theme::COMPONENT),
                None => (placed.stub_text(&[*src]), theme::TEXT_WEAK),
            };
            painter.text(a - vec2(0.0, 2.0), Align2::CENTER_BOTTOM, text, placed.stub_font(), text_color);
        }
    }
    for (src, reader) in bindings.pairs {
        let Some(to) = placed.geo(reader) else { continue };
        let Some(from) = placed.geo(src) else { continue };
        let kind = if bindings.cells.contains(&(src, reader)) { DataKind::Table } else { DataKind::Chan };
        // A component holding the channel has no chan port: from its right edge.
        let chan_out = from.outputs.iter().find(|o| o.kind == kind).map(|o| o.pos);
        let Some(a) = chan_out.or_else(|| from.comp.then(|| from.rect.right_center())) else {
            continue;
        };
        let b = top_or_bottom(from.rect, to.rect);
        let key = WireKey::Binding((src, reader));
        let hot = input.highlight.contains(&reader) && input.highlight.contains(&src);
        let touched = [src, reader].iter().any(|id| selection.contains(id) || hovered == Some(*id))
            || hovered_line == Some(key);
        let color = theme::kind_color(kind).gamma_multiply(if hot || touched { 1.0 } else { 0.7 });
        if input.binding_lines || hot || touched {
            dashed(painter, a, b, color, zoom);
            lines.push((key, vec![a, b]));
        } else {
            let away = if b.y > to.rect.center().y { 1.0 } else { -1.0 };
            dashed(painter, b, b + vec2(0.0, 12.0 * zoom * away), color, zoom);
        }
        painter.circle_filled(b, 3.0 * zoom, color);
    }
    lines
}

/// Where a dashed line from `from` enters `to`: the middle of its top, or of its bottom when
/// the source lies below it.
fn top_or_bottom(from: Rect, to: Rect) -> Pos2 {
    if from.center().y > to.max.y { pos2(to.center().x, to.max.y) } else { pos2(to.center().x, to.min.y) }
}

/// Node references (tex.select, tex.feedback): a dashed line in the data kind's colour from the
/// named node's first output to the top of the node that names it.
fn draw_references(painter: &egui::Painter, input: &Inputs<'_>, placed: &Placed<'_>) {
    let (net, zoom) = (placed.net, placed.view.zoom);
    for node in net.children(placed.level) {
        let Some(to) = placed.geo(node.id) else { continue };
        let Some(desc) = input.types.desc(&node.kind) else { continue };
        for spec in desc.params.iter().filter(|s| s.node_ref) {
            let Some(text) = node.param(desc, &spec.name).and_then(|v| v.as_str()) else { continue };
            if text.trim().is_empty() {
                continue;
            }
            let Ok(src) = net.resolve_from(node.id, text) else { continue };
            let Some(from) = placed.geo(src) else { continue };
            let Some((a, kind)) = from.outputs.first().map(|o| (o.pos, o.kind)) else { continue };
            let b = top_or_bottom(from.rect, to.rect);
            let color = theme::kind_color(kind).gamma_multiply(0.7);
            dashed(painter, a, b, color, zoom);
            painter.circle_filled(b, 3.0 * zoom, color);
        }
    }
}

fn draw_grid(painter: &egui::Painter, canvas: Rect, view: View) {
    let step = 40.0 * view.zoom;
    if step < 8.0 {
        return;
    }
    let color = Color32::from_white_alpha(10);
    let start = to_graph(canvas, view, canvas.min);
    let first_x = (start.x / 40.0).floor() * 40.0;
    let first_y = (start.y / 40.0).floor() * 40.0;
    let mut x = to_screen(canvas, view, pos2(first_x, 0.0)).x;
    while x < canvas.max.x {
        painter.line_segment([pos2(x, canvas.min.y), pos2(x, canvas.max.y)], Stroke::new(1.0, color));
        x += step;
    }
    let mut y = to_screen(canvas, view, pos2(0.0, first_y)).y;
    while y < canvas.max.y {
        painter.line_segment([pos2(canvas.min.x, y), pos2(canvas.max.x, y)], Stroke::new(1.0, color));
        y += step;
    }
}

/// The `?` at the right end of a node's header, in screen points.
fn help_rect(node: Rect, zoom: f32) -> Rect {
    let size = HEADER * zoom;
    Rect::from_min_size(pos2(node.max.x - size, node.min.y), vec2(size, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letting_go_returns_a_held_button_once_and_ends_a_drag() {
        let mut editor = Editor::default();
        let mut layout = Layout::load(None);
        editor.drag = Drag::Nodes;
        editor.body_press =
            Some(node_controls::Press { node: NodeId(7), what: node_controls::Pressed::Button { place: 1 } });
        assert_eq!(editor.let_go(&mut layout), Some(ButtonId { node: NodeId(7), place: 1 }));
        assert!(matches!(editor.drag, Drag::None));
        assert_eq!(editor.let_go(&mut layout), None, "released once");
        editor.body_press =
            Some(node_controls::Press { node: NodeId(8), what: node_controls::Pressed::Toggle });
        assert_eq!(editor.let_go(&mut layout), None, "a toggle switched on its click");
        assert!(editor.body_press.is_none());
    }

    /// Two nodes with a third between them, so the careful route differs from the quick one
    /// only by where the routing runs; what counts is that it arrives without blocking.
    #[test]
    fn careful_routes_arrive_from_a_thread() {
        let ctx = egui::Context::default();
        let nodes = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(80.0, 40.0)),
            Rect::from_min_size(pos2(150.0, 0.0), vec2(80.0, 40.0)),
            Rect::from_min_size(pos2(300.0, 0.0), vec2(80.0, 40.0)),
        ];
        let wires: Vec<Ends> = [(0, 2), (0, 1), (1, 2)]
            .iter()
            .map(|&(f, t): &(usize, usize)| Ends {
                a: nodes[f].right_center(),
                b: nodes[t].left_center(),
                from: nodes[f],
                to: nodes[t],
                source: (NodeId(f as u64), 0),
            })
            .collect();
        let mut cache = RouteCache::default();
        let quick = cache.get(&ctx, &wires, &nodes, false).to_vec();
        assert_eq!(quick, wires::route_each(&wires, &nodes), "the quick routes stand in at once");
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while cache.key.as_ref().is_some_and(|k| k.2) {
            assert!(Instant::now() < deadline, "the careful routes never came");
            std::thread::sleep(std::time::Duration::from_millis(2));
            cache.get(&ctx, &wires, &nodes, false);
        }
        let careful = wires::route_all(&wires, &nodes);
        assert_eq!(cache.get(&ctx, &wires, &nodes, false), careful.as_slice());
        // Dragging the middle node down re-routes its own wires quickly; the wire past it
        // keeps its careful route, during the drag and after the drop.
        let moved = [nodes[0], nodes[1].translate(vec2(0.0, 60.0)), nodes[2]];
        let moved_wires = ends(&moved, &[(0, 2), (0, 1), (1, 2)]);
        let dragged = cache.get(&ctx, &moved_wires, &moved, true).to_vec();
        let each = wires::route_each(&moved_wires, &moved);
        assert_eq!(dragged, vec![careful[0].clone(), each[1].clone(), each[2].clone()]);
        assert!(cache.pending.is_none());
        let rested = settle(&ctx, &mut cache, &moved_wires, &moved);
        assert_eq!(rested[0], careful[0], "the wire past the moved node stays put");
        assert_eq!(
            rested,
            wires::route_around(&moved_wires, &moved, &[Some(careful[0].clone()), None, None])
        );
    }

    fn ends(nodes: &[Rect], pairs: &[(usize, usize)]) -> Vec<Ends> {
        pairs
            .iter()
            .map(|&(f, t)| Ends {
                a: nodes[f].right_center(),
                b: nodes[t].left_center(),
                from: nodes[f],
                to: nodes[t],
                source: (NodeId(f as u64), 0),
            })
            .collect()
    }

    /// Asks for careful routes until they arrive.
    fn settle(ctx: &egui::Context, cache: &mut RouteCache, wires: &[Ends], nodes: &[Rect]) -> Vec<Route> {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let routes = cache.get(ctx, wires, nodes, false).to_vec();
            if cache.key.as_ref().is_some_and(|k| !k.2) {
                return routes;
            }
            assert!(Instant::now() < deadline, "the careful routes never came");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn a_wire_reroutes_when_a_moved_node_lands_on_it() {
        let ctx = egui::Context::default();
        let nodes = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(80.0, 40.0)),
            Rect::from_min_size(pos2(400.0, 0.0), vec2(80.0, 40.0)),
            Rect::from_min_size(pos2(200.0, 200.0), vec2(80.0, 40.0)),
        ];
        let wires = ends(&nodes, &[(0, 1)]);
        let mut cache = RouteCache::default();
        let before = settle(&ctx, &mut cache, &wires, &nodes);
        assert_eq!(before, wires::route_all(&wires, &nodes));
        // The unwired node dragged onto the wire: the wire goes around it.
        let moved = [nodes[0], nodes[1], nodes[2].translate(vec2(0.0, -200.0))];
        let dragged = cache.get(&ctx, &wires, &moved, true).to_vec();
        assert_ne!(dragged, before);
        assert!(!wires::runs_through(&dragged[0], &moved[2..]));
        // Dragged elsewhere, away from the wire: it stays.
        let aside = [nodes[0], nodes[1], nodes[2].translate(vec2(0.0, 100.0))];
        assert_eq!(cache.get(&ctx, &wires, &aside, true).to_vec(), before);
    }
}
