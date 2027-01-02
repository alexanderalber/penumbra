//! The viewer: the output of the selected node, or of a pinned one, at full rate. Textures fit
//! the panel; channels show their values and a short history (or all samples when a channel
//! carries many) on labelled axes, on one scale or a lane each ([`crate::plot`]); tables show
//! their first rows; geometry and materials their pictures, lights a line each. An audio
//! analysis shows its meters ([`crate::meters`]) and a beat grid the overview of its sound file
//! ([`crate::overview`]) unless the plot is chosen; sound shows as a waveform with peak meters
//! ([`crate::scope`]).

use std::collections::{BTreeMap, VecDeque};

use egui::emath::GuiRounding as _;
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use penumbra_core::{Chans, FrameTime, Name, NodeId, SampleAxis, Table};
use penumbra_graph::{Data, DataKind, Network};
use penumbra_ops::freeview::Request;
use penumbra_ops::view::{Lens, Viewpoint};

use crate::automation;
use crate::editor::format_value;
use crate::frame::{self, Act, Parts};
use crate::icons::Icon;
use crate::layout::{AudioView, ChanScale};
use crate::mapping::{MapEditor, MapInputs};
use crate::meters::{AudioMeters, AudioNode};
use crate::navigate::{Mode, Move, Navigation, Scene};
use crate::overview::{BeatSources, GridNode, OverviewView};
use crate::plot::{self, Scale, Series, XAxis};
use crate::regions::{RegionEditor, RegionInputs};
use crate::shapes::{ShapeEditor, ShapeInputs};
use crate::surfaces::{SurfaceEditor, SurfaceInputs};
use crate::textures::Textures;
use crate::{Action, theme};

/// Channel samples kept for the curve (four seconds at 60 fps).
const HISTORY: usize = 240;
/// Channels drawn as curves and listed; more are counted.
const MAX_CURVES: usize = 16;
/// The widest name the output dropdown shows in full, in points.
const OUTPUT_TEXT: f32 = 110.0;
/// Table rows drawn.
const MAX_ROWS: usize = 200;

/// The margin between the picture area and the picture fitted into it.
pub const INSET: f32 = 4.0;
/// The groups of a render's strip: its three modes, and taking the view.
const MODE_STRIP: &[usize] = &[3, 1];

#[derive(Default)]
pub struct Viewer {
    pub pinned: Option<NodeId>,
    pub output: u32,
    /// Per channel: (show frame, value), oldest first.
    history: BTreeMap<Name, VecDeque<(i64, f64)>>,
    history_of: Option<(NodeId, u32)>,
    last_frame: Option<i64>,
    pub map: MapEditor,
    pub shapes: ShapeEditor,
    pub surfaces: SurfaceEditor,
    pub regions: RegionEditor,
    /// The node shown in the viewer's window of its own, if one is open (the main viewer's).
    pub window: Option<NodeId>,
    /// The free view's cameras and the modes chosen for 3D nodes.
    pub nav: Navigation,
    /// How several channels are scaled; kept in the layout, set by the app before drawing.
    pub chan_scale: ChanScale,
    /// What `ChanScale::Auto` decided last, for its hysteresis.
    auto_lanes: bool,
    /// Room kept free left and right of the title row and an editor's controls, for a viewer that
    /// fills a window of its own to the edge.
    pub margin: f32,
    /// The picture area drawn last, without the parts of the frame around it.
    pub picture: Option<Rect>,
    /// What an audio analysis shows; kept in the layout, set by the app before drawing.
    pub audio_view: AudioView,
    /// The audio analysis shown, as the header found it (it has the network; the picture
    /// below does not).
    audio: Option<AudioNode>,
    meters: AudioMeters,
    /// Where a beat grid's overview reads its file's analysis; set by the app before drawing.
    pub beat_sources: Option<BeatSources>,
    /// The beat grid shown, as the header found it.
    grid: Option<GridNode>,
    overview: OverviewView,
    /// The picture and the parts of the frame around it.
    framed: Option<Rect>,
    /// The recent blocks of a sound shown.
    scope: crate::scope::Scope,
}

/// What the viewer needs to look around in a 3D node.
pub struct NavInputs<'a> {
    pub scene: &'a Scene,
    /// The free view as the engine drew it for this viewer, if it asked.
    pub free: Option<&'a Result<penumbra_ops::freeview::Picture, String>>,
    pub net: &'a Network,
    pub types: &'a penumbra_graph::NodeTypes,
    pub can_edit: bool,
    pub new_group: &'a dyn Fn() -> penumbra_core::GroupId,
}

impl Viewer {
    /// The node shown: the pinned one, else the given selection.
    pub fn target(&self, net: &Network, selected: Option<NodeId>) -> Option<NodeId> {
        let id = self.pinned.filter(|id| net.node(*id).is_some()).or(selected)?;
        // A sink (`out` family) has nothing to show itself; show what it sends out.
        match net.node(id) {
            // A note has no picture: the viewer stays empty rather than saying "no output yet".
            Some(n) if penumbra_ops::note::is_note(n) => None,
            Some(n) if n.kind.starts_with("out.") => {
                n.inputs.first().copied().flatten().map(|p| p.node).or(Some(id))
            }
            // A component shows its first picture output, since a picture says most about it:
            // a simulation with a `grains` channel beside its `out` picture shows the picture.
            // Without one it shows its first output (the output nodes are `tex.out`, `chan.out`, ...).
            Some(n) if n.kind == penumbra_ops::comp::COMP_KIND => net
                .children(Some(id))
                .filter(|c| c.kind.ends_with(".out"))
                .min_by(|a, b| {
                    let shows = |kind: &str| match kind {
                        "tex.out" => 0,
                        "geo.out" => 1,
                        "mat.out" => 2,
                        _ => 3,
                    };
                    shows(a.kind.as_str())
                        .cmp(&shows(b.kind.as_str()))
                        .then_with(|| penumbra_graph::natural_cmp(a.name.as_str(), b.name.as_str()))
                })
                .map(|c| c.id)
                .or(Some(id)),
            _ => Some(id),
        }
    }

    /// The title row: what is shown, its output (a dropdown when it has several, by the outputs'
    /// `names`) and size; at the right the icons that change how it is shown, pin and window (not
    /// in the viewer's window, `in_window`). Always one row: what does not fit is cut short.
    #[allow(clippy::too_many_arguments)]
    pub fn header(
        &mut self,
        ui: &mut Ui,
        net: &Network,
        target: Option<NodeId>,
        outputs: Option<&Vec<Data>>,
        names: &[String],
        in_window: bool,
        scene: Option<&Scene>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        self.audio = target.and_then(|id| AudioNode::of(net, id));
        self.grid = target.and_then(|id| GridNode::of(net, id));
        let data = outputs.and_then(|o| o.get(self.output as usize));
        let acts = self.title_acts(data, target, in_window);

        // No wider than what is visible: the panel's content may reach past the column.
        ui.add_space(self.margin);
        let all = ui.available_rect_before_wrap();
        let right = (all.max.x.min(ui.clip_rect().max.x) - self.margin).max(all.min.x);
        let row = Rect::from_min_size(all.min, vec2(right - all.min.x, frame::TITLE_BUTTON.y));
        ui.allocate_rect(row, Sense::hover());
        let icons =
            (acts.len() as f32 * (frame::TITLE_BUTTON.x + frame::BUTTON_GAP) - frame::BUTTON_GAP).max(0.0);
        let split = (row.max.x - icons).max(row.min.x);
        let part = |ui: &mut Ui, salt: &str, rect: Rect| {
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout));
            ui.shrink_clip_rect(rect.expand(1.0));
            ui
        };
        let mut right = part(ui, "title_icons", row.with_min_x(split));
        right.spacing_mut().item_spacing.x = frame::BUTTON_GAP;
        for act in &acts {
            if !frame::icon_button(&mut right, frame::TITLE_BUTTON, act, auto) {
                continue;
            }
            match act.what {
                Title::AudioView => self.audio_view = self.audio_view.next(),
                Title::Scale => self.chan_scale = self.chan_scale.next(),
                Title::Pin => {
                    actions.push(Action::Pin(if self.pinned.is_some() { None } else { target }));
                }
                Title::Window => self.window = target,
            }
        }

        let mut left = part(ui, "title", row.with_max_x((split - 6.0).max(row.min.x)));
        let ui = &mut left;
        // A node with a run of outputs names only those it shows (and the one picked).
        let all = outputs.map_or(0, Vec::len);
        let count = if names.is_empty() { all } else { names.len().max(self.output as usize + 1).min(all) };
        let choose = count > 1 && !scene.is_some_and(|sc| self.nav.mode(sc) == Mode::Free);
        let names: Vec<String> =
            (0..count).map(|o| names.get(o).cloned().unwrap_or_else(|| format!("out {o}"))).collect();
        let font = egui::TextStyle::Button.resolve(ui.style());
        let width_of = |ui: &Ui, text: &str| {
            ui.painter().layout_no_wrap(text.to_string(), font.clone(), theme::TEXT).size().x
        };
        // As wide as the longest name, so the size beside it stays put from output to output.
        let pick = if choose {
            let text = names.iter().map(|n| width_of(ui, n)).fold(0.0, f32::max).min(OUTPUT_TEXT);
            let space = ui.spacing();
            text + space.icon_width + 2.0 * space.button_padding.x + space.icon_spacing + 2.0
        } else {
            0.0
        };
        let title =
            target.and_then(|id| net.path_of(id)).map_or("nothing selected".to_string(), |p| p.to_string());
        let room = (ui.available_width() - pick - ui.spacing().item_spacing.x).max(0.0);
        let short = shorten_path(&title, |t| width_of(ui, t) <= room);
        let r = ui.add(egui::Label::new(RichText::new(&short).color(theme::TEXT_WEAK)).truncate());
        if short != title {
            r.on_hover_text(&title);
        }
        if choose {
            let now = Some(self.output as usize);
            let tip = "The output shown";
            if let Some(o) = frame::pick(ui, "output", pick, now, "", &names, tip, auto) {
                self.output = o as u32;
            }
        }
        let mut size = data.and_then(size_line);
        if !self.nav.horizon_locked && scene.is_some_and(|sc| self.nav.mode(sc) != Mode::Picture) {
            let told = "3D mouse: horizon unlocked";
            size = Some(size.map_or(told.to_string(), |s| format!("{told}, {s}")));
        }
        if let Some(size) = size
            && ui.available_width() > 24.0
        {
            ui.add(egui::Label::new(RichText::new(size).color(theme::TEXT_WEAK)).truncate());
        }
    }

    /// The icons at the right of the title row.
    fn title_acts(
        &self,
        data: Option<&Data>,
        target: Option<NodeId>,
        in_window: bool,
    ) -> Vec<Act<'static, Title>> {
        let mut acts = Vec::new();
        // The meters view stands for the analysis' channel outputs; its `meters` output is
        // a texture and shows as one. A beat grid's overview likewise.
        let on_chan = data.is_none_or(|d| d.kind() == DataKind::Chan);
        let pictured = self.audio.is_some() || self.grid.is_some();
        let meters = pictured && self.audio_view == AudioView::Meters && on_chan;
        if pictured && on_chan {
            let (now, icon) = match (self.audio_view, self.grid.is_some()) {
                (AudioView::Meters, true) => ("view: overview", Icon::Meters),
                (AudioView::Meters, false) => ("view: meters", Icon::Meters),
                (AudioView::Plot, _) => ("view: plot", Icon::Plot),
            };
            let tip = if self.grid.is_some() {
                "Click to switch. overview: the whole sound file with its level, bars and sections, \
                 and the time around the playhead below; click in it to play from there. plot: the \
                 grid's channels as curves"
            } else {
                "Click to switch. meters: levels, beat and bar, tempo, hits and spectrum at a \
                 glance. plot: the analysis channels as curves"
            };
            acts.push(Act::new(Title::AudioView, "audio_view", icon, now, format!("Now {now}. {tip}")));
        }
        if data.is_some_and(|d| d.kind() == DataKind::Chan) && !meters {
            let (now, icon) = match self.chan_scale {
                ChanScale::Auto => ("scale: auto", Icon::ScaleAuto),
                ChanScale::Shared => ("scale: shared", Icon::ScaleShared),
                ChanScale::PerChannel => ("scale: per channel", Icon::ScaleLanes),
            };
            let tip = "Click to switch. shared: one scale for all channels, to compare them. per \
                       channel: a lane each, with its own scale. auto: lanes when a moving channel \
                       would look flat on the shared scale";
            acts.push(Act::new(Title::Scale, "scale", icon, now, format!("Now {now}. {tip}")));
        }
        if !in_window {
            let pinned = self.pinned.is_some();
            let tip = if pinned { "Follow the selection again" } else { "Keep showing this node" };
            let pin = Act::new(Title::Pin, "pin", Icon::Pin, "pin", tip);
            acts.push(pin.on(pinned).enabled(pinned || target.is_some()));
            if self.window.is_none() && target.is_some() {
                let tip = "Show this node in a window of its own";
                acts.push(Act::new(Title::Window, "window", Icon::Window, "window", tip));
            }
        }
        acts
    }

    /// The picture (or the channel's curve), filling the rest of `ui`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        target: Option<NodeId>,
        outputs: Option<&Vec<Data>>,
        time: Option<FrameTime>,
        background: Color32,
        textures: &mut Textures,
        map: Option<&MapInputs<'_>>,
        shapes: Option<&ShapeInputs<'_>>,
        surfaces: Option<&SurfaceInputs<'_>>,
        regions: Option<&RegionInputs>,
        nav: Option<&NavInputs<'_>>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let shown = outputs.and_then(|o| o.get(self.output as usize).or_else(|| o.first()));
        let raster = shown.and_then(|d| d.get::<penumbra_gpu::Tex>()).map_or((1920, 1080), |t| t.size());
        // An editor works on a picture: a table output shows alone, as from any other node.
        let pictured = shown.is_none_or(|d| d.kind() == DataKind::Tex);
        let (map, shapes) = (map.filter(|_| pictured), shapes.filter(|_| pictured));
        if regions.is_none() {
            self.regions.close();
        }
        if surfaces.is_none() {
            self.surfaces.close();
        }
        let mode = nav.map(|n| self.nav.mode(n.scene));
        let render = nav.filter(|n| n.scene.render);
        // No wider than what is visible: a header line too long for a narrow column widens the
        // space below it, and the picture would run out of sight on the right.
        let visible = (ui.clip_rect().max.x - ui.cursor().min.x).max(0.0);
        let size = vec2(ui.available_width().min(visible), ui.available_height());
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let parts = if regions.is_some() {
            Parts { strip: &[], row: true, block: true }
        } else if map.is_some() {
            Parts { strip: crate::mapping::STRIP, row: true, block: true }
        } else if shapes.is_some() {
            Parts { strip: crate::shapes::STRIP, row: true, block: true }
        } else if surfaces.is_some() {
            Parts { strip: crate::surfaces::STRIP, row: true, block: true }
        } else {
            Parts { strip: if render.is_some() { MODE_STRIP } else { &[] }, ..Parts::default() }
        };
        let area = if parts == Parts::default() { area } else { area.shrink2(vec2(self.margin, 0.0)) };
        let places = frame::places(area, parts);
        self.framed = Some(area);
        if let Some(nav) = render {
            self.mode_strip(ui, places.strip, nav.net, nav.scene, auto, actions);
        }
        let rect = places.canvas;
        let sense =
            if mode.is_some_and(|m| m != Mode::Picture) { Sense::click_and_drag() } else { Sense::hover() };
        let response = ui.interact(rect, ui.scope_id().with("viewer_canvas"), sense);
        self.canvas(
            ui, rect, &response, target, outputs, time, background, textures, map, shapes, surfaces, regions,
            nav, auto, actions,
        );
        // After the picture, so they speak of what was selected there in this frame.
        if let Some(input) = regions {
            self.regions.controls(ui, &places, input, auto);
        } else if let Some(map) = map {
            self.map.controls(ui, &places, map, auto, actions);
        } else if let Some(input) = shapes {
            self.shapes.controls(ui, &places, raster, input, auto, actions);
        } else if let Some(input) = surfaces {
            self.surfaces.controls(ui, &places, input, auto, actions);
        }
    }

    /// The picture itself in `rect`, with an editor's handles over it.
    #[allow(clippy::too_many_arguments)]
    fn canvas(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        response: &egui::Response,
        target: Option<NodeId>,
        outputs: Option<&Vec<Data>>,
        time: Option<FrameTime>,
        background: Color32,
        textures: &mut Textures,
        map: Option<&MapInputs<'_>>,
        shapes: Option<&ShapeInputs<'_>>,
        surfaces: Option<&SurfaceInputs<'_>>,
        regions: Option<&RegionInputs>,
        nav: Option<&NavInputs<'_>>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let mode = nav.map(|n| self.nav.mode(n.scene));
        self.picture = Some(rect);
        auto.add("viewer", rect, "viewer");
        let painter = ui.painter_at(rect);
        let frame_radius = CornerRadius::same(18);
        painter.rect_filled(rect, frame_radius, background);
        painter.rect_stroke(rect, frame_radius, Stroke::new(1.0, theme::HAIRLINE), StrokeKind::Inside);
        let Some(id) = target else { return };
        if let Some(input) = regions {
            // The editor draws the camera picture itself: the node's own (the labels) shows
            // nothing to the eye, and it may not exist before the first call.
            self.regions.canvas(ui, rect, input, auto);
            return;
        }
        if let (Some(nav), Some(mode)) = (nav, mode)
            && mode != Mode::Picture
        {
            let ppp = painter.pixels_per_point();
            let area = rect.shrink(INSET);
            self.nav.size = (
                (area.width() * ppp).round().max(16.0) as u32,
                (area.height() * ppp).round().max(16.0) as u32,
            );
            let m = crate::navigate::mouse_move(ui, response, area.height());
            let now = std::time::Instant::now();
            if response.double_clicked() && mode == Mode::Free {
                self.nav.home(nav.scene.node);
            } else if let Err(e) =
                self.nav.apply(&m, nav.scene, nav.net, nav.types, nav.can_edit, nav.new_group, now, actions)
            {
                actions.push(Action::Message(e));
            }
            self.nav.settle(now, response.dragged() || !m.is_none());
            if mode == Mode::Free {
                self.free_picture(&painter, rect, id, nav, textures);
                return;
            }
        }
        let data = outputs.and_then(|o| o.get(self.output as usize).or_else(|| o.first()));
        if let Some(input) = surfaces {
            // Also without a picture: a text that never parsed is put right with the editor's help.
            let tex = data.and_then(|d| d.get::<penumbra_gpu::Tex>());
            let shown = tex.and_then(|t| textures.show((id, self.output), t));
            let size = tex.map_or((1920, 1080), penumbra_gpu::Tex::size);
            let rect = (rect, self.framed.unwrap_or(rect));
            self.surfaces.canvas(ui, rect, shown, size, input, textures, auto, actions);
            return;
        }
        let Some(data) = data else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no output yet",
                egui::FontId::proportional(14.0),
                theme::TEXT_WEAK,
            );
            return;
        };
        match data.kind() {
            DataKind::Tex => {
                if let Some(tex) = data.get::<penumbra_gpu::Tex>()
                    && let Some(tid) = textures.show((id, self.output), tex)
                {
                    let aspect = tex.width() as f32 / tex.height().max(1) as f32;
                    if let Some(map) = map {
                        self.map.canvas(ui, rect, tid, aspect, map, auto, actions);
                        return;
                    }
                    if let Some(input) = shapes {
                        self.shapes.canvas(ui, rect, tid, aspect, tex.size(), input, auto, actions);
                        return;
                    }
                    let area = rect.shrink(INSET);
                    let w = area.width().min(area.height() * aspect);
                    // On whole pixels: the checker's anti-aliased edge would show as a grey
                    // line below or beside a picture ending inside a pixel.
                    let fit = Rect::from_center_size(area.center(), vec2(w, w / aspect))
                        .round_to_pixels(painter.pixels_per_point());
                    if self.audio.is_some_and(|a| a.id == id) {
                        // The analysis' meters are made to be seen on black, as in the meters
                        // view; the texture itself stays transparent to lay over a picture.
                        painter.rect_filled(fit, CornerRadius::ZERO, Color32::BLACK);
                    } else {
                        theme::checker(&painter, fit, 1.5);
                    }
                    painter.image(
                        tid,
                        fit,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if data.is_skipped() {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "not drawn yet",
                        egui::FontId::proportional(14.0),
                        theme::TEXT_WEAK,
                    );
                }
            }
            DataKind::Chan => {
                if self.audio_view == AudioView::Meters
                    && let Some(node) = self.audio.filter(|a| a.id == id)
                {
                    let now = ui.input(|i| i.time);
                    let outputs = outputs.map(Vec::as_slice).unwrap_or_default();
                    self.meters.draw(&painter, rect, &node, outputs.first(), outputs.get(1), now);
                } else if self.audio_view == AudioView::Meters
                    && let Some(node) = self.grid.filter(|g| g.id == id)
                {
                    self.overview.draw(ui, rect, &node, self.beat_sources.as_ref(), auto, actions);
                } else if let Some(chans) = data.get::<Chans>() {
                    self.channels(&painter, rect, id, chans, time);
                }
            }
            DataKind::Audio => {
                let now = ui.input(|i| i.time);
                self.scope.feed(id, self.output, data, now);
                self.scope.draw(&painter, rect);
            }
            DataKind::Table => {
                if let Some(table) = data.get::<Table>() {
                    table_grid(&painter, rect.shrink(8.0), table);
                }
            }
            DataKind::Geo | DataKind::Mat => {
                // The geometry's picture (framed, lit; a tex.render shows it from a camera), or
                // the material's on a sphere.
                if let Some(tex) = preview_of(data)
                    && let Some(tid) = textures.show((id, self.output), tex)
                {
                    let aspect = tex.width() as f32 / tex.height().max(1) as f32;
                    let area = rect.shrink(INSET);
                    let w = area.width().min(area.height() * aspect);
                    // On whole pixels: the checker's anti-aliased edge would show as a grey
                    // line below or beside a picture ending inside a pixel.
                    let fit = Rect::from_center_size(area.center(), vec2(w, w / aspect))
                        .round_to_pixels(painter.pixels_per_point());
                    theme::checker(&painter, fit, 1.5);
                    painter.image(
                        tid,
                        fit,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
            DataKind::Light => {
                if let Some(lights) = data.get::<penumbra_gpu::Lights>() {
                    let mut y = rect.min.y + 8.0;
                    for l in &lights.0 {
                        let swatch = Rect::from_min_size(pos2(rect.min.x + 8.0, y + 2.0), vec2(12.0, 12.0));
                        painter.rect_filled(swatch, CornerRadius::same(2), light_swatch(l));
                        painter.text(
                            pos2(swatch.max.x + 6.0, y),
                            egui::Align2::LEFT_TOP,
                            light_line(l),
                            egui::FontId::proportional(13.0),
                            theme::TEXT,
                        );
                        y += 18.0;
                    }
                }
            }
            DataKind::Vol | DataKind::Bodies | DataKind::Pts => {
                if let Some(lines) = summary_lines(data) {
                    for (i, line) in lines.into_iter().enumerate() {
                        painter.text(
                            pos2(rect.min.x + 8.0, rect.min.y + 8.0 + i as f32 * 18.0),
                            egui::Align2::LEFT_TOP,
                            line,
                            egui::FontId::proportional(13.0),
                            theme::TEXT,
                        );
                    }
                }
            }
            DataKind::View => {
                if let Some(v) = data.get::<Viewpoint>() {
                    for (i, line) in view_lines(v).into_iter().enumerate() {
                        painter.text(
                            pos2(rect.min.x + 8.0, rect.min.y + 8.0 + i as f32 * 18.0),
                            egui::Align2::LEFT_TOP,
                            line,
                            egui::FontId::proportional(13.0),
                            theme::TEXT,
                        );
                    }
                }
            }
        }
    }

    /// The free view's picture with its lines, fitted into `rect`.
    fn free_picture(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        id: NodeId,
        nav: &NavInputs<'_>,
        textures: &mut Textures,
    ) {
        let message = |text: &str| {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(14.0),
                theme::TEXT_WEAK,
            );
        };
        match nav.free {
            Some(Ok(picture)) if picture.node == id => {
                self.nav.arrived(picture);
                // A slot of its own in the texture cache: the node's outputs use their numbers.
                let Some(tid) = textures.show((id, u32::MAX), &picture.tex) else { return };
                let (w, h) = picture.tex.size();
                let aspect = w as f32 / h.max(1) as f32;
                let area = rect.shrink(INSET);
                let fw = area.width().min(area.height() * aspect);
                let fit = Rect::from_center_size(area.center(), vec2(fw, fw / aspect))
                    .round_to_pixels(painter.pixels_per_point());
                theme::checker(painter, fit, 1.5);
                painter.image(tid, fit, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                crate::navigate::draw_lines(painter, fit, picture);
            }
            Some(Err(e)) => message(e),
            _ => message("drawing the free view"),
        }
    }

    /// What the free view asks the engine for, while the viewer shows one of `scene`.
    pub fn free_request(&self, scene: &Scene) -> Option<Request> {
        (self.nav.mode(scene) == Mode::Free).then(|| Request {
            node: scene.node,
            output: self.output,
            camera: self.nav.camera(scene.node),
            size: self.nav.size,
        })
    }

    /// A move from elsewhere (the 3D mouse, a command), applied as the mouse's are.
    pub fn navigate(
        &mut self,
        m: &Move,
        nav: &NavInputs<'_>,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let now = std::time::Instant::now();
        let r = self.nav.apply(m, nav.scene, nav.net, nav.types, nav.can_edit, nav.new_group, now, actions);
        self.nav.settle(now, !m.is_none());
        r
    }

    /// A render's strip: picture, free view or steer, then taking the free view into the camera
    /// node.
    fn mode_strip(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        net: &Network,
        scene: &Scene,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        #[derive(Clone, Copy)]
        enum Do {
            Mode(Mode),
            TakeView,
        }
        let current = self.nav.mode(scene);
        let why = scene.steer.as_ref().err().map(String::as_str);
        let mode = |mode: Mode, id, icon, tip| {
            Act::new(Do::Mode(mode), id, icon, mode.name(), tip).on(current == mode)
        };
        let modes = [
            mode(Mode::Picture, "mode.picture", Icon::Picture, "Picture: the render's own"),
            mode(
                Mode::Free,
                "mode.free",
                Icon::Cube,
                "Free view: look around with a camera of the viewer's own. Drag to turn, middle-drag to \
                 move, right-drag or the wheel to come closer, double-click to start over",
            ),
            mode(
                Mode::Steer,
                "mode.steer",
                Icon::Camera,
                why.unwrap_or("Steer: navigating moves the render's camera; each movement is one undo step"),
            )
            .enabled(why.is_none()),
        ];
        let take = [Act::new(
            Do::TakeView,
            "take_view",
            Icon::CameraHere,
            "take view",
            why.unwrap_or(
                "Take view: moves the render's camera to where the free view looks from (one undo step)",
            ),
        )
        .enabled(why.is_none() && current == Mode::Free)];
        match frame::strip(ui, rect, &[&modes, &take], auto) {
            Some(Do::Mode(mode)) => self.nav.set_mode(scene.node, mode),
            Some(Do::TakeView) => match self.nav.take_view(scene, net) {
                Ok(ops) => actions.push(Action::Edit { ops, label: "take the view".into(), group: None }),
                Err(e) => actions.push(Action::Message(e)),
            },
            None => {}
        }
    }

    /// Curves of the channels: their samples when they carry many, else the last four seconds
    /// of their values, on labelled axes; the names and values on top.
    ///
    /// The history is keyed by show frame, not by UI frame or cook pass: the UI repaints on its
    /// own beat, so it sometimes misses a pass, and the clock may skip a late frame. Placing each
    /// value at its frame keeps the curve's time axis true instead of putting a kink there.
    fn channels(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        id: NodeId,
        chans: &Chans,
        time: Option<FrameTime>,
    ) {
        let frame = time.map(|t| t.frame);
        let shown: Vec<&penumbra_core::Channel> = chans.channels().iter().take(MAX_CURVES).collect();
        // A seek backwards starts over, like another node.
        if self.history_of != Some((id, self.output)) || frame < self.last_frame {
            self.history.clear();
            self.history_of = Some((id, self.output));
            self.auto_lanes = false;
        }
        // A trail that has just started has one sample but is still a trail.
        let sampled = chans.window() > 1;
        if let Some(now) = frame
            && !sampled
        {
            self.last_frame = Some(now);
            self.history.retain(|name, _| shown.iter().any(|c| &c.name == name));
            for c in &shown {
                let h = self.history.entry(c.name.clone()).or_default();
                // The same frame again (paused, or a repaint between passes) updates its value,
                // so an edit while paused still shows.
                match h.back_mut() {
                    Some(last) if last.0 == now => last.1 = c.value(),
                    _ => h.push_back((now, c.value())),
                }
                while h.front().is_some_and(|(f, _)| now - f >= HISTORY as i64) {
                    h.pop_front();
                }
            }
        }
        // The x of each point: seconds before now, or the sample index for samples that are
        // not moments. The history is in show frames, so at the show's rate.
        let show_rate = time.map_or(60.0, |t| t.rate.as_f64()).max(1e-6);
        let x = if !sampled {
            XAxis::Seconds { span: (HISTORY - 1) as f64 / show_rate }
        } else if chans.axis() == SampleAxis::Index {
            XAxis::Index { last: chans.len().saturating_sub(1) as f64 }
        } else {
            // The whole window, so a growing trail fills in from the right with now at 0.
            XAxis::Seconds { span: chans.window().saturating_sub(1) as f64 / chans.rate() }
        };
        let series: Vec<Series<'_>> = shown
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let points = if sampled {
                    let last = c.samples.len().saturating_sub(1);
                    c.samples
                        .iter()
                        .enumerate()
                        .map(|(k, v)| match x {
                            XAxis::Index { .. } => (k as f64, *v),
                            XAxis::Seconds { .. } => (-((last - k) as f64) / chans.rate(), *v),
                        })
                        .collect()
                } else {
                    let now = frame.unwrap_or(0);
                    self.history
                        .get(&c.name)
                        .map(|h| h.iter().map(|(f, v)| (-((now - f) as f64) / show_rate, *v)).collect())
                        .unwrap_or_default()
                };
                Series { color: i, name: c.name.as_str(), value: c.value(), points }
            })
            .collect();
        let scale = match self.chan_scale {
            ChanScale::Shared => Scale::Shared,
            ChanScale::PerChannel => Scale::Lanes,
            ChanScale::Auto => {
                self.auto_lanes = plot::auto_lanes(&series, self.auto_lanes);
                if self.auto_lanes { Scale::Lanes } else { Scale::Shared }
            }
        };
        let more = chans.channels().len().saturating_sub(MAX_CURVES);
        plot::draw(painter, rect.shrink(4.0), &series, more, x, scale);
        if chans.is_empty() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no channels",
                egui::FontId::proportional(14.0),
                theme::TEXT_WEAK,
            );
        }
    }
}

/// What the title row does when one of its icons is clicked.
#[derive(Clone, Copy)]
enum Title {
    AudioView,
    Scale,
    Pin,
    Window,
}

/// `path` with `…` for its first levels until it `fits`: the node's own name matters most.
fn shorten_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut shown = path.to_string();
    let mut rest = path;
    while !fits(&shown) {
        let Some(next) = rest.get(1..).and_then(|r| r.find('/')).and_then(|i| rest.get(i + 1..)) else {
            break;
        };
        rest = next;
        shown = format!("…{rest}");
    }
    shown
}

/// What an output holds, in a few words: a picture's size, a channel count, triangles.
fn size_line(data: &Data) -> Option<String> {
    match data.kind() {
        DataKind::Tex => data.get::<penumbra_gpu::Tex>().map(|t| format!("{} x {}", t.width(), t.height())),
        DataKind::Chan => data.get::<Chans>().map(|c| {
            let n = c.channels().len();
            let rate = c.rate();
            // Audio comes in blocks whose length changes from frame to frame (one or two
            // device callbacks); the count would flicker and says nothing.
            if c.len() > 1 && rate < penumbra_audio::analysis::MIN_RATE {
                format!("{n} ch x {} @ {rate} Hz", c.len())
            } else {
                format!("{n} ch @ {rate} Hz")
            }
        }),
        DataKind::Audio => {
            data.get::<Chans>().map(|c| format!("{} ch @ {} Hz", c.channels().len(), c.rate()))
        }
        DataKind::Table => data.get::<Table>().map(|t| format!("{} x {}", t.num_rows(), t.num_cols())),
        DataKind::Mat => data.get::<penumbra_gpu::Mat>().map(|m| match m.material.shading {
            _ if m.material.wire.is_some() => "wireframe".to_string(),
            penumbra_gpu::geo::Shading::Constant => "constant".to_string(),
            penumbra_gpu::geo::Shading::Phong => "phong".to_string(),
            penumbra_gpu::geo::Shading::Pbr => "pbr".to_string(),
            penumbra_gpu::geo::Shading::Occluder => "occluder".to_string(),
        }),
        DataKind::Light => data.get::<penumbra_gpu::Lights>().map(|l| {
            let n = l.0.len();
            format!("{n} light{}", if n == 1 { "" } else { "s" })
        }),
        DataKind::View => data.get::<Viewpoint>().map(|v| match v.lens {
            Lens::Fov { .. } => "camera".to_string(),
            Lens::Calibrated(_) => "calibrated camera".to_string(),
            Lens::Ortho { .. } => "orthographic camera".to_string(),
            Lens::Screen { .. } => "screen camera".to_string(),
        }),
        DataKind::Geo => data.get::<penumbra_gpu::Geo>().map(|g| {
            let parts = g.shown_parts();
            let line = format!(
                "{parts} part{}, {} triangles",
                if parts == 1 { "" } else { "s" },
                g.triangle_count()
            );
            // Points without exact bounds: their box was read back late, so say "about".
            let late = g.items.iter().filter_map(|i| i.instances.as_deref()).filter(|i| i.late);
            match late.map(|i| i.extent).reduce(f32::max) {
                Some(e) => format!("{line}, within about {} m", format_value(f64::from(e))),
                None => line,
            }
        }),
        DataKind::Pts => data.get::<penumbra_gpu::Points>().and_then(|p| pts_lines(p).into_iter().next()),
        _ => None,
    }
}

/// The first rows of a table as a grid of monospace cells, columns as wide as their longest
/// shown cell (capped).
pub fn table_grid(painter: &egui::Painter, rect: Rect, table: &Table) {
    let font = egui::FontId::monospace(12.0);
    let row_h = 16.0;
    let rows = table.rows().iter().take(MAX_ROWS.min((rect.height() / row_h).floor().max(0.0) as usize));
    let shown: Vec<&Vec<String>> = rows.collect();
    let cols = shown.iter().map(|r| r.len()).max().unwrap_or(0).min(64);
    let char_w = 7.2;
    let widths: Vec<f32> = (0..cols)
        .map(|c| {
            let chars = shown
                .iter()
                .filter_map(|r| r.get(c))
                .map(|s| crate::editor::format_cell(s).chars().count())
                .max()
                .unwrap_or(0);
            (chars.clamp(1, 40) as f32 * char_w + 12.0).min(rect.width())
        })
        .collect();
    for (r, row) in shown.iter().enumerate() {
        let y = rect.min.y + r as f32 * row_h;
        if r % 2 == 1 {
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), row_h)),
                CornerRadius::ZERO,
                Color32::from_white_alpha(6),
            );
        }
        let mut x = rect.min.x + 4.0;
        for (c, cell) in row.iter().enumerate().take(cols) {
            if x > rect.max.x {
                break;
            }
            let shown_cell = crate::editor::format_cell(cell);
            let text: String =
                shown_cell.chars().take(40).map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
            painter.text(pos2(x, y + 1.0), egui::Align2::LEFT_TOP, text, font.clone(), theme::TEXT);
            x += widths.get(c).copied().unwrap_or(0.0);
        }
    }
    if table.num_rows() == 0 {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "empty table",
            egui::FontId::proportional(14.0),
            theme::TEXT_WEAK,
        );
    } else if table.num_rows() > shown.len() {
        painter.text(
            rect.right_bottom(),
            egui::Align2::RIGHT_BOTTOM,
            format!("{} of {} rows", shown.len(), table.num_rows()),
            egui::FontId::proportional(11.0),
            theme::TEXT_WEAK,
        );
    }
}

/// The picture a geometry or material output shows of itself.
pub(crate) fn preview_of(data: &Data) -> Option<&penumbra_gpu::Tex> {
    match data.kind() {
        DataKind::Geo => data.get::<penumbra_gpu::Geo>().and_then(|g| g.preview.as_ref()),
        DataKind::Mat => data.get::<penumbra_gpu::Mat>().and_then(|m| m.preview.as_ref()),
        _ => None,
    }
}

/// A light's colour for a swatch: its hue at full brightness (intensity aside), to sRGB.
pub(crate) fn light_swatch(l: &penumbra_gpu::render::Light) -> Color32 {
    let peak = l.color.iter().copied().fold(0.0f32, f32::max);
    if !peak.is_finite() || peak <= 1e-6 {
        return Color32::from_gray(30);
    }
    let [r, g, b] = l.color.map(|c| {
        let v = (c / peak).clamp(0.0, 1.0).powf(1.0 / 2.2);
        (v * 255.0).round() as u8
    });
    Color32::from_rgb(r, g, b)
}

pub(crate) fn light_name(l: &penumbra_gpu::render::Light) -> &'static str {
    use penumbra_gpu::render::LightKind;
    match l.kind {
        LightKind::Ambient => "ambient",
        LightKind::Directional => "directional",
        LightKind::Point => "point",
        LightKind::Spot => "spot",
        LightKind::Projector => "projector",
        LightKind::Environment => "environment",
    }
}

/// Three lines on a result that has no picture, as a viewer and a node body show it: a volume
/// or a group of bodies. `None` for anything else.
pub(crate) fn summary_lines(data: &Data) -> Option<Vec<String>> {
    if let Some(m) = data.get::<penumbra_gpu::Medium>() {
        return Some(vol_lines(m).into());
    }
    if let Some(p) = data.get::<penumbra_gpu::Points>() {
        return Some(pts_lines(p));
    }
    data.get::<penumbra_ops::rigid::group::Bodies>().map(|b| bodies_lines(b).into())
}

/// What a set of points holds: how many, their order, each attribute with its type, the box
/// around them where known.
pub(crate) fn pts_lines(p: &penumbra_gpu::Points) -> Vec<String> {
    use penumbra_gpu::points::Strips;
    let plural = |n: u32| if n == 1 { "" } else { "s" };
    // Points that are lines count as lines: two points each, or `len` in a row.
    let (per, what) = match p.strips() {
        Strips::Pairs => (2, "line".to_string()),
        Strips::Regular { len, closed } if len > 0 => {
            (len, format!("{} of {len} points", if closed { "ring" } else { "line" }))
        }
        _ => (1, "point".to_string()),
    };
    let unit = |n: u32| match what.split_once(' ') {
        Some((head, tail)) => format!("{head}{} {tail}", plural(n)),
        None => format!("{what}{}", plural(n)),
    };
    // A count on the GPU shows as last read back, a frame or so late, without waiting for it.
    let most = p.count().at_most() / per;
    let count = match (p.count().known(), p.count().seen()) {
        (Some(n), _) => format!("{} {}", n / per, unit(n / per)),
        (None, Some(n)) => format!("{} of at most {most} {}", n / per, unit(most)),
        (None, None) => format!("up to {most} {}", unit(most)),
    };
    let count = match p.strips() {
        Strips::Runs { closed: false } => format!("{count}, on lines of any length"),
        Strips::Runs { closed: true } => format!("{count}, on rings of any length"),
        Strips::Grid { rows: true, columns: true, .. } => format!("{count}, lines along rows and columns"),
        Strips::Grid { rows: true, .. } => format!("{count}, lines along rows"),
        Strips::Grid { columns: true, .. } => format!("{count}, lines along columns"),
        _ => count,
    };
    let mut lines = vec![match p.dims() {
        Some([r, c, 1]) => format!("{count}, {r} x {c}"),
        Some([r, c, s]) => format!("{count}, {r} x {c} x {s}"),
        None => count,
    }];
    lines.extend(
        p.attrs()
            .iter()
            .filter(|a| !penumbra_gpu::points::internal(a.name()))
            .map(|a| format!("{} {}", a.name(), a.ty().wgsl())),
    );
    if let Some(b) = p.bounds() {
        let f = |v: [f32; 3]| v.map(|c| format_value(f64::from(c))).join(", ");
        lines.push(format!("from {} to {}", f(b.min), f(b.max)));
    }
    lines
}

/// What a volume holds: its cells and its box.
fn vol_lines(m: &penumbra_gpu::Medium) -> [String; 3] {
    let [x, y, z] = m.volume.size();
    let f = |v: [f32; 3]| v.map(|c| format_value(f64::from(c))).join(", ");
    [format!("{x} x {y} x {z} cells"), format!("box {} m", f(m.size)), format!("at {}", f(m.center))]
}

/// What a group of bodies holds: how many, what they collide as, what they are made of.
fn bodies_lines(b: &penumbra_ops::rigid::group::Bodies) -> [String; 3] {
    let f = |v: f32| format_value(f64::from(v));
    let m = b.material;
    [
        format!("{} bodies, collide as {}", b.starts.len(), b.shape_name()),
        format!("friction {}, bounce {}", f(m.friction), f(m.bounce)),
        format!("density {}", f(m.density)),
    ]
}

/// Where a camera is, its lens, its depth range.
pub(crate) fn view_lines(v: &Viewpoint) -> [String; 3] {
    let p = v.position();
    let lens = match v.lens {
        Lens::Fov { degrees, .. } => format!("fov {}°", format_value(degrees)),
        Lens::Calibrated(_) => format!("calibrated, fov {}°", format_value(v.fov().unwrap_or(0.0))),
        Lens::Ortho { height, .. } => format!("orthographic, {} high", format_value(height)),
        // The size to compare with the screen's own, when its corners were measured.
        Lens::Screen { size: [w, h], .. } => format!("screen of {w:.2} x {h:.2} m"),
    };
    [
        format!("at ({}, {}, {})", format_value(p[0]), format_value(p[1]), format_value(p[2])),
        lens,
        format!("near {}, far {}", format_value(v.near), format_value(v.far)),
    ]
}

/// What kind, where, how bright.
fn light_line(l: &penumbra_gpu::render::Light) -> String {
    use penumbra_gpu::render::LightKind;
    let p = |v: [f64; 3]| format!("({}, {}, {})", format_value(v[0]), format_value(v[1]), format_value(v[2]));
    let peak = l.color.iter().copied().fold(0.0f32, f32::max);
    let at = match l.kind {
        LightKind::Ambient => String::new(),
        LightKind::Directional => format!(" towards {}", p(l.direction)),
        LightKind::Point | LightKind::Spot | LightKind::Projector => format!(" at {}", p(l.position)),
        LightKind::Environment => match &l.environment {
            Some(e) => format!(" turned {}°", format_value(e.turn)),
            None => String::new(),
        },
    };
    format!("{}{at}, {}", light_name(l), format_value(f64::from(peak)))
}

#[cfg(test)]
mod tests {
    use penumbra_graph::{Network, Op};

    use super::Viewer;

    #[test]
    fn a_component_shows_its_picture_output_before_a_channel_output() {
        let types = penumbra_ops::builtin_types().unwrap();
        let create = |path: &str, kind: &str| Op::Create {
            path: path.parse().unwrap(),
            kind: kind.into(),
            params: Default::default(),
        };
        let ops = vec![
            create("/sand", "comp.base"),
            create("/sand/grains", "chan.out"),
            create("/sand/out", "tex.out"),
            create("/sand/also", "tex.out"),
            create("/meter", "comp.base"),
            create("/meter/b", "chan.out"),
            create("/meter/a", "chan.out"),
            create("/empty", "comp.base"),
        ];
        let net = Network::new().apply(&types, &ops).unwrap().network;
        let id = |path: &str| net.resolve(&path.parse().unwrap()).unwrap();
        let shown = |path: &str| Viewer::default().target(&net, Some(id(path)));
        assert_eq!(shown("/sand"), Some(id("/sand/also")), "the first picture by name, not `grains`");
        assert_eq!(shown("/meter"), Some(id("/meter/a")), "no picture: the first output by name");
        assert_eq!(shown("/empty"), Some(id("/empty")));
    }
}
