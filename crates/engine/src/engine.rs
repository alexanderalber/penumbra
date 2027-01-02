//! The engine: an open project session plus the threads that keep it alive.
//!
//! - The **cook thread** owns the [`Cooker`] and the show clock. It is paced by the vsync of
//!   one projector output ([`Engine::vsync`]) or, without one, by a timer thread
//!   ([`crate::ticker`], with the [`Pacer`]'s own timer behind it), takes a
//!   snapshot of the document per frame and cooks the sinks and the nodes watched over the
//!   control channel. Anything that
//!   needs the cooker (node status, the thumbnail switch) is sent to it as a task and runs
//!   between two frames ([`Engine::on_cook`]); this is the dispatch onto the engine that control
//!   channel handlers, which run on their connection's thread, need.
//! - The **project thread** calls [`Session::poll`] a few times per second: external edits of
//!   the project file and autosave. File IO therefore never runs on the cook thread.
//!
//! Edits do not go through either thread: the session and its document are safe to call from
//! any thread.
//!
//! The GPU arrives after the start ([`Engine::attach_gpu`]): the app gets its device from
//! eframe once the window is open. Until then `tex` nodes report that there is no GPU.
//!
//! **The UI's view:** the editor says what it shows ([`Engine::set_view`]: viewer nodes cooked
//! every frame, thumbnails cooked as low-priority sinks, one node whose instance params it
//! needs), and after every pass the cook thread publishes a [`ViewFrame`] with the status of
//! every node and the outputs of the requested ones ([`Engine::view`]). Textures stay on the
//! GPU; the frame holds handles to them, so a node's texture ring does not render into a
//! texture the UI still shows.
//!
//! **The outputs' view:** in every pass, as soon as the sinks (projectors, sound, recordings,
//! every node without an output) are cooked and before anything that only the editor or the
//! control channel looks at, the cook thread submits their GPU work and publishes an
//! [`OutputFrame`]: every `out.projector` with the texture feeding it. The output threads (crate
//! `penumbra-output`) wait for it ([`Engine::wait_output`]) and draw it; what they find out
//! about displays and windows comes back through the [`OutputBoard`], which projector nodes
//! read as a resource.
//!
//! **Mappers:** `tex.mapper` nodes find the others on their surface through a [`Mappers`]
//! resource, which the cook thread prunes after every pass; a mapper among the viewers is
//! published with its mapping, for the editor's handles.
//!
//! **Resolution analysis** (`res.*`): while the overlay is on or the UI asks for it
//! ([`ViewRequest::resolution`]), the cook thread repeats the analysis every
//! [`RES_INTERVAL`] passes and whenever the network changes, publishes it in the
//! [`ViewFrame`] and hands each mapper and render node its overlay. Meanwhile render nodes
//! measure what their camera sees of their texture ([`Renders`]); the measurements come back
//! without waiting (the cook thread polls the GPU after every pass) and are taken up before the
//! next analysis, which then runs at once.
//!
//! **Persistent state** ([`crate::state`]): after every pass the cook thread lets its
//! [`StateKeeper`] move a state snapshot along (collect handles, record GPU copies, hand mapped
//! buffers to the writer thread) and start one when due. The saved state is read back on a
//! thread of its own when the GPU arrives ([`Engine::attach_gpu`]); until then nothing is saved,
//! so a start without a GPU cannot overwrite it. [`Engine::shutdown`] saves once more.
//!
//! **Device hubs** ([`crate::hubs`]): every hub below goes through one list for what the engine
//! does with all of them (provide to the cooker, tell what the network wants, shut down).
//!
//! **OSC** ([`crate::osc`]): the cook thread tells the [`penumbra_osc::Hub`] which ports the
//! network's `chan.osc_in` nodes want whenever the network changes; the hub is a resource of
//! the cooker (the nodes read what arrived); the **osc thread** turns messages into param edits
//! and ends learns.
//!
//! **Audio:** likewise, the cook thread tells the audio [`AudioHub`] which input devices the
//! network's `audio.device_in` nodes want; the hub keeps a stream thread per device, and the
//! nodes read what arrived. **Sound out** the other way: the `out.audio` nodes hand their blocks
//! to the audio outputs ([`penumbra_audio::Outputs`]), one bus per device; after every pass the
//! cook thread has each bus sum its blocks and push them to its device's player, or fade out
//! while the show stands still. **Cameras** the same way: the [`CameraHub`] opens what the
//! `tex.video_in` nodes want, a capture thread per camera, and keeps each one's newest frame.
//! **DMX** the other way round: the [`DmxHub`] is a resource the `out.dmx` nodes put their slots
//! into, with a sending thread per target; the [`DmxInputs`] one the `chan.dmx_in` nodes read
//! from, with a listener thread per protocol and port. **Recordings** likewise: the [`RecordHub`] gives each
//! `out.video` node a recording with a thread of its own; closing a project drops the nodes,
//! which finishes their files, and [`Engine::shutdown`] waits for them (bounded).
//!
//! **Another project** ([`Engine::open_project`]): the threads above stop (state saved and
//! changes written as at closing) and start again for the new session with a fresh cook state.
//! What does not belong to a project stays: the GPU, the output board and windows, the OSC
//! audio, DMX and camera hubs, the component library, the clipboard. [`Engine::generation`] tells the UI.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use penumbra_audio::Hub as AudioHub;
use penumbra_camera::Hub as CameraHub;
use penumbra_core::{
    Error, FrameTime, LatePolicy, NodeId, PaceSource, Pacer, ParamSpec, Rate, ShowClock, lock,
};
use penumbra_dmx::Hub as DmxHub;
use penumbra_dmx::Inputs as DmxInputs;
use penumbra_gpu::Gpu;
use penumbra_graph::{
    CookReport, Cooker, Data, JobPool, Later, Network, NodeStatus, NodeTypes, Op, PERSIST_STATE, Port,
    ResetOutcome, ThumbnailMode,
};
use penumbra_ops::freeview;
use penumbra_ops::keyboard::Keyboard;
use penumbra_ops::mapping::Mapping;
use penumbra_ops::out::{Mappings, OutputBoard, ProjectorFrame};
use penumbra_ops::res::{Report, Scene};
use penumbra_ops::tex::mapper::Mappers;
use penumbra_ops::tex::render::Renders;
use penumbra_ops::tex::scan::Scans;
use penumbra_project::Session;
use penumbra_record::Hub as RecordHub;
use penumbra_spacenav::SpaceNav;
use penumbra_system::LoadMeter;
use serde::Serialize;

use crate::hubs::Hubs;
use crate::meter::CookMeter;
use crate::osc::OscShared;
use crate::pictures::GeoPictures;
use crate::state::{RestoreReport, SaveReport, StateKeeper, StateShared};
use crate::ticker::Ticker;

/// How often the project thread looks at the file and autosaves.
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How long closing the app waits for recordings to finish their files.
pub const RECORD_FINISH: Duration = Duration::from_secs(5);
/// How long the state snapshot at closing may take, and when the system is about to end the app.
const STATE_SAVE: Duration = Duration::from_secs(10);
const STATE_SAVE_HURRIED: Duration = Duration::from_secs(1);
/// How often and after which pause the threads of a project are started again when another
/// project did not open and the system refuses a thread.
const RELAUNCH_TRIES: u32 = 10;
const RELAUNCH_PAUSE: Duration = Duration::from_millis(200);
/// How long a command waits for the cook thread before giving up.
pub const COOK_TASK_TIMEOUT: Duration = Duration::from_secs(5);
/// Frames a `cook.step` may run ahead of the GPU. The CPU cooks a frame faster than the GPU draws
/// it, so a long step would otherwise leave seconds of work queued, and the next read-back would
/// give up waiting for it.
const STEP_GPU_EVERY: u64 = 8;

/// How often a stepping cook thread looks for messages; it has nothing else to do.
const STEPPING_POLL: Duration = Duration::from_millis(100);
/// The share of a refresh period the output that paces the show clock waits for the picture cooked
/// for its vsync. The rest of the period is for drawing it and for the GPU.
pub const OUTPUT_WAIT: f64 = 0.75;
/// Passes between two resolution analyses while they are wanted and the network stays the
/// same (a second at 60 Hz; sizes change without an edit only when a file loads). An analysis
/// costs about a millisecond per mapper with a mesh.
pub const RES_INTERVAL: u64 = 60;

type CookTask = Box<dyn FnOnce(&mut CookState) + Send>;

enum CookMsg {
    Run(CookTask),
    /// The pacing output presented a frame at this moment.
    Vsync(Instant),
    /// The ticker ticked; ignored while a real output paces.
    Tick(Instant),
    /// Cook this many frames now, one frame of show time each, and answer with the last pass
    /// published ([`Engine::step`]).
    Step(u64, mpsc::Sender<u64>),
    Stop,
}

/// What the UI shows, so the cook thread knows what to cook and publish ([`Engine::set_view`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewRequest {
    /// Cooked every frame, like an output (the viewer).
    pub viewers: Vec<NodeId>,
    /// The outputs the viewers show, so a lazy one among them is made
    /// ([`penumbra_graph::NodeDesc::lazy_output`]).
    pub shown: Vec<Port>,
    /// Cooked as low-priority sinks (the editor's visible nodes) in [`ThumbnailMode::Always`].
    pub thumbnails: Vec<NodeId>,
    /// Visible nodes whose thumbnail is paused: never cooked for, shown only while current.
    pub passive: Vec<NodeId>,
    /// The node whose instance params are published (the selected one, for the param panel).
    pub detail: Option<NodeId>,
    /// Publish the resolution analysis ([`ViewFrame::resolution`]).
    pub resolution: bool,
    /// Free views to draw after every pass, one per viewer showing one ([`ViewFrame::free`]).
    pub free: Vec<freeview::Request>,
}

/// What the cook thread publishes after every pass for the UI.
#[derive(Clone, Default)]
pub struct ViewFrame {
    pub pass: u64,
    pub time: Option<FrameTime>,
    pub playing: bool,
    /// What drives the show clock.
    pub pace: Option<PaceSource>,
    /// The global thumbnail switch (`cook.thumbnails`).
    pub thumbnails: ThumbnailMode,
    /// Cook passes between two thumbnail cooks of a node (`cook.thumbnails`' `every`).
    pub thumbnail_every: u32,
    /// Duration of the last pass.
    pub elapsed: Duration,
    /// Status of every node the cooker knows, without instance params.
    pub status: BTreeMap<NodeId, NodeStatus>,
    /// Each component with nodes in error inside it, at any depth, to those nodes in path order
    /// ([`Network::inside_components`]).
    pub errors_inside: BTreeMap<NodeId, Vec<NodeId>>,
    /// Outputs of the viewers and of the nodes in `pictures`.
    pub outputs: BTreeMap<NodeId, Vec<Data>>,
    /// The thumbnails to draw. An outdated picture is worse than none, so a picture nobody cooks is
    /// only shown while [`Cooker::current`] says it is up to date: [`ThumbnailMode::Always`] shows
    /// every requested thumbnail (cooked, rate limited), plus current passive ones;
    /// [`ThumbnailMode::WhenFree`] only current ones (those that cooked for an output or the
    /// viewer, or that nothing changed for); [`ThumbnailMode::Never`] none.
    pub pictures: BTreeSet<NodeId>,
    /// Instance params of [`ViewRequest::detail`].
    pub detail_params: Option<(NodeId, Vec<ParamSpec>)>,
    /// When [`ViewRequest::detail`] is a component: the instance params of the inner nodes its
    /// exposed params lead to, so it can show a shader's own params as its own.
    pub inner_params: BTreeMap<NodeId, Vec<ParamSpec>>,
    /// The mappings of the `tex.mapper` nodes among the viewers.
    pub mappings: BTreeMap<NodeId, Arc<Mapping>>,
    /// The latest resolution analysis, while the overlay is on or the view asks for it.
    pub resolution: Option<Arc<Report>>,
    /// The resolution overlay is on (`res.overlay`).
    pub overlay: bool,
    /// The free views asked for, in the request's order: the picture, or why there is none.
    pub free: Vec<(freeview::Request, Result<freeview::Picture, String>)>,
}

/// How the cook passes went since the last reset (`cook.stats`): the numbers a soak test
/// watches for stalls.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PassStats {
    pub passes: u64,
    /// Show frames that passed (more than `passes` when frames were skipped).
    pub frames: u64,
    pub cook_ms_total: f64,
    pub cook_ms_max: f64,
    /// Longest time between the starts of two passes.
    pub gap_ms_max: f64,
    /// Passes that took longer than a frame period.
    pub slow: u64,
    /// Gaps longer than 1.5 frame periods (a frame shown twice).
    pub late: u64,
    /// Gaps longer than 100 ms (a visible stall).
    pub stalls: u64,
    /// Passes that moved the show clock by more than one frame (a jump in the picture).
    pub jumps: u64,
    /// From the tick or vsync a pass answers to its picture handed to the output windows.
    pub output_ms_total: f64,
    pub output_ms_max: f64,
    /// Pictures handed over later than the pacing output waits ([`OUTPUT_WAIT`]): it shows the
    /// one before again.
    pub output_late: u64,
    /// Seconds covered.
    pub seconds: f64,
    #[serde(skip)]
    since: Option<Instant>,
    #[serde(skip)]
    last_start: Option<Instant>,
}

impl PassStats {
    /// `output`: from the tick of the pass to its picture handed to the outputs.
    fn add(&mut self, start: Instant, cook: Duration, output: Duration, frames: u64, period: Duration) {
        let since = *self.since.get_or_insert(start);
        self.seconds = start.saturating_duration_since(since).as_secs_f64();
        self.passes += 1;
        self.frames += frames;
        let ms = cook.as_secs_f64() * 1000.0;
        self.cook_ms_total += ms;
        self.cook_ms_max = self.cook_ms_max.max(ms);
        if cook > period {
            self.slow += 1;
        }
        if frames > 1 {
            self.jumps += 1;
        }
        let ms = output.as_secs_f64() * 1000.0;
        self.output_ms_total += ms;
        self.output_ms_max = self.output_ms_max.max(ms);
        if output > period.mul_f64(OUTPUT_WAIT) {
            self.output_late += 1;
        }
        if let Some(last) = self.last_start {
            let gap = start.saturating_duration_since(last);
            self.gap_ms_max = self.gap_ms_max.max(gap.as_secs_f64() * 1000.0);
            if gap > period.mul_f64(1.5) {
                self.late += 1;
            }
            if gap > Duration::from_millis(100) {
                self.stalls += 1;
            }
        }
        self.last_start = Some(start);
    }

    /// The numbers so far; starts counting afresh, keeping the time of the last pass so the
    /// next gap is still measured.
    pub fn take(&mut self) -> PassStats {
        let out = self.clone();
        *self = PassStats { last_start: self.last_start, ..PassStats::default() };
        out
    }
}

/// Where the frames' time went since the last `cook.profile` reset, by step of the frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSpent {
    pub frames: u64,
    /// When counting started.
    pub since: Option<Instant>,
    /// Taking the network snapshot, and telling the hubs when it changed.
    pub network: Duration,
    /// The cook pass ([`penumbra_graph::PassSpent`] splits it).
    pub cook: Duration,
    /// Handing the audio blocks of the pass to the devices.
    pub audio: Duration,
    /// Collecting the projector outputs.
    pub outputs: Duration,
    /// Dropping what deleted nodes left in the shared resources.
    pub prune: Duration,
    /// The resolution analysis.
    pub resolution: Duration,
    /// Polling the GPU.
    pub gpu_poll: Duration,
    /// State snapshots.
    pub state: Duration,
    /// Drawing the free views the editor asks for.
    pub free_views: Duration,
    /// Publishing statuses, thumbnails and viewer pictures to the editor.
    pub publish: Duration,
    /// The whole frame.
    pub total: Duration,
}

/// What the cook thread publishes in every pass for the projector outputs, before the editor's
/// nodes cook.
#[derive(Clone, Default)]
pub struct OutputFrame {
    pub pass: u64,
    pub time: Option<FrameTime>,
    pub projectors: Vec<ProjectorFrame>,
}

/// Everything the cook thread owns. Tasks sent with [`Engine::on_cook`] get it mutably.
pub struct CookState {
    pub cooker: Cooker,
    pub clock: ShowClock,
    pacer: Pacer,
    /// Nodes cooked every frame because a client asked to watch them (`node.watch`).
    pub watched: BTreeSet<NodeId>,
    /// The last cook pass.
    pub last: CookReport,
    /// Sinks of the last snapshot looked at, recomputed when the snapshot changes.
    sinks: Option<(Arc<Network>, Vec<NodeId>)>,
    gpu: Option<Gpu>,
    view: Arc<ViewShared>,
    mappings: Mappings,
    mappers: Mappers,
    /// Render nodes' measured fields and overlays.
    pub renders: Renders,
    /// What draws the free views, one per request.
    free_views: Vec<freeview::FreeView>,
    /// Pictures of the geometry the UI shows.
    pictures: GeoPictures,
    /// The ticker, parked while real vsyncs arrive ([`CookState::pace_ticker`]).
    ticker: Arc<Ticker>,
    /// The resolution overlay is on (`res.overlay`).
    overlay: bool,
    /// The latest analysis with the network and pass it was made for.
    resolution: Option<(Arc<Network>, u64, Arc<Report>)>,
    /// State snapshots ([`crate::state`]).
    pub state: StateKeeper,
    /// Cook pass timings since the last `cook.stats` reset.
    pub stats: PassStats,
    /// Frame steps since the last `cook.profile` reset.
    pub spent: FrameSpent,
    /// Told what the network wants when it changes.
    hubs: Arc<Hubs>,
    /// The show clock moves only by [`Engine::step`]: no passes on the timer or on vsyncs.
    /// For renders that must not depend on how fast the machine is.
    pub stepping: bool,
    /// Added to the cooker's pass numbers in what is published, so they keep growing when
    /// another project opens (the output threads wait for a pass newer than the last they drew).
    pass_base: u64,
    /// The project this cook thread cooks ([`Engine::generation`] when it started).
    generation: u64,
}

/// Shared between the cook thread, the UI and the outputs.
#[derive(Default)]
struct ViewShared {
    request: Mutex<ViewRequest>,
    frame: Mutex<Arc<ViewFrame>>,
    output: Mutex<Arc<OutputFrame>>,
    output_ready: Condvar,
    /// The pass times of the last seconds.
    meter: Mutex<CookMeter>,
}

impl CookState {
    /// Blocks until the GPU has caught up with the frames cooked so far. A GPU that takes too
    /// long is only logged, so a hung adapter cannot stop the steps for good.
    fn wait_for_gpu(&self) {
        if let Some(gpu) = &self.gpu
            && let Err(e) = gpu.wait(penumbra_gpu::readback::READ_TIMEOUT)
        {
            log::warn!("cook.step: {e}");
        }
    }

    /// Moves state snapshots along while stepping, when no pass does: the readback is polled,
    /// a requested or due snapshot starts, a finished one goes to the writer.
    fn keep_state(&mut self, session: &Session) {
        if self.gpu.as_ref().is_some_and(Gpu::is_lost) {
            return;
        }
        if let Some(gpu) = &self.gpu {
            gpu.poll();
        }
        let net = session.doc().snapshot();
        self.state.after_pass(
            &self.cooker,
            &net,
            self.gpu.as_ref(),
            self.clock.now().frame,
            // Before the project file loads, the empty document has no state of the project.
            session.autosave_on() && !session.unloaded(),
        );
    }

    /// What drives the show clock now.
    pub fn pace(&self) -> PaceSource {
        self.pacer.source(Instant::now())
    }

    /// What the projectors need of every node they show, after the last pass.
    pub fn analyze_resolution(&self, net: &Network, types: &NodeTypes) -> Report {
        let board = self.cooker.resource::<OutputBoard>().map(OutputBoard::state);
        let max_side = self.gpu.as_ref().map_or(penumbra_ops::tex::MAX_SIDE as u32, Gpu::max_texture_size);
        penumbra_ops::res::analyze(&Scene {
            net,
            types,
            cooker: &self.cooker,
            board: board.as_ref(),
            max_side,
        })
    }

    /// Turns the resolution overlay on the mappers and render nodes on or off.
    pub fn set_overlay(&mut self, on: bool, net: &Arc<Network>, types: &NodeTypes) {
        self.overlay = on;
        self.renders.set_active(on);
        if on {
            self.renders.collect();
            let report = Arc::new(self.analyze_resolution(net, types));
            self.show_overlays(&report);
            self.resolution = Some((net.clone(), self.last.pass, report));
        } else {
            self.mappers.set_overlays(BTreeMap::new());
            self.renders.set_overlays(BTreeMap::new());
        }
    }

    fn show_overlays(&self, report: &Report) {
        self.mappers.set_overlays(report.overlays.clone());
        self.renders.set_overlays(report.overlays.clone());
    }

    /// Repeats the analysis when it is wanted and due: every [`RES_INTERVAL`] passes, when the
    /// network changed, and when a render node's measurement arrived.
    fn refresh_resolution(&mut self, net: &Arc<Network>, types: &NodeTypes, wanted: bool) {
        self.renders.set_active(wanted || self.overlay);
        if !(wanted || self.overlay) {
            self.resolution = None;
            return;
        }
        let due = self.resolution.as_ref().is_none_or(|(n, pass, _)| {
            !Arc::ptr_eq(n, net) || self.last.pass.saturating_sub(*pass) >= RES_INTERVAL
        });
        let arrived = self.renders.collect();
        if !(due || arrived) {
            return;
        }
        let report = Arc::new(self.analyze_resolution(net, types));
        if self.overlay {
            self.show_overlays(&report);
        }
        self.resolution = Some((net.clone(), self.last.pass, report));
    }

    /// One pass, `due` show frames after the last; `tick` is the moment it answers to.
    fn frame(&mut self, session: &Session, due: u64, tick: Instant) {
        // A lost device fails every call and reads back garbage: no more passes (and so no
        // state snapshots) until the app ends.
        if due == 0 || self.gpu.as_ref().is_some_and(Gpu::is_lost) {
            return;
        }
        self.clock.advance(due);
        let started = Instant::now();
        let net = session.doc().snapshot();
        let fresh = !self.sinks.as_ref().is_some_and(|(n, _)| Arc::ptr_eq(n, &net));
        if fresh {
            let types = session.types();
            let sinks = net
                .nodes()
                .filter(|n| types.desc(&n.kind).is_some_and(|d| d.outputs.is_empty() && !d.container))
                .map(|n| n.id)
                .collect();
            self.sinks = Some((net.clone(), sinks));
            for hub in self.hubs.all() {
                hub.network_changed(&net, types);
            }
            // The thumbnails are a project setting: undo, a file edit and `cook.thumbnails`
            // all arrive here.
            let (mode, every) = net.thumbnails();
            let mut policy = self.cooker.thumbnail_policy();
            if (policy.mode, policy.min_interval) != (mode, every) {
                policy.mode = mode;
                policy.min_interval = every;
                self.cooker.set_thumbnail_policy(policy);
            }
        }
        let sinks = self.sinks.as_ref().map(|(_, s)| s.clone()).unwrap_or_default();
        self.watched.retain(|id| net.node(*id).is_some());
        let request = lock(&self.view.request).clone();
        let watched = self.watched.iter().chain(&request.viewers);
        let viewers: Vec<NodeId> = watched.copied().filter(|id| net.node(*id).is_some()).collect();
        let shown: Vec<Port> = request.shown.iter().copied().filter(|p| net.node(p.node).is_some()).collect();
        self.cooker.set_exact_frames(self.stepping);
        let t_network = Instant::now();
        // The pass's GPU work goes out a few passes at a time and at its end, and before a node
        // reads back or uploads: a submission per pass cost more CPU time than the pass.
        let gpu = self.gpu.clone();
        let deferral = gpu.as_ref().map(Gpu::defer);
        if let Some(w) = self.cooker.resource::<penumbra_ops::readback::ReadWaits>() {
            w.refill();
        }
        let later = Later { viewers: &viewers, shown: &shown, thumbnails: &request.thumbnails };
        let begun = self.cooker.begin(&net, self.clock.now(), &sinks, later);
        // What the show puts out leaves now: no projector and no sound waits for the editor's
        // viewers and thumbnails. The GPU gets the outputs' work first, too.
        if let Some(gpu) = &gpu {
            gpu.flush();
        }
        let t_cooked = Instant::now();
        // The blocks the `out.audio` nodes played in this pass go to their devices. Offline
        // renders (every frame, slower than real time) do not play.
        let realtime = self.clock.policy() == LatePolicy::Realtime;
        self.hubs.audio_out.after_pass(self.clock.is_playing(), realtime);
        self.hubs.midi.show_runs(self.clock.is_playing() && realtime && !self.stepping);
        let t_audio = Instant::now();
        let output = OutputFrame {
            pass: self.pass_base + begun.pass(),
            time: Some(self.clock.now()),
            projectors: penumbra_ops::out::collect(&net, session.types(), &self.cooker, &mut self.mappings),
        };
        *lock(&self.view.output) = Arc::new(output);
        self.view.output_ready.notify_all();
        let t_outputs = Instant::now();
        self.last = self.cooker.finish(begun);
        // Before the deferral's end, so resolving the pass's timestamps adds no submission.
        if let Some(gpu) = &gpu {
            gpu.end_timing_frame();
        }
        drop(deferral);
        self.write_bound_presets(session, &net);
        let t_cook = Instant::now();
        self.mappers.prune(&net);
        self.renders.prune(&net);
        if let Some(t) = self.cooker.resource::<penumbra_ops::tex::blob_track::BlobTracks>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::tex::video_file::VideoRestarts>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::seek::Seeks>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::audio::instrument::Presses>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::audio::file::SoundFiles>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::out::table::TableOuts>() {
            t.prune(|id| net.node(id).is_some());
        }
        if let Some(t) = self.cooker.resource::<penumbra_ops::out::mesh::MeshOuts>() {
            t.prune(|id| net.node(id).is_some());
        }
        let t_prune = Instant::now();
        self.refresh_resolution(&net, session.types(), request.resolution);
        let t_resolution = Instant::now();
        if let Some(gpu) = &self.gpu {
            gpu.poll();
        }
        let t_poll = Instant::now();
        self.state.after_pass(
            &self.cooker,
            &net,
            self.gpu.as_ref(),
            self.clock.now().frame,
            // A project that did not load is an empty stand-in; its state must not replace the
            // project's.
            session.autosave_on() && !session.unloaded(),
        );
        let t_state = Instant::now();
        let free = self.draw_free_views(&net, &request.free);
        let t_free = Instant::now();
        self.publish(&net, session.types(), &request, started, free);
        let t_publish = Instant::now();
        let spent = &mut self.spent;
        spent.since.get_or_insert(started);
        spent.frames += 1;
        spent.network += t_network - started;
        spent.cook += (t_cooked - t_network) + (t_cook - t_outputs);
        spent.audio += t_audio - t_cooked;
        spent.outputs += t_outputs - t_audio;
        spent.prune += t_prune - t_cook;
        spent.resolution += t_resolution - t_prune;
        spent.gpu_poll += t_poll - t_resolution;
        spent.state += t_state - t_poll;
        spent.free_views += t_free - t_state;
        spent.publish += t_publish - t_free;
        spent.total += t_publish - started;
        let handed_over = t_outputs.saturating_duration_since(tick);
        self.stats.add(started, self.last.elapsed, handed_over, due, self.clock.now().rate.period());
        // The whole pass, not only the cooking: outputs, free views and publishing take from
        // the same frame.
        let took = started.elapsed();
        let gpu_passes = self.gpu.as_ref().map(|g| (g.timing_state(), g.take_gpu_passes()));
        let mut meter = lock(&self.view.meter);
        meter.add(started, took);
        meter.set_gpu_state(gpu_passes.as_ref().map(|(state, _)| *state));
        for p in gpu_passes.iter().flat_map(|(_, passes)| passes) {
            meter.add_gpu(p.at, &p.nodes);
        }
    }

    /// Writes the entries that bindings of choices with presets changed to in this pass, each
    /// with its values, as one live edit ([`Cooker::bound_presets`], [`Session::edit_bound`]).
    /// The next pass sees the new entry and its values together.
    fn write_bound_presets(&mut self, session: &Session, net: &Network) {
        let ops: Vec<Op> = self
            .cooker
            .bound_presets()
            .into_iter()
            .filter_map(|(id, name, value)| {
                let param = net.path_of(id)?.param(name).ok()?;
                Some(Op::Set { param, value })
            })
            .collect();
        if ops.is_empty() {
            return;
        }
        if let Err(e) = session.edit_bound(&ops) {
            log::warn!("a bound preset was not written: {e}");
        }
    }

    /// The free views the UI asks for, drawn from this pass's results.
    fn draw_free_views(
        &mut self,
        net: &Network,
        requests: &[freeview::Request],
    ) -> Vec<(freeview::Request, Result<freeview::Picture, String>)> {
        self.free_views.truncate(requests.len());
        while self.free_views.len() < requests.len() {
            self.free_views.push(freeview::FreeView::new());
        }
        let Some(gpu) = &self.gpu else {
            return requests.iter().map(|r| (*r, Err("no GPU yet".to_string()))).collect();
        };
        requests
            .iter()
            .zip(self.free_views.iter_mut())
            .map(|(r, fv)| (*r, fv.draw(gpu, net, &self.cooker, &self.renders, r).map_err(|e| e.0)))
            .collect()
    }

    /// The instance params (a shader's header) of the nodes that component `id`'s exposed
    /// params lead to; empty for any other node.
    fn exposed_instance_params(
        &self,
        net: &Network,
        types: &NodeTypes,
        id: NodeId,
    ) -> BTreeMap<NodeId, Vec<ParamSpec>> {
        let mut out = BTreeMap::new();
        for x in net.exposed(types, id) {
            let Ok(target) = x.target.and_then(|t| net.resolve_alias(types, &t).map_err(|e| e.0)) else {
                continue;
            };
            let Some(inner) = net.resolve(target.node()) else { continue };
            if out.contains_key(&inner) {
                continue;
            }
            if let Some(params) = self.cooker.status(inner).and_then(|s| s.params) {
                out.insert(inner, params);
            }
        }
        out
    }

    /// Parks the ticker while a real output's vsyncs pace (its ticks would only be dropped) and
    /// runs it at the show rate otherwise. The cook loop calls this on every message and on
    /// the pacer's own deadline, which comes a few periods after the last real vsync, so the
    /// ticker resumes when an output stops presenting.
    fn pace_ticker(&self, now: Instant) {
        let period = (!self.pacer.vsync_recent(now)).then(|| self.clock.now().rate.period());
        self.ticker.set(period);
    }

    /// Bytes on the GPU the cook thread holds besides the nodes: the free views' renderers and
    /// pictures, and the pictures of geometry for the editor and the viewer.
    pub fn view_gpu_bytes(&self) -> (u64, u64) {
        (self.free_views.iter().map(freeview::FreeView::gpu_bytes).sum(), self.pictures.gpu_bytes())
    }

    fn publish(
        &mut self,
        net: &Network,
        types: &NodeTypes,
        request: &ViewRequest,
        wall: Instant,
        free: Vec<(freeview::Request, Result<freeview::Picture, String>)>,
    ) {
        let mut frame = ViewFrame {
            free,
            pass: self.pass_base + self.last.pass,
            time: Some(self.clock.now()),
            playing: self.clock.is_playing(),
            pace: Some(self.pacer.source(wall)),
            thumbnails: self.cooker.thumbnail_policy().mode,
            thumbnail_every: self.cooker.thumbnail_policy().min_interval,
            elapsed: self.last.elapsed,
            resolution: self.resolution.as_ref().map(|(_, _, r)| r.clone()),
            overlay: self.overlay,
            ..ViewFrame::default()
        };
        for node in net.nodes() {
            if let Some(status) = self.cooker.status_brief(node.id) {
                frame.status.insert(node.id, status);
            }
        }
        frame.errors_inside = net.inside_components(
            types,
            frame.status.iter().filter(|(_, s)| s.error.is_some()).map(|(id, _)| *id),
        );
        let now = self.clock.now();
        frame.pictures = match frame.thumbnails {
            ThumbnailMode::Always => {
                // Cooked for (rate limited, so at most a few frames old).
                let mut p: BTreeSet<NodeId> = request.thumbnails.iter().copied().collect();
                p.extend(self.cooker.current(&request.passive, now));
                p
            }
            ThumbnailMode::WhenFree => {
                let all: Vec<NodeId> = request.thumbnails.iter().chain(&request.passive).copied().collect();
                self.cooker.current(&all, now)
            }
            ThumbnailMode::Never => BTreeSet::new(),
        };
        self.pictures.prune(|id| net.node(id).is_some());
        let pass = self.last.pass;
        let every = u64::from(frame.thumbnail_every.max(1));
        // The pictures of geometry go out together, and before the editor gets to see them.
        let gpu = self.gpu.clone();
        let deferral = gpu.as_ref().map(Gpu::defer);
        for &id in request.viewers.iter().chain(&frame.pictures) {
            if frame.outputs.contains_key(&id) {
                continue;
            }
            if let Some(outputs) = self.cooker.outputs(id) {
                let mut outputs = outputs.to_vec();
                if let Some(gpu) = &self.gpu {
                    let every = if request.viewers.contains(&id) { 1 } else { every };
                    self.pictures.attach(gpu, id, &mut outputs, pass, every);
                }
                frame.outputs.insert(id, outputs);
            }
        }
        drop(deferral);
        for &id in &request.viewers {
            if let Some(m) = self.mappers.mapping(id) {
                frame.mappings.insert(id, m);
            }
        }
        frame.pictures.retain(|id| frame.outputs.contains_key(id));
        frame.detail_params = request.detail.and_then(|id| Some((id, self.cooker.status(id)?.params?)));
        frame.inner_params =
            request.detail.map(|id| self.exposed_instance_params(net, types, id)).unwrap_or_default();
        *lock(&self.view.frame) = Arc::new(frame);
    }
}

pub struct Engine {
    /// The open project; another one replaces it in [`Engine::open_project`].
    session: Mutex<Arc<Session>>,
    /// Counts the projects opened in this run, so the UI notices a switch.
    generation: AtomicU64,
    /// The node types; the same for every project.
    types: Arc<NodeTypes>,
    pool: Arc<JobPool>,
    gpu: OnceLock<Gpu>,
    board: OutputBoard,
    view: Arc<ViewShared>,
    cook: Mutex<Sender<CookMsg>>,
    stop_project: Mutex<Option<Sender<()>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// Held while a project closes and another opens, and by the shutdown.
    pub(crate) switching: Mutex<()>,
    /// The user's component library (`comp.*`); `None` until set or asked for.
    library: Mutex<Option<std::path::PathBuf>>,
    /// What each listed component file says about itself, so that listing the library does not
    /// parse files that have not changed.
    described: Mutex<crate::components::DescribedFiles>,
    /// The component library shipped with penumbra ([`crate::components::shipped_source`]); `None`
    /// offers none (tests).
    shipped: Mutex<Option<std::path::PathBuf>>,
    /// Where the recently opened projects are listed; `None` lists nothing (tests, headless).
    recent: Mutex<Option<std::path::PathBuf>>,
    /// The nodes copied last (`node.copy`, Ctrl+C).
    clipboard: Mutex<Option<crate::clipboard::Clipboard>>,
    /// Where a lost GPU device is recorded for the next start ([`crate::crash`]); `None`
    /// records nothing (tests, headless).
    crash_marker: Mutex<Option<std::path::PathBuf>>,
    /// A message the UI keeps showing until the clock runs again (why the project opened
    /// paused).
    notice: Mutex<Option<String>>,
    /// Show mode ([`Engine::set_show`]).
    show: AtomicBool,
    /// Bytes of the editor's display copies of node pictures ([`Engine::set_display_bytes`]).
    display_bytes: AtomicU64,
    /// Where show mode is kept across restarts; `None` keeps it in memory only (headless, tests).
    show_file: Mutex<Option<std::path::PathBuf>>,
    /// Keeps the show screen's values across a crash ([`crate::show_values`]).
    show_values: Arc<crate::show_values::Keeper>,
    state: Arc<StateShared>,
    /// OSC, audio, DMX, cameras, recordings, scans, the 3D mouse.
    hubs: Arc<Hubs>,
    /// The timer pacing the show clock while no output does, one thread per open project.
    ticker: Arc<Ticker>,
    /// CPU and GPU load, sampled while asked for.
    load: LoadMeter,
    /// Video memory, wgpu's allocator and the working set, read while asked for.
    memory: crate::memory::MemoryMeter,
    /// A measurement (`projector.match`, `scan.capture`, `projector.flatfield`) is running: one
    /// at a time, two would fight over the projectors.
    measuring: AtomicBool,
    /// The helper job going on and the last of each (`job.status`).
    jobs: crate::jobs::Jobs,
    shut: AtomicBool,
    /// Whether the shutdown has run; held while it does, so that whoever asks for a second one
    /// waits for the first.
    shut_down: Mutex<bool>,
    /// How many more worker threads start before two in a row fail.
    #[cfg(test)]
    pub(crate) spawns_left: std::sync::atomic::AtomicI64,
}

/// What becomes of changes the open project cannot write when another one opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    /// The open project stays open; the error begins with [`NOT_SAVED`].
    Refuse,
    /// The other project opens, and they are gone unless the caller has put them elsewhere. This
    /// counts for the project the caller means, by its [`Engine::generation`]: one that opened
    /// meanwhile stays open.
    Discard(u64),
}

/// How the error begins when a project cannot be left because its last changes are not in its
/// file ([`Unsaved::Refuse`]).
pub const NOT_SAVED: &str = "the open project stays open, its last changes cannot be saved";

/// Why no other project opens while a projector.match, a scan.capture or the like runs.
const MEASURING: &str = "a measurement with the camera is running (projector.match, scan.capture, ...): the open project stays open until it has ended";

/// What [`Engine::reset_nodes`] did, by node path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ResetReport {
    /// Started over.
    pub reset: Vec<String>,
    /// Locked: they keep their held outputs.
    pub locked: Vec<String>,
    /// Asked for, but they keep no state.
    pub stateless: Vec<String>,
}

impl ResetReport {
    /// A short line for the status bar.
    pub fn message(&self) -> String {
        fn names(paths: &[String]) -> String {
            const SHOWN: usize = 4;
            let mut text = paths.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
            if paths.len() > SHOWN {
                text.push_str(&format!(" and {} more", paths.len() - SHOWN));
            }
            text
        }
        let mut parts = Vec::new();
        if self.reset.is_empty() {
            parts.push("nothing to reset".to_string());
        } else {
            parts.push(format!("reset {}", names(&self.reset)));
        }
        if !self.locked.is_empty() {
            parts.push(format!("locked, kept: {}", names(&self.locked)));
        }
        if !self.stateless.is_empty() && self.reset.is_empty() {
            parts.push(format!("no state: {}", names(&self.stateless)));
        }
        parts.join("; ")
    }
}

impl Engine {
    /// Starts the cook and project threads for `session`.
    pub fn start(session: Arc<Session>) -> Result<Arc<Engine>, Error> {
        // Look for Python now, so the log says at startup whether script nodes can run; Python
        // itself starts with the first script.
        penumbra_script::host();
        let (cook, _) = mpsc::channel();
        let engine = Arc::new(Engine {
            session: Mutex::new(session.clone()),
            generation: AtomicU64::new(0),
            types: session.types().clone(),
            pool: Arc::new(JobPool::with_default_threads()?),
            gpu: OnceLock::new(),
            board: OutputBoard::new(),
            view: Arc::new(ViewShared::default()),
            cook: Mutex::new(cook),
            stop_project: Mutex::new(None),
            threads: Mutex::new(Vec::new()),
            switching: Mutex::new(()),
            library: Mutex::new(None),
            described: Mutex::new(Default::default()),
            shipped: Mutex::new(None),
            recent: Mutex::new(None),
            clipboard: Mutex::new(None),
            crash_marker: Mutex::new(None),
            notice: Mutex::new(None),
            show: AtomicBool::new(false),
            display_bytes: AtomicU64::new(0),
            show_file: Mutex::new(None),
            show_values: Arc::default(),
            state: Arc::new(StateShared::default()),
            hubs: Arc::new(Hubs::new()),
            ticker: Arc::new(Ticker::default()),
            load: LoadMeter::new(),
            memory: crate::memory::MemoryMeter::new(),
            measuring: AtomicBool::new(false),
            jobs: crate::jobs::Jobs::default(),
            shut: AtomicBool::new(false),
            shut_down: Mutex::new(false),
            #[cfg(test)]
            spawns_left: std::sync::atomic::AtomicI64::new(i64::MAX),
        });
        engine.launch(&session, 0)?;
        Ok(engine)
    }

    /// A fresh cook state for `session`, with the resources that outlive a project.
    fn cook_state(&self, session: &Session, pass_base: u64) -> CookState {
        let rate = Rate::FPS_60;
        let mut cooker = Cooker::new(session.types().clone(), self.pool.clone());
        cooker.set_base_dir(Some(session.dir().to_path_buf()));
        cooker.provide(self.board.clone());
        let mappers = Mappers::new();
        cooker.provide(mappers.clone());
        let renders = Renders::new();
        cooker.provide(renders.clone());
        for hub in self.hubs.all() {
            hub.provide(&mut cooker);
        }
        cooker.provide(penumbra_ops::tex::blob_track::BlobTracks::new());
        cooker.provide(penumbra_ops::readback::ReadWaits::new());
        cooker.provide(penumbra_ops::tex::video_file::VideoRestarts::new());
        cooker.provide(penumbra_ops::seek::Seeks::new());
        cooker.provide(penumbra_ops::audio::instrument::Presses::new());
        cooker.provide(penumbra_ops::out::table::TableOuts::new());
        cooker.provide(penumbra_ops::out::mesh::MeshOuts::new());
        let gpu = self.gpu.get().cloned();
        if let Some(gpu) = &gpu {
            cooker.provide(gpu.clone());
        }
        CookState {
            cooker,
            clock: ShowClock::new(rate, LatePolicy::Realtime),
            pacer: Pacer::new(rate, Instant::now()),
            watched: BTreeSet::new(),
            last: CookReport::default(),
            sinks: None,
            gpu,
            view: self.view.clone(),
            mappings: Mappings::default(),
            mappers,
            renders,
            free_views: Vec::new(),
            pictures: GeoPictures::default(),
            ticker: self.ticker.clone(),
            overlay: false,
            resolution: None,
            state: StateKeeper::new(self.state.clone(), session.dir()),
            stats: PassStats::default(),
            spent: FrameSpent::default(),
            hubs: self.hubs.clone(),
            pass_base,
            stepping: false,
            generation: self.generation(),
        }
    }

    /// Starts the cook, project and osc threads for `session`; all of them or, on an error,
    /// none.
    fn launch(self: &Arc<Self>, session: &Arc<Session>, pass_base: u64) -> Result<(), Error> {
        let started = self.start_threads(session, pass_base);
        if started.is_err() {
            self.join_threads();
        }
        started
    }

    /// Starts a worker thread, which [`Engine::join_threads`] ends.
    fn worker(&self, name: &str, run: impl FnOnce() + Send + 'static) -> Result<(), Error> {
        let spawn = || {
            #[cfg(test)]
            if (-1..=0).contains(&self.spawns_left.fetch_sub(1, Ordering::AcqRel)) {
                return Err(std::io::Error::other("no thread left for this test"));
            }
            std::thread::Builder::new().name(name.into()).spawn(run)
        };
        let thread = spawn().map_err(|e| Error::new(format!("cannot start a thread: {e}")))?;
        lock(&self.threads).push(thread);
        Ok(())
    }

    fn start_threads(self: &Arc<Self>, session: &Arc<Session>, pass_base: u64) -> Result<(), Error> {
        let state = self.cook_state(session, pass_base);
        let period = state.clock.rate().period();

        let (cook_tx, cook_rx) = mpsc::channel();
        let cook_session = session.clone();
        self.worker("cook", move || cook_loop(&cook_session, state, &cook_rx))?;
        *lock(&self.cook) = cook_tx.clone();
        self.ticker.set(Some(period));
        self.ticker.stop(false);
        let (ticker, tick_tx) = (self.ticker.clone(), cook_tx.clone());
        self.worker("pacer", move || ticker.run(|at| tick_tx.send(CookMsg::Tick(at)).is_ok()))?;

        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let project_session = session.clone();
        let show_values = self.show_values.clone();
        let places_tx = cook_tx;
        let engine = Arc::downgrade(self);
        let mut unloaded = session.unloaded();
        *lock(&self.stop_project) = Some(stop_tx);
        self.worker("project", move || {
            while let Err(RecvTimeoutError::Timeout) = stop_rx.recv_timeout(POLL_INTERVAL) {
                project_session.poll(Instant::now());
                if unloaded && !project_session.unloaded() {
                    unloaded = false;
                    if let Some(engine) = engine.upgrade() {
                        engine.loaded_late(&project_session);
                    }
                }
                if project_session.locked() {
                    // The cue lists' places for the next tick, collected between two frames
                    // without waiting for them.
                    let keeper = show_values.clone();
                    let collect: CookTask = Box::new(move |st| keeper.set_places(st.cooker.show_places()));
                    places_tx.send(CookMsg::Run(collect)).ok();
                }
                show_values.tick(&project_session);
            }
            // The last change before the project closes (or the app ends in show mode).
            show_values.tick(&project_session);
        })?;

        self.hubs.osc.resume();
        let (osc_session, osc_shared) = (session.clone(), self.hubs.osc.clone());
        self.worker("osc", move || crate::osc::run(&osc_session, &osc_shared))
    }

    /// Saves the state if due (and `save_state`; for `save_timeout` at most), stops the project's threads and writes its
    /// unsaved changes.
    fn stop_threads(&self, save_state: bool, save_timeout: Duration) {
        let session = self.session();
        let snapshot = session.clone();
        // A run that writes nothing by itself (headless without `--save`) takes no closing
        // snapshot either; `state.save` still writes one. Nor does a project whose file never
        // loaded: its state on disk belongs to the nodes that are not there.
        let due = save_state
            && session.autosave_on()
            && !session.unloaded()
            && match self.on_cook(move |st| st.state.due(&st.cooker, &snapshot.doc().snapshot())) {
                Ok(due) => due,
                Err(e) => {
                    log::warn!("state at closing: not saved, cannot ask whether a save is due: {e}");
                    false
                }
            };
        if due
            && !self.state.holding()
            && let Err(e) = self.save_state(save_timeout)
        {
            log::warn!("state at closing: {e}");
        }
        self.join_threads();
        session.flush(Instant::now());
    }

    /// Ends the threads [`Engine::launch`] started, whichever run.
    fn join_threads(&self) {
        lock(&self.cook).send(CookMsg::Stop).ok();
        self.ticker.stop(true);
        self.hubs.osc.stop();
        if let Some(stop) = lock(&self.stop_project).take() {
            drop(stop);
        }
        let threads = std::mem::take(&mut *lock(&self.threads));
        for t in threads {
            if t.join().is_err() {
                log::error!("a worker thread panicked");
            }
        }
    }

    /// Runs `old` again after the project that was to replace it did not open because of `why`.
    /// Its threads have just ended, so the system has room for them; when a thread does not
    /// start all the same, it is tried again for a moment, since without them nothing plays.
    /// Returns the error for whoever asked for the other project.
    fn run_again(self: &Arc<Self>, old: &Arc<Session>, pass_base: u64, why: Error) -> Error {
        old.reopen();
        let mut started = self.launch(old, pass_base);
        for _ in 0..RELAUNCH_TRIES {
            if started.is_ok() {
                break;
            }
            std::thread::sleep(RELAUNCH_PAUSE);
            started = self.launch(old, pass_base);
        }
        match started {
            Ok(()) => {
                if self.gpu().is_some() {
                    self.restore_in_background();
                }
                why
            }
            Err(again) => {
                log::error!("cannot start the old project again: {again}");
                why.context(format!("nothing plays now, start penumbra again ({again})"))
            }
        }
    }

    /// Closes the open project and opens `session` instead; the GPU, the outputs and the hubs
    /// stay. The old project's state is saved and its unsaved changes written first, as at
    /// closing. That can take seconds, so the UI calls this from a thread of its own.
    pub fn open_project(self: &Arc<Self>, session: Arc<Session>, unsaved: Unsaved) -> Result<(), Error> {
        self.replace_project(true, unsaved, move || Ok(session))
    }

    /// [`Engine::open_project`] with the new session made by `make` once the old project is
    /// closed, so `make` may rewrite the old project's directory (an example opened afresh
    /// while it is open). `save_state` false skips the old project's closing state snapshot,
    /// for a directory about to be replaced. When `make` fails, the old project opens again.
    /// Changes of the old project that cannot be written stop it before anything closes, unless
    /// `unsaved` says to go on.
    pub fn replace_project<F>(
        self: &Arc<Self>,
        save_state: bool,
        unsaved: Unsaved,
        make: F,
    ) -> Result<(), Error>
    where
        F: FnOnce() -> Result<Arc<Session>, Error>,
    {
        let _switch = lock(&self.switching);
        if self.shut.load(Ordering::Acquire) {
            return Err(Error::new("the app is closing"));
        }
        if self.show_on() {
            return Err(Error::new(crate::show::SWITCH_REFUSED));
        }
        // It would go on against the next project: its patterns on projectors of that one, its
        // files in the old folder. A tex.scan's own scan is stopped below instead.
        if self.measuring.load(Ordering::Acquire) && !self.scans().running() {
            return Err(Error::new(MEASURING));
        }
        let (old, generation) = self.current();
        let discard = unsaved != Unsaved::Refuse;
        if discard && unsaved != Unsaved::Discard(generation) {
            return Err(Error::new(format!(
                "{} opened meanwhile and stays open; try again",
                old.dir().display()
            )));
        }
        old.close(discard).map_err(|e| Error::new(format!("{NOT_SAVED}: {e}")))?;
        let pass_base = self.view().pass.max(self.output().pass);
        for hub in self.hubs.all() {
            hub.project_closing();
        }
        self.stop_threads(save_state, STATE_SAVE);
        // The old project's threads are stopped: a panic here must not leave none running.
        let made = catch_unwind(AssertUnwindSafe(make))
            .unwrap_or_else(|_| Err(Error::new("opening the project failed unexpectedly (a panic)")));
        let session = match made {
            Ok(session) => session,
            Err(e) => return Err(self.run_again(&old, pass_base, e)),
        };
        // A run that writes no project file by itself (headless without `--save`) keeps to
        // that in the project it switches to.
        if !old.autosave_on() {
            session.set_autosave(false);
        }
        *lock(&self.view.request) = ViewRequest::default();
        *lock(&self.view.frame) = Arc::new(ViewFrame { pass: pass_base, ..ViewFrame::default() });
        *lock(&self.view.output) = Arc::new(OutputFrame { pass: pass_base, ..OutputFrame::default() });
        self.state.update(|s| {
            s.restore = None;
            s.last_error = None;
        });
        self.show_session(&session);
        if let Err(e) = self.launch(&session, pass_base) {
            self.show_session(&old);
            return Err(self.run_again(&old, pass_base, e));
        }
        if self.gpu().is_some() {
            self.restore_in_background();
        }
        self.remember(session.dir());
        Ok(())
    }

    /// Makes `session` the open one.
    pub(crate) fn show_session(&self, session: &Arc<Session>) {
        // Together, so [`Engine::current`] never pairs a session with another's generation.
        let mut open = lock(&self.session);
        *open = session.clone();
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Marks a measurement as running; false when one already is.
    pub(crate) fn begin_measurement(&self) -> bool {
        self.measuring.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// The measurement [`Engine::begin_measurement`] marked has ended.
    pub(crate) fn end_measurement(&self) {
        self.measuring.store(false, Ordering::Release);
    }

    /// The open project.
    pub fn session(&self) -> Arc<Session> {
        lock(&self.session).clone()
    }

    /// The node types (every project's session shares them).
    pub fn types(&self) -> &Arc<NodeTypes> {
        &self.types
    }

    /// Grows by one whenever another project opens ([`Engine::open_project`]).
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The open project with its [`Engine::generation`], read together. For work that hands
    /// the session to the cook thread: [`Engine::on_cook_in`] refuses it once another project
    /// opened.
    pub fn current(&self) -> (Arc<Session>, u64) {
        let open = lock(&self.session);
        (open.clone(), self.generation())
    }

    /// Where recently opened projects are listed (`None`: nowhere). The app sets it; tests and
    /// headless runs leave it unset, so they never touch the user's list.
    pub fn set_recent_file(&self, file: Option<std::path::PathBuf>) {
        *lock(&self.recent) = file;
    }

    /// The recently opened projects, newest first, only those that still have a project file.
    pub fn recent(&self) -> Vec<std::path::PathBuf> {
        let file = lock(&self.recent).clone();
        file.map(|f| crate::projects::read_recent(&f)).unwrap_or_default()
    }

    /// Puts `dir` on top of the recent projects.
    pub fn remember(&self, dir: &std::path::Path) {
        let file = lock(&self.recent).clone();
        if let Some(file) = file
            && let Err(e) = crate::projects::remember(&file, dir)
        {
            log::warn!("recent projects: {e}");
        }
    }

    /// The directory of the user's component library, shared by all projects: set by
    /// [`Engine::set_library`], else `PENUMBRA_LIBRARY`, else `components` beside the demo
    /// project (`%LOCALAPPDATA%\penumbra\components`, `$XDG_DATA_HOME/penumbra/components`).
    pub fn library(&self) -> Option<std::path::PathBuf> {
        let set = lock(&self.library).clone();
        set.or_else(crate::components::default_library)
    }

    /// What the listed component files say about themselves.
    pub(crate) fn described(&self) -> std::sync::MutexGuard<'_, crate::components::DescribedFiles> {
        lock(&self.described)
    }

    /// The nodes copied last, with what their locked nodes held.
    pub(crate) fn clipboard(&self) -> &Mutex<Option<crate::clipboard::Clipboard>> {
        &self.clipboard
    }

    /// Points the component library somewhere else (tests, a project that brings its own).
    pub fn set_library(&self, dir: Option<std::path::PathBuf>) {
        *lock(&self.library) = dir;
    }

    /// The component library shipped with penumbra, if the app found one
    /// ([`crate::components::shipped_source`]).
    pub fn shipped_library(&self) -> Option<std::path::PathBuf> {
        lock(&self.shipped).clone()
    }

    /// Offers the components in `dir` as penumbra's own (the app passes
    /// [`crate::components::shipped_source`]; tests a folder of their own).
    pub fn set_shipped_library(&self, dir: Option<std::path::PathBuf>) {
        *lock(&self.shipped) = dir;
    }

    /// Where a lost GPU device is recorded for the next start (see [`crate::crash`]); `None`
    /// records nothing. The app sets it; tests and headless runs leave it unset.
    pub fn set_crash_marker(&self, file: Option<std::path::PathBuf>) {
        *lock(&self.crash_marker) = file;
    }

    /// Writes the crash marker, if one is set, so the next start opens paused and says
    /// `reason`. For a lost GPU device (done here, see [`Engine::attach_gpu`]) and for the app
    /// ending on an error of its own.
    pub fn record_crash(&self, reason: &str) {
        let file = lock(&self.crash_marker).clone();
        // Before anything that may hang on the lost device: the show screen's last values.
        self.show_values.tick(&self.session());
        let Some(file) = file else { return };
        let project = self.session().dir().to_path_buf();
        let time = self.output().time.or(self.view().time);
        match crate::crash::write(&file, &project, reason, time.map(|t| t.frame)) {
            Ok(()) => log::info!("recorded how this run ended in {}", file.display()),
            Err(e) => log::error!("cannot record how this run ended: {e}"),
        }
    }

    /// Tells the engine how many bytes the editor holds in display copies of node pictures
    /// (8-bit copies egui draws), so `node.memory` can count them.
    pub fn set_display_bytes(&self, bytes: u64) {
        self.display_bytes.store(bytes, Ordering::Relaxed);
    }

    /// What [`Engine::set_display_bytes`] said last.
    pub fn display_bytes(&self) -> u64 {
        self.display_bytes.load(Ordering::Relaxed)
    }

    /// Whether show mode is on: the project is locked against edits and not written, the
    /// project cannot be switched ([`crate::show`]).
    pub fn show_on(&self) -> bool {
        self.show.load(Ordering::Acquire)
    }

    /// Where show mode is kept across restarts. Reads it: when the file says show mode is on,
    /// it is on from now (the project locked), and the values the show screen's controls had
    /// before a crash or close are set again ([`crate::show_values`], kept beside `file`).
    /// Returns whether it is on.
    pub fn set_show_file(&self, file: Option<std::path::PathBuf>) -> bool {
        let on = file.as_deref().is_some_and(|f| crate::show::read(f).on);
        let values = file.as_deref().map(|f| f.with_file_name(crate::show_values::FILE));
        *lock(&self.show_file) = file;
        if on {
            self.show.store(true, Ordering::Release);
            let session = self.session();
            session.set_locked(true);
            // Before the keeper knows its file, so it cannot write the file's values over the
            // kept ones first. A project that has not loaded yet gets them once it does.
            if let Some(values) = values.as_deref()
                && !session.unloaded()
            {
                self.restore_show_values(values, &session);
            }
        }
        self.show_values.set_file(values);
        on
    }

    /// Sets what a show had changed before a restart again in the locked `session`, from the
    /// file `values` if there is one ([`crate::show_values`]).
    fn restore_show_values(&self, values: &std::path::Path, session: &Session) {
        if !values.exists() {
            return;
        }
        match crate::show_values::restore(values, session) {
            Ok(r) => {
                log::info!(
                    "show mode: as before the restart, {} values of the show screen, {} params set by address \
                     and {} places in the show",
                    r.values,
                    r.live,
                    r.places.len()
                );
                self.restore_places(r.places);
            }
            Err(e) => log::warn!("show mode: the show's kept values and cues are not used: {e}"),
        }
    }

    /// The project file of `session` loads at last ([`Session::unloaded`]): what a start gives
    /// a project comes now, the values a show had set before a restart and the saved state.
    fn loaded_late(self: &Arc<Self>, session: &Session) {
        // From the show file, which is known before the project is locked: a load right after
        // that is not missed.
        if session.locked()
            && let Some(show) = self.show_file()
        {
            self.restore_show_values(&show.with_file_name(crate::show_values::FILE), session);
        }
        // Without a GPU yet, its arrival reads the state back.
        if self.gpu().is_some() {
            self.restore_in_background();
        }
    }

    /// Gives nodes back their places in the show from before a restart, on the cook thread
    /// between two frames ([`Cooker::restore_show_place`]).
    fn restore_places(&self, places: Vec<(NodeId, String)>) {
        if places.is_empty() {
            return;
        }
        let net = self.session().doc().snapshot();
        let restored = self.on_cook(move |st| {
            places
                .into_iter()
                .filter_map(|(id, place)| {
                    let failed = st.cooker.restore_show_place(id, place).err()?;
                    Some(format!(
                        "{}: {failed}",
                        net.path_of(id).map_or_else(|| id.to_string(), |p| p.to_string())
                    ))
                })
                .collect::<Vec<_>>()
        });
        match restored {
            Ok(failed) => {
                for f in failed {
                    log::info!("show mode: a kept place is not taken: {f}");
                }
            }
            Err(e) => log::warn!("show mode: the places in the show are not given back: {e}"),
        }
    }

    /// The file show mode is kept in, if any.
    pub fn show_file(&self) -> Option<std::path::PathBuf> {
        lock(&self.show_file).clone()
    }

    /// Turns show mode on or off and keeps it in the show file. Turning it on locks the open
    /// project, its unsaved changes written first ([`Session::lock_saved`]; what cannot be written
    /// is logged and stays in the session's `write_error`); off unlocks it, and the next poll
    /// reads whatever changed on disk meanwhile.
    pub fn set_show(&self, on: bool) -> Result<(), Error> {
        let _switch = lock(&self.switching);
        let session = self.session();
        if let Some(file) = self.show_file() {
            let mut kept = crate::show::read(&file);
            if kept.on != on {
                kept.since = crate::show::now_ms();
            }
            kept.on = on;
            kept.project = session.dir().display().to_string();
            crate::show::write(&file, &kept)?;
        }
        if on {
            if let Err(e) = session.lock_saved(Instant::now()) {
                log::error!("show mode is on, but the last changes are not saved: {e}");
            }
        } else {
            session.set_locked(false);
        }
        self.show.store(on, Ordering::Release);
        if !on {
            // The values the show screen set reach the file at once, not a second later: show
            // mode no longer restores them after a crash.
            session.flush(Instant::now());
        }
        log::info!("show mode {}", if on { "on" } else { "off" });
        Ok(())
    }

    /// Moves the show clock to `frame`, without waiting for the cook thread.
    pub fn seek(&self, frame: i64) {
        self.post_cook(move |st| st.clock.seek(frame));
    }

    /// The message shown until the clock runs again, if any ([`Engine::set_notice`]).
    pub fn notice(&self) -> Option<String> {
        lock(&self.notice).clone()
    }

    pub fn set_notice(&self, notice: Option<String>) {
        *lock(&self.notice) = notice;
    }

    /// Runs or stops the show clock, without waiting for the cook thread. Running it also
    /// clears the notice (it says why the clock was stopped).
    pub fn play(&self, playing: bool) {
        if playing {
            self.set_notice(None);
        }
        self.post_cook(move |st| {
            if playing {
                st.clock.play();
            } else {
                st.clock.pause();
            }
        });
    }

    /// Hands the GPU to the cook thread. Only the first call counts. Then reads the saved state
    /// back on a thread of its own ([`crate::state`]), unless `state.config` says not to.
    ///
    /// From then on a lost device is recorded in the crash marker ([`Engine::set_crash_marker`])
    /// the moment wgpu reports it, and the cook thread stops using the GPU.
    pub fn attach_gpu(self: &Arc<Self>, gpu: Gpu) -> Result<(), Error> {
        if self.gpu.set(gpu.clone()).is_err() {
            return Err(Error::new("the engine has a GPU already"));
        }
        self.load.set_adapter(&gpu.info().name);
        let engine = Arc::downgrade(self);
        gpu.on_lost(Arc::new(move |reason: &str| {
            if let Some(engine) = engine.upgrade() {
                engine.record_crash(&format!("GPU device lost: {reason}"));
            }
        }));
        self.on_cook(move |st| {
            st.cooker.provide(gpu.clone());
            st.gpu = Some(gpu);
        })?;
        self.restore_in_background();
        Ok(())
    }

    /// Reads the open project's saved state back on a thread of its own, unless `state.config`
    /// says not to; until it is done, nothing is saved ([`StateStatus::holding`]).
    ///
    /// [`StateStatus::holding`]: crate::state::StateStatus::holding
    fn restore_in_background(self: &Arc<Self>) {
        if !self.state.config().restore_on_start {
            return;
        }
        let engine = Arc::downgrade(self);
        let generation = self.generation();
        let spawned = std::thread::Builder::new().name("state-restore".into()).spawn(move || {
            let Some(engine) = engine.upgrade() else { return };
            // No project switch while the state is read back, so it cannot land in the next
            // project or end the next project's holding early.
            let _switch = lock(&engine.switching);
            if engine.generation() != generation || engine.shut.load(Ordering::Acquire) {
                return;
            }
            // Without the project's nodes there is nothing to give the state to: it is read
            // back once the project file loads ([`Engine::loaded_late`]). That may have happened
            // between the two starts of this thread; the state is given back once.
            if engine.session().unloaded() || !engine.state.holding() {
                return;
            }
            let project = engine.session().dir().to_path_buf();
            let fresh = engine.state.take_fresh(&project);
            match engine.restore(None, fresh) {
                Ok(r) if !r.restored.is_empty() => {
                    log::info!(
                        "state: restored {} nodes from {}",
                        r.restored.len(),
                        r.file.as_deref().unwrap_or("?")
                    )
                }
                Ok(r) => log::info!("state: {}", r.note.as_deref().unwrap_or("nothing restored")),
                Err(e) => log::warn!("state: {e}"),
            }
            engine.state.update(|s| s.holding = false);
            // Asked for while the state was read back: it is discarded now.
            let asked_meanwhile = engine.state.take_fresh(&project);
            if fresh || asked_meanwhile {
                match engine.discard_state() {
                    Ok(note) => log::info!("state: {note}"),
                    Err(e) => log::warn!("state: fresh start: {e}"),
                }
            }
        });
        if let Err(e) = spawned {
            log::error!("cannot start the state restore thread: {e}");
            self.state.update(|s| s.holding = false);
        }
    }

    /// State snapshots: configuration and status.
    pub fn state(&self) -> &Arc<StateShared> {
        &self.state
    }

    /// OSC: the hub, params set by address, learn.
    pub fn osc(&self) -> &Arc<OscShared> {
        &self.hubs.osc
    }

    /// HTTP and WebSocket in: the listeners of the `chan.http_in` nodes.
    pub fn http(&self) -> &penumbra_http::Hub {
        &self.hubs.http
    }

    /// MIDI devices: the inputs and outputs of the `chan.midi_in` and `out.midi` nodes.
    pub fn midi(&self) -> &penumbra_midi::Hub {
        &self.hubs.midi
    }

    /// Pro DJ Link: the listeners of the `chan.prolink_in` nodes and the simulated players.
    pub fn prolink(&self) -> &penumbra_prolink::Link {
        &self.hubs.prolink
    }

    /// The audio inputs.
    pub fn audio(&self) -> &AudioHub {
        &self.hubs.audio
    }

    /// The audio outputs (`out.audio`).
    pub fn audio_out(&self) -> &penumbra_audio::Outputs {
        &self.hubs.audio_out
    }

    /// How the `audio.file` nodes stand.
    pub fn sound_files(&self) -> &penumbra_ops::audio::file::SoundFiles {
        &self.hubs.sound_files
    }

    /// The beat analyses of sound files (`chan.beat_grid`).
    pub fn beat_files(&self) -> &penumbra_ops::audio::beat_grid::BeatFiles {
        &self.hubs.beat_files
    }

    /// The DMX outputs.
    pub fn dmx(&self) -> &DmxHub {
        &self.hubs.dmx
    }

    /// The DMX inputs.
    pub fn dmx_in(&self) -> &DmxInputs {
        &self.hubs.dmx_in
    }

    /// The serial, UDP and TCP links of `chan.data_in` and `out.data`.
    pub fn net(&self) -> &penumbra_net::Hub {
        &self.hubs.net
    }

    /// The cameras.
    pub fn camera(&self) -> &CameraHub {
        &self.hubs.camera
    }

    /// The movie recordings.
    pub fn record(&self) -> &RecordHub {
        &self.hubs.record
    }

    /// The helper jobs (`scan.blend`, `projector.match`, `projector.flatfield`).
    pub fn jobs(&self) -> &crate::jobs::Jobs {
        &self.jobs
    }

    /// The scans of `tex.scan` nodes.
    pub fn scans(&self) -> &Scans {
        &self.hubs.scans
    }

    /// The 3D mouse; [`SpaceNav::start`] opens it.
    pub fn spacenav(&self) -> &SpaceNav {
        &self.hubs.spacenav
    }

    /// The keyboard: the windows pass keys on while a `chan.keyboard_in` exists.
    pub fn keyboard(&self) -> &Keyboard {
        &self.hubs.keyboard
    }

    /// The momentary `chan.button`s held now, in the editor or by `chan.press`.
    pub fn buttons(&self) -> &penumbra_ops::chan::controls::Buttons {
        &self.hubs.buttons
    }

    /// The mouse: the wheel the output windows pass on while a `chan.mouse_in` exists.
    pub fn mouse(&self) -> &penumbra_ops::mouse::Mouse {
        &self.hubs.mouse
    }

    /// CPU and GPU load; sampled on a thread of its own while asked for.
    pub fn load(&self) -> &LoadMeter {
        &self.load
    }

    /// The latest memory reading ([`crate::memory`]), a few seconds old at most; cheap enough
    /// for every frame.
    pub fn memory(&self) -> crate::memory::Memory {
        self.memory.latest(self.gpu())
    }

    /// The pass times of the last seconds ([`crate::meter`]).
    pub fn cook_meter(&self) -> CookMeter {
        lock(&self.view.meter).clone()
    }

    /// The newest `max` pass times in milliseconds, without cloning the full profiling history.
    pub fn recent_cook_ms(&self, max: usize) -> Vec<f64> {
        let guard = lock(&self.view.meter);
        let now = Instant::now();
        let all: Vec<f64> = guard.samples(now).map(|s| s.ms).collect();
        let tail = all.len().saturating_sub(max);
        all.get(tail..).unwrap_or(&[]).to_vec()
    }

    /// The smoothed pass time in milliseconds, `None` before the first pass.
    pub fn cook_smoothed(&self) -> Option<f64> {
        lock(&self.view.meter).smoothed()
    }

    /// The smoothed GPU time per pass in milliseconds while GPU timing runs: `None` once the
    /// newest timed pass is older than 2 s ([`CookMeter::gpu_smoothed`]), so a number that stopped
    /// being measured does not stay on show.
    pub fn gpu_smoothed(&self) -> Option<f64> {
        lock(&self.view.meter).gpu_smoothed(Instant::now(), Duration::from_secs(2))
    }

    /// Keeps GPU timing on for `for_` from now, for the meter; a longer time set by
    /// `cook.profile` stays. Nothing happens without a GPU or where it cannot time its work.
    pub fn keep_gpu_timing(&self, for_: Duration) {
        if let Some(g) = self.gpu() {
            g.keep_timing_until(Instant::now() + for_);
        }
    }

    /// The `n` nodes with the most GPU time per timed pass in the meter's window, the most first:
    /// path, kind and milliseconds. Nodes deleted since are left out.
    pub fn gpu_top(&self, n: usize) -> Vec<(String, String, f64)> {
        let top = lock(&self.view.meter).gpu_top(Instant::now(), n);
        if top.is_empty() {
            return Vec::new();
        }
        let net = self.session().doc().snapshot();
        top.into_iter()
            .filter_map(|(id, ms)| Some((net.path_of(id)?.to_string(), net.node(id)?.kind.clone(), ms)))
            .collect()
    }

    /// The project's state directory.
    pub fn state_dir(&self) -> std::path::PathBuf {
        crate::state::dir_of(self.session().dir())
    }

    /// Takes a state snapshot now and waits up to `timeout` for the file. The cook thread only
    /// starts it; the waiting happens here.
    pub fn save_state(&self, timeout: Duration) -> Result<SaveReport, Error> {
        if let Some(why) = self.gpu().and_then(Gpu::lost) {
            // What a lost device reads back is garbage; the last good file stays.
            return Err(Error::new(format!("not saving the state: the GPU device is lost ({why})")));
        }
        if self.session().unloaded() {
            return Err(Error::new(
                "not saving the state: the project file has not loaded, and the saved state belongs to it",
            ));
        }
        let seq = self.on_cook(|st| st.state.request())??;
        self.state.wait_for(seq, timeout)
    }

    /// Reads the saved state (`file`, else the project's latest, else its previous) and gives
    /// it back to the nodes. Reading and uploading run on this thread; the cook thread only
    /// hands the results over between two frames.
    pub fn restore_state(&self, file: Option<&std::path::Path>) -> Result<RestoreReport, Error> {
        self.restore(file, false)
    }

    /// [`Engine::restore_state`]; operators' state is taken only with the project setting
    /// [`PERSIST_STATE`] on and not on a `fresh` start. Locked outputs are taken always.
    fn restore(&self, file: Option<&std::path::Path>, fresh: bool) -> Result<RestoreReport, Error> {
        let started = Instant::now();
        let limits = self.state.config().limits;
        let mut report = RestoreReport::default();
        let (session, generation) = self.current();
        let dir = crate::state::dir_of(session.dir());
        if let Some(saved) = crate::state::load(&dir, file, &limits, &mut report) {
            let net = session.doc().snapshot();
            let take_state = !fresh && net.switch(PERSIST_STATE);
            let prepared = crate::state::prepare(saved, &net, self.gpu(), take_state, &mut report);
            // Another project's nodes may have the same ids: the state goes only to this one.
            let results = self.on_cook_in(generation, move |st| {
                // Bring the cooker up to this network first, so new nodes can take state.
                st.cooker.cook_between(&net, st.clock.now(), &[], &[]);
                prepared
                    .into_iter()
                    .map(|(id, path, kept)| (path, st.cooker.restore(id, kept)))
                    .collect::<Vec<_>>()
            })?;
            for (path, r) in results {
                match r {
                    Ok(()) => report.restored.push(path),
                    Err(e) => report.skipped.push((path, e)),
                }
            }
        }
        report.ms = started.elapsed().as_secs_f64() * 1000.0;
        self.state.update(|s| s.restore = Some(report.clone()));
        Ok(report)
    }

    /// Discards what operators hold beyond their params, now and on disk (the Helpers button,
    /// `state.discard`, `--fresh`): every operator with state starts over, a snapshot of what is
    /// left (the locked nodes' outputs) is written, the file from before becomes
    /// `discarded.pnstate` (one kept, in case it was a mistake), and no older one stays. Returns
    /// what happened, for a message.
    pub fn discard_state(&self) -> Result<String, Error> {
        if self.state.holding() {
            // The start restore has not run yet: let it leave the state out instead.
            self.state.start_fresh(self.session().dir());
            return Ok("the saved state will not be read back".into());
        }
        if self.session().unloaded() {
            return Err(Error::new("not discarding the state: the project file has not loaded"));
        }
        if let Some(why) = self.gpu().and_then(Gpu::lost) {
            return Err(Error::new(format!("not discarding the state: the GPU device is lost ({why})")));
        }
        let (session, generation) = self.current();
        // In one task: no periodic snapshot can come between forgetting and the request.
        let (nodes, seq) = self.on_cook_in(generation, |st| {
            st.state.invalidate();
            let nodes = st.cooker.forget_state();
            (nodes, st.state.request())
        })?;
        let done =
            format!("started fresh: {nodes} nodes forgot what they held; locked nodes keep their outputs");
        let dir = crate::state::dir_of(session.dir());
        let discarded = dir.join(crate::state::DISCARDED);
        let saved = seq.and_then(|seq| self.state.wait_for(seq, Duration::from_secs(20)));
        match saved {
            // The save turned the file from before into `previous`.
            Ok(_) => {
                let previous = dir.join(crate::state::PREVIOUS);
                if previous.exists() {
                    std::fs::rename(&previous, &discarded)
                        .map_err(|e| Error::new(format!("cannot move {} aside: {e}", previous.display())))?;
                }
                Ok(done)
            }
            // Without a new file the old ones go anyway, or the next start would bring the
            // discarded state back. The locked outputs reach the disk with the next snapshot.
            Err(e) => {
                let latest = dir.join(crate::state::LATEST);
                let previous = dir.join(crate::state::PREVIOUS);
                if latest.exists() {
                    std::fs::rename(&latest, &discarded)
                        .map_err(|e| Error::new(format!("cannot move {} aside: {e}", latest.display())))?;
                }
                if previous.exists() {
                    std::fs::remove_file(&previous)
                        .map_err(|e| Error::new(format!("cannot delete {}: {e}", previous.display())))?;
                }
                Ok(format!(
                    "{done}; the locked nodes' outputs are not on disk yet ({}), the next snapshot writes them",
                    e.0
                ))
            }
        }
    }

    /// Starts the given nodes over (`node.reset`, the reset button, R in the editor): what a
    /// feedback loop, cache, time machine, tracker or similar node holds is dropped, and it
    /// cooks as if new. A component stands for the stateful nodes inside it, at any depth.
    /// Locked nodes keep their held outputs. The state files are left alone; the next snapshot
    /// writes what is held then.
    pub fn reset_nodes(&self, ids: &[NodeId]) -> Result<ResetReport, Error> {
        let net = self.session().doc().snapshot();
        let types = self.types.clone();
        let stateful =
            |id: NodeId| net.node(id).and_then(|n| types.desc(&n.kind)).is_some_and(|d| d.stateful);
        let container =
            |id: NodeId| net.node(id).and_then(|n| types.desc(&n.kind)).is_some_and(|d| d.container);
        // (node, asked for by name): nodes found inside a component count only when stateful.
        let mut targets: Vec<(NodeId, bool)> = Vec::new();
        let mut stack: Vec<NodeId> = Vec::new();
        for &id in ids {
            if net.node(id).is_none() {
                return Err(Error::new(format!("no node with id {id}")));
            }
            if container(id) {
                stack.push(id);
            } else {
                targets.push((id, true));
            }
        }
        while let Some(parent) = stack.pop() {
            for child in net.children(Some(parent)) {
                if container(child.id) {
                    stack.push(child.id);
                } else if stateful(child.id) {
                    targets.push((child.id, false));
                }
            }
        }
        targets.sort_unstable();
        targets.dedup_by_key(|t| t.0);
        let ids: Vec<NodeId> = targets.iter().map(|t| t.0).collect();
        let outcomes =
            self.on_cook(move |st| ids.iter().map(|&id| st.cooker.reset(id)).collect::<Vec<_>>())?;
        let mut report = ResetReport::default();
        for ((id, asked), outcome) in targets.into_iter().zip(outcomes) {
            let path = net.path_of(id).map(|p| p.to_string()).unwrap_or_default();
            match outcome {
                ResetOutcome::Reset => report.reset.push(path),
                ResetOutcome::NotCooked if stateful(id) => report.reset.push(path),
                ResetOutcome::Locked => report.locked.push(path),
                ResetOutcome::Stateless | ResetOutcome::NotCooked if asked => report.stateless.push(path),
                _ => {}
            }
        }
        Ok(report)
    }

    pub fn gpu(&self) -> Option<&Gpu> {
        self.gpu.get()
    }

    /// Tells the cook thread what the UI shows; used from the next pass on.
    pub fn set_view(&self, request: ViewRequest) {
        let mut current = lock(&self.view.request);
        if *current != request {
            *current = request;
        }
    }

    /// The view request in effect.
    pub fn view_request(&self) -> ViewRequest {
        lock(&self.view.request).clone()
    }

    /// The latest published frame (empty before the first pass).
    pub fn view(&self) -> Arc<ViewFrame> {
        lock(&self.view.frame).clone()
    }

    /// What the output side reports (displays, windows, projectors) and reads.
    pub fn board(&self) -> &OutputBoard {
        &self.board
    }

    /// The latest output frame (empty before the first pass).
    pub fn output(&self) -> Arc<OutputFrame> {
        lock(&self.view.output).clone()
    }

    /// Waits until a pass newer than `after` is published, at most `timeout`; returns the
    /// latest frame either way.
    pub fn wait_output(&self, after: u64, timeout: Duration) -> Arc<OutputFrame> {
        let guard = lock(&self.view.output);
        let (guard, _) = self
            .view
            .output_ready
            .wait_timeout_while(guard, timeout, |f| f.pass <= after)
            .unwrap_or_else(PoisonError::into_inner);
        guard.clone()
    }

    /// Whether the ticker ticks (it is parked while real vsyncs arrive).
    #[cfg(test)]
    pub(crate) fn ticking(&self) -> bool {
        self.ticker.ticking()
    }

    /// The pacing output presented a frame at `at` (called from its thread): the cook thread
    /// cooks the next frame now instead of waiting for its timer.
    pub fn vsync(&self, at: Instant) {
        lock(&self.cook).send(CookMsg::Vsync(at)).ok();
    }

    /// Switches the show clock to stepping ([`CookState::stepping`]) or back to the timer and
    /// the outputs' vsyncs. Back on the timer, the show goes on from where the steps left it.
    pub fn set_stepping(&self, on: bool) -> Result<(), Error> {
        self.on_cook(move |st| {
            st.stepping = on;
            if on {
                // No pass comes by itself any more, so nothing else would say so.
                st.hubs.midi.show_runs(false);
            }
            // Counting starts afresh, so the timer does not catch up on the stepped time.
            st.pacer = Pacer::new(st.clock.now().rate, Instant::now());
        })
    }

    /// Cooks `frames` frames at once, each one frame of show time later (while the clock
    /// plays), and returns the pass number of the last, as [`ViewFrame::pass`] gives it. Waits
    /// at most `timeout`.
    pub fn step(&self, frames: u64, timeout: Duration) -> Result<u64, Error> {
        let (tx, rx) = mpsc::channel();
        lock(&self.cook)
            .send(CookMsg::Step(frames, tx))
            .map_err(|_| Error::new("the cook thread has stopped"))?;
        rx.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => Error::new("the cook thread did not finish the steps in time"),
            RecvTimeoutError::Disconnected => Error::new("the cook thread dropped the steps"),
        })
    }

    /// Runs `task` on the cook thread between two frames and returns its result.
    pub fn on_cook<R, F>(&self, task: F) -> Result<R, Error>
    where
        R: Send + 'static,
        F: FnOnce(&mut CookState) -> R + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let run: CookTask = Box::new(move |state| {
            // The caller may have given up waiting; then nobody wants the result.
            tx.send(task(state)).ok();
        });
        lock(&self.cook).send(CookMsg::Run(run)).map_err(|_| Error::new("the cook thread has stopped"))?;
        rx.recv_timeout(COOK_TASK_TIMEOUT).map_err(|e| match e {
            RecvTimeoutError::Timeout => Error::new("the cook thread did not answer in time"),
            RecvTimeoutError::Disconnected => Error::new("the cook thread dropped the request"),
        })
    }

    /// [`Engine::on_cook`] for work on the project of `generation` ([`Engine::current`]):
    /// refused, without running `task`, when the cook thread cooks another project by then.
    pub fn on_cook_in<R, F>(&self, generation: u64, task: F) -> Result<R, Error>
    where
        R: Send + 'static,
        F: FnOnce(&mut CookState) -> R + Send + 'static,
    {
        self.on_cook(move |st| (st.generation == generation).then(|| task(st)))?
            .ok_or_else(|| Error::new("another project was opened meanwhile; nothing was done"))
    }

    /// Runs `task` on the cook thread between two frames without waiting for it, for the UI
    /// (play, pause, the thumbnail switch), which must not stall on the cook thread.
    pub fn post_cook<F>(&self, task: F)
    where
        F: FnOnce(&mut CookState) + Send + 'static,
    {
        if lock(&self.cook).send(CookMsg::Run(Box::new(task))).is_err() {
            log::warn!("the cook thread has stopped");
        }
    }

    /// Whether [`Engine::shutdown`] was called: long work on other threads ends, and the app can
    /// tell a window that was closed from one that failed.
    pub fn shutting_down(&self) -> bool {
        self.shut.load(Ordering::Acquire)
    }

    /// Stops both threads and writes unsaved changes (unless the file holds an edit that does not
    /// merge, see [`Session::save_changes`]). Called when the app closes. When it runs already on
    /// another thread, this waits for its end.
    pub fn shutdown(&self) {
        self.shut_down_within(STATE_SAVE);
    }

    /// [`Engine::shutdown`] for an app the system ends within seconds: every recording begins to
    /// finish its file at once, beside the rest of the shutdown, and the state snapshot gets less
    /// time.
    pub fn shutdown_hurried(&self) {
        self.shut.store(true, Ordering::Release);
        self.hubs.record.stop_all();
        self.shut_down_within(STATE_SAVE_HURRIED);
    }

    fn shut_down_within(&self, save_timeout: Duration) {
        self.shut.store(true, Ordering::Release);
        let mut shut_down = lock(&self.shut_down);
        if std::mem::replace(&mut *shut_down, true) {
            return;
        }
        let _switch = lock(&self.switching);
        self.stop_threads(true, save_timeout);
        // In the order of the list: the cook thread has dropped its nodes, so every recording
        // is finishing its file, which comes first.
        for hub in self.hubs.all() {
            hub.shutdown();
        }
        self.load.shutdown();
        self.memory.shutdown();
    }
}

fn cook_loop(session: &Session, mut state: CookState, rx: &Receiver<CookMsg>) {
    // Every core may be busy with an encoder, a compile or software rendering. The pictures go
    // first; it is one thread, so input, sound and the control channel keep the other cores.
    if !penumbra_system::process::favor_thread() {
        log::debug!("the cook thread runs at normal priority");
    }
    loop {
        if state.stepping {
            // No pass of its own: only tasks and steps, so the ticker's ticks are dropped too.
            match rx.recv_timeout(STEPPING_POLL) {
                Ok(msg) => {
                    if !handle(std::iter::once(msg).chain(rx.try_iter()), session, &mut state) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Saving still has to go on (`state.save`, the periodic snapshot, closing).
            if state.stepping && catch_unwind(AssertUnwindSafe(|| state.keep_state(session))).is_err() {
                log::error!("moving a state snapshot along panicked");
            }
            continue;
        }
        let now = Instant::now();
        state.pace_ticker(now);
        let deadline = state.pacer.next_deadline();
        // Past the deadline this still takes what waits first: after a pass of many periods the
        // ticks that came meanwhile say how much time passed.
        let first = match rx.recv_timeout(deadline.saturating_duration_since(now)) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => None,
        };
        if !handle(first.into_iter().chain(rx.try_iter()), session, &mut state) {
            return;
        }
    }
}

fn run_frame(session: &Session, state: &mut CookState, due: u64, tick: Instant) {
    // The cooker catches operator panics itself; this guards the loop's own code.
    if catch_unwind(AssertUnwindSafe(|| state.frame(session, due, tick))).is_err() {
        log::error!("a cook pass panicked; continuing with the next frame");
    }
}

/// Runs the messages waiting for the cook thread: the tasks in order, then one pass if one is
/// due ([`Pacer::answer`]), for the newest vsync or tick among them. Outputs and the ticker keep sending vsyncs while a pass runs, so
/// when passes take longer than a frame, several are waiting; a pass for each would let the
/// queue grow without end and keep tasks waiting behind it. The newest one alone tells the
/// pacer how many frames passed. Without one, the pacer's own time counts. `false` means stop.
///
/// The time that passed before a task started, moved or changed the clock is not the new run's:
/// after a long pass the show goes on from where the task put it.
fn handle(msgs: impl Iterator<Item = CookMsg>, session: &Session, state: &mut CookState) -> bool {
    let (mut real, mut tick) = (None, None);
    let clock = state.clock.clone();
    for msg in msgs {
        match msg {
            CookMsg::Run(task) => {
                if catch_unwind(AssertUnwindSafe(|| task(state))).is_err() {
                    log::error!("a cook-thread task panicked");
                }
            }
            CookMsg::Vsync(at) => real = Some(at),
            CookMsg::Tick(at) => tick = Some(at),
            CookMsg::Step(frames, reply) => {
                for i in 1..=frames {
                    run_frame(session, state, 1, Instant::now());
                    if i.is_multiple_of(STEP_GPU_EVERY) {
                        state.wait_for_gpu();
                    }
                }
                state.wait_for_gpu();
                reply.send(state.pass_base + state.last.pass).ok();
            }
            CookMsg::Stop => return false,
        }
    }
    if state.stepping {
        return true;
    }
    if let Some((due, at)) = state.pacer.answer(real, tick, Instant::now()) {
        let due = if state.clock == clock { due } else { due.min(1) };
        run_frame(session, state, due, at);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_stats_count_slow_late_and_stalled_passes() {
        let period = Duration::from_millis(16);
        let ms = Duration::from_millis;
        let t0 = Instant::now();
        let mut s = PassStats::default();
        s.add(t0, ms(10), ms(4), 1, period);
        s.add(t0 + ms(16), ms(20), ms(14), 1, period);
        // 44 ms after the one before: a frame shown twice.
        s.add(t0 + ms(60), ms(5), ms(2), 3, period);
        // 140 ms: a visible stall too.
        s.add(t0 + ms(200), ms(5), ms(2), 9, period);
        assert_eq!((s.passes, s.frames, s.slow, s.late, s.stalls), (4, 14, 1, 2, 1));
        assert!((s.cook_ms_total - 40.0).abs() < 1e-9 && (s.cook_ms_max - 20.0).abs() < 1e-9);
        assert!((s.gap_ms_max - 140.0).abs() < 1e-9);
        assert!((s.seconds - 0.2).abs() < 1e-9);
        // The second pass handed its picture over after three quarters of the period.
        assert_eq!((s.jumps, s.output_late), (2, 1));
        assert!((s.output_ms_total - 22.0).abs() < 1e-9 && (s.output_ms_max - 14.0).abs() < 1e-9);

        // Taken: counting starts afresh, the next gap is still measured.
        let taken = s.take();
        assert_eq!(taken.passes, 4);
        assert_eq!((s.passes, s.late), (0, 0));
        s.add(t0 + ms(400), ms(5), ms(2), 1, period);
        assert_eq!((s.passes, s.late, s.stalls), (1, 1, 1));
        assert_eq!(s.seconds, 0.0);
    }
}
