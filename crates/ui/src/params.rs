//! The param panel of the selected node: one row per declared parameter (the type's, then a
//! shader's own from its header), widgets chosen by the [`ParamSpec`]. The main rows are always
//! shown; params of a named group sit in a section of their own, folded away until opened
//! (`param.group.<name>`, "more" last). Whether a section is open is remembered per node type.
//! One drag is one undo step: all edits of a drag share a history group.
//!
//! A parameter driven by a channel shows the channel's value live, its widget (or the bound
//! component's) disabled, and the source next to it. The link button binds and unbinds
//! (`param.<path>.bind`).
//!
//! The circled "i" before each name (`param.<path>.info`) opens the param's help: what it does,
//! what each choice does, default, range and unit ([`ParamSpec::help`], the same as
//! `node.kinds {kind, param}` returns). A click outside or Escape closes it.
//!
//! With several nodes of one kind selected the panel shows the first of them and what is set there
//! goes to all of them ([`crate::peers`]); a param whose values differ says so beside its name.
//!
//! A component's choice with presets gets a quiet line under its row while it has something to
//! say: the params that differ from the chosen entry with "back" (`param.<path>.back`), and the
//! entry a binding names while the stored one is in effect (`param.<path>.binding`).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use egui::{RichText, Ui};
use penumbra_core::declare::{Declaration, Job, Reset};
use penumbra_core::{
    Cell, Chans, GroupId, Index, Name, NodeId, ParamKind, ParamPath, ParamSpec, Table, Value, palette,
};
use penumbra_graph::{Bind, Data, DataKind, Network, NodeDef, NodeStatus, NodeTypes, Op};

use crate::icons::{self, Icon};
use crate::listing::Listing;
use crate::{Action, automation, theme};

pub struct Inputs<'a> {
    pub net: &'a Network,
    pub types: &'a NodeTypes,
    pub node: NodeId,
    /// The other selected nodes, which get every edit made here.
    pub peers: &'a [NodeId],
    pub status: Option<&'a NodeStatus>,
    /// Every node's status: a component shows what its followers warn about.
    pub statuses: &'a BTreeMap<NodeId, NodeStatus>,
    /// Params the instance declares (a shader's header), when the cook thread published them.
    pub instance: Option<&'a [ParamSpec]>,
    /// For a component: the params the inner nodes its exposed params lead to declare
    /// themselves (a shader's header), by inner node.
    pub inner: &'a BTreeMap<NodeId, Vec<ParamSpec>>,
    pub can_edit: bool,
    pub project_dir: Option<&'a Path>,
    pub new_group: &'a dyn Fn() -> GroupId,
    /// Connected displays, offered for a projector's `display`.
    pub displays: &'a [penumbra_ops::out::DisplayInfo],
    /// Outputs the cook thread published (thumbnails, viewer): where the bind menu finds the
    /// channel names of chan nodes on screen.
    pub outputs: &'a BTreeMap<NodeId, Vec<Data>>,
    /// A chan node whose output wire is being dragged in the editor: dropped onto a param
    /// (or one component's field) it binds it.
    pub chan_drag: Option<NodeId>,
    /// The engine's cameras, offered for a `tex.video_in`'s `device` and `mode`.
    pub cameras: &'a penumbra_camera::Hub,
    /// The engine's audio inputs: a `audio.device_in`'s `device` names the device it reads.
    pub audio: &'a penumbra_audio::Hub,
    /// The engine's audio outputs: an `out.audio` shows how its device plays.
    pub audio_out: &'a penumbra_audio::Outputs,
    /// The engine's sound files: an `audio.file` shows what it plays.
    pub sound_files: &'a penumbra_ops::audio::file::SoundFiles,
    /// The engine's beat analyses: a `chan.beat_grid` shows how its file's stands.
    pub beat_files: &'a penumbra_ops::audio::beat_grid::BeatFiles,
    /// The engine's recordings: an `out.video` or `out.audio_file` shows its own and has start
    /// and stop.
    pub record: &'a penumbra_record::Hub,
    /// The engine's scans: a `tex.scan` shows how its scan stands and has scan and cancel.
    pub scans: &'a penumbra_ops::tex::scan::Scans,
    /// The show's frame rate, when known: a special value standing for it shows it.
    pub show_rate: Option<f64>,
}

/// A text field's buffer, committed on Enter or when focus leaves, and the value it started from:
/// the param's value when the field took the focus. Only a buffer typed into is committed, so a
/// field that merely loses the focus does not write back a value changed meanwhile elsewhere
/// (undo, Claude, the viewer's editors).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Typed {
    pub(crate) text: String,
    pub(crate) start: String,
}

impl Typed {
    pub(crate) fn new(current: &str) -> Self {
        Self { text: current.to_string(), start: current.to_string() }
    }

    /// After the field `r` was drawn with `current` as the param's value: the text to commit when
    /// the focus left with something typed. Without the focus the buffer follows the value; with
    /// it, too, while nothing has been typed yet.
    pub(crate) fn settle(&mut self, r: &egui::Response, current: &str) -> Option<String> {
        self.follow(r.has_focus(), r.lost_focus(), current)
    }

    /// [`Typed::settle`] for a field that has the focus (`focused`) or lost it this frame (`lost`).
    fn follow(&mut self, focused: bool, lost: bool, current: &str) -> Option<String> {
        if lost {
            let typed = self.text != self.start && self.text != current;
            return typed.then(|| self.text.clone());
        }
        let untouched = self.text == self.start;
        if (!focused || untouched) && (self.text != current || self.start != current) {
            *self = Self::new(current);
        }
        None
    }
}

#[derive(Default)]
pub struct ParamPanel {
    /// The widget being dragged or typed into and its history group.
    group: Option<(egui::Id, GroupId)>,
    group_seen: bool,
    /// Text being typed into, by param path, committed on Enter or when focus leaves.
    fields: HashMap<String, Typed>,
    /// The node of the name field and what it holds.
    rename: Option<(NodeId, Typed)>,
    /// The source a `tex.shapes`' trace row names, by node path.
    trace_from: HashMap<String, String>,
    /// Files offered for a file param, listed when its menu opens.
    files: Listing<Vec<String>>,
    /// Audio inputs offered for a `audio.device_in`'s `device`, listed when its menu opens
    /// (listing takes some milliseconds, too long for every frame).
    audio_inputs: Listing<Result<Vec<penumbra_audio::DeviceInfo>, String>>,
    /// Cameras offered for a `tex.video_in`'s `device` or `mode`, listed when the menu opens
    /// (listing opens every camera briefly).
    cameras: Listing<Result<Vec<penumbra_camera::DeviceInfo>, String>>,
    /// Spout senders offered for a `tex.spout_in`'s `sender`, listed when the menu opens.
    spout_senders: Listing<Vec<penumbra_spout::Listing>>,
    /// Monitors and windows offered for a `tex.screen_in`'s `display` or `window`, listed when
    /// the menu opens.
    screen_sources: Listing<penumbra_screen::Sources>,
    /// MIDI devices offered for a `chan.midi_in`'s or `out.midi`'s `device`, listed when
    /// the menu opens.
    midi_ports: Listing<penumbra_midi::Ports>,
    /// The faces of the scene a `tex.face_content` names, listed when its face menu opens.
    faces: Option<(String, Result<Vec<FaceOffer>, String>)>,
    /// Actions a widget asked for that are not edits of the param (a face's template).
    pending: Vec<Action>,
    /// Lines the colour row being drawn takes: swatch and fields on one, the fields below the
    /// swatch, or the fields two by two below it (narrow column).
    color_lines: u8,
    /// Lines each colour row needs, measured in its cell last frame (the cell's width is only
    /// known once the label is drawn, and the label needs the row's height).
    color_measured: HashMap<String, u8>,
    /// The label of the row being drawn when it is not the param's name (an exposed param).
    label: Option<String>,
    /// The row being drawn has a param of its own as its label (a constant's channel name).
    name_edit: Option<ParamSpec>,
    /// The row being drawn is row k of a constant and may be taken away; `removed` says it was.
    removable: Option<usize>,
    removed: bool,
    /// The project's own palettes, when they were read and from which directory: read again
    /// after a second, so an edit of the file shows without reading it every frame.
    palettes: Option<(std::time::Instant, Option<std::path::PathBuf>, Vec<palette::Palette>)>,
    /// What the row being drawn says at its right end about where its value goes or lives (a
    /// component's rows).
    tag: Option<Tag>,
    /// The components whose `params` box is open.
    box_open: std::collections::BTreeSet<NodeId>,
    /// The row being drawn is a component's row of an inner param (an `@expose` line): its link
    /// menu offers no component section, the row being on the component already.
    on_component: bool,
    /// The row being drawn is a component's choice with presets. Bound, it shows the stored
    /// entry: that entry and its values stay in effect until the binding gives another one.
    preset_choice: bool,
}

/// The note at the right end of a component's row.
enum Tag {
    /// A param the component holds (an `@param` line), and the params that follow it: their
    /// nodes and how the row names them (`step.preset`). Then its job through the component's
    /// own lines (presets, `@reset`), which makes it do something even when nothing follows it.
    Used(Vec<(NodeId, String)>, Option<Job>, Vec<Reset>),
    /// An inner param shown on the component (an `@expose` line): its node and how the row
    /// names it (`step.feed`).
    Inside(NodeId, String),
}

impl ParamPanel {
    /// The project's own palettes (its palettes file), read at most once a second.
    fn project_palettes(&mut self, dir: Option<&Path>) -> Vec<palette::Palette> {
        let fresh = self.palettes.as_ref().is_some_and(|(at, d, _)| {
            at.elapsed() < std::time::Duration::from_secs(1) && d.as_deref() == dir
        });
        if !fresh {
            let list = dir.map(|d| penumbra_ops::palette::load(&d.join(palette::FILE)).0).unwrap_or_default();
            self.palettes = Some((std::time::Instant::now(), dir.map(Path::to_path_buf), list));
        }
        self.palettes.as_ref().map(|(_, _, l)| l.clone()).unwrap_or_default()
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        self.group_seen = false;
        let several = !input.peers.is_empty();
        let made_before = actions.len();
        let Some(node) = input.net.node(input.node) else { return };
        let Some(path) = input.net.path_of(input.node) else { return };
        let desc = input.types.desc(&node.kind);

        // Name (rename on Enter), kind, summary, status.
        ui.horizontal(|ui| {
            // A name typed for the node shown before, left by selecting another node: committed
            // as focus leaving the field commits it.
            if let Some((old, typed)) = self.rename.take_if(|(id, _)| several || *id != input.node)
                && typed.text != typed.start
                && let Some(was) = input.net.node(old).filter(|n| typed.text != n.name.as_str())
                && let Some(old_path) = input.net.path_of(was.id)
            {
                actions.push(rename_action(input, &old_path, &typed.text));
            }
            if several {
                let r = ui.heading(format!("{} nodes", input.peers.len() + 1));
                auto.add("param.several", r.rect, "several nodes");
            } else {
                let (_, typed) =
                    self.rename.get_or_insert_with(|| (input.node, Typed::new(node.name.as_str())));
                let name_w = (ui.available_width() - 170.0).clamp(72.0, 160.0);
                let r = ui.add_enabled(
                    input.can_edit,
                    egui::TextEdit::singleline(&mut typed.text)
                        .font(egui::TextStyle::Heading)
                        .desired_width(name_w),
                );
                auto.add("param.name", r.rect, "name");
                if let Some(text) = typed.settle(&r, node.name.as_str()) {
                    actions.push(rename_action(input, &path, &text));
                }
            }
            theme::keycap(ui, &node.kind);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut locked = node.locked;
                let lock_r = ui
                    .add_enabled_ui(input.can_edit, |ui| theme::lock_icon_button(ui, locked))
                    .inner
                    .on_hover_text(if locked { "Unlock node" } else { "Lock node output" });
                auto.add("param.locked", lock_r.rect, "locked");
                if lock_r.clicked() {
                    locked = !locked;
                    actions.push(Action::edit(vec![Op::Lock { path: path.clone(), locked }]));
                }
                // Not an edit, so allowed while Claude edits too.
                let r = ui
                    .small_button("?")
                    .on_hover_text(format!("Documentation of {} in the browser", node.kind));
                auto.add("param.help", r.rect, format!("documentation of {}", node.kind));
                if r.clicked() {
                    actions.push(Action::Help(node.kind.clone()));
                }
            });
        });
        if let Some(d) = desc {
            ui.label(RichText::new(&d.summary).color(theme::TEXT_WEAK).small());
        }
        if several {
            let text =
                format!("Values of {}. A change goes to all: {}", node.name, crate::peers::names(input));
            ui.add(egui::Label::new(RichText::new(text).small()).wrap());
        }
        if let Some(s) = input.status {
            if let Some(e) = &s.error {
                ui.colored_label(theme::ERROR, e);
                if e.starts_with(penumbra_ops::script::NO_PYTHON) {
                    // The way out when the search fails. Not an edit: nothing in the project
                    // changes, so allowed while Claude edits too.
                    let r = ui.button("choose Python ...").on_hover_text(crate::python::HINT);
                    auto.add("param.choose_python", r.rect, "choose Python");
                    if r.clicked() {
                        actions.push(Action::ChoosePython);
                    }
                }
            }
            if let Some(w) = &s.warning {
                ui.colored_label(theme::WARNING, w);
            }
        }
        if desc.is_some_and(|d| d.container) {
            follower_problems(ui, input, node, auto, actions);
        }
        ui.horizontal(|ui| {
            if desc.is_some_and(|d| d.stateful || d.container) {
                // Not an edit, so allowed while Claude edits too.
                let tip = if desc.is_some_and(|d| d.container) {
                    "Start over every stateful node inside this component, once (R over the editor). The `reset` row below does the same in every frame while it is on, and takes a key"
                } else {
                    "Start over: forget what this node holds from earlier frames (R over the editor)"
                };
                let r = ui.button("reset").on_hover_text(tip);
                auto.add("param.reset", r.rect, "reset");
                if r.clicked() {
                    let mut nodes = vec![input.node];
                    nodes.extend(input.peers);
                    actions.push(Action::Reset(nodes));
                }
            }
            if let Some(s) = input.status {
                let mut text = format!("cook {:.2} ms", s.stats.average.as_secs_f64() * 1000.0);
                if s.gpu_bytes > 0 {
                    text.push_str(&format!("   {}", crate::memory::bytes(s.gpu_bytes)));
                }
                ui.label(RichText::new(text).color(theme::TEXT_WEAK).small()).on_hover_text(
                    "Average cook time, and the video memory the node holds: its textures, frame stacks, meshes",
                );
            }
        });
        if !several {
            self.own_rows(ui, input, node, &path, auto, actions);
        }
        ui.add_space(4.0);

        let Some(desc) = desc else {
            ui.colored_label(theme::ERROR, format!("unknown node kind `{}`", node.kind));
            return;
        };
        theme::well_frame().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                // Numbers in a monospace font: with proportional digits a changing value (a drag, a
                // bound live value) wobbled inside its field.
                ui.style_mut().drag_value_text_style = egui::TextStyle::Monospace;
                ui.add_enabled_ui(input.can_edit, |ui| {
                    // A constant's params are its rows, drawn as such below.
                    let constant = node.kind == penumbra_ops::chan::CONSTANT;
                    let general = |_: &&ParamSpec| !constant;
                    let main: Vec<&ParamSpec> =
                        desc.params.iter().filter(|s| s.group.is_empty()).filter(general).collect();
                    self.rows(ui, input, node, "params", &main, auto, actions);
                    // A component's own rows come first; its text is edited under them, not among
                    // the kind's rarely used params.
                    let declares = penumbra_graph::declares(desc);
                    if declares {
                        self.component_rows(ui, input, node, auto, actions);
                    }
                    if constant {
                        self.constant_rows(ui, input, node, auto, actions);
                    } else if declares {
                        let kind: Vec<ParamSpec> = desc
                            .params
                            .iter()
                            .filter(|s| s.name != penumbra_graph::PARAMS)
                            .cloned()
                            .collect();
                        self.groups(ui, input, node, "", &kind, auto, actions);
                    } else {
                        self.groups(ui, input, node, "", &desc.params, auto, actions);
                    }
                    if constant {
                        // Its rows are its declared params.
                    } else if desc.extra_params {
                        self.instance_params(ui, input, node, auto, actions);
                    } else {
                        // Values from the project file the type no longer declares.
                        let stray: Vec<(&penumbra_core::Name, &Value)> = node
                            .params
                            .iter()
                            .filter(|(n, _)| node.spec(desc, n.as_str()).is_none())
                            .collect();
                        let note = format!("not a param of {}", node.kind);
                        stray_values(ui, input, node, &note, &stray, auto, actions);
                    }
                });
            });
        });
        if !self.group_seen {
            self.group = None;
        }
        actions.append(&mut self.pending);
        if several {
            for action in actions.iter_mut().skip(made_before) {
                if let Action::Edit { ops, .. } = action {
                    *ops = crate::peers::spread(input, std::mem::take(ops));
                }
            }
        }
    }

    /// The buttons and state rows that only some kinds have (cues, recordings, scans), for one
    /// selected node.
    fn own_rows(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        path: &penumbra_core::NodePath,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        if node.kind == penumbra_ops::tex::blob_track::BLOB_TRACK {
            // Not an edit (nothing in the network changes), so allowed while Claude edits too.
            ui.horizontal(|ui| {
                let r = ui.button("learn background").on_hover_text("The next frame becomes the empty scene");
                auto.add("param.learn", r.rect, "learn background");
                if r.clicked() {
                    actions.push(Action::LearnBackground { node: input.node, delay: 0.0 });
                }
                let r =
                    ui.button("in 5 s").on_hover_text("Learns in 5 s: time to step out of the picture first");
                auto.add("param.learn_later", r.rect, "learn in 5 s");
                if r.clicked() {
                    actions.push(Action::LearnBackground { node: input.node, delay: 5.0 });
                }
                let mode = input.types.desc(&node.kind).and_then(|d| node.param(d, "mode"));
                if mode.and_then(Value::as_str) == Some("capture") {
                    let r = ui.button("capture").on_hover_text(
                        "Shows the even light, looks at one picture and holds the blobs (blob_track.capture)",
                    );
                    auto.add("param.capture", r.rect, "capture");
                    if r.clicked() {
                        actions.push(Action::CaptureBlobs(input.node));
                    }
                }
            });
        }
        if node.kind == penumbra_ops::tex::VIDEO_FILE {
            // Not an edit either: a cue, allowed while Claude edits.
            let r =
                ui.button("restart").on_hover_text("Start the clip over from `start` (video_file.restart)");
            auto.add("param.restart", r.rect, "restart");
            if r.clicked() {
                actions.push(Action::RestartVideo(input.node));
            }
        }
        if node.kind == penumbra_ops::audio::instrument::INSTRUMENT {
            // A cue like restart, allowed while Claude edits.
            let r = ui.button("play").on_hover_text(
                "Plays one note now, as channel 0 of play would. Heard through an out.audio while the show plays (audio.play)",
            );
            auto.add("param.play", r.rect, "play");
            if r.clicked() {
                actions.push(Action::PlayInstrument(input.node));
            }
        }
        if node.kind == penumbra_ops::audio::file::FILE {
            sound_file_row(ui, input, auto, actions);
        }
        if node.kind == penumbra_ops::audio::beat_grid::BEAT_GRID {
            beat_grid_row(ui, input, node, auto);
        }
        if node.kind == penumbra_ops::out::video::VIDEO_OUT {
            record_row(ui, input, node, auto, actions);
        }
        if node.kind == penumbra_ops::out::audio_file::AUDIO_FILE_OUT {
            sound_record_row(ui, input, node, auto, actions);
        }
        if node.kind == penumbra_ops::out::audio::AUDIO_OUT {
            audio_out_row(ui, input, auto);
        }
        if node.kind == penumbra_ops::tex::scan::SCAN {
            scan_row(ui, input, node, auto, actions);
        }
        if crate::model_map::is_mapped(input.net, node.id) {
            crate::model_map::params_row(ui, input.net, input.types, node.id, input.can_edit, auto, actions);
        }
        if node.kind == penumbra_ops::tex::shapes::SHAPES {
            let from = self.trace_from.entry(path.to_string()).or_default();
            trace_row(ui, input, node, from, auto, actions);
        }
    }

    /// A component's rows, in the order of its `params` text: the params it holds (`@param`
    /// lines) and the inner params it shows (`@expose` lines), the main rows first, then each
    /// `@group` folded. Each row says at its right end who follows it or where it lives. Below
    /// them, the text itself in a fold, with the lines that declare nothing.
    fn component_rows(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(desc) = input.types.desc(&node.kind) else { return };
        let Some(declared) = node.declared(desc) else { return };
        let Some(path) = input.net.path_of(node.id) else { return };
        let followers = input.net.followers(node.id);
        let exposed = penumbra_graph::exposed_of(&path, &declared);
        // A shader param at its default is known from the header the cook thread published.
        let presets = input.net.preset_status(input.types, node.id, |t| {
            let id = input.net.resolve(t.node())?;
            input.inner.get(&id)?.iter().find(|s| s.name == t.param().as_str()).map(|s| s.default.clone())
        });
        let mut groups: Vec<&str> = vec![""];
        for d in &declared.lines {
            let g = declaration_group(d);
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        let mut problems: Vec<String> = presets
            .iter()
            .flat_map(|p| p.problems.iter().map(|e| format!("presets of {}: {e}", p.choice)))
            .collect();
        ui.add_space(4.0);
        for group in groups {
            let lines: Vec<&Declaration> =
                declared.lines.iter().filter(|d| declaration_group(d) == group).collect();
            if lines.is_empty() {
                continue;
            }
            let mut draw = |me: &mut Self, ui: &mut Ui, problems: &mut Vec<String>| {
                egui::Grid::new(("params_component", group)).num_columns(2).spacing([8.0, 6.0]).show(
                    ui,
                    |ui| {
                        for d in &lines {
                            match d {
                                Declaration::Param(spec) => {
                                    let list = followers
                                        .get(spec.name.as_str())
                                        .map(|l| {
                                            l.iter()
                                                .filter_map(|(id, part)| {
                                                    follower_label(input, &path, *id, part)
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    let job = declared.job(&spec.name);
                                    let resets = declared.resets.clone();
                                    me.tag = Some(Tag::Used(list, job, resets));
                                    match presets.iter().find(|p| p.choice.as_str() == spec.name) {
                                        Some(status) => {
                                            me.preset_choice = true;
                                            me.row(
                                                ui,
                                                input,
                                                node,
                                                &with_entry_docs(spec, status),
                                                auto,
                                                actions,
                                            );
                                            me.preset_choice = false;
                                            preset_note(ui, input, node, status, auto, actions);
                                        }
                                        None => me.row(ui, input, node, spec, auto, actions),
                                    }
                                    me.tag = None;
                                }
                                Declaration::Expose(line) => {
                                    let Some(x) = exposed.iter().find(|x| x.name == line.name) else {
                                        continue;
                                    };
                                    me.exposed_row(ui, input, node, x, &line.target, problems, auto, actions);
                                }
                            }
                        }
                    },
                );
            };
            if group.is_empty() {
                draw(self, ui, &mut problems);
            } else {
                let id = format!("declared.{group}");
                let r = egui::CollapsingHeader::new(RichText::new(group).color(theme::TEXT_WEAK))
                    .id_salt(("param_group", node.kind.as_str(), id.as_str()))
                    .show(ui, |ui| draw(self, ui, &mut problems));
                auto.add(format!("param.group.{id}"), r.header_response.rect, group);
            }
        }
        for p in problems {
            ui.colored_label(theme::WARNING, p);
        }
        self.params_box(ui, input, node, desc, &declared, auto, actions);
    }

    /// The row of an inner param a component shows (an `@expose` line `x`, written `target_text`),
    /// or why there is none into `problems`.
    #[allow(clippy::too_many_arguments)]
    fn exposed_row(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        comp: &NodeDef,
        x: &penumbra_graph::Exposed,
        target_text: &str,
        problems: &mut Vec<String>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let target = x.target.clone().and_then(|t| input.net.resolve_alias(input.types, &t).map_err(|e| e.0));
        let found = target.as_ref().ok().and_then(|t| {
            let id = input.net.resolve(t.node())?;
            let inner = input.net.node(id)?;
            let name = t.param().as_str();
            let spec = match input.types.desc(&inner.kind)?.param_spec(name) {
                Some(spec) => spec.clone(),
                // A param the inner node's file declares (a shader's header).
                None => input.inner.get(&id)?.iter().find(|s| s.name == name)?.clone(),
            };
            Some((inner.clone(), spec))
        });
        match (found, target) {
            (Some((inner, spec)), _)
                if crate::model_map::greyed(input.net, input.types, comp.id, x.name.as_str()) =>
            {
                ui.add_enabled(false, egui::Label::new(x.name.to_string()));
                let value = input.types.desc(&inner.kind).and_then(|d| inner.param(d, &spec.name));
                ui.add_enabled(false, egui::Label::new(crate::model_map::value_text(value)));
                ui.end_row();
            }
            (Some((inner, spec)), _) => {
                self.label = Some(x.name.to_string());
                self.tag = Some(Tag::Inside(inner.id, target_text.to_string()));
                self.on_component = true;
                self.row(ui, input, &inner, &spec, auto, actions);
                self.on_component = false;
                self.tag = None;
                self.label = None;
            }
            (None, Ok(t)) => {
                let id = input.net.resolve(t.node());
                let declared_by_file = id
                    .and_then(|id| input.net.node(id))
                    .and_then(|n| input.types.desc(&n.kind))
                    .is_some_and(|d| d.extra_params);
                if !declared_by_file {
                    problems.push(format!("{}: {t} does not exist", x.name));
                } else if id.is_some_and(|id| input.inner.contains_key(&id)) {
                    // A shader's params are known once it has compiled: no alarm before that.
                    problems.push(format!(
                        "{}: the file of {} declares no `{}`",
                        x.name,
                        t.node(),
                        t.param()
                    ));
                }
            }
            (None, Err(e)) => problems.push(format!("{}: {e}", x.name)),
        }
    }

    /// A component's `params` text in a fold under its rows ("edit params", open or closed per
    /// component for the run), sized to its lines up to [`BOX_MAX_LINES`], committed when the focus leaves.
    /// The lines that declare nothing are listed right below it, as typed; the fold's header
    /// counts them while it is closed.
    #[allow(clippy::too_many_arguments)]
    fn params_box(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        desc: &penumbra_graph::NodeDesc,
        declared: &penumbra_core::declare::Declared,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(path) = input.net.path_of(node.id) else { return };
        let Ok(param) = named(&path, penumbra_graph::PARAMS) else { return };
        let key = param.to_string();
        let current =
            node.params.get(penumbra_graph::PARAMS).and_then(Value::as_str).unwrap_or_default().to_string();
        if declared.lines.is_empty() && declared.errors.is_empty() {
            let hint = "No params yet. To give this component one, open the link menu of a param inside and pick \"Show on component\" or \"Put on component\", or type a line under \"edit params\".";
            ui.add(egui::Label::new(RichText::new(hint).color(theme::TEXT_WEAK)).wrap());
        }
        let field = self.fields.entry(key.clone()).or_insert_with(|| Typed::new(&current));
        // While typing, the lines are checked as they stand.
        let errors: Vec<String> = if field.text == current {
            declared.errors.clone()
        } else {
            let mut params = node.params.clone();
            params.insert(param.param().clone(), Value::Text(field.text.clone()));
            penumbra_graph::declared_in(desc, &params).map(|d| d.errors).unwrap_or_default()
        };
        let open = self.box_open.contains(&node.id);
        let title = match (open, errors.len()) {
            (false, 1) => RichText::new("edit params (1 line declares nothing)").color(theme::WARNING),
            (false, n) if n > 1 => {
                RichText::new(format!("edit params ({n} lines declare nothing)")).color(theme::WARNING)
            }
            _ => RichText::new("edit params").color(theme::TEXT_WEAK),
        };
        let lines = current.lines().count().max(field.text.lines().count()) + 1;
        let rows = lines.clamp(BOX_MIN_LINES, BOX_MAX_LINES);
        let mut commit: Option<String> = None;
        let r = egui::CollapsingHeader::new(title).id_salt(("params_box", node.id)).open(Some(open)).show(ui, |ui| {
            let mono = egui::TextStyle::Monospace;
            let pad = ui.spacing().button_padding.y.max(4.0);
            // One line more than the rows: room for the margin and a horizontal scroll bar.
            let height = ui.text_style_height(&mono) * (rows + 1) as f32 + 2.0 * pad;
            // Line numbers beside the lines, as the errors below name them; a line runs on to
            // the right rather than wrapping, so each line of text is one row.
            let numbers: String =
                (1..=field.text.lines().count().max(1)).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
            let r = egui::ScrollArea::vertical()
                .id_salt(("params_box_scroll", node.id))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.add_space(0.0);
                        ui.vertical(|ui| {
                            ui.add_space(pad);
                            ui.label(RichText::new(numbers).text_style(mono.clone()).color(theme::TEXT_IDLE));
                        });
                        let font = mono.resolve(ui.style());
                        let color = ui.visuals().text_color();
                        let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                            let job =
                                egui::text::LayoutJob::simple(text.as_str().to_string(), font.clone(), color, f32::INFINITY);
                            ui.painter().layout_job(job)
                        };
                        egui::ScrollArea::horizontal()
                            .id_salt(("params_box_wide", node.id))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let width = ui.available_width();
                                ui.add(
                                    egui::TextEdit::multiline(&mut field.text)
                                        .code_editor()
                                        .desired_rows(rows)
                                        .desired_width(width)
                                        .layouter(&mut layouter),
                                )
                            })
                            .inner
                    })
                    .inner
                })
                .inner;
            auto.add(format!("param.{key}"), r.rect, "params");
            commit = field.settle(&r, &current);
            for (i, e) in errors.iter().enumerate() {
                let r = ui.add(egui::Label::new(RichText::new(e).color(theme::WARNING)).wrap());
                auto.add(format!("param.{key}.error.{i}"), r.rect, e.clone());
            }
            let hint = "One line each: `@param speed float = 1 0..4 -- what it does` gives the component a param, `@expose speed = lfo1.rate` shows a param inside, `@group look` folds the lines after it, `@reset preset seed` starts the component over when one of these params changes.";
            code_hint(ui, hint);
        });
        auto.add(format!("param.{key}.edit"), r.header_response.rect, "edit params");
        if r.header_response.clicked() && !self.box_open.remove(&node.id) {
            self.box_open.insert(node.id);
        }
        if let Some(text) = commit {
            actions.push(Action::edit(vec![Op::Set { param, value: Value::Text(text) }]));
        }
    }

    /// A `chan.constant`'s rows: the channel's name in an editable label, its value as a param
    /// row (slider, bind, reset), "-" to take the row away and "+" below to add one
    /// (`param.<path>.row.<k>.remove`, `param.<path>.row.add`).
    fn constant_rows(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        use penumbra_ops::chan::{CONSTANT_MAX_ROWS, constant_row, constant_row_specs};
        let Some(desc) = input.types.desc(&node.kind) else { return };
        let Some(path) = input.net.path_of(node.id) else { return };
        let rows = constant_rows_of(node);
        let mut remove: Option<usize> = None;
        egui::Grid::new("params_constant").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            for k in 0..rows {
                let [name_spec, value_spec] = if k == 0 {
                    let (n, v) = constant_row(0);
                    match (desc.param_spec(&n), desc.param_spec(&v)) {
                        (Some(n), Some(v)) => [n.clone(), v.clone()],
                        _ => continue,
                    }
                } else {
                    constant_row_specs(k)
                };
                self.name_edit = Some(name_spec);
                self.removable = (rows > 1).then_some(k);
                self.row(ui, input, node, &value_spec, auto, actions);
                if self.removed {
                    remove = Some(k);
                }
                self.name_edit = None;
                self.removable = None;
                self.removed = false;
            }
        });
        let add = ui.add_enabled(rows < CONSTANT_MAX_ROWS, egui::Button::new("+").small());
        auto.add(format!("param.{path}.row.add"), add.rect, "add a row");
        if add.on_hover_text("add a channel").clicked() {
            actions.push(Action::edit(constant_add_ops(&path, node, rows)));
        }
        if let Some(k) = remove {
            actions.push(Action::edit(constant_remove_ops(input.net, &path, node, k, rows)));
        }
    }

    /// The label cell of a row whose label is a param of its own (a constant's channel name):
    /// a text field, committed on Enter or when focus leaves.
    fn name_field(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        spec: &ParamSpec,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) -> Option<egui::Response> {
        let path = input.net.path_of(node.id)?;
        let param = ParamPath::new(path, spec.name.parse().ok()?).ok()?;
        let key = param.to_string();
        let current =
            node.params.get(spec.name.as_str()).unwrap_or(&spec.default).as_str().unwrap_or("").to_string();
        let field = self.fields.entry(key.clone()).or_insert_with(|| Typed::new(&current));
        // A fixed width: in the grid's first column the box would shrink to its text.
        let r =
            ui.add_sized([100.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut field.text));
        auto.add(format!("param.{key}"), r.rect, spec.name.clone());
        if let Some(text) = field.settle(&r, &current) {
            actions.push(Action::edit(vec![Op::Set { param, value: Value::Text(text.trim().to_string()) }]));
        }
        Some(r)
    }

    fn instance_params(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(desc) = input.types.desc(&node.kind) else { return };
        ui.add_space(6.0);
        let source = if node.kind.starts_with("script.") { "from the script" } else { "from the shader" };
        ui.label(RichText::new(source).color(theme::TEXT_WEAK).small());
        let declared = input.instance.unwrap_or(&[]);
        let main: Vec<&ParamSpec> = declared.iter().filter(|s| s.group.is_empty()).collect();
        let is_dial = |s: &&ParamSpec| {
            s.kind == ParamKind::Float
                && s.range.is_some()
                && !node.binds.keys().any(|k| k.param.as_str() == s.name)
        };
        let dial_specs: Vec<&ParamSpec> = main.iter().copied().filter(is_dial).collect();
        if dial_specs.len() >= 2 {
            let row_specs: Vec<&ParamSpec> = main.iter().copied().filter(|s| !is_dial(s)).collect();
            if !row_specs.is_empty() {
                self.rows(ui, input, node, "params_instance", &row_specs, auto, actions);
            }
            self.dial_rows(ui, input, node, &dial_specs, auto, actions);
        } else {
            self.rows(ui, input, node, "params_instance", &main, auto, actions);
        }
        self.groups(ui, input, node, "instance.", declared, auto, actions);
        // Values nobody declares (a renamed header param): shown so they can be removed.
        let stray: Vec<(&penumbra_core::Name, &Value)> = node
            .params
            .iter()
            .filter(|(n, _)| {
                desc.param_spec(n.as_str()).is_none() && !declared.iter().any(|s| s.name == n.as_str())
            })
            .collect();
        if input.instance.is_some() {
            stray_values(ui, input, node, "not declared by the shader", &stray, auto, actions);
        }
    }

    /// Eclipse rotary dials for bounded scalar float instance params, adapting count per row to
    /// available width and preserving help, bind menu, wire drop, peer-diff, and Op::Reset parity.
    fn dial_rows(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        specs: &[&ParamSpec],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(node_path) = input.net.path_of(node.id) else { return };
        let Some(desc) = input.types.desc(&node.kind) else { return };
        let per_row = ((ui.available_width() + 10.0) / 102.0).floor().clamp(1.0, 3.0) as usize;
        ui.add_space(2.0);
        for chunk in specs.chunks(per_row) {
            ui.horizontal(|ui| {
                let row_w = chunk.len() as f32 * 92.0 + (chunk.len().saturating_sub(1)) as f32 * 10.0;
                let pad = ((ui.available_width() - row_w) / 2.0).max(0.0);
                if pad > 0.0 {
                    ui.add_space(pad);
                }
                ui.spacing_mut().item_spacing.x = 10.0;
                for spec in chunk {
                    let Some(range) = spec.range else { continue };
                    let Ok(param_name) = Name::new(&spec.name) else { continue };
                    let Ok(param) = ParamPath::new(node_path.clone(), param_name) else { continue };
                    let key = param.to_string();
                    let explicit = node.params.get(spec.name.as_str());
                    let compared = crate::peers::compared(input, node, spec);
                    let current = node
                        .param(desc, &spec.name)
                        .and_then(Value::as_f64)
                        .or_else(|| spec.default.as_f64())
                        .unwrap_or(range.min);
                    let span = (range.max - range.min).abs();
                    let digits = if span <= 0.15 {
                        4
                    } else if span <= 2.5 {
                        3
                    } else {
                        2
                    };
                    ui.vertical(|ui| {
                        ui.set_width(92.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut val = current;
                        let tip = if spec.full_doc().is_empty() {
                            format!("{} (drag vertically; Shift for fine; double-click to reset)", spec.name)
                        } else {
                            spec.full_doc()
                        };
                        let (r, dial_reset) =
                            theme::dial(ui, &spec.name, &mut val, (range.min, range.max), digits);
                        let r = r.on_hover_text(tip);
                        auto.add(format!("param.{key}"), r.rect, spec.name.clone());
                        auto.add(format!("param.{key}.0"), r.rect, spec.name.clone());
                        if let Some(src) = input.chan_drag.filter(|s| *s != node.id) {
                            drop_target(ui, input, src, &param, spec, r.rect, &[r.rect], actions);
                        }
                        if dial_reset {
                            actions.push(Action::edit(vec![Op::Reset { param: param.clone() }]));
                        } else if r.dragged() || r.changed() {
                            let id = r.id;
                            self.group_seen = true;
                            let group = match self.group {
                                Some((g_id, g)) if g_id == id => g,
                                _ => {
                                    let g = (input.new_group)();
                                    self.group = Some((id, g));
                                    g
                                }
                            };
                            if r.changed() {
                                actions.push(Action::Edit {
                                    ops: vec![Op::Set { param: param.clone(), value: Value::Float(val) }],
                                    label: format!("set {}", spec.name),
                                    group: Some(group),
                                });
                            }
                        }
                        // Compact footer row preserving info, bind menu, reset, and multi-select diff.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.add_space(16.0);
                            help_button(ui, spec, &key, None, auto);
                            if spec.bindable() {
                                bind_menu(
                                    ui,
                                    input,
                                    node,
                                    &param,
                                    spec,
                                    input.peers.is_empty(),
                                    auto,
                                    actions,
                                );
                            }
                            let reset_btn = ui
                                .add_visible(explicit.is_some() || compared.any_set, |ui: &mut Ui| {
                                    icons::small_button(ui, Icon::Reset)
                                })
                                .on_hover_text("reset to the default");
                            auto.add(format!("param.{key}.reset"), reset_btn.rect, "reset");
                            if reset_btn.clicked() {
                                actions.push(Action::edit(vec![Op::Reset { param: param.clone() }]));
                            }
                        });
                        if let Some(values) = &compared.differ {
                            let d = ui
                                .label(RichText::new("differs").small().color(theme::WARNING))
                                .on_hover_text(values);
                            auto.add(format!("param.{key}.differs"), d.rect, values.clone());
                        }
                    });
                }
            });
            ui.add_space(4.0);
        }
    }

    /// `specs` as rows of one grid.
    #[allow(clippy::too_many_arguments)]
    fn rows(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        grid: &str,
        specs: &[&ParamSpec],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        if specs.is_empty() {
            return;
        }
        egui::Grid::new(grid).num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            for spec in specs {
                self.row(ui, input, node, spec, auto, actions);
            }
        });
    }

    /// The named groups of `specs`, each a section folded away until opened
    /// (`param.group.<prefix><name>`). The open state belongs to the node type, so opening a
    /// render's camera section opens it for every render.
    #[allow(clippy::too_many_arguments)]
    fn groups(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        prefix: &str,
        specs: &[ParamSpec],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        for group in penumbra_core::param::groups(specs) {
            let members: Vec<&ParamSpec> = specs.iter().filter(|s| s.group == group).collect();
            let id = format!("{prefix}{group}");
            let r = egui::CollapsingHeader::new(RichText::new(group).color(theme::TEXT_WEAK))
                .id_salt(("param_group", node.kind.as_str(), id.as_str()))
                .show(ui, |ui| {
                    self.rows(ui, input, node, &format!("params_{id}"), &members, auto, actions);
                });
            auto.add(format!("param.group.{id}"), r.header_response.rect, group);
        }
    }

    /// One parameter: label, widget, reset button.
    fn row(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        spec: &ParamSpec,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some(path) = input.net.path_of(node.id) else { return };
        let Ok(name) = spec.name.parse::<penumbra_core::Name>() else { return };
        let Ok(param) = ParamPath::new(path, name) else { return };
        let key = param.to_string();
        let explicit = node.params.get(spec.name.as_str());
        let stored = explicit.unwrap_or(&spec.default).clone();
        // Bound parts: `None` for the whole param, `Some(i)` for component i.
        let bound: Vec<Option<u8>> =
            node.binds.keys().filter(|k| k.param.as_str() == spec.name).map(|k| k.component).collect();
        // A bound param shows what the node cooks with.
        let live = input.status.and_then(|s| s.bound.get(spec.name.as_str()));
        let preset_choice = std::mem::take(&mut self.preset_choice);
        let value = live.filter(|_| !bound.is_empty() && !preset_choice).unwrap_or(&stored).clone();
        let name_edit = self.name_edit.take();
        let tag = self.tag.take();
        let on_component = self.on_component;
        // Bound only by following a component's param: told apart from a channel's binding.
        let follows_only =
            node.binds.iter().filter(|(k, _)| k.param.as_str() == spec.name).all(|(_, b)| b.param.is_some());
        // A component's param that no node follows and its own lines give no job does nothing.
        let unused = matches!(&tag, Some(Tag::Used(list, None, _)) if list.is_empty());
        let removable = self.removable;
        let mut remove_clicked = false;
        let compared = crate::peers::compared(input, node, spec);
        let mut label = RichText::new(self.label.as_deref().unwrap_or(&spec.name));
        let inactive = input.types.get(&node.kind).and_then(|t| t.inactive(node, &spec.name));
        let replaced = inactive.is_some();
        // Does nothing with the other params or the wiring as they are: drawn dimmed, still
        // editable, so a value can be set ahead and the rows do not move when a preset changes.
        let idle = if replaced {
            None
        } else {
            input.types.desc(&node.kind).and_then(|d| {
                d.inapplicable(node, &spec.name, |p| input.status.and_then(|s| s.bound.get(p).cloned()))
            })
        };
        if replaced {
            label = label.color(theme::TEXT_WEAK).italics();
        } else if idle.is_some() {
            label = label.color(theme::TEXT_IDLE);
        } else if !bound.is_empty() && follows_only {
            label = label.color(theme::COMPONENT);
        } else if !bound.is_empty() {
            label = label.color(theme::kind_color(DataKind::Chan));
        } else if unused {
            label = label.color(theme::TEXT_IDLE);
        } else if explicit.is_none() {
            label = label.color(theme::TEXT_WEAK);
        }
        // Too narrow for the swatch and four number fields side by side, a colour takes more
        // lines (they clipped at the right edge).
        let is_color = spec.kind == ParamKind::Color;
        self.color_lines = if is_color { self.color_measured.get(&key).copied().unwrap_or(1) } else { 1 };
        let height = row_height(ui, spec, self.color_lines);
        let one = ui.spacing().interact_size.y;
        // The grid centres a cell in its row; the label of a taller row sits at its top. The
        // help button comes first, so the buttons form a column whatever the names' lengths.
        let l = ui
            .allocate_ui_with_layout(
                egui::vec2(0.0, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if height > one {
                        let text = ui.text_style_height(&egui::TextStyle::Body);
                        ui.add_space(((one - text) / 2.0).max(0.0));
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let note = match (inactive, &idle) {
                            (Some(why), _) => Some(format!("Not used now. {why}.")),
                            (None, Some(why)) => Some(format!("{why}.")),
                            (None, None) => None,
                        };
                        help_button(ui, spec, &key, note.as_deref(), auto);
                        if let Some(values) = &compared.differ {
                            let r = ui
                                .label(RichText::new("differs").small().color(theme::WARNING))
                                .on_hover_text(values);
                            auto.add(format!("param.{key}.differs"), r.rect, values.clone());
                        }
                        match &name_edit {
                            Some(name_spec) => self.name_field(ui, input, node, name_spec, auto, actions),
                            None => {
                                Some(ui.add(egui::Label::new(label).wrap_mode(egui::TextWrapMode::Extend)))
                            }
                        }
                    })
                    .inner
                },
            )
            .inner;
        if let Some(l) = l {
            if let Some(why) = inactive {
                l.on_hover_text(format!("{why}. {}", spec.full_doc()));
            } else if let Some(why) = &idle {
                l.on_hover_text(format!("{why}. {}", spec.full_doc()));
            } else if !spec.full_doc().is_empty() {
                l.on_hover_text(spec.full_doc());
            }
        }
        let mut new: Option<Value> = None;
        let mut active_id: Option<(egui::Id, bool)> = None;
        // Rects of the parts (slider, number fields), as `param.<path>.<i>`.
        let mut parts: Vec<egui::Rect> = Vec::new();
        // The cell spans the column's width: reset, bindings and bind button from the right
        // edge, the widget in what is left, so sliders and text fields use the whole width
        // whatever the node. A text box of several lines hangs from the top.
        let align = if height > one { egui::Align::Min } else { egui::Align::Center };
        let cell = |ui: &mut Ui| {
            if replaced {
                ui.disable();
            } else if idle.is_some() || unused {
                ui.multiply_opacity(IDLE_OPACITY);
            }
            if let Some(k) = removable {
                let r = ui.small_button("-").on_hover_text("take this row away");
                auto.add(format!("param.{}.row.{k}.remove", param.node()), r.rect, "remove the row");
                remove_clicked = r.clicked();
            }
            let reset = ui
                .add_visible(explicit.is_some() || compared.any_set, |ui: &mut Ui| {
                    icons::small_button(ui, Icon::Reset)
                })
                .on_hover_text("reset to the default");
            auto.add(format!("param.{key}.reset"), reset.rect, "reset");
            if let Some(tag) = &tag {
                row_tag(ui, input, &key, tag, auto, actions);
            }
            let binds: Vec<_> = node.binds.iter().filter(|(k, _)| k.param.as_str() == spec.name).collect();
            for (part, b) in binds.into_iter().rev() {
                if let Some(name) = &b.param {
                    follower_source(ui, input, node, &key, part.component, b.node, name, auto, actions);
                    continue;
                }
                let from = input.net.path_of(b.node).map_or("?".to_string(), |p| {
                    if let Some(name) = &b.param {
                        return if node.parent == Some(b.node) {
                            format!("{}.{name}", penumbra_graph::follow::PARENT)
                        } else {
                            format!("{p}.{name}")
                        };
                    }
                    let p = level_of(input.net, node.id).write_ref(&p);
                    let p = match (&b.channel, &b.cell) {
                        (_, Some(cell)) => format!("{p}, {cell}"),
                        (Some(c), None) => format!("{p}:{c}"),
                        (None, None) => p,
                    };
                    match &b.format {
                        Some(f) => format!("{p} as {f}"),
                        None => p,
                    }
                });
                // The default font has no arrows; the link icon before it says enough.
                let text = match part.component {
                    Some(c) => format!("{c}: {from}"),
                    None => from,
                };
                let kind = if b.cell.is_some() { DataKind::Table } else { DataKind::Chan };
                ui.label(RichText::new(text).color(theme::kind_color(kind)).small());
            }
            if spec.bindable() {
                let offer_component = !on_component && input.peers.is_empty();
                bind_menu(ui, input, node, &param, spec, offer_component, auto, actions);
            }
            if is_color {
                let lines = color_lines(ui);
                if lines != self.color_lines {
                    self.color_measured.insert(key.clone(), lines);
                    ui.ctx().request_repaint();
                }
            }
            line(ui, height, egui::Layout::left_to_right(align), |ui| {
                let mut track = |r: &egui::Response| {
                    parts.push(r.rect);
                    let active = r.dragged() || r.has_focus();
                    if r.changed() || active {
                        active_id = Some((r.id, active));
                    }
                };
                self.widget(ui, input, node, spec, &key, &value, &stored, &bound, &mut track, auto, &mut new);
            });
            reset
        };
        let row = line(ui, height, egui::Layout::right_to_left(align), cell);
        let (widget, reset) = (row.response, row.inner);
        self.removed = remove_clicked;
        // A click on a switch's row goes to the box: the row's middle is empty.
        let row_rect = match (&spec.kind, parts.first()) {
            (ParamKind::Bool, Some(r)) => *r,
            _ => widget.rect,
        };
        auto.add(format!("param.{key}"), row_rect, spec.name.clone());
        for (i, r) in parts.iter().enumerate() {
            auto.add(format!("param.{key}.{i}"), *r, spec.name.clone());
        }
        if let Some(src) = input.chan_drag.filter(|s| *s != node.id) {
            drop_target(ui, input, src, &param, spec, widget.rect, &parts, actions);
        }
        ui.end_row();

        let group = match active_id {
            Some((wid, active)) => {
                let g = match self.group {
                    Some((id, g)) if id == wid => g,
                    _ => {
                        let g = (input.new_group)();
                        self.group = Some((wid, g));
                        g
                    }
                };
                if active {
                    self.group_seen = true;
                }
                Some(g)
            }
            None => None,
        };
        if let Some(value) = new {
            actions.push(Action::Edit {
                ops: vec![Op::Set { param: param.clone(), value }],
                label: String::new(),
                group,
            });
        }
        if reset.clicked() {
            actions.push(Action::edit(vec![Op::Reset { param }]));
        }
    }

    /// The editing widget of one param, left to right in the width `ui` offers; ranged floats
    /// stretch their slider, text fields and menus their box to fill it.
    #[allow(clippy::too_many_arguments)]
    fn widget(
        &mut self,
        ui: &mut Ui,
        input: &Inputs<'_>,
        node: &NodeDef,
        spec: &ParamSpec,
        key: &str,
        value: &Value,
        stored: &Value,
        bound: &[Option<u8>],
        track: &mut dyn FnMut(&egui::Response),
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let whole_bound = bound.contains(&None);
        let part_bound =
            |i: usize| whole_bound || bound.iter().any(|c| c.is_some_and(|c| usize::from(c) == i));
        match &spec.kind {
            ParamKind::Bool => {
                let mut b = value.as_bool().unwrap_or(false);
                let r = ui.add_enabled_ui(!whole_bound, |ui| theme::toggle_switch(ui, &mut b)).inner;
                track(&r);
                if r.changed() {
                    *new = Some(Value::Bool(b));
                }
            }
            ParamKind::Int => {
                let mut i = value.as_i64().unwrap_or(0);
                let mut dv = egui::DragValue::new(&mut i).speed(0.1);
                if let Some(r) = spec.hard_limit().or(spec.range) {
                    dv = dv.range(r.min as i64..=r.max as i64).clamp_existing_to_range(r.hard);
                }
                let dv = with_specials(dv, spec, input.show_rate);
                let r = ui.add_enabled(!whole_bound, dv);
                track(&r);
                if r.changed() {
                    *new = Some(Value::Int(i));
                }
            }
            ParamKind::Float => {
                let mut f = value.as_f64().unwrap_or(0.0);
                if spec.range.is_none() {
                    let r =
                        ui.add_enabled(!whole_bound, float_drag(&mut f, spec, whole_bound, input.show_rate));
                    track(&r);
                    if r.changed() {
                        *new = Some(Value::Float(f));
                    }
                    return;
                }
                // The number at the right end, the slider in all the width before it. Parts
                // stay in reading order: slider first. The number's width is fixed per param:
                // following its text, it moved the slider under a still pointer, which picked
                // another value, which changed the text again (the field flickered between two
                // numbers).
                let pos = spec.to_slider(f).unwrap_or(0.0);
                let number_w = number_width(ui, spec, input.show_rate);
                let one = ui.spacing().interact_size.y;
                line(ui, one, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let size = [number_w, ui.spacing().interact_size.y];
                    let number = ui
                        .add_enabled_ui(!whole_bound, |ui| {
                            ui.add_sized(size, float_drag(&mut f, spec, whole_bound, input.show_rate))
                        })
                        .inner;
                    let mut pos = pos;
                    ui.spacing_mut().slider_width = ui.available_width().max(40.0);
                    let slider = ui
                        .add_enabled(!whole_bound, egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false));
                    track(&slider);
                    track(&number);
                    if number.changed() {
                        *new = Some(Value::Float(f));
                    } else if slider.changed()
                        && let Some(v) = spec.from_slider(pos)
                    {
                        *new = Some(Value::Float(v));
                    }
                });
            }
            ParamKind::Vec(n) => {
                let mut c: Vec<f64> = value.components().map(<[f64]>::to_vec).unwrap_or_default();
                c.resize(usize::from(*n), 0.0);
                let mut changed = false;
                ui.spacing_mut().item_spacing.x = 4.0;
                let w = share(ui, c.len());
                for (i, x) in c.iter_mut().enumerate() {
                    let mut dv = egui::DragValue::new(x).speed(0.01).max_decimals(4);
                    if part_bound(i) {
                        dv = dv.fixed_decimals(3);
                    }
                    let r = ui
                        .add_enabled_ui(!part_bound(i), |ui| {
                            ui.add_sized([w, ui.spacing().interact_size.y], dv)
                        })
                        .inner;
                    track(&r);
                    changed |= r.changed();
                }
                if changed {
                    *new = vector(&keep_bound(&c, stored, &part_bound));
                }
            }
            ParamKind::Color => {
                let mut c: Vec<f64> = value.components().map(<[f64]>::to_vec).unwrap_or_default();
                c.resize(4, 1.0);
                let (r0, g0, b0, a0) = (c.first(), c.get(1), c.get(2), c.get(3));
                let get = |x: Option<&f64>| x.copied().unwrap_or(1.0) as f32;
                let mut rgba = egui::Rgba::from_rgba_unmultiplied(get(r0), get(g0), get(b0), get(a0));
                let mut changed = false;
                let swatch = |ui: &mut Ui,
                              c: &mut Vec<f64>,
                              changed: &mut bool,
                              track: &mut dyn FnMut(&egui::Response)| {
                    let r = ui
                        .add_enabled_ui(bound.is_empty(), |ui| {
                            egui::color_picker::color_edit_button_rgba(
                                ui,
                                &mut rgba,
                                egui::color_picker::Alpha::OnlyBlend,
                            )
                        })
                        .inner;
                    track(&r);
                    if r.changed() {
                        let [r1, g1, b1, a1] = rgba.to_rgba_unmultiplied();
                        *c = vec![f64::from(r1), f64::from(g1), f64::from(b1), f64::from(a1)];
                        *changed = true;
                    }
                };
                // Exact numbers, also above 1 (HDR), which the picker cannot show.
                let fields = |ui: &mut Ui,
                              c: &mut Vec<f64>,
                              parts: std::ops::Range<usize>,
                              changed: &mut bool,
                              track: &mut dyn FnMut(&egui::Response)| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let w = share(ui, parts.len());
                    for (i, x) in c.iter_mut().enumerate().filter(|(i, _)| parts.contains(i)) {
                        let mut dv = egui::DragValue::new(x).speed(0.005).max_decimals(3);
                        if part_bound(i) {
                            dv = dv.fixed_decimals(3);
                        }
                        let r = ui
                            .add_enabled_ui(!part_bound(i), |ui| {
                                ui.add_sized([w, ui.spacing().interact_size.y], dv)
                            })
                            .inner;
                        track(&r);
                        *changed |= r.changed();
                    }
                };
                let mut swatch = swatch;
                match self.color_lines {
                    1 => {
                        swatch(ui, &mut c, &mut changed, track);
                        fields(ui, &mut c, 0..4, &mut changed, track);
                    }
                    2 => {
                        ui.vertical(|ui| {
                            swatch(ui, &mut c, &mut changed, track);
                            ui.horizontal(|ui| fields(ui, &mut c, 0..4, &mut changed, track));
                        });
                    }
                    _ => {
                        ui.vertical(|ui| {
                            swatch(ui, &mut c, &mut changed, track);
                            ui.horizontal(|ui| fields(ui, &mut c, 0..2, &mut changed, track));
                            ui.horizontal(|ui| fields(ui, &mut c, 2..4, &mut changed, track));
                        });
                    }
                }
                if changed {
                    *new = vector(&keep_bound(&c, stored, &part_bound));
                }
            }
            ParamKind::Choice(choices) => {
                let current = value.as_str().unwrap_or("");
                let options: Vec<&str> = choices.iter().map(String::as_str).collect();
                ui.add_enabled_ui(!whole_bound, |ui| choice_box(ui, key, current, &options, Some(spec), new));
            }
            ParamKind::Palette => {
                let project = self.project_palettes(input.project_dir);
                let resolved = palette::resolve(value, &project);
                // A channel gives a number: show the name it picks.
                let current = match (value, &resolved) {
                    (Value::Text(t), _) => t.clone(),
                    (_, Ok(Some(p))) => p.name.clone(),
                    (v, _) => v.to_string(),
                };
                let one = ui.spacing().interact_size.y;
                line(ui, one, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !whole_bound {
                        palette_menu(ui, key, &project, &resolved, auto, new);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let colours =
                            resolved.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.colours.as_slice());
                        let r = palette_strip(ui, colours, egui::vec2(64.0, one - 4.0));
                        match &resolved {
                            Err(e) => {
                                r.on_hover_text(e);
                            }
                            Ok(Some(p)) => {
                                r.on_hover_text(p.hex().join(" "));
                            }
                            Ok(None) => {
                                r.on_hover_text("no palette");
                            }
                        }
                        let field =
                            self.fields.entry(key.to_string()).or_insert_with(|| Typed::new(&current));
                        let width = ui.available_width();
                        let r = ui.add_enabled(
                            !whole_bound,
                            egui::TextEdit::singleline(&mut field.text)
                                .desired_width(width)
                                .hint_text("a name or hex colours"),
                        );
                        track(&r);
                        if let Some(text) = field.settle(&r, &current) {
                            *new = Some(Value::Text(text));
                        }
                    });
                });
            }
            ParamKind::Text | ParamKind::File { .. } => {
                if node.kind == penumbra_ops::chan::controls::DROPDOWN && spec.name == "value" {
                    dropdown_box(ui, input, node, key, value, whole_bound, new);
                    return;
                }
                if (node.kind == penumbra_ops::tex::TEXT || node.kind == penumbra_ops::geo_text::GEO_TEXT)
                    && let Some(options) = font_options(node, spec)
                {
                    let current = value.as_str().unwrap_or("");
                    let options: Vec<&str> = options.iter().map(String::as_str).collect();
                    ui.add_enabled_ui(!whole_bound, |ui| choice_box(ui, key, current, &options, None, new));
                    return;
                }
                let current = value.as_str().unwrap_or("").to_string();
                // Menus at the right end, the text box in the width before them.
                let height = row_height(ui, spec, 1);
                line(ui, height, egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if let ParamKind::File { extensions } = &spec.kind {
                        self.file_menu(ui, input.project_dir, key, extensions, new);
                    }
                    if node.kind == penumbra_ops::out::PROJECTOR && spec.name == "display" {
                        display_menu(ui, input.displays, key, auto, new);
                    }
                    if node.kind == penumbra_ops::audio::AUDIO_IN && spec.name == "device" {
                        self.device_menu(ui, key, false, auto, new);
                    }
                    if node.kind == penumbra_ops::out::audio::AUDIO_OUT && spec.name == "device" {
                        self.device_menu(ui, key, true, auto, new);
                    }
                    if node.kind == penumbra_ops::tex::VIDEO_IN
                        && (spec.name == "device" || spec.name == "mode")
                    {
                        let device = input
                            .types
                            .desc(&node.kind)
                            .and_then(|d| node.param(d, "device"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        self.camera_menu(ui, input.cameras, key, spec.name == "mode", &device, auto, new);
                    }
                    if node.kind == penumbra_ops::tex::face_content::FACE_CONTENT && spec.name == "face" {
                        let scene = input
                            .types
                            .desc(&node.kind)
                            .and_then(|d| node.param(d, "scene"))
                            .and_then(Value::as_str)
                            .unwrap_or(penumbra_ops::tex::face_content::DEFAULT_SCENE)
                            .to_string();
                        self.face_menu(ui, input.project_dir, &scene, key, auto, new);
                    }
                    if (node.kind == penumbra_ops::midi::MIDI_IN || node.kind == penumbra_ops::midi::MIDI_OUT)
                        && spec.name == "device"
                    {
                        self.midi_menu(ui, key, node.kind == penumbra_ops::midi::MIDI_OUT, auto, new);
                    }
                    if node.kind == penumbra_ops::tex::SPOUT_IN && spec.name == "sender" {
                        self.spout_menu(ui, key, auto, new);
                    }
                    if node.kind == penumbra_ops::tex::NDI_IN && spec.name == "source" {
                        ndi_menu(ui, key, auto, new);
                    }
                    if node.kind == penumbra_ops::tex::SCREEN_IN
                        && (spec.name == "display" || spec.name == "window")
                    {
                        self.screen_menu(ui, key, spec.name == "window", auto, new);
                    }
                    if node.kind == penumbra_ops::out::ndi::NDI_OUT && spec.name == "name" {
                        ndi_link(ui, key, auto);
                    }
                    if spec.node_ref {
                        node_menu(ui, input, node, key, auto, new);
                    }
                    let field = self.fields.entry(key.to_string()).or_insert_with(|| Typed::new(&current));
                    let width = ui.available_width();
                    // A bound text shows what the binding gives and is not edited here.
                    ui.add_enabled_ui(!whole_bound, |ui| {
                        let r = if spec.multiline {
                            // A text longer than the box (a script) scrolls inside it rather than
                            // growing over the rows below.
                            egui::ScrollArea::vertical()
                                .id_salt(("multiline", key))
                                .max_height(height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut field.text)
                                            .code_editor()
                                            .desired_rows(multiline_rows(spec))
                                            .desired_width(width),
                                    )
                                })
                                .inner
                        } else if node.kind == penumbra_ops::audio::AUDIO_IN && spec.name == "device" {
                            audio_device_box(ui, &mut field.text, width, input.audio, &current)
                        } else {
                            ui.add(egui::TextEdit::singleline(&mut field.text).desired_width(width))
                        };
                        // Changed elsewhere (undo, Claude) shows the new value.
                        if let Some(text) = field.settle(&r, &current) {
                            *new = Some(Value::Text(text));
                        }
                    });
                });
            }
        }
    }

    fn file_menu(
        &mut self,
        ui: &mut Ui,
        dir: Option<&Path>,
        key: &str,
        extensions: &[String],
        new: &mut Option<Value>,
    ) {
        let Some(dir) = dir else { return };
        let r = ui.menu_button("\u{2026}", |ui| {
            let (dir, extensions) = (dir.to_path_buf(), extensions.to_vec());
            let Some(files) = self.files.get(ui, key, "files", move || list_files(&dir, &extensions)) else {
                return;
            };
            if files.is_empty() {
                ui.label(RichText::new("no matching files in the project directory").color(theme::TEXT_WEAK));
            }
            for f in files {
                if ui.button(f).clicked() {
                    *new = Some(Value::Text(f.clone()));
                    ui.close();
                }
            }
        });
        if r.inner.is_none() {
            self.files.closed(key);
        }
    }

    /// The audio inputs of this machine for a `audio.device_in`'s `device`, or its outputs for
    /// an `out.audio`'s (`param.<path>.device.menu`, entries `device.default` and `device.<i>`).
    fn device_menu(
        &mut self,
        ui: &mut Ui,
        key: &str,
        outputs: bool,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let r = ui.menu_button("\u{2026}", |ui| {
            let label = if outputs { "the system's default output" } else { "the system's default input" };
            let r = ui.button(label).on_hover_text("Leaves `device` empty");
            auto.add("device.default", r.rect, if outputs { "default output" } else { "default input" });
            if r.clicked() {
                *new = Some(Value::Text(String::new()));
                ui.close();
            }
            let name = if outputs { "audio outputs" } else { "audio inputs" };
            let list = self.audio_inputs.get(ui, key, name, move || {
                if outputs {
                    penumbra_audio::playback::output_devices()
                } else {
                    penumbra_audio::capture::devices()
                }
            });
            match list {
                Some(Ok(list)) if list.is_empty() => {
                    let text = if outputs { "no audio outputs found" } else { "no audio inputs found" };
                    ui.label(RichText::new(text).color(theme::TEXT_WEAK));
                }
                Some(Ok(list)) => {
                    for (i, d) in list.iter().enumerate() {
                        let mut text = d.name.clone();
                        if let (Some(rate), Some(ch)) = (d.rate, d.channels) {
                            text.push_str(&format!("  {rate} Hz, {ch} ch"));
                        }
                        if d.default {
                            text.push_str("  (default)");
                        }
                        let r = ui.button(text);
                        auto.add(format!("device.{i}"), r.rect, d.name.clone());
                        if r.clicked() {
                            *new = Some(Value::Text(d.name.clone()));
                            ui.close();
                        }
                    }
                }
                Some(Err(e)) => {
                    ui.colored_label(theme::WARNING, e);
                }
                None => {}
            }
        });
        auto.add(
            format!("param.{key}.menu"),
            r.response.rect,
            if outputs { "audio outputs" } else { "audio inputs" },
        );
        if r.inner.is_none() {
            self.audio_inputs.closed(key);
        }
    }

    /// The faces of the scene in folder `scene` for a `tex.face_content`'s `face`
    /// (`param.<path>.menu`, entries `face.<folder>`): regions first, then the faces of
    /// `scan.scene` in a submenu. Picking one without a template makes it, off the UI thread.
    fn face_menu(
        &mut self,
        ui: &mut Ui,
        dir: Option<&Path>,
        scene: &str,
        key: &str,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let Some(dir) = dir else { return };
        let mut picked: Option<FaceOffer> = None;
        let r = ui.menu_button("\u{2026}", |ui| {
            if self.faces.as_ref().is_none_or(|(k, _)| k != key) {
                self.faces = Some((key.to_string(), face_offers(dir, scene)));
            }
            match self.faces.as_ref().map(|(_, l)| l) {
                Some(Ok(list)) => {
                    let entry = |ui: &mut Ui, f: &FaceOffer, auto: &mut automation::Registry| {
                        let made = if f.made { "" } else { "  (its template is made when picked)" };
                        let r = ui.button(format!("{}  {} px{made}", f.name, f.pixels));
                        auto.add(format!("face.{}", f.folder), r.rect, f.name.clone());
                        r.clicked()
                    };
                    let (regions, faces): (Vec<&FaceOffer>, Vec<&FaceOffer>) =
                        list.iter().partition(|f| f.region);
                    if regions.is_empty() {
                        ui.label(
                            RichText::new("no regions (scan.regions groups the faces)")
                                .color(theme::TEXT_WEAK),
                        );
                    }
                    for f in regions {
                        if entry(ui, f, auto) {
                            picked = Some(f.clone());
                            ui.close();
                        }
                    }
                    let r = ui.menu_button(format!("faces of scan.scene ({})", faces.len()), |ui| {
                        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                            for f in &faces {
                                if entry(ui, f, auto) {
                                    picked = Some((*f).clone());
                                    ui.close();
                                }
                            }
                        });
                    });
                    auto.add("face.faces", r.response.rect, "faces of scan.scene");
                }
                Some(Err(e)) => {
                    ui.colored_label(theme::WARNING, e);
                }
                None => {}
            }
        });
        auto.add(format!("param.{key}.menu"), r.response.rect, "faces of the scene");
        if r.inner.is_none() && self.faces.as_ref().is_some_and(|(k, _)| k == key) {
            self.faces = None;
        }
        if let Some(f) = picked {
            *new = Some(Value::Text(f.name.clone()));
            if !f.made {
                self.pending.push(Action::FaceTemplate { scene: scene.to_string(), face: f.name });
            }
        }
    }

    /// The Spout senders running now for a `tex.spout_in`'s `sender`
    /// (`param.<path>.menu`, entries `sender.default` and `sender.<i>`).
    fn spout_menu(
        &mut self,
        ui: &mut Ui,
        key: &str,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let r = ui.menu_button("\u{2026}", |ui| {
            let r = ui.button("the active sender").on_hover_text("Leaves `sender` empty");
            auto.add("sender.default", r.rect, "active sender");
            if r.clicked() {
                *new = Some(Value::Text(String::new()));
                ui.close();
            }
            if !penumbra_spout::SUPPORTED {
                ui.label(RichText::new("Spout exists only on Windows").color(theme::TEXT_WEAK));
                return;
            }
            let Some(list) = self.spout_senders.get(ui, key, "Spout senders", penumbra_spout::senders) else {
                return;
            };
            if list.is_empty() {
                ui.label(RichText::new("no Spout senders running").color(theme::TEXT_WEAK));
            }
            for (i, s) in list.iter().enumerate() {
                let r = ui.button(format!("{}  {}x{}, {}", s.name, s.width, s.height, s.program));
                auto.add(format!("sender.{i}"), r.rect, s.name.clone());
                if r.clicked() {
                    *new = Some(Value::Text(s.name.clone()));
                    ui.close();
                }
            }
        });
        auto.add(format!("param.{key}.menu"), r.response.rect, "Spout senders");
        if r.inner.is_none() {
            self.spout_senders.closed(key);
        }
    }

    /// The monitors (or windows) that can be captured now, for a `tex.screen_in`'s `display` (or
    /// `window`) (`param.<path>.menu`, entries `screen.primary` and `screen.<i>`).
    fn screen_menu(
        &mut self,
        ui: &mut Ui,
        key: &str,
        windows: bool,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let r = ui.menu_button("\u{2026}", |ui| {
            let name = if windows { "windows" } else { "monitors" };
            let Some(sources) = self.screen_sources.get(ui, key, name, penumbra_screen::sources) else {
                return;
            };
            if let Some(e) = &sources.error {
                ui.colored_label(theme::WARNING, e);
                return;
            }
            if windows {
                if sources.windows.is_empty() {
                    ui.label(RichText::new("no windows with a title").color(theme::TEXT_WEAK));
                }
                for (i, w) in sources.windows.iter().enumerate() {
                    let r = ui.button(format!("{}  {}x{}, {}", w.title, w.width, w.height, w.program));
                    auto.add(format!("screen.{i}"), r.rect, w.title.clone());
                    if r.clicked() {
                        *new = Some(Value::Text(w.title.clone()));
                        ui.close();
                    }
                }
                return;
            }
            let r = ui.button("the primary monitor").on_hover_text("Leaves `display` empty");
            auto.add("screen.primary", r.rect, "primary monitor");
            if r.clicked() {
                *new = Some(Value::Text(String::new()));
                ui.close();
            }
            for (i, m) in sources.monitors.iter().enumerate() {
                let primary = if m.primary { ", primary" } else { "" };
                let r = ui
                    .button(format!("{}  {}  {}x{}{primary}", m.index, m.id, m.width, m.height))
                    .on_hover_text(&m.os_name);
                auto.add(format!("screen.{i}"), r.rect, m.id.clone());
                if r.clicked() {
                    *new = Some(Value::Text(m.id.clone()));
                    ui.close();
                }
            }
        });
        let label = if windows { "windows" } else { "monitors" };
        auto.add(format!("param.{key}.menu"), r.response.rect, label);
        if r.inner.is_none() {
            self.screen_sources.closed(key);
        }
    }

    /// The MIDI inputs (or outputs) of this machine for a `chan.midi_in`'s (or `out.midi`'s)
    /// `device` (`param.<path>.menu`, entries `midi.all` for an input and `midi.<i>`).
    fn midi_menu(
        &mut self,
        ui: &mut Ui,
        key: &str,
        outputs: bool,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let r = ui.menu_button("\u{2026}", |ui| {
            if !outputs {
                let r = ui.button("every MIDI input").on_hover_text("Leaves `device` empty");
                auto.add("midi.all", r.rect, "every input");
                if r.clicked() {
                    *new = Some(Value::Text(String::new()));
                    ui.close();
                }
            }
            let Some(ports) = self.midi_ports.get(ui, key, "MIDI devices", penumbra_midi::hub::list) else {
                return;
            };
            if let Some(e) = &ports.error {
                ui.colored_label(theme::WARNING, e);
            }
            let list = if outputs { &ports.outputs } else { &ports.inputs };
            if list.is_empty() {
                let text = if outputs { "no MIDI outputs found" } else { "no MIDI inputs found" };
                ui.label(RichText::new(text).color(theme::TEXT_WEAK));
            }
            for (i, name) in list.iter().enumerate() {
                let r = ui.button(name);
                auto.add(format!("midi.{i}"), r.rect, name.clone());
                if r.clicked() {
                    *new = Some(Value::Text(name.clone()));
                    ui.close();
                }
            }
        });
        auto.add(
            format!("param.{key}.menu"),
            r.response.rect,
            if outputs { "MIDI outputs" } else { "MIDI inputs" },
        );
        if r.inner.is_none() {
            self.midi_ports.closed(key);
        }
    }

    /// The cameras of this machine for a `tex.video_in`'s `device`, or the modes of the camera
    /// its `device` picks for `mode` (`param.<path>.menu`, entries `camera.first` /
    /// `mode.best` and `camera.<i>` / `mode.<i>`).
    #[allow(clippy::too_many_arguments)]
    fn camera_menu(
        &mut self,
        ui: &mut Ui,
        hub: &penumbra_camera::Hub,
        key: &str,
        modes: bool,
        device: &str,
        auto: &mut automation::Registry,
        new: &mut Option<Value>,
    ) {
        let r = ui.menu_button("\u{2026}", |ui| {
            let mut pick = |ui: &mut Ui, id: String, text: String, value: String, hover: &str| {
                let r = ui.button(text).on_hover_text(hover);
                auto.add(id, r.rect, value.clone());
                if r.clicked() {
                    *new = Some(Value::Text(value));
                    ui.close();
                }
            };
            if modes {
                pick(
                    ui,
                    "mode.best".into(),
                    "auto".into(),
                    String::new(),
                    "Leaves `mode` empty: the largest size, then the highest rate",
                );
            } else {
                pick(
                    ui,
                    "camera.first".into(),
                    "the first camera".into(),
                    String::new(),
                    "Leaves `device` empty",
                );
            }
            let hub = hub.clone();
            let list = match self.cameras.get(ui, key, "cameras", move || hub.devices()) {
                Some(Ok(list)) => list,
                Some(Err(e)) => {
                    ui.colored_label(theme::WARNING, e);
                    return;
                }
                None => return,
            };
            if !modes {
                if list.is_empty() {
                    ui.label(RichText::new("no cameras found").color(theme::TEXT_WEAK));
                }
                for (i, d) in list.iter().enumerate() {
                    pick(ui, format!("camera.{i}"), d.name.clone(), d.name.clone(), &d.id);
                }
                return;
            }
            let Some(cam) = camera_for(list, device) else {
                ui.label(RichText::new("no camera matches `device`").color(theme::TEXT_WEAK));
                return;
            };
            if let Some(e) = &cam.error {
                ui.colored_label(theme::WARNING, e);
            }
            for (i, m) in cam.modes.iter().enumerate() {
                if m.readable {
                    pick(ui, format!("mode.{i}"), m.label.clone(), m.label.clone(), &cam.name);
                } else {
                    ui.label(RichText::new(format!("{} (not read)", m.label)).color(theme::TEXT_WEAK));
                }
            }
        });
        auto.add(
            format!("param.{key}.menu"),
            r.response.rect,
            if modes { "camera modes" } else { "cameras" },
        );
        if r.inner.is_none() {
            self.cameras.closed(key);
        }
    }
}

/// The camera a `device` pattern picks from a list: empty the first, else an exact name, else
/// the first containing it (as the capture thread picks).
fn camera_for<'l>(
    list: &'l [penumbra_camera::DeviceInfo],
    pattern: &str,
) -> Option<&'l penumbra_camera::DeviceInfo> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return list.first();
    }
    let lower = pattern.to_lowercase();
    list.iter()
        .find(|d| d.name.eq_ignore_ascii_case(pattern))
        .or_else(|| list.iter().find(|d| d.name.to_lowercase().contains(&lower)))
}

/// `add` in a layout as wide as `ui` offers and as high as the param's widget: one line, or the
/// box of a text of several lines. A row's grid cell centres what it is given in the row's
/// height, so a cell claiming less than it draws would sink a little lower every frame.
/// A `audio.device_in`'s `device` box. It names the device actually read: greyed inside the box
/// while `device` is empty (the system's default input), on hover otherwise. The name comes from
/// the stream already open, so nothing is listed per frame.
fn audio_device_box(
    ui: &mut Ui,
    buffer: &mut String,
    width: f32,
    hub: &penumbra_audio::Hub,
    current: &str,
) -> egui::Response {
    let device = hub.stream_status(current.trim()).and_then(|s| s.device);
    let hint = match &device {
        Some(name) => format!("default: {name}"),
        None => "the default input".to_string(),
    };
    let r = ui.add(egui::TextEdit::singleline(buffer).hint_text(hint).desired_width(width));
    match device {
        Some(name) => r.on_hover_text(format!("Reading {name}")),
        None => r.on_hover_text("No device open yet"),
    }
}

/// The circled "i" of a param row and the help it opens beside it (`param.<key>.info`, the
/// overlay `param.info`): what the param does, the meaning of each choice, then type, default,
/// range, unit and slider curve. `inactive` says why the param does not count at the moment.
fn help_button(
    ui: &mut Ui,
    spec: &ParamSpec,
    key: &str,
    note: Option<&str>,
    auto: &mut automation::Registry,
) {
    let popup_id = ui.make_persistent_id(("param_help", key));
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let (r, clicked) = icons::info_button(ui, open);
    auto.add(format!("param.{key}.info"), r.rect, format!("help on {}", spec.name));
    let r = if open {
        r
    } else {
        let tip = "What this param does, its range and default";
        r.on_hover_text(tip).on_disabled_hover_text(tip)
    };
    let shown = egui::Popup::from_response(&r)
        .id(popup_id)
        .open_memory(clicked.then_some(egui::SetOpenCommand::Toggle))
        // Beside the panel, over the editor, so the param's own row and its neighbours stay
        // in sight; below the button when the window has no room on the left.
        .align(egui::RectAlign::LEFT_START)
        .align_alternatives(&[egui::RectAlign::BOTTOM_START, egui::RectAlign::RIGHT_START])
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| help_body(ui, &spec.help(), note));
    if let Some(shown) = shown {
        auto.add("param.info", shown.response.rect, format!("help on {}", spec.name));
    }
}

/// Opacity of the widgets of a param that does nothing at the moment: weaker, still readable.
const IDLE_OPACITY: f32 = 0.55;

/// Width of the help overlay's text, in points.
const HELP_WIDTH: f32 = 300.0;

/// `note` says why the param does nothing at the moment, as a sentence.
fn help_body(ui: &mut Ui, help: &penumbra_core::ParamHelp, note: Option<&str>) {
    ui.set_max_width(HELP_WIDTH);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&help.name).strong().color(theme::TEXT));
        let mut kind = help.type_label.clone();
        if !help.group.is_empty() {
            kind.push_str(&format!(", in {}", help.group));
        }
        ui.label(RichText::new(kind).color(theme::TEXT_WEAK).small());
    });
    ui.add_space(2.0);
    if help.doc.is_empty() && help.choices.iter().all(|c| c.doc.is_empty()) {
        ui.label(RichText::new("Not described yet.").color(theme::TEXT_WEAK).italics());
    } else if !help.doc.is_empty() {
        ui.add(egui::Label::new(&help.doc).wrap());
    }
    if let Some(note) = note {
        ui.add(egui::Label::new(RichText::new(note).color(theme::WARNING)).wrap());
    }
    if !help.choices.is_empty() {
        ui.add_space(4.0);
        egui::Grid::new("param_help_choices").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            for c in &help.choices {
                ui.label(
                    RichText::new(&c.value).small().family(egui::FontFamily::Monospace).color(theme::TEXT),
                );
                ui.add(egui::Label::new(RichText::new(&c.doc).small()).wrap());
                ui.end_row();
            }
        });
    }
    if !help.specials.is_empty() {
        ui.add_space(4.0);
        egui::Grid::new("param_help_specials").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            for line in &help.specials {
                let (value, label) = line.split_once(": ").unwrap_or((line.as_str(), ""));
                ui.label(RichText::new(value).small().family(egui::FontFamily::Monospace).color(theme::TEXT));
                ui.add(egui::Label::new(RichText::new(label).small()).wrap());
                ui.end_row();
            }
        });
    }
    ui.add_space(4.0);
    ui.separator();
    let facts = help_facts(help);
    egui::Grid::new("param_help_facts").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
        for (name, value) in facts {
            ui.label(RichText::new(name).color(theme::TEXT_WEAK).small());
            ui.add(egui::Label::new(RichText::new(value).small()).wrap());
            ui.end_row();
        }
    });
}

/// The lines below the help's text: default, range, unit, slider, channels.
fn help_facts(help: &penumbra_core::ParamHelp) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    let default = if help.default.is_empty() { "empty".to_string() } else { help.default.clone() };
    facts.push(("default", default));
    if !help.range.is_empty() {
        let held = format!("the slider's; values are held within {}", help.limit);
        let how = if !help.limit.is_empty() {
            held.as_str()
        } else if help.clamped {
            "values outside are clamped"
        } else {
            "the slider's; typed values outside are kept"
        };
        facts.push(("range", format!("{}, {how}", help.range)));
    } else if !help.unit.is_empty() {
        facts.push(("unit", help.unit.clone()));
    }
    match help.curve.as_str() {
        "log" => facts.push(("slider", "logarithmic: equal steps are equal ratios".to_string())),
        "power" => facts.push(("slider", "finer near the minimum".to_string())),
        _ => {}
    }
    if !help.applies.is_empty() {
        facts.push(("applies", help.applies.clone()));
    }
    if help.bindable {
        facts.push((
            "channels",
            "can drive this param: the chain-link button, or drop a chan wire on it".to_string(),
        ));
    }
    facts
}

fn line<R>(
    ui: &mut Ui,
    height: f32,
    layout: egui::Layout,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), layout, add)
}

/// Height of a param row: one line, more (a colour in a narrow column), or the box of a text of
/// several lines.
fn row_height(ui: &Ui, spec: &ParamSpec, lines: u8) -> f32 {
    let one = ui.spacing().interact_size.y;
    if spec.multiline {
        // What `TextEdit::multiline(..).code_editor().desired_rows(multiline_rows(spec))` takes.
        ui.text_style_height(&egui::TextStyle::Monospace) * multiline_rows(spec) as f32
            + 2.0 * ui.spacing().button_padding.y.max(4.0)
    } else {
        let n = f32::from(lines.max(1));
        n * one + (n - 1.0) * ui.spacing().item_spacing.y
    }
}

/// Lines a colour row needs in the width `ui` has left: 1 for swatch and four number fields
/// side by side, 2 with the fields below the swatch, 3 with them two by two. A number field is
/// never narrower than its text, so the widths are measured, not assumed (the fields still clipped
/// at a fixed guess).
fn color_lines(ui: &Ui) -> u8 {
    let s = ui.spacing();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let text = ui.fonts_mut(|f| f.layout_no_wrap("0.000".into(), font, egui::Color32::WHITE).size().x);
    let field = text + 2.0 * s.button_padding.x + 2.0;
    let gap = 4.0;
    let room = ui.available_width();
    let four = 4.0 * field + 3.0 * gap;
    if room >= s.interact_size.x + s.item_spacing.x + four {
        1
    } else if room >= four {
        2
    } else {
        3
    }
}

/// `path.name` as a param path.
fn named(path: &penumbra_core::NodePath, name: &str) -> Result<ParamPath, penumbra_core::Error> {
    path.param(name.parse()?)
}

/// How many rows a `chan.constant` has.
fn constant_rows_of(node: &NodeDef) -> usize {
    let max = penumbra_ops::chan::CONSTANT_MAX_ROWS;
    let rows = node.params.get("rows").and_then(Value::as_i64).unwrap_or(1);
    usize::try_from(rows).unwrap_or(1).clamp(1, max)
}

/// The edit that adds a row to a `chan.constant`, its channel named so that no row shares it.
fn constant_add_ops(path: &penumbra_core::NodePath, node: &NodeDef, rows: usize) -> Vec<Op> {
    use penumbra_ops::chan::{constant_row, constant_row_specs};
    let name_of = |k: usize| {
        let (name, _) = constant_row(k);
        node.params
            .get(name.as_str())
            .and_then(Value::as_str)
            .map_or_else(|| format!("chan{k}"), str::to_string)
    };
    let taken: Vec<String> = (0..rows).map(name_of).collect();
    let k = rows;
    let mut ops = Vec::new();
    let (name_param, _) = constant_row(k);
    let [name_spec, _] = constant_row_specs(k);
    let default = name_spec.default.as_str().unwrap_or("value").to_string();
    // A row left over from a lower `rows` keeps its name.
    let current =
        node.params.get(name_param.as_str()).and_then(Value::as_str).map_or(default.clone(), str::to_string);
    if taken.contains(&current) {
        let free = (k..k + 1000).map(|i| format!("chan{i}")).find(|n| !taken.contains(n)).unwrap_or(default);
        if let Ok(param) = named(path, &name_param) {
            ops.push(Op::Set { param, value: Value::Text(free) });
        }
    }
    if let Ok(param) = named(path, "rows") {
        ops.push(Op::Set { param, value: Value::Int(i64::try_from(k + 1).unwrap_or(1)) });
    }
    ops
}

/// The edit that takes row `k` (from 0) of `rows` away from a `chan.constant`: the rows after it move up
/// one (names, values and bindings), the last one is cleared. One undo step.
fn constant_remove_ops(
    net: &Network,
    path: &penumbra_core::NodePath,
    node: &NodeDef,
    k: usize,
    rows: usize,
) -> Vec<Op> {
    use penumbra_ops::chan::{constant_row, constant_row_specs};
    let mut ops = Vec::new();
    let default_name = |j: usize| constant_row_specs(j)[0].default.as_str().unwrap_or("value").to_string();
    let bind_of =
        |param: &str| node.binds.iter().find(|(p, _)| p.param.as_str() == param && p.component.is_none());
    for j in k..rows {
        let (name_j, value_j) = constant_row(j);
        let (Ok(name_p), Ok(value_p)) = (named(path, &name_j), named(path, &value_j)) else { continue };
        if bind_of(&value_j).is_some() {
            ops.push(Op::Unbind { param: value_p.clone(), component: None });
        }
        if j + 1 == rows {
            ops.push(Op::Reset { param: name_p });
            ops.push(Op::Reset { param: value_p });
            continue;
        }
        // Row j takes row j + 1's name (also a default one, so the channel keeps its name),
        // value and binding.
        let (name_next, value_next) = constant_row(j + 1);
        let name = node
            .params
            .get(name_next.as_str())
            .and_then(Value::as_str)
            .map_or_else(|| default_name(j + 1), str::to_string);
        if name == default_name(j) {
            ops.push(Op::Reset { param: name_p });
        } else {
            ops.push(Op::Set { param: name_p, value: Value::Text(name) });
        }
        match node.params.get(value_next.as_str()) {
            Some(v) => ops.push(Op::Set { param: value_p.clone(), value: v.clone() }),
            None => ops.push(Op::Reset { param: value_p.clone() }),
        }
        if let Some((_, b)) = bind_of(&value_next)
            && let Some(from) = net.path_of(b.node)
        {
            ops.push(b.op(value_p, None, from));
        }
    }
    if let Ok(param) = named(path, "rows") {
        ops.push(Op::Set {
            param,
            value: Value::Int(i64::try_from(rows.saturating_sub(1).max(1)).unwrap_or(1)),
        });
    }
    ops
}

/// Lines a component's `params` box shows at least and at most; longer texts scroll.
const BOX_MIN_LINES: usize = 4;
const BOX_MAX_LINES: usize = 24;

/// Lines of a multiline text param's box, unless the param asks for more ([`ParamSpec::lines`]).
const MULTILINE_ROWS: usize = 6;

fn multiline_rows(spec: &ParamSpec) -> usize {
    if spec.lines == 0 { MULTILINE_ROWS } else { usize::from(spec.lines) }
}

/// The width of each of `n` fields sharing what is left of the line.
fn share(ui: &Ui, n: usize) -> f32 {
    let n = n.max(1) as f32;
    let gaps = ui.spacing().item_spacing.x * (n - 1.0);
    ((ui.available_width() - gaps) / n).floor().max(24.0)
}

/// The text every ranged float's number field has room for.
const NUMBER_ROOM: &str = "10.000";

/// A width for a ranged float's number field that holds its usual values: the widest of the
/// range's ends with three decimals and the unit, and of its special values' labels. At least
/// [`NUMBER_ROOM`] wide, so that the fields and sliders of most rows line up.
fn number_width(ui: &Ui, spec: &ParamSpec, show_rate: Option<f64>) -> f32 {
    let unit = spec.unit.symbol();
    let unit = if unit.is_empty() { String::new() } else { format!(" {unit}") };
    let (lo, hi) = spec.range.map_or((0.0, 1.0), |r| (r.min, r.max));
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let width =
        |text: String| ui.fonts_mut(|f| f.layout_no_wrap(text, font.clone(), egui::Color32::WHITE).size().x);
    let numbers = [lo, hi].iter().map(|v| width(format!("{v:.3}{unit}"))).fold(0.0, f32::max);
    let labels = spec.specials.iter().map(|s| width(special_text(s, show_rate))).fold(0.0, f32::max);
    let max = if spec.specials.is_empty() { 110.0 } else { 170.0 };
    let room = width(NUMBER_ROOM.to_string());
    (numbers.max(labels).max(room) + 2.0 * ui.spacing().button_padding.x).min(max)
}

/// What a number field shows for special value `s`: its label, and in brackets what it comes
/// out as when that is known (`show rate (60 Hz)`).
fn special_text(s: &penumbra_core::Special, show_rate: Option<f64>) -> String {
    match (s.resolves, show_rate) {
        (Some(penumbra_core::Resolves::ShowRate), Some(rate)) => {
            let rate = egui::emath::format_with_decimals_in_range(rate, 0..=2);
            format!("{} ({rate} Hz)", s.label)
        }
        _ => s.label.clone(),
    }
}

/// `dv` showing `spec`'s special values by name (typing the name sets them, numbers still
/// work) and its unit after any other value. Without special values only the unit.
fn with_specials<'a>(
    dv: egui::DragValue<'a>,
    spec: &ParamSpec,
    show_rate: Option<f64>,
) -> egui::DragValue<'a> {
    let unit = spec.unit.symbol();
    if spec.specials.is_empty() {
        return if unit.is_empty() { dv } else { dv.suffix(format!(" {unit}")) };
    }
    let shown: Vec<(f64, String)> =
        spec.specials.iter().map(|s| (s.value, special_text(s, show_rate))).collect();
    let unit = if unit.is_empty() { String::new() } else { format!(" {unit}") };
    let named = spec.clone();
    let symbol = spec.unit.symbol().to_string();
    dv.custom_formatter(move |n, decimals| match shown.iter().find(|(v, _)| *v == n) {
        Some((_, text)) => text.clone(),
        None => format!("{}{unit}", egui::emath::format_with_decimals_in_range(n, decimals)),
    })
    .custom_parser(move |text| {
        if let Some(s) = named.special_named(text) {
            return Some(s.value);
        }
        let text = text.trim();
        let text = if symbol.is_empty() { text } else { text.strip_suffix(symbol.as_str()).unwrap_or(text) };
        let digits: String = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| if c == '\u{2212}' { '-' } else { c })
            .collect();
        digits.parse().ok()
    })
}

/// The number field of a float param.
fn float_drag<'a>(
    f: &'a mut f64,
    spec: &ParamSpec,
    live: bool,
    show_rate: Option<f64>,
) -> egui::DragValue<'a> {
    let speed = spec.range.map_or(0.01, |r| (r.max - r.min) / 300.0);
    let mut dv = egui::DragValue::new(f).speed(speed).max_decimals(4);
    if live {
        // A live value with a fixed number of decimals, so the field does not change width
        // every frame.
        dv = dv.fixed_decimals(3);
    }
    if let Some(r) = spec.hard_limit() {
        dv = dv.range(r.min..=r.max);
    }
    with_specials(dv, spec, show_rate)
}

/// A menu of `options` as wide as `ui` offers. A value not among them (a font that is not
/// installed here) stays shown as the current one.
/// A strip of `colours` side by side in `size` (a dashed outline for none).
fn palette_strip(ui: &mut Ui, colours: Option<&[[f64; 4]]>, size: egui::Vec2) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    match colours.filter(|c| !c.is_empty()) {
        Some(colours) => {
            let w = rect.width() / colours.len() as f32;
            for (i, c) in colours.iter().enumerate() {
                let [cr, cg, cb, ca] = c.map(|x| x as f32);
                let fill = egui::Color32::from(egui::Rgba::from_rgba_unmultiplied(cr, cg, cb, ca));
                let x = rect.left() + w * i as f32;
                let cell =
                    egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(x + w, rect.bottom()));
                painter.rect_filled(cell, 0.0, fill);
            }
            painter.rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.0, theme::TEXT_WEAK),
                egui::StrokeKind::Inside,
            );
        }
        None => {
            painter.rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.0, theme::TEXT_WEAK),
                egui::StrokeKind::Inside,
            );
        }
    }
    r
}

/// The palettes to pick from for a palette param (`param.<path>.menu`, entries
/// `palette.<name>` and `palette.none`): the built-in palettes, colormaps and the project's
/// own, each with its colours.
fn palette_menu(
    ui: &mut Ui,
    key: &str,
    project: &[palette::Palette],
    current: &Result<Option<palette::Palette>, String>,
    auto: &mut automation::Registry,
    new: &mut Option<Value>,
) {
    let picked = current.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.name.as_str());
    let r = ui.menu_button("\u{2026}", |ui| {
        let all = palette::all(project);
        let sections = [
            ("palettes", palette::Source::Builtin, palette::Kind::Palette),
            ("colormaps", palette::Source::Builtin, palette::Kind::Colormap),
            ("this project (palettes.txt)", palette::Source::Project, palette::Kind::Palette),
        ];
        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            for (title, source, kind) in sections {
                let list: Vec<&palette::Palette> = all
                    .iter()
                    .filter(|p| p.source == source && (source == palette::Source::Project || p.kind == kind))
                    .collect();
                if list.is_empty() {
                    continue;
                }
                ui.label(RichText::new(title).color(theme::TEXT_WEAK).small());
                for p in list {
                    let r = ui
                        .horizontal(|ui| {
                            palette_strip(ui, Some(&p.colours), egui::vec2(72.0, 14.0));
                            ui.selectable_label(picked == Some(p.name.as_str()), &p.name)
                        })
                        .inner;
                    auto.add(format!("palette.{}", p.name), r.rect, p.name.clone());
                    if r.clicked() {
                        *new = Some(Value::Text(p.name.clone()));
                        ui.close();
                    }
                }
            }
            ui.separator();
            let r = ui.button("none").on_hover_text("Leaves the palette empty");
            auto.add("palette.none", r.rect, "no palette");
            if r.clicked() {
                *new = Some(Value::Text(String::new()));
                ui.close();
            }
        });
    });
    auto.add(format!("param.{key}.menu"), r.response.rect, "palettes");
}

/// A choice's box. An entry that `spec` describes shows its doc under the pointer.
fn choice_box(
    ui: &mut Ui,
    key: &str,
    current: &str,
    options: &[&str],
    spec: Option<&ParamSpec>,
    new: &mut Option<Value>,
) {
    egui::ComboBox::from_id_salt(key)
        .selected_text(current)
        .width(ui.available_width())
        .height(400.0)
        .show_ui(ui, |ui| {
            for &choice in options {
                let mut r = ui.selectable_label(choice == current, choice);
                if let Some(doc) = spec.and_then(|s| s.doc_of_choice(choice)).filter(|d| !d.is_empty()) {
                    r = r.on_hover_text(doc);
                }
                if r.clicked() && choice != current {
                    *new = Some(Value::Text(choice.to_string()));
                }
            }
        });
}

/// `spec` of a choice with presets, with the doc of each entry's `@preset` lines as the doc
/// of that entry where the spec has none: the help and the box show them.
fn with_entry_docs(spec: &ParamSpec, status: &penumbra_graph::PresetStatus) -> ParamSpec {
    let mut spec = spec.clone();
    for (entry, doc) in &status.entries {
        if !doc.is_empty() && spec.doc_of_choice(entry).is_none() {
            spec = spec.choice_doc(entry, doc);
        }
    }
    spec
}

/// Most names a note lists before it counts the rest.
const NOTE_NAMES: usize = 3;

/// `feed, kill, steps +2`: the first [`NOTE_NAMES`] names and how many more.
fn short_list(names: &[Name]) -> String {
    let shown: Vec<&str> = names.iter().take(NOTE_NAMES).map(Name::as_str).collect();
    let mut text = shown.join(", ");
    if names.len() > NOTE_NAMES {
        text.push_str(&format!(" +{}", names.len() - NOTE_NAMES));
    }
    text
}

/// The quiet line under a component's choice with presets, drawn only when it has something
/// to say: the params the presets write whose value differs from the chosen entry, with "back"
/// to write the entry's values again (`param.<path>.back`, one undo step), and the entry a
/// binding names while another one is in effect (`param.<path>.binding`).
fn preset_note(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    status: &penumbra_graph::PresetStatus,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let Some(path) = input.net.path_of(node.id) else { return };
    let Ok(param) = named(&path, status.choice.as_str()) else { return };
    let key = param.to_string();
    let chosen = status.chosen.as_str();
    let binding = node
        .is_bound(status.choice.as_str())
        .then_some(())
        .and_then(|_| input.status?.bound.get(status.choice.as_str()))
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
        .filter(|e| e != chosen);
    if status.changed.is_empty() && binding.is_none() {
        return;
    }
    ui.label("");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let weak = |text: &str| RichText::new(text).small().color(theme::TEXT_WEAK);
        if !status.changed.is_empty() {
            let text = format!("{} changed", short_list(&status.changed));
            let all: Vec<&str> = status.changed.iter().map(Name::as_str).collect();
            let r = ui.label(weak(&text)).on_hover_text(format!(
                "These params differ from the values of {chosen}: {}. \"back\" sets them to those values again.",
                all.join(", ")
            ));
            auto.add(format!("param.{key}.changed"), r.rect, text);
            let back = ui
                .add_enabled(input.can_edit, egui::Button::new(RichText::new("back").small()).small())
                .on_hover_text(format!("set the values of {chosen} again"));
            auto.add(format!("param.{key}.back"), back.rect, format!("back to {chosen}"));
            if back.clicked() {
                actions.push(Action::Edit {
                    ops: vec![Op::Set { param: param.clone(), value: Value::Text(chosen.to_string()) }],
                    label: format!("back to {chosen}"),
                    group: None,
                });
            }
        }
        if let Some(entry) = &binding {
            if !status.changed.is_empty() {
                ui.label(weak("\u{b7}"));
            }
            let text = format!("binding says {entry}");
            let r = ui
                .label(RichText::new(&text).small().color(theme::kind_color(DataKind::Chan)))
                .on_hover_text(format!(
                    "The binding names {entry}. {chosen} and its values stay in effect until the binding gives another entry."
                ));
            auto.add(format!("param.{key}.binding"), r.rect, text);
        }
    });
    ui.end_row();
}

/// The `value` of a `chan.dropdown`: a box offering its entries. While `value` names none, the
/// box shows `value` with a question mark.
fn dropdown_box(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    key: &str,
    value: &Value,
    bound: bool,
    new: &mut Option<Value>,
) {
    use penumbra_ops::chan::controls::{dropdown_entries, dropdown_pick};
    let text = input.types.desc(&node.kind).and_then(|d| node.param(d, "entries")).and_then(Value::as_str);
    let (entries, _) = dropdown_entries(text.unwrap_or_default());
    let current = value.as_str().unwrap_or("");
    let shown = match dropdown_pick(&entries, current).and_then(|i| entries.get(i)) {
        Some(e) => e.clone(),
        None => format!("{}?", current.trim()),
    };
    ui.add_enabled_ui(!bound, |ui| {
        egui::ComboBox::from_id_salt(key)
            .selected_text(shown.as_str())
            .width(ui.available_width())
            .height(400.0)
            .show_ui(ui, |ui| {
                for entry in &entries {
                    if ui.selectable_label(*entry == shown, entry.as_str()).clicked() && *entry != shown {
                        *new = Some(Value::Text(entry.clone()));
                    }
                }
            });
    });
}

/// What the `font` and `style` of `tex.text` and `geo.text` offer: the installed and bundled families, and the
/// styles of the node's family. `None` (a plain text box) while the fonts are being scanned,
/// for any other param, and for the style of a family that is not installed.
fn font_options(node: &NodeDef, spec: &ParamSpec) -> Option<Vec<String>> {
    let families = penumbra_ops::tex::font_families()?;
    match spec.name.as_str() {
        "font" => Some(families.iter().map(|(f, _)| f.clone()).collect()),
        "style" => {
            let family =
                node.params.get("font").and_then(Value::as_str).unwrap_or(penumbra_ops::tex::DEFAULT_FONT);
            families.iter().find(|(f, _)| f.eq_ignore_ascii_case(family)).map(|(_, styles)| styles.clone())
        }
        _ => None,
    }
}

/// A face a `tex.face_content` can show, as its face menu offers it.
#[derive(Clone, Debug)]
struct FaceOffer {
    name: String,
    folder: String,
    pixels: u64,
    region: bool,
    /// Its template exists.
    made: bool,
}

/// The faces of the scene in `scene` (relative to the project `dir`), as `scan.faces` lists them.
fn face_offers(dir: &Path, scene: &str) -> Result<Vec<FaceOffer>, String> {
    use penumbra_engine::scan_faces;
    use penumbra_ops::tex::face_content::{FACES_FOLDER, UV_CAMERA};
    let scene_dir = scan_faces::scene_dir(dir, Some(Path::new(scene)));
    let (list, _) = scan_faces::surfaces(&scene_dir).map_err(|e| e.0)?;
    Ok(list
        .into_iter()
        .map(|s| FaceOffer {
            made: scene_dir.join(FACES_FOLDER).join(&s.folder).join(UV_CAMERA).exists(),
            name: s.name,
            folder: s.folder,
            pixels: s.camera_pixels,
            region: s.kind == scan_faces::Kind::Region,
        })
        .collect())
}

/// The connected displays for a projector's `display` (`param.<path>.display.menu`, entries
/// `display.<i>`).
fn display_menu(
    ui: &mut Ui,
    displays: &[penumbra_ops::out::DisplayInfo],
    key: &str,
    auto: &mut automation::Registry,
    new: &mut Option<Value>,
) {
    let r = ui.menu_button("\u{2026}", |ui| {
        if displays.is_empty() {
            ui.label(RichText::new("no displays known (headless?)").color(theme::TEXT_WEAK));
        }
        for (i, d) in displays.iter().enumerate() {
            let hz = d.refresh_hz.map_or(String::new(), |hz| format!(" @ {hz:.0} Hz"));
            let mut text = RichText::new(format!("{}  {}x{}{hz}", d.id, d.size[0], d.size[1]));
            if d.editor {
                text = text.color(theme::TEXT_WEAK);
            }
            let mut r = ui.button(text);
            if d.editor {
                r = r.on_hover_text("This display shows the editor; a projector on it stays closed");
            }
            auto.add(format!("display.{i}"), r.rect, d.id.clone());
            if r.clicked() {
                *new = Some(Value::Text(d.id.clone()));
                ui.close();
            }
        }
    });
    auto.add(format!("param.{key}.menu"), r.response.rect, "displays");
}

/// The nodes a node reference param can name: those with an output of the node's own output
/// kind, other than itself (`param.<path>.<name>.menu`, entries `noderef.<i>`).
fn node_menu(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    key: &str,
    auto: &mut automation::Registry,
    new: &mut Option<Value>,
) {
    let kind = input.types.desc(&node.kind).and_then(|d| d.outputs.first()).map(|o| o.kind);
    let level = level_of(input.net, node.id);
    let r = ui.menu_button("\u{2026}", |ui| {
        let mut paths: Vec<String> = input
            .net
            .nodes()
            .filter(|n| n.id != node.id)
            .filter(|n| {
                let outs = input.types.desc(&n.kind).map(|d| d.outputs.as_slice()).unwrap_or(&[]);
                outs.iter().any(|o| Some(o.kind) == kind)
            })
            .filter_map(|n| input.net.path_of(n.id).map(|p| level.write_ref(&p)))
            .collect();
        sort_refs(&mut paths);
        if paths.is_empty() {
            ui.label(RichText::new("no node to name").color(theme::TEXT_WEAK));
        }
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for (i, p) in paths.iter().enumerate() {
                let r = ui.button(p);
                auto.add(format!("noderef.{i}"), r.rect, p.clone());
                if r.clicked() {
                    *new = Some(Value::Text(p.clone()));
                    ui.close();
                }
            }
        });
    });
    auto.add(format!("param.{key}.menu"), r.response.rect, "nodes");
}

/// Values nobody declares, each with a remove button (`param.<path>.<name>.remove`).
fn stray_values(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    note: &str,
    stray: &[(&penumbra_core::Name, &Value)],
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    if stray.is_empty() {
        return;
    }
    let Some(path) = input.net.path_of(node.id) else { return };
    ui.add_space(6.0);
    ui.label(RichText::new(note).color(theme::WARNING).small());
    for (name, value) in stray {
        ui.horizontal(|ui| {
            ui.label(format!("{name} = {value}"));
            let r = icons::small_button(ui, Icon::Remove).on_hover_text("remove");
            auto.add(format!("param.{path}.{name}.remove"), r.rect, "remove");
            if r.clicked()
                && let Ok(param) = ParamPath::new(path.clone(), (*name).clone())
            {
                actions.push(Action::edit(vec![Op::Reset { param }]));
            }
        });
    }
}

/// `edited` with every bound component taken from `stored` instead: the widgets show the
/// channel's values, but an edit of another component must not write them into the project.
fn keep_bound(edited: &[f64], stored: &Value, bound: &dyn Fn(usize) -> bool) -> Vec<f64> {
    let stored = stored.components().unwrap_or(&[]);
    edited
        .iter()
        .enumerate()
        .map(|(i, x)| if bound(i) { stored.get(i).copied().unwrap_or(*x) } else { *x })
        .collect()
}

/// While a chan wire is dragged: outlines the param (or the vector component) under the
/// pointer and binds it on release. Scalars take the whole row, vectors and colours the field of
/// one component.
#[allow(clippy::too_many_arguments)]
fn drop_target(
    ui: &mut Ui,
    input: &Inputs<'_>,
    src: NodeId,
    param: &ParamPath,
    spec: &ParamSpec,
    row: egui::Rect,
    parts: &[egui::Rect],
    actions: &mut Vec<Action>,
) {
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else { return };
    let target = match (&spec.kind, spec.bind_components()) {
        // A text or a choice takes the channel as a whole.
        (_, 0) if spec.bindable() => row.contains(pointer).then_some((row, None)),
        (_, 0) => None,
        (_, 1) => row.contains(pointer).then_some((row, None)),
        // The colour's first part is the picker; its numbers follow.
        (ParamKind::Color, _) => parts
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, r)| r.contains(pointer))
            .and_then(|(i, r)| Some((*r, Some(u8::try_from(i - 1).ok()?)))),
        _ => parts
            .iter()
            .enumerate()
            .find(|(_, r)| r.contains(pointer))
            .and_then(|(i, r)| Some((*r, Some(u8::try_from(i).ok()?)))),
    };
    let Some((rect, component)) = target else { return };
    ui.painter().rect_stroke(
        rect.expand(2.0),
        egui::CornerRadius::same(3),
        egui::Stroke::new(2.0, theme::kind_color(DataKind::Chan)),
        egui::StrokeKind::Outside,
    );
    if ui.input(|i| i.pointer.primary_released())
        && input.can_edit
        && let Some(from) = input.net.path_of(src)
    {
        actions.push(Action::edit(vec![Bind::chan(src, None).op(param.clone(), component, from)]));
    }
}

/// The link button of a bindable param (`param.<path>.bind`): chan nodes to bind to (with their
/// channels where known; a vector or colour first asks for the component), and unbind.
#[allow(clippy::too_many_arguments)]
fn bind_menu(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    param: &ParamPath,
    spec: &ParamSpec,
    offer_component: bool,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let key = param.to_string();
    // Named as the project file names them, from the node's level.
    let level = level_of(input.net, node.id);
    let mut sources: Vec<(NodeId, String)> = input
        .net
        .nodes()
        .filter(|n| n.id != node.id)
        .filter(|n| {
            input.types.desc(&n.kind).is_some_and(|d| d.outputs.iter().any(|o| o.kind == DataKind::Chan))
        })
        .filter_map(|n| Some((n.id, level.write_ref(&input.net.path_of(n.id)?))))
        .collect();
    sources.sort_by_key(|(_, label)| ref_order(label));
    // A text or a choice also takes a table cell.
    let cells = spec.bind_components() == 0;
    let mut tables: Vec<(NodeId, String)> = input
        .net
        .nodes()
        .filter(|n| cells && n.id != node.id)
        .filter(|n| {
            input.types.desc(&n.kind).is_some_and(|d| d.outputs.iter().any(|o| o.kind == DataKind::Table))
        })
        .filter_map(|n| Some((n.id, level.write_ref(&input.net.path_of(n.id)?))))
        .collect();
    tables.sort_by_key(|(_, label)| ref_order(label));
    let id = ui.make_persistent_id(("bind", &key));
    let hover = if cells { "bind to a channel or a table cell" } else { "bind to a channel" };
    let r = icons::small_button(ui, Icon::Bind).on_hover_text(hover);
    auto.add(format!("param.{key}.bind"), r.rect, "bind");
    egui::Popup::menu(&r).id(id).show(|ui| {
        if offer_component && component_section(ui, input, node, param, spec, auto, actions) {
            ui.separator();
        }
        let n = spec.bind_components();
        if cells {
            source_list(ui, input, &sources, param, None, auto, actions);
            ui.separator();
            table_list(ui, input, &tables, param, auto, actions);
        } else if n == 1 {
            source_list(ui, input, &sources, param, None, auto, actions);
        } else {
            for c in 0..n {
                let label = match (&spec.kind, c) {
                    (ParamKind::Color, 0) => "r".to_string(),
                    (ParamKind::Color, 1) => "g".to_string(),
                    (ParamKind::Color, 2) => "b".to_string(),
                    (ParamKind::Color, _) => "a".to_string(),
                    (_, 0) => "x".to_string(),
                    (_, 1) => "y".to_string(),
                    (_, 2) => "z".to_string(),
                    _ => "w".to_string(),
                };
                let r = ui.menu_button(format!("{c} ({label})"), |ui| {
                    source_list(ui, input, &sources, param, Some(c), auto, actions);
                });
                auto.add(format!("bind.component.{c}"), r.response.rect, label);
            }
        }
        ui.separator();
        let listening = input.net.nodes().any(|n| {
            n.kind == penumbra_ops::osc::OSC_IN
                || n.kind == penumbra_ops::http::HTTP_IN
                || n.kind == penumbra_ops::midi::MIDI_IN
                || n.kind == penumbra_ops::keyboard::KEYBOARD_IN
                || n.kind == penumbra_ops::spacemouse::SPACEMOUSE_IN
        });
        let listening = listening && input.peers.is_empty();
        let needs = if !input.peers.is_empty() {
            "Select a single node to learn from OSC"
        } else {
            "Needs a chan.osc_in, chan.http_in, chan.midi_in, chan.keyboard_in or chan.spacemouse_in node: Tab > chan > osc_in"
        };
        let r = ui
            .add_enabled(listening && input.can_edit, egui::Button::new("learn from OSC"))
            .on_hover_text(if listening {
                "Bind to the next OSC address that arrives with a number (a vector: one number per component), to the next MIDI control moved that a chan.midi_in reads, to the next key a chan.keyboard_in lists, or to the 3D mouse's button or axis moved most"
            } else {
                needs
            })
            .on_disabled_hover_text(if listening { "Not while Claude is editing" } else { needs });
        auto.add("bind.learn", r.rect, "learn from OSC");
        if r.clicked() {
            actions.push(Action::LearnOsc(param.to_string()));
            ui.close();
        }
        if node.binds.keys().any(|k| k.param.as_str() == spec.name) {
            ui.separator();
            for part in node.binds.keys().filter(|k| k.param.as_str() == spec.name) {
                let text = match part.component {
                    Some(c) => format!("unbind {c}"),
                    None => "unbind".to_string(),
                };
                let r = ui.button(text);
                auto.add(format!("bind.unbind.{part}"), r.rect, "unbind");
                if r.clicked() {
                    actions.push(Action::edit(vec![Op::Unbind {
                        param: param.clone(),
                        component: part.component,
                    }]));
                    ui.close();
                }
            }
        }
    });
}

/// A weak hint whose parts in backticks are set in the code font, as the text box shows them
/// (the panel's font would join `--` into a dash).
fn code_hint(ui: &mut Ui, text: &str) {
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextStyle::Body.resolve(ui.style());
    let code = egui::TextStyle::Monospace.resolve(ui.style());
    for (i, part) in text.split('`').enumerate() {
        let font = if i % 2 == 1 { code.clone() } else { plain.clone() };
        let format = egui::TextFormat { font_id: font, color: theme::TEXT_WEAK, ..Default::default() };
        job.append(part, 0.0, format);
    }
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).wrap());
}

/// The `@group` a line of a component's text sits in.
fn declaration_group(d: &Declaration) -> &str {
    match d {
        Declaration::Param(spec) => spec.group.as_str(),
        Declaration::Expose(line) => line.group.as_str(),
    }
}

/// How a component's row names a param that follows it: `step.preset` for one inside, a path
/// from the component for one further away.
fn follower_label(
    input: &Inputs<'_>,
    comp: &penumbra_core::NodePath,
    id: NodeId,
    part: &penumbra_core::ParamPart,
) -> Option<(NodeId, String)> {
    let path = input.net.path_of(id)?;
    let name = comp.write_ref(&path);
    let name = name.strip_prefix("./").unwrap_or(&name).to_string();
    Some((id, format!("{name}.{part}")))
}

/// A click on `r` goes to node `id`: the level it sits on, the node selected there.
fn reveal_on_click(ui: &Ui, r: &egui::Response, id: NodeId, actions: &mut Vec<Action>) {
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if r.clicked() {
        actions.push(Action::Reveal(id));
    }
}

/// The note at the right end of a component's row (`param.<path>.used`, `param.<path>.inside`):
/// who follows a param it holds, with a list to go to them, or which inner param a shown row
/// sets.
fn row_tag(
    ui: &mut Ui,
    input: &Inputs<'_>,
    key: &str,
    tag: &Tag,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    // One width for all, so the link buttons of a component's rows stand in one column.
    let size = egui::vec2(TAG_WIDTH, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        tag_cell(ui, input, key, tag, auto, actions);
    });
}

/// What [`row_tag`] puts into its cell.
fn tag_cell(
    ui: &mut Ui,
    input: &Inputs<'_>,
    key: &str,
    tag: &Tag,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    match tag {
        Tag::Used(list, Some(job), resets) if list.is_empty() => {
            let name = key.rsplit('.').next().unwrap_or(key);
            let (text, hover) = job_text(name, job, resets);
            let r = ui.add(egui::Label::new(RichText::new(&text).color(theme::TEXT_WEAK)).truncate());
            auto.add(format!("param.{key}.used"), r.rect, text);
            r.on_hover_text(hover);
        }
        Tag::Used(list, None, _) if list.is_empty() => {
            let r = ui.add(egui::Label::new(RichText::new("unused").color(theme::TEXT_IDLE)).truncate());
            auto.add(format!("param.{key}.used"), r.rect, "unused");
            r.on_hover_text(
                "No node inside follows this param, so it changes nothing yet. To use it, open the link menu of a param inside and pick it under \"component\".",
            );
        }
        Tag::Used(list, _, _) => {
            let nodes: Vec<&str> = list.iter().map(|(_, l)| l.split('.').next().unwrap_or(l)).collect();
            let text = match nodes.as_slice() {
                [one] => format!("used by {one}"),
                _ => format!("used by {}", list.len()),
            };
            let r = ui.add(
                egui::Label::new(RichText::new(text).color(theme::COMPONENT))
                    .truncate()
                    .sense(egui::Sense::click()),
            );
            auto.add(format!("param.{key}.used"), r.rect, "followers");
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let names: Vec<&str> = list.iter().map(|(_, l)| l.as_str()).collect();
            let r = r.on_hover_text(format!(
                "Followed by {}. Click to list them and go to one.",
                names.join(", ")
            ));
            egui::Popup::menu(&r).id(ui.make_persistent_id(("used", key))).show(|ui| {
                for (i, (id, label)) in list.iter().enumerate() {
                    let b = ui.button(label);
                    auto.add(format!("param.{key}.used.{i}"), b.rect, label.clone());
                    if b.clicked() {
                        actions.push(Action::Reveal(*id));
                        ui.close();
                    }
                }
            });
        }
        Tag::Inside(id, text) => {
            let r = ui.add(
                egui::Label::new(RichText::new(text).color(theme::TEXT_WEAK))
                    .truncate()
                    .sense(egui::Sense::click()),
            );
            auto.add(format!("param.{key}.inside"), r.rect, text.clone());
            let node = input.net.node(*id).map_or_else(String::new, |n| n.name.to_string());
            let r = r.on_hover_text(format!(
                "This row sets {text}, a param of {node} inside the component; the value is kept there. Click to go to {node}."
            ));
            reveal_on_click(ui, &r, *id, actions);
        }
    }
}

/// The tag text and its hover for a component's param that no inner param follows but that has
/// a job through the component's lines.
fn job_text(name: &str, job: &Job, resets: &[Reset]) -> (String, String) {
    match job {
        Job::Writes(names) => {
            let list: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
            // The cell is narrow: the count only, the hover names the params.
            let text = format!("writes {}", list.len());
            (text, format!("Choosing an entry writes its values into {}.", list.join(", ")))
        }
        Job::Condition => {
            let mut on: Vec<&str> = Vec::new();
            let mut off: Vec<&str> = Vec::new();
            for r in resets {
                match &r.when {
                    Some(w) if w.param.as_str() == name && w.unless => off.push(r.name.as_str()),
                    Some(w) if w.param.as_str() == name => on.push(r.name.as_str()),
                    _ => {}
                }
            }
            let mut lines = Vec::new();
            if !on.is_empty() {
                lines.push(format!(
                    "While {name} is on, a change of {} starts the component over.",
                    on.join(", ")
                ));
            }
            if !off.is_empty() {
                lines.push(format!(
                    "While {name} is off, a change of {} starts the component over.",
                    off.join(", ")
                ));
            }
            ("restart rule".to_string(), lines.join(" "))
        }
        Job::Restarts => {
            ("restarts".to_string(), "A change of this param starts the component over.".to_string())
        }
    }
}

/// Where a param that follows a component's param takes its value from (`param.<path>.from`):
/// `parent.preset` in the components' colour, a click away from the component.
#[allow(clippy::too_many_arguments)]
fn follower_source(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    key: &str,
    component: Option<u8>,
    source: NodeId,
    name: &Name,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let comp = input.net.node(source).map_or_else(|| "?".to_string(), |n| n.name.to_string());
    let (text, hover) = if node.parent == Some(source) {
        (
            format!("{}.{name}", penumbra_graph::follow::PARENT),
            format!(
                "Takes its value from `{name}` of {comp}, the component this node sits in (its parent). Click to go to {comp}."
            ),
        )
    } else {
        let path = input.net.path_of(source).map_or_else(|| "?".to_string(), |p| p.to_string());
        (
            format!("{path}.{name}"),
            format!("Takes its value from `{name}` of the component {path}. Click to go there."),
        )
    };
    let text = match component {
        Some(c) => format!("{c}: {text}"),
        None => text,
    };
    let r =
        ui.add(egui::Label::new(RichText::new(&text).color(theme::COMPONENT)).sense(egui::Sense::click()));
    auto.add(format!("param.{key}.from"), r.rect, text.clone());
    let r = r.on_hover_text(hover);
    reveal_on_click(ui, &r, source, actions);
}

/// The link menu's section for a param inside a component: the component's params it can
/// follow (`bind.parent.<name>`), and the two ways to put it on the component, each with a line
/// on what it does (`bind.show`, `bind.put`). Whether there was a section.
fn component_section(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    param: &ParamPath,
    spec: &ParamSpec,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) -> bool {
    let Some(comp) = node.parent else { return false };
    let Some(cnode) = input.net.node(comp) else { return false };
    let Some(cdesc) = input.types.desc(&cnode.kind) else { return false };
    let Some(declared) = cnode.declared(cdesc) else { return false };
    let Some(comp_path) = input.net.path_of(comp) else { return false };
    let cname = cnode.name.to_string();
    ui.set_max_width(MENU_TEXT_WIDTH);
    let hint = |ui: &mut Ui, text: String| code_hint(ui, &text);
    let r = ui.label(RichText::new(format!("component {cname}")).color(theme::COMPONENT).strong());
    auto.add("bind.parent", r.rect, format!("component {cname}"));
    let following = node
        .binds
        .iter()
        .find(|(k, b)| k.param.as_str() == spec.name && k.component.is_none() && b.node == comp)
        .and_then(|(_, b)| b.param.clone());
    let fitting: Vec<&ParamSpec> =
        declared.params().filter(|s| penumbra_graph::follow::alike(spec, s)).collect();
    for s in &fitting {
        let on = following.as_ref().is_some_and(|f| f.as_str() == s.name);
        let r = ui.add_enabled(input.can_edit, egui::Button::selectable(on, format!("follow {}", s.name)));
        auto.add(format!("bind.parent.{}", s.name), r.rect, format!("follow {}", s.name));
        let r = r.on_hover_text(format!("This param takes its value from `{}` on {cname}", s.name));
        if r.clicked()
            && !on
            && let Ok(name) = s.name.parse::<Name>()
        {
            actions.push(Action::edit(vec![Bind::follow(comp, name).op(
                param.clone(),
                None,
                comp_path.clone(),
            )]));
            ui.close();
        }
    }
    if fitting.is_empty() {
        hint(ui, format!("{cname} has no param of this kind to follow."));
    }
    ui.add_space(4.0);
    let value = node.params.get(spec.name.as_str()).cloned().unwrap_or_else(|| spec.default.clone());
    let show = input.net.show_param(input.types, param, None);
    let r = ui.add_enabled(input.can_edit && show.is_ok(), egui::Button::new("Show on component"));
    auto.add("bind.show", r.rect, "Show on component");
    if r.clicked() {
        actions.push(Action::PutParam { param: param.clone(), show: true });
        ui.close();
    }
    hint(
        ui,
        match &show {
            Ok(p) => format!("A row `{}` on {cname} sets this param. The value stays here.", p.name),
            Err(e) => format!("{e}."),
        },
    );
    let put = input.net.put_param(input.types, param, spec, &value, None);
    let r = ui.add_enabled(input.can_edit && put.is_ok(), egui::Button::new("Put on component"));
    auto.add("bind.put", r.rect, "Put on component");
    if r.clicked() {
        actions.push(Action::PutParam { param: param.clone(), show: false });
        ui.close();
    }
    hint(
        ui,
        match &put {
            Ok(p) if p.put == penumbra_graph::Put::Followed => {
                format!("{cname} has a param `{}` already. This param follows it.", p.name)
            }
            Ok(p) if p.put == penumbra_graph::Put::Replaced => {
                format!(
                    "The row `{}` on {cname} becomes a param {cname} holds. This param follows it.",
                    p.name
                )
            }
            Ok(p) => format!(
                "{cname} gets a param `{}` that holds the value. This param follows it, and other params inside can too.",
                p.name
            ),
            Err(e) => format!("{e}."),
        },
    );
    true
}

/// What the params that follow a component's params warn about, at the top of its panel: one
/// line per warning, cut to the panel's width and whole on hover, naming the node; a click goes
/// there (`param.<path>.follower.<i>`). At most [`MAX_FOLLOWER_LINES`], then a count.
fn follower_problems(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let Some(path) = input.net.path_of(node.id) else { return };
    let problems = penumbra_graph::follow::problems(input.net, input.statuses, node.id);
    for (i, (id, warning)) in problems.iter().enumerate().take(MAX_FOLLOWER_LINES) {
        let at = input.net.path_of(*id).map_or_else(
            || "?".to_string(),
            |p| {
                let r = path.write_ref(&p);
                r.strip_prefix("./").unwrap_or(&r).to_string()
            },
        );
        let text = format!("{at}: {warning}");
        let r = ui.add(
            egui::Label::new(RichText::new(&text).color(theme::WARNING))
                .truncate()
                .sense(egui::Sense::click()),
        );
        auto.add(format!("param.{path}.follower.{i}"), r.rect, text.clone());
        let r = r
            .on_hover_text(format!("{text}\n\nA param of {at} follows this component. Click to go to {at}."));
        reveal_on_click(ui, &r, *id, actions);
    }
    if problems.len() > MAX_FOLLOWER_LINES {
        let more = problems.len() - MAX_FOLLOWER_LINES;
        ui.colored_label(theme::WARNING, format!("and {more} more inside"));
    }
}

/// Most warnings of followers a component's panel lists one by one.
const MAX_FOLLOWER_LINES: usize = 4;

/// How wide the note at the right end of a component's row is; a longer one is cut short, its
/// hover text says it whole.
const TAG_WIDTH: f32 = 92.0;

/// How wide the text in the link menu's component section may run before it wraps.
const MENU_TEXT_WIDTH: f32 = 300.0;

/// Chan nodes to bind to, each with its channels when the view has its output (automation ids
/// `bind.<i>` for a node's first channel, `bind.<i>.<channel>` for a named one).
fn source_list(
    ui: &mut Ui,
    input: &Inputs<'_>,
    sources: &[(NodeId, String)],
    param: &ParamPath,
    component: Option<u8>,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    if sources.is_empty() {
        ui.label(RichText::new("no chan nodes in the network").color(theme::TEXT_WEAK));
    }
    let mut chosen: Option<(NodeId, Option<Name>)> = None;
    for (i, (id, path)) in sources.iter().enumerate() {
        let names: Vec<Name> = input
            .outputs
            .get(id)
            .and_then(|o| o.iter().find(|d| d.kind() == DataKind::Chan))
            .and_then(|d| d.get::<Chans>())
            .map(|c| c.names().cloned().collect())
            .unwrap_or_default();
        if names.len() <= 1 {
            let label = match names.first() {
                Some(n) if n.as_str() != "value" => format!("{path}:{n}"),
                _ => path.clone(),
            };
            let r = ui.button(label);
            auto.add(format!("bind.{i}"), r.rect, path.clone());
            if r.clicked() {
                chosen = Some((*id, None));
            }
        } else {
            let r = ui.menu_button(path, |ui| {
                for n in &names {
                    let r = ui.button(n.as_str());
                    auto.add(format!("bind.{i}.{n}"), r.rect, n.to_string());
                    if r.clicked() {
                        chosen = Some((*id, Some(n.clone())));
                    }
                }
            });
            auto.add(format!("bind.{i}"), r.response.rect, path.clone());
        }
    }
    if let Some((id, channel)) = chosen
        && let Some(from) = input.net.path_of(id)
    {
        actions.push(Action::edit(vec![Bind::chan(id, channel).op(param.clone(), component, from)]));
        ui.close();
    }
}

/// Most rows and columns of a table the bind menu lists.
const MENU_CELLS: usize = 24;

/// Table nodes to bind a text or a choice to, each with its rows and their cells when the view
/// has its output (automation ids `bind.table.<i>`, `bind.table.<i>.<row>` and
/// `bind.table.<i>.<row>.<col>`); a table the view has no data of binds its first cell.
fn table_list(
    ui: &mut Ui,
    input: &Inputs<'_>,
    tables: &[(NodeId, String)],
    param: &ParamPath,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    if tables.is_empty() {
        ui.label(RichText::new("no table nodes in the network").color(theme::TEXT_WEAK));
    }
    let cell_label = |i: usize, text: &str| {
        let text = crate::editor::format_cell(text);
        let short: String = text.chars().take(24).collect();
        if short.len() < text.len() { format!("{i}: {short}...") } else { format!("{i}: {short}") }
    };
    let mut chosen: Option<(NodeId, usize, usize)> = None;
    for (i, (id, path)) in tables.iter().enumerate() {
        let table = input
            .outputs
            .get(id)
            .and_then(|o| o.iter().find(|d| d.kind() == DataKind::Table))
            .and_then(|d| d.get::<Table>());
        let Some(table) = table.filter(|t| t.num_rows() > 0) else {
            let r = ui.button(format!("{path}, row 0, column 0"));
            auto.add(format!("bind.table.{i}"), r.rect, path.clone());
            if r.clicked() {
                chosen = Some((*id, 0, 0));
            }
            continue;
        };
        let r = ui.menu_button(path, |ui| {
            for (row, cells) in table.rows().iter().enumerate().take(MENU_CELLS) {
                let label = cell_label(row, cells.first().map_or("", String::as_str));
                if cells.len() <= 1 {
                    let r = ui.button(label);
                    auto.add(format!("bind.table.{i}.{row}"), r.rect, format!("row {row}"));
                    if r.clicked() {
                        chosen = Some((*id, row, 0));
                    }
                    continue;
                }
                let r = ui.menu_button(label, |ui| {
                    for (col, text) in cells.iter().enumerate().take(MENU_CELLS) {
                        let r = ui.button(cell_label(col, text));
                        auto.add(format!("bind.table.{i}.{row}.{col}"), r.rect, format!("column {col}"));
                        if r.clicked() {
                            chosen = Some((*id, row, col));
                        }
                    }
                });
                auto.add(format!("bind.table.{i}.{row}"), r.response.rect, format!("row {row}"));
            }
        });
        auto.add(format!("bind.table.{i}"), r.response.rect, path.clone());
    }
    if let Some((id, row, col)) = chosen
        && let Some(from) = input.net.path_of(id)
        && let (Ok(row), Ok(col)) = (u32::try_from(row), u32::try_from(col))
    {
        let cell = Cell { row: Index::At(row), col: Index::At(col) };
        let bind = Bind { node: id, channel: None, cell: Some(cell), format: None, param: None };
        actions.push(Action::edit(vec![bind.op(param.clone(), None, from)]));
        ui.close();
    }
}

/// The level a node sits on, from which its references are written.
fn level_of(net: &Network, id: NodeId) -> penumbra_core::NodePath {
    net.path_of(id).and_then(|p| p.parent()).unwrap_or_else(penumbra_core::NodePath::root)
}

/// Sort key of a reference in a menu: nodes on the same level first, then below, then up, then
/// absolute ones.
fn ref_order(label: &str) -> (u8, String) {
    let group = if label.starts_with('/') {
        3
    } else if label.starts_with("..") {
        2
    } else if label.contains('/') {
        1
    } else {
        0
    };
    (group, label.to_lowercase())
}

fn sort_refs(refs: &mut [String]) {
    refs.sort_by_key(|r| ref_order(r));
}

pub(crate) fn vector(c: &[f64]) -> Option<Value> {
    Some(match *c {
        [x, y] => Value::Vec2([x, y]),
        [x, y, z] => Value::Vec3([x, y, z]),
        [x, y, z, w] => Value::Vec4([x, y, z, w]),
        _ => return None,
    })
}

/// The rename of the node at `path` to `text`: the same ops as `node.rename`, so expose lines and
/// node references follow; a message when the name is not allowed.
fn rename_action(input: &Inputs<'_>, path: &penumbra_core::NodePath, text: &str) -> Action {
    let renamed = text.parse().map_err(|e: penumbra_core::Error| e.to_string()).and_then(|name| {
        penumbra_graph::rename(input.net, input.types, path, &name).map_err(|e| e.to_string())
    });
    match renamed {
        Ok(ops) => Action::edit(ops),
        Err(e) => Action::Message(e),
    }
}

/// Files under `dir` (two levels deep, at most [`MAX_FILES`]) with one of `extensions`, as
/// relative paths with forward slashes. At most [`MAX_VISITED`] entries are looked at: a project
/// folder holding a large library offers what was found by then.
fn list_files(dir: &Path, extensions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut visited = 0usize;
    let mut stack = vec![(dir.to_path_buf(), 0)];
    'dirs: while let Some((d, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            visited += 1;
            if out.len() >= MAX_FILES || visited > MAX_VISITED {
                break 'dirs;
            }
            // The entry's type comes with the listing, without asking the file system again. A
            // link to a folder is not followed.
            let Ok(kind) = e.file_type() else { continue };
            let p = e.path();
            if kind.is_dir() {
                if depth < 2 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let ext = p.extension().and_then(|x| x.to_str()).map(str::to_lowercase).unwrap_or_default();
            if (!extensions.is_empty() && !extensions.contains(&ext)) || ext == "tmp" {
                continue;
            }
            if let Ok(rel) = p.strip_prefix(dir) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// The most files a file param's menu offers.
const MAX_FILES: usize = 500;
/// The most directory entries the file menu looks at.
const MAX_VISITED: usize = 20_000;

/// Params of a node as a map, for `ui.state`.
pub fn values(net: &Network, types: &NodeTypes, id: NodeId) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Some(node) = net.node(id) else { return out };
    if let Some(desc) = types.desc(&node.kind) {
        for spec in &desc.params {
            out.insert(
                spec.name.clone(),
                node.params.get(spec.name.as_str()).unwrap_or(&spec.default).clone(),
            );
        }
    }
    for (name, value) in &node.params {
        out.entry(name.to_string()).or_insert_with(|| value.clone());
    }
    out
}

/// A `tex.shapes`'s trace row: the node whose picture is traced (typed, or picked from the
/// menu) and the button that writes its outlines into `shapes` with the tag `trace`, replacing
/// the lines traced before (`shapes.trace` with its defaults; one undo step).
fn trace_row(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    from: &mut String,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.add_enabled_ui(input.can_edit, |ui| {
            let tip = "Traces the outlines of this node's picture into `poly` lines tagged `trace`; \
                       lines traced before are replaced. Threshold 0.5 on alpha (a cut-out), else on \
                       brightness; specks under 64 pixels dropped, holes filled. shapes.trace has the \
                       other settings";
            let r = ui.add_enabled(!from.trim().is_empty(), egui::Button::new("trace")).on_hover_text(tip);
            auto.add("param.trace", r.rect, "trace");
            if r.clicked() {
                actions.push(Action::Trace { node: input.node, from: from.trim().to_string() });
            }
            let mut picked = None;
            node_menu(ui, input, node, "trace", auto, &mut picked);
            if let Some(Value::Text(p)) = picked {
                *from = p;
            }
            let r = ui.add(
                egui::TextEdit::singleline(from).hint_text("mask node").desired_width(ui.available_width()),
            );
            auto.add("param.trace_from", r.rect, "trace from");
        });
    });
}

/// A `tex.scan`'s scan button (cancel while a scan runs) and how its scan stands: the step and
/// a progress bar while running, then how the last run ended, its error or its warnings.
fn scan_row(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let state = input.scans.state(input.node).unwrap_or_default();
    let busy = input.scans.running();
    ui.horizontal(|ui| {
        if state.running {
            let r = ui.button("cancel").on_hover_text("Stop the scan before its next picture (scan.cancel)");
            auto.add("param.scan_cancel", r.rect, "cancel scan");
            if r.clicked() {
                actions.push(Action::CancelScan);
            }
            let bar = egui::ProgressBar::new(state.progress.unwrap_or(0.0))
                .text(RichText::new(&state.step).small())
                .desired_width(ui.available_width());
            let r = ui.add(bar);
            auto.add("param.scan_progress", r.rect, "scan progress");
            return;
        }
        let tip = "Scans every tex.scan that names the same camera as this one, one projector after \
                   another (about 20 s each; the projector being scanned shows the patterns, the others \
                   black). Then lines the projectors up (when each tex.scan names its mapper) and \
                   blends them (scan.run). Keep the room dark and nothing moving";
        let tip = if busy { "Another scan is running" } else { tip };
        let r = ui
            .add_enabled(input.can_edit && !busy, egui::Button::new("scan"))
            .on_hover_text(tip)
            .on_disabled_hover_text(tip);
        auto.add("param.scan", r.rect, "scan");
        if r.clicked() {
            actions.push(Action::Scan(input.node));
        }
        let (text, colour) = match &state.error {
            Some(e) => (e.clone(), theme::ERROR),
            None if state.step.is_empty() => {
                // Before any run in this session: what the node holds from the files.
                let desc = input.types.desc(&node.kind);
                let text = |name: &str| {
                    desc.and_then(|d| node.param(d, name)).and_then(Value::as_str).unwrap_or("").to_string()
                };
                let dir = input.project_dir.unwrap_or(Path::new("."));
                let folder = penumbra_ops::tex::scan::scan_folder(dir, &text("folder"), &text("projector"));
                let shown =
                    folder.strip_prefix(dir).unwrap_or(&folder).display().to_string().replace('\\', "/");
                if text("projector").trim().is_empty() {
                    ("name the projector to scan".to_string(), theme::WARNING)
                } else if penumbra_ops::tex::scan::has_scan(&folder) {
                    (format!("holds the scan in {shown}"), theme::TEXT_WEAK)
                } else {
                    (format!("no scan in {shown} yet"), theme::WARNING)
                }
            }
            None => (state.step.clone(), theme::TEXT_WEAK),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour).small()).wrap());
    });
    for w in &state.warnings {
        ui.add(egui::Label::new(RichText::new(w).color(theme::WARNING).small()).wrap());
    }
}

/// The record or stop button of a recording node (`out.video`, `out.audio_file`). It switches
/// the `record` param (an edit, one undo step), so button and param always agree; while a
/// channel drives `record` the button is off. `tips` name the commands for on and off.
fn record_button(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
    tips: [&str; 2],
) {
    let bound = node.binds.keys().any(|k| k.param.as_str() == "record");
    let stored = node.params.get("record").and_then(Value::as_bool).unwrap_or(false);
    let live = input.status.and_then(|s| s.bound.get("record")).and_then(Value::as_bool);
    let on = if bound { live.unwrap_or(stored) } else { stored };
    let [start, stop] = tips;
    let (label, tip, id) =
        if on { ("stop", stop, "param.record_stop") } else { ("record", start, "param.record_start") };
    let tip = if bound { "record is bound to a channel; unbind record to switch it here" } else { tip };
    let r = ui
        .add_enabled(input.can_edit && !bound, egui::Button::new(label))
        .on_hover_text(tip)
        .on_disabled_hover_text(tip);
    auto.add(id, r.rect, label);
    if r.clicked()
        && let Some(path) = input.net.path_of(input.node)
        && let Ok(name) = "record".parse::<Name>()
        && let Ok(param) = ParamPath::new(path, name)
    {
        actions.push(Action::Edit {
            ops: vec![Op::Set { param, value: Value::Bool(!on) }],
            label: if on { "stop recording" } else { "start recording" }.into(),
            group: None,
        });
    }
}

/// An `out.audio_file`'s record or stop button and how its recording stands.
fn sound_record_row(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let status = input.record.sound_status(input.node);
    ui.horizontal(|ui| {
        record_button(
            ui,
            input,
            node,
            auto,
            actions,
            [
                "Turn record on: start recording to a new WAV file (audio_file_out.start)",
                "Turn record off: stop recording and finish the file (audio_file_out.stop)",
            ],
        );
        let Some(s) = &status else {
            ui.label(RichText::new("not recording").color(theme::TEXT_WEAK).small());
            return;
        };
        let name = recorded_name(&s.file, &s.parts);
        let format = if s.rate > 0 {
            let ch = match s.channels {
                1 => "mono".to_string(),
                2 => "stereo".to_string(),
                n => format!("{n} channels"),
            };
            format!("{} kHz {ch}", f64::from(s.rate) / 1000.0)
        } else {
            String::new()
        };
        let (text, colour) = if s.recording && !s.opened {
            ("waiting for sound: the file starts with it".to_string(), theme::TEXT_WEAK)
        } else if s.recording {
            let text = format!("{name}  {:.1} s  {format}  {} dropped", s.seconds, s.dropped);
            (text, if s.dropped > 0 || s.refused > 0 { theme::WARNING } else { theme::ERROR })
        } else if s.finishing {
            (format!("{name}: finishing the file ..."), theme::TEXT_WEAK)
        } else if let Some(e) = &s.error {
            (e.clone(), theme::ERROR)
        } else if !s.opened {
            ("no sound came: no file written".to_string(), theme::TEXT_WEAK)
        } else {
            (format!("saved {name}: {:.1} s, {format}, {} dropped", s.seconds, s.dropped), theme::TEXT_WEAK)
        };
        ui.label(RichText::new(text).color(colour).small()).on_hover_text(&s.file);
    });
}

/// The name of a recording's file; with files before it, which one of them it is.
fn recorded_name(file: &str, parts: &[String]) -> String {
    let name =
        Path::new(file).file_name().map_or_else(|| file.to_string(), |n| n.to_string_lossy().into_owned());
    if parts.is_empty() { name } else { format!("{name} (file {})", parts.len() + 1) }
}

/// An `out.video`'s record or stop button and how its recording stands.
fn record_row(
    ui: &mut Ui,
    input: &Inputs<'_>,
    node: &NodeDef,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    let status = input.record.status(input.node);
    ui.horizontal(|ui| {
        record_button(
            ui,
            input,
            node,
            auto,
            actions,
            [
                "Turn record on: start recording to a new file (video_out.start)",
                "Turn record off: stop recording and finish the file (video_out.stop)",
            ],
        );
        let Some(s) = &status else {
            ui.label(RichText::new("not recording").color(theme::TEXT_WEAK).small());
            return;
        };
        let name = recorded_name(&s.file, &s.parts);
        let (text, colour) = if s.recording {
            let text = format!(
                "{name}  {:.1} s  {} frames  {} dropped  {}encoder {:.0} fps",
                s.seconds,
                s.frames,
                s.dropped,
                match s.encoder.as_str() {
                    "gpu" => "GPU ",
                    "cpu" => "CPU ",
                    _ => "",
                },
                s.encoder_fps
            );
            (text, if s.dropped > 0 { theme::WARNING } else { theme::ERROR })
        } else if s.finishing {
            (format!("{name}: finishing the file ..."), theme::TEXT_WEAK)
        } else if let Some(e) = &s.error {
            (e.clone(), theme::ERROR)
        } else {
            let text =
                format!("saved {name}: {:.1} s, {} frames, {} dropped", s.seconds, s.frames, s.dropped);
            (text, theme::TEXT_WEAK)
        };
        let hover = match &s.encoder_note {
            Some(why) => format!("{}\nH.264 on the CPU: {why}", s.file),
            None => s.file.clone(),
        };
        ui.label(RichText::new(text).color(colour).small()).on_hover_text(hover);
    });
}

/// How an `out.audio`'s device plays: device, rate, latency, gaps, what the limiter takes off;
/// and the mute of every output (`audio.mute`), which is not an edit.
/// An `audio.file`'s play button (a cue, allowed while Claude edits) and what it plays.
fn sound_file_row(
    ui: &mut Ui,
    input: &Inputs<'_>,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        let r = ui.button("play").on_hover_text(
            "Starts the file over from `start`, as a one-shot sample with loop off. Heard through an out.audio while the show plays (audio.play)",
        );
        auto.add("param.play", r.rect, "play");
        if r.clicked() {
            actions.push(Action::PlayInstrument(input.node));
        }
        let weak = theme::TEXT_WEAK;
        let Some(s) = input.sound_files.get(input.node) else {
            ui.label(RichText::new("not playing").color(weak).small());
            return;
        };
        let (text, colour) = match (&s.decoder.error, &s.decoder.info) {
            (Some(e), _) => (e.clone(), theme::WARNING),
            (None, None) if s.file.is_empty() => ("no file".to_string(), weak),
            (None, None) => ("opening ...".to_string(), weak),
            (None, Some(i)) => {
                let ch = match i.channels {
                    1 => "mono".to_string(),
                    2 => "stereo".to_string(),
                    n => format!("{n} channels"),
                };
                let length = i.seconds().map_or_else(|| "?".to_string(), clock);
                let how = if i.in_memory { "in memory" } else { "streamed" };
                let mut text = format!("{}  {} kHz {ch}  {}  {how}", i.codec, f64::from(i.rate) / 1000.0, length);
                let colour = if s.gaps > 0 {
                    text.push_str(&format!("  {} gaps", s.gaps));
                    theme::WARNING
                } else {
                    weak
                };
                (text, colour)
            }
        };
        ui.label(RichText::new(text).color(colour).small());
    });
}

/// How the beat analysis of a `chan.beat_grid`'s file stands: a progress bar and cancel while it
/// runs (the beats, then the levels if they take longer), then the beats found; analyze again
/// after a cancel or a failure (`beats.analyze`).
fn beat_grid_row(ui: &mut Ui, input: &Inputs<'_>, node: &NodeDef, auto: &mut automation::Registry) {
    let source = node.inputs.first().copied().flatten();
    let Some(file) =
        source.and_then(|p| input.sound_files.get(p.node)).map(|s| s.file).filter(|f| !f.is_empty())
    else {
        return;
    };
    let file = Path::new(&file);
    let Some(analysis) = input.beat_files.get(file) else { return };
    let s = analysis.state();
    let weak = theme::TEXT_WEAK;
    ui.horizontal(|ui| {
        if s.busy() {
            let r = ui.button("cancel").on_hover_text(
                "Stops finding the beats. The beats found so far stay; analyze starts over (beats.cancel)",
            );
            auto.add("param.beats_cancel", r.rect, "cancel beat analysis");
            if r.clicked() {
                input.beat_files.cancel(file);
            }
            let ready = match s.grid.as_ref().map(|g| g.final_until) {
                Some(t) if t.is_finite() => format!(", ready to {}", clock(t)),
                _ => String::new(),
            };
            let (what, progress) = if s.running {
                ("finding beats", s.progress)
            } else if s.envelopes_running {
                ("measuring levels", s.envelope_progress)
            } else {
                ("finding sections", 1.0)
            };
            // `as`: a fraction for the bar.
            let bar = egui::ProgressBar::new(progress as f32)
                .text(RichText::new(format!("{what} {:.0} %{ready}", progress * 100.0)).small())
                .desired_width(ui.available_width());
            let r = ui.add(bar);
            auto.add("param.beats_progress", r.rect, "beat analysis progress");
            return;
        }
        let complete = s.grid.as_ref().is_some_and(|g| g.complete());
        if !complete {
            let r = ui.button("analyze").on_hover_text("Finds the beats of the file again (beats.analyze)");
            auto.add("param.beats_analyze", r.rect, "analyze beats");
            if r.clicked() {
                input.beat_files.restart(file);
            }
        }
        let (text, colour) = match (&s.error, &s.grid) {
            (Some(e), _) => (format!("no beats: {e}"), theme::WARNING),
            (None, Some(g)) if complete => {
                let n = g.grid.beats().len();
                let found = format!("{n} beats, {} bars, found in {:.1} s", g.bars.len(), s.seconds);
                match (&s.envelope_error, &s.sections_error, &s.sections) {
                    (Some(e), _, _) => (format!("{found}; no levels: {e}"), theme::WARNING),
                    (None, Some(e), _) => (format!("{found}; no sections: {e}"), theme::WARNING),
                    (None, None, Some(x)) => {
                        let x = &x.sections;
                        (format!("{found}; {} sections in {} tracks", x.len(), x.tracks()), weak)
                    }
                    (None, None, None) => (found, weak),
                }
            }
            (None, Some(g)) => (format!("cancelled after {} beats", g.beats.beats.len()), theme::WARNING),
            (None, None) => ("cancelled".to_string(), theme::WARNING),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour).small()).wrap());
    });
}

/// Seconds as m:ss.s.
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0);
    let m = (s / 60.0).floor();
    format!("{m:.0}:{:04.1}", s - m * 60.0)
}

fn audio_out_row(ui: &mut Ui, input: &Inputs<'_>, auto: &mut automation::Registry) {
    let out = input.audio_out;
    let lane = out.lane_status(input.node);
    let bus = lane.as_ref().and_then(|(k, _)| out.bus_status(k));
    ui.horizontal(|ui| {
        let muted = out.muted();
        let (label, tip) = if muted {
            ("unmute all", "Every audio output is muted; this unmutes them (audio.mute false)")
        } else {
            ("mute all", "Mutes every audio output at once, a panic button (audio.mute)")
        };
        let r = ui.button(label).on_hover_text(tip);
        auto.add("param.audio_mute", r.rect, label);
        if r.clicked() {
            out.set_muted(!muted);
        }
        let weak = theme::TEXT_WEAK;
        let Some(bus) = bus else {
            ui.label(RichText::new("not playing").color(weak).small());
            return;
        };
        let mut text = String::new();
        let mut colour = weak;
        match &bus.player {
            Some(p) if p.open => {
                text.push_str(&format!(
                    "{}  {} Hz  {:.0} ms ({:.0} queued + {:.0} device)",
                    p.device.as_deref().unwrap_or("?"),
                    p.rate,
                    p.latency_ms,
                    p.engine.fill_ms,
                    p.device_ms
                ));
                if p.engine.underruns > 0 || p.glitches > 0 {
                    text.push_str(&format!("  {} gaps  {} glitches", p.engine.underruns, p.glitches));
                    colour = theme::WARNING;
                }
            }
            Some(p) => {
                // The node's warning has the whole error.
                text.push_str(if p.error.is_some() {
                    "the device does not open"
                } else {
                    "opening the device ..."
                });
                colour = theme::WARNING;
            }
            None => text.push_str("no device (offline)"),
        }
        if bus.paused {
            text.push_str("  paused");
        }
        if let Some((_, l)) = &lane {
            text.push_str(&format!("  limiter -{:.1} dB", l.reduction_held_db));
            if l.reduction_held_db >= 1.0 {
                colour = theme::WARNING;
            }
        }
        // Truncated: a long line would widen the panel and push the rows' right ends out of view.
        ui.add(egui::Label::new(RichText::new(text).color(colour).small()).truncate()).on_hover_text(
            "The device, its rate, the delay from a frame to the speaker, and the most the limiter took off \
             in the last two seconds (audio.status)",
        );
    });
}

/// The NDI sources on the network for a `tex.ndi_in`'s `source` (`param.<path>.menu`, entries
/// `source.first` and `source.<i>`). The list is read every frame while the menu is open, so it
/// fills in as sources answer. Ends with the link to NDI's site its licence asks for.
fn ndi_menu(ui: &mut Ui, key: &str, auto: &mut automation::Registry, new: &mut Option<Value>) {
    let r = ui.menu_button("\u{2026}", |ui| {
        let r = ui.button("the first source").on_hover_text("Leaves `source` empty");
        auto.add("source.first", r.rect, "first source");
        if r.clicked() {
            *new = Some(Value::Text(String::new()));
            ui.close();
        }
        match penumbra_ndi::sources() {
            Err(e) => {
                ui.colored_label(theme::WARNING, e);
            }
            Ok(list) => {
                if list.is_empty() {
                    let text = if penumbra_ndi::settling() {
                        "looking for sources..."
                    } else {
                        "no NDI sources on the network"
                    };
                    ui.label(RichText::new(text).color(theme::TEXT_WEAK));
                }
                for (i, s) in list.iter().enumerate() {
                    let r = ui.button(&s.name).on_hover_text(&s.url);
                    auto.add(format!("source.{i}"), r.rect, s.name.clone());
                    if r.clicked() {
                        *new = Some(Value::Text(s.name.clone()));
                        ui.close();
                    }
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        ui.separator();
        ndi_link(ui, key, auto);
    });
    auto.add(format!("param.{key}.menu"), r.response.rect, "NDI sources");
}

/// The link to NDI's site, which its licence asks for wherever NDI is chosen
/// (`param.<path>.ndi`).
fn ndi_link(ui: &mut Ui, key: &str, auto: &mut automation::Registry) {
    let r = ui
        .hyperlink_to(RichText::new("NDI\u{ae}").color(theme::TEXT_WEAK), penumbra_ndi::SITE)
        .on_hover_text("NDI\u{ae} is a registered trademark of Vizrt NDI AB. ndi.video");
    auto.add(format!("param.{key}.ndi"), r.rect, "ndi.video");
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::NodePath;

    #[test]
    fn the_file_menu_lists_matching_files_two_folders_deep() {
        let dir = penumbra_core::scratch::ScratchDir::new("ui-list-files").unwrap();
        let root = dir.path();
        for f in ["a.png", "b.txt", "sub/c.PNG", "sub/x/d.png", "sub/x/y/e.png", "f.png.tmp"] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"").unwrap();
        }
        assert_eq!(list_files(root, &["png".to_string()]), ["a.png", "sub/c.PNG", "sub/x/d.png"]);
        assert_eq!(list_files(root, &[]).len(), 4, "every file but the temporary one");
    }

    #[test]
    fn a_text_field_commits_only_what_was_typed() {
        // Focus taken and left without typing, while the value changed elsewhere: nothing to
        // write back.
        let mut t = Typed::new("a");
        assert_eq!(t.follow(true, false, "a"), None);
        assert_eq!(t.follow(false, true, "b"), None, "the value changed while focused, nothing typed");
        assert_eq!(t.follow(false, false, "b"), None);
        assert_eq!(t, Typed::new("b"), "follows the value without the focus");
        // Focused and untouched: still follows.
        assert_eq!(t.follow(true, false, "c"), None);
        assert_eq!(t, Typed::new("c"));
        // Typed: kept while focused, committed when the focus leaves.
        t.text = "typed".into();
        assert_eq!(t.follow(true, false, "d"), None);
        assert_eq!(t.text, "typed", "what is typed stays while focused");
        assert_eq!(t.follow(false, true, "d"), Some("typed".into()));
        assert_eq!(t.follow(false, false, "typed"), None);
        assert_eq!(t, Typed::new("typed"));
        // Typed back to the value it started from: nothing to commit.
        t.text = "x".into();
        t.text = "typed".into();
        assert_eq!(t.follow(false, true, "typed"), None);
    }

    fn set(p: &str, v: impl Into<Value>) -> Op {
        Op::Set { param: ParamPath::parse(p).unwrap(), value: v.into() }
    }

    #[test]
    fn constant_rows_move_up_when_one_goes() {
        let types = penumbra_ops::builtin_types().unwrap();
        let create = |p: &str, kind: &str| Op::Create {
            path: NodePath::parse(p).unwrap(),
            kind: kind.into(),
            params: Default::default(),
        };
        let net = Network::new()
            .apply(
                &types,
                &[
                    create("/lfo", "chan.lfo"),
                    create("/c", "chan.constant"),
                    set("/c.rows", 3_i64),
                    set("/c.name0", "a"),
                    set("/c.value0", 0.1),
                    set("/c.value1", 0.2),
                    set("/c.name2", "z"),
                    set("/c.value2", 0.3),
                    Op::Bind {
                        param: ParamPath::parse("/c.value2").unwrap(),
                        component: None,
                        from: "/lfo".parse().unwrap(),
                        channel: None,
                        cell: None,
                        format: None,
                        from_param: None,
                    },
                ],
            )
            .unwrap()
            .network;
        let path: NodePath = "/c".parse().unwrap();
        let id = net.resolve(&path).unwrap();
        let ops = constant_remove_ops(&net, &path, net.node(id).unwrap(), 0, 3);
        let net = net.apply(&types, &ops).unwrap().network;
        let c = net.node(id).unwrap();
        let get = |n: &str| c.params.get(n).cloned();
        // Row 1 (default name `chan1`) is now row 0 and keeps its channel name.
        assert_eq!(get("name0"), Some(Value::Text("chan1".into())));
        assert_eq!(get("value0"), Some(Value::Float(0.2)));
        assert_eq!(get("name1"), Some(Value::Text("z".into())));
        assert_eq!(get("value1"), Some(Value::Float(0.3)));
        assert_eq!((get("name2"), get("value2")), (None, None));
        assert_eq!(get("rows"), Some(Value::Int(2)));
        let bound: Vec<String> = c.binds.keys().map(ToString::to_string).collect();
        assert_eq!(bound, ["value1"]);
        // Adding a row picks a name no row has.
        let ops = constant_add_ops(&path, c, 2);
        let net = net.apply(&types, &ops).unwrap().network;
        let c = net.node(id).unwrap();
        assert_eq!(c.params.get("rows"), Some(&Value::Int(3)));
        assert_eq!(c.params.get("name2"), None, "chan2 is free");
    }
}
