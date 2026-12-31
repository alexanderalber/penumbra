//! `tex.blob_track`: finds blobs in the input (a camera, usually) and follows them with ids that
//! stay, by [`penumbra_track::Tracker`].
//!
//! The GPU shrinks the input to `size` pixels wide; that small picture is read back and
//! analysed on the cook thread (a few hundred thousand pixels at most, well under a
//! millisecond). The readback waits up to [`WAIT`] within the cook, so with a quick GPU the
//! blobs belong to the frame that just arrived; when it takes longer the node cooks again once
//! the copy is there, and a frame arriving in between is skipped rather than queued.
//!
//! Outputs: `out`, a picture of what the tracker sees at the analysed size (`show`); `blobs`,
//! a table with a header row and one row per blob; `chans`, `count` plus [`SLOT_CHANNELS`]
//! per slot. A blob keeps its slot while it is tracked and a new one takes the lowest
//! free slot, so a binding to `x1` follows one person rather than whoever is first in the list.
//!
//! With `mode` `capture` the node looks only when asked: see [`Light`]. In between its outputs
//! stand still, and a changed param looks at the captured picture again.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use half::f16;
use half::slice::HalfFloatSliceExt;
use penumbra_core::{Channel, Chans, Curve, Error, Name, NodeId, ParamSpec, Table, Unit, lock};
use penumbra_gpu::{Gpu, PassInput, PendingRead, ReadPool, ReadState, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator, Waker,
};
use penumbra_track::{Blob, Detect, Image, Settings, Tracker};

use super::{PassCell, gpu, waiting};
use crate::on_gpu;

/// The node kind.
pub const BLOB_TRACK: &str = "tex.blob_track";
const SOURCE: &str = include_str!("blob_track.wgsl");
/// How long a cook waits for the readback of the frame it just started.
pub const WAIT: Duration = Duration::from_millis(4);
/// A readback older than this is given up.
const STALE: Duration = Duration::from_secs(2);
/// The same while the clock waits for every frame: a software GPU on a busy machine may take
/// seconds, and nobody watches meanwhile.
const STALE_EXACT: Duration = Duration::from_secs(20);

/// How long a capture waits for the camera's next picture once `wait` is over.
const NO_PICTURE: f64 = 2.0;

/// How long a cook waits for its readback: [`WAIT`] in a live show, where a late result shows a
/// frame later rather than holding up the frame; up to [`STALE_EXACT`] while the clock waits for
/// every frame, so the result belongs to the frame that asked for it on every run.
fn wait_for(cx: &CookContext<'_>) -> Duration {
    if cx.exact_frames() { STALE_EXACT } else { WAIT }
}

/// How old a readback may get before it is given up.
fn stale(cx: &CookContext<'_>) -> Duration {
    if cx.exact_frames() { STALE_EXACT } else { STALE }
}

/// Most slots in `chans`.
const MAX_SLOTS: i64 = 32;
/// Columns of `blobs`.
pub const COLUMNS: [&str; 17] = [
    "id",
    "x",
    "y",
    "left",
    "top",
    "width",
    "height",
    "area",
    "age",
    "vx",
    "vy",
    "r",
    "g",
    "b",
    "angle",
    "rect_width",
    "rect_height",
];
/// Channels of `chans` per slot, each with the slot's number.
pub const SLOT_CHANNELS: [&str; 7] = ["id", "x", "y", "area", "angle", "rect_width", "rect_height"];

fn desc() -> NodeDesc {
    NodeDesc::new(BLOB_TRACK, "Tracks people, hands or bright spots in a camera image. Each tracked region keeps its ID as it moves. Use its position to make content follow it.")
        .stateful()
        .param(
            ParamSpec::choice("mode", &["live", "capture"])
                .doc("When the tracker looks at the picture")
                .choice_doc("live", "at every new picture")
                .choice_doc(
                    "capture",
                    "at one picture per capture, under an even light, and the blobs stand still until the \
                     next: for things on a surface you project on. The channel `light` is 1 while your \
                     content has to show that light",
                ),
        )
        .param(
            ParamSpec::float("trigger", 0.0)
                .range(0.0, 1.0)
                .applies_when("mode", &["capture"])
                .doc("Each time it rises past 0.5 a capture starts: bind a button, a key or a channel. blob_track.capture does the same"),
        )
        .param(
            ParamSpec::float("every", 0.0)
                .clamp(0.0, 86_400.0)
                .range(0.0, 60.0)
                .curve(Curve::Power(2.0))
                .unit(Unit::Seconds)
                .special(0.0, "off")
                .applies_when("mode", &["capture"])
                .doc("A capture starts by itself this long after the start of the last one"),
        )
        .param(
            ParamSpec::float("wait", 0.25)
                .clamp(0.0, 10.0)
                .range(0.0, 1.0)
                .unit(Unit::Seconds)
                .applies_when("mode", &["capture"])
                .doc(
                    "From `light` turning 1 until a camera picture may be used. It must be longer than the light \
                     takes to come back through the camera: scan.capture reports that time as latency_ms. Too \
                     short, and the projected content is taken for blobs",
                ),
        )
        .param(
            ParamSpec::choice("detect", &["background", "bright"])
                .doc("What counts as part of a blob")
                .choice_doc(
                    "background",
                    "what differs from the empty scene (the `background` input where connected, else learned: `blob_track.learn`)",
                )
                .choice_doc("bright", "whatever is brighter than `threshold`"),
        )
        .param(
            ParamSpec::float("threshold", 0.1)
                .clamp(0.0, 1.0)
                .range(0.0, 0.5)
                .curve(Curve::Power(2.0))
                .doc("Difference to the background (in any channel), or brightness, from which a pixel counts"),
        )
        .param(
            ParamSpec::float("adapt", 30.0)
                .clamp(0.0, 3600.0)
                .range(0.0, 300.0)
                .curve(Curve::Power(2.0))
                .unit(Unit::Seconds)
                .special(0.0, "never")
                .doc(
                    "How soon a lasting change (light, a moved chair) becomes background; someone standing \
                     still fades ten times slower",
                ),
        )
        .param(
            ParamSpec::float("min_area", 0.1)
                .clamp(0.0, 100.0)
                .range(0.0, 5.0)
                .curve(Curve::Power(2.0))
                .unit(Unit::Percent)
                .doc("Smaller blobs are ignored (of the picture's area)"),
        )
        .param(
            ParamSpec::float("max_area", 50.0)
                .clamp(0.0, 100.0)
                .range(1.0, 100.0)
                .unit(Unit::Percent)
                .doc("Larger blobs are ignored (the whole room changing is not a blob)"),
        )
        .param(
            ParamSpec::int("max_blobs", 16)
                .clamp(1.0, 256.0)
                .range(1.0, 32.0)
                .doc("Most blobs reported; with more found, the largest are kept"),
        )
        .param(
            ParamSpec::choice("show", &["overlay", "mask", "difference", "background"])
                .doc("What `out` shows")
                .choice_doc("overlay", "the picture with the blobs marked: each one's box, and dimmer its turned rectangle")
                .choice_doc("mask", "the pixels counted, white on black")
                .choice_doc("difference", "the difference to the background (the threshold is mid grey)")
                .choice_doc("background", "the learned background"),
        )
        .param(
            ParamSpec::int("size", 320)
                .clamp(16.0, 1920.0)
                .range(64.0, 960.0)
                .curve(Curve::Log)
                .unit(Unit::Pixels)
                .more()
                .doc("Width the input is analysed at; more finds smaller things and costs more"),
        )
        .param(
            ParamSpec::int("open", 1)
                .clamp(0.0, 16.0)
                .range(0.0, 6.0)
                .unit(Unit::Pixels)
                .more()
                .doc("Removes specks and lines thinner than twice this (at the analysed size)"),
        )
        .param(
            ParamSpec::int("close", 2)
                .clamp(0.0, 16.0)
                .range(0.0, 6.0)
                .unit(Unit::Pixels)
                .more()
                .doc("Fills holes and joins parts closer than twice this"),
        )
        .param(
            ParamSpec::float("reach", 0.15)
                .clamp(0.0, 2.0)
                .range(0.0, 0.5)
                .more()
                .doc("How far a blob may jump between frames and keep its id, as a share of the width. Measured from where the blob's speed puts it"),
        )
        .param(
            ParamSpec::float("hold", 0.5)
                .clamp(0.0, 60.0)
                .range(0.0, 5.0)
                .unit(Unit::Seconds)
                .more()
                .doc("A blob gone for less keeps its id when it comes back"),
        )
        .param(ParamSpec::int("slots", 4).clamp(0.0, MAX_SLOTS as f64).range(0.0, 8.0).more().doc(
            "Blobs in `chans`, each as id, x, y, area, angle, rect_width, rect_height with the slot's number (id 0: empty)",
        ))
        .input("in", DataKind::Tex)
        .input("background", DataKind::Tex)
        .output("out", DataKind::Tex)
        .output("blobs", DataKind::Table)
        .output("chans", DataKind::Chan)
        .describe_output("out", "What the tracker sees, at the analysed size (`show`)")
        .describe_output(
            "blobs",
            "One row per blob: id, x, y, left, top, width, height, area, age, vx, vy, r, g, b, angle, \
             rect_width, rect_height. angle is in degrees, counter-clockwise, of the turned rectangle \
             rect_width by rect_height that stands for the blob",
        )
        .describe_output("chans", "count, and id, x, y, area, angle, rect_width, rect_height per slot (x1, y1, ...); a blob keeps \
             its slot. light: 1 while a capture needs the even light, else 0")
        .describe_input("in", "The picture to search, a camera usually. Transparent parts count as black, half transparent ones as half as bright")
        .describe_input("background", "The empty scene, for detect background; unconnected: learned")
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(
        FnNodeType::new(desc(), || Box::new(BlobTrack::new()) as Box<dyn Operator>).warm_up(on_gpu(warm_up)),
    )
}

fn pass(gpu: &Gpu) -> Result<Arc<penumbra_gpu::Pass>, Error> {
    gpu.cached_pass(BLOB_TRACK, SOURCE, &[])
}

fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    pass(gpu).map(|_| ())
}

/// Requests to the blob trackers from outside the cook (`blob_track.learn`), by node. Provided by
/// the engine as a cooker resource; cheap to clone.
#[derive(Clone, Default)]
pub struct BlobTracks(Arc<Mutex<BTreeMap<NodeId, Entry>>>);

struct Entry {
    waker: Waker,
    /// When the node takes a frame as the background.
    learn: Option<Instant>,
    /// A capture is asked for.
    capture: bool,
    /// Captures finished, and what the last one came to: the blobs seen, or why it failed.
    done: u64,
    result: Option<Result<usize, String>>,
}

/// What was asked of a node since its last cook.
#[derive(Default)]
struct Asked {
    learn: bool,
    capture: bool,
}

impl BlobTracks {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<NodeId, Entry>> {
        lock(&self.0)
    }

    /// The node takes the first frame after `delay` as the background (a delay gives whoever
    /// clicked time to leave the picture). False when it has not cooked yet.
    pub fn learn(&self, node: NodeId, delay: Duration) -> bool {
        let mut entries = self.lock();
        let Some(e) = entries.get_mut(&node) else { return false };
        e.learn = Some(Instant::now() + delay);
        e.waker.wake();
        true
    }

    /// The node starts a capture. Returns how many it has finished; `None` when it has not cooked
    /// yet.
    pub fn capture(&self, node: NodeId) -> Option<u64> {
        let mut entries = self.lock();
        let e = entries.get_mut(&node)?;
        e.capture = true;
        e.waker.wake();
        Some(e.done)
    }

    /// What the last capture came to (the blobs seen, or why it failed), once more than `before`
    /// are finished.
    pub fn captured(&self, node: NodeId, before: u64) -> Option<Result<usize, String>> {
        let entries = self.lock();
        let e = entries.get(&node)?;
        if e.done > before { e.result.clone() } else { None }
    }

    /// Records what a capture came to.
    fn finished(&self, node: NodeId, result: Result<usize, String>) {
        if let Some(e) = self.lock().get_mut(&node) {
            e.done += 1;
            e.result = Some(result);
        }
    }

    /// Seconds until the node learns, if it is about to.
    pub fn learning_in(&self, node: NodeId) -> Option<f64> {
        let at = self.lock().get(&node)?.learn?;
        Some(at.saturating_duration_since(Instant::now()).as_secs_f64())
    }

    /// Forgets nodes not in `keep`.
    pub fn prune(&self, keep: impl Fn(NodeId) -> bool) {
        self.lock().retain(|id, _| keep(*id));
    }

    /// Registers the node's waker; what was asked and is due.
    fn check_in(&self, node: NodeId, waker: Waker) -> Asked {
        let mut entries = self.lock();
        let e = entries.entry(node).or_insert_with(|| Entry {
            waker: waker.clone(),
            learn: None,
            capture: false,
            done: 0,
            result: None,
        });
        e.waker = waker;
        let learn = e.learn.is_some_and(|at| at <= Instant::now());
        if learn {
            e.learn = None;
        } else if e.learn.is_some() {
            // Nothing else may cook the node when the time comes.
            e.waker.wake();
        }
        Asked { learn, capture: std::mem::take(&mut e.capture) }
    }
}

/// Where a capture stands. The content shows an even light while the channel `light` is 1. The
/// camera sees that light a good while after the channel turned (the output's frame, the
/// projector, the exposure, the way to the computer), so pictures arriving within `wait` count
/// for nothing. Of the pictures after it the first is let go too: it may have been exposed just
/// before the light was complete. The second is the one looked at, and the light goes off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Light {
    #[default]
    Off,
    /// On since the given time. `passed`: a picture after `wait` was let go.
    On { since: f64, passed: bool },
    /// Off again, the picture is on its way back from the GPU.
    Reading,
}

impl Light {
    /// A cook at `now`, `new` when a new picture arrived: whether that picture is to be read, or
    /// that none came in time.
    fn step(&mut self, now: f64, wait: f64, new: bool) -> Step {
        let Light::On { since, passed } = self else { return Step::Nothing };
        let over = now - *since - wait;
        if over < 0.0 {
            return Step::Nothing;
        }
        if new {
            if *passed {
                *self = Light::Reading;
                return Step::Read;
            }
            *passed = true;
        }
        if over > NO_PICTURE {
            *self = Light::Off;
            return Step::GiveUp;
        }
        Step::Nothing
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Nothing,
    Read,
    GiveUp,
}

/// The params an analysis depends on besides the picture.
type Look = (Settings, String, usize);

/// What `mode` `capture` keeps.
#[derive(Default)]
struct Capture {
    light: Light,
    /// The picture read back becomes the background.
    learn: bool,
    /// The trigger was up at the last cook; `None` before the first, where it does not count.
    trigger: Option<bool>,
    /// When the last capture started, or the node its work: `every` counts from here.
    started: Option<f64>,
    /// The time of the last picture looked at.
    looked: Option<f64>,
    /// That picture and how it was looked at, to look again with other params.
    held: Option<(Image, Look)>,
    /// Why the last capture failed.
    problem: Option<String>,
}

struct BlobTrack {
    tracker: Tracker,
    small: TexRing,
    small_background: TexRing,
    view: TexRing,
    pool: ReadPool,
    /// The readback in flight and when its frame arrived.
    pending: Option<(PendingRead, Instant)>,
    /// When the last analysed frame arrived.
    last_frame: Option<Instant>,
    /// The blob id in each slot of `chans`.
    slots: Vec<Option<u64>>,
    outputs: Option<Vec<Data>>,
    /// A param changed since the last frame was taken: the same frame is analysed again, so
    /// a still picture shows the change too.
    redo: bool,
    pass: PassCell,
    capture: Capture,
    /// `mode` at the last cook was `capture`.
    capturing: bool,
    /// The blobs in `outputs`.
    blobs: Vec<Blob>,
    /// What the seconds of a live show count from.
    epoch: Instant,
}

impl BlobTrack {
    fn new() -> Self {
        BlobTrack {
            tracker: Tracker::new(),
            small: TexRing::new(),
            small_background: TexRing::new(),
            view: TexRing::new(),
            pool: ReadPool::default(),
            pending: None,
            last_frame: None,
            slots: Vec::new(),
            outputs: None,
            redo: false,
            pass: PassCell::default(),
            capture: Capture::default(),
            capturing: false,
            blobs: Vec::new(),
            epoch: Instant::now(),
        }
    }
}

fn settings(cx: &CookContext<'_>) -> Result<Settings, CookError> {
    let int = |name: &str| -> Result<usize, CookError> { Ok(usize::try_from(cx.int(name)?).unwrap_or(0)) };
    Ok(Settings {
        detect: if cx.text("detect")? == "bright" { Detect::Bright } else { Detect::Background },
        threshold: cx.float("threshold")? as f32,
        adapt: cx.float("adapt")? as f32,
        open: int("open")?,
        close: int("close")?,
        min_area: (cx.float("min_area")? / 100.0) as f32,
        max_area: (cx.float("max_area")? / 100.0) as f32,
        max_blobs: int("max_blobs")?.max(1),
        reach: cx.float("reach")? as f32,
        hold: cx.float("hold")? as f32,
        looks: cx.text("mode")? == "capture",
    })
}

impl Operator for BlobTrack {
    fn gpu_bytes(&self) -> u64 {
        self.small.bytes() + self.small_background.bytes() + self.view.bytes() + self.pool.bytes()
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let asked =
            cx.resource::<BlobTracks>().map(|t| t.check_in(cx.node(), cx.waker())).unwrap_or_default();
        let capturing = cx.text("mode")? == "capture";
        if capturing != self.capturing {
            // A background learned under the content is none under the even light, nor the other
            // way round.
            self.capturing = capturing;
            self.tracker.forget();
            self.capture = Capture::default();
            self.pending = None;
            self.outputs = None;
        }
        if capturing {
            return self.cook_capture(cx, gpu, &asked);
        }
        if asked.learn {
            self.tracker.learn();
        }
        let src = cx.input_as::<Tex>(0).ok_or_else(|| waiting(cx))?;
        // A readback that never arrives (a lost device) must not stop the node for good. One that
        // arrived late is taken: the picture may stand still, and nothing would ask for another.
        let given_up = |(read, started): &(PendingRead, Instant)| {
            started.elapsed() > stale(cx) && read.state() != ReadState::Ready
        };
        if self.pending.as_ref().is_some_and(given_up) {
            self.pending = None;
            self.redo = true;
        }
        self.redo |= cx.inputs_changed() || cx.params_changed();
        if (cx.first_cook() || self.outputs.is_none() || self.redo) && self.pending.is_none() {
            self.redo = false;
            self.start(cx, gpu, src)?;
        }
        let ready = match &self.pending {
            Some((read, _)) => crate::readback::wait(cx, gpu, read, wait_for(cx)),
            None => ReadState::Waiting,
        };
        match ready {
            ReadState::Ready => {
                if let Some((read, arrived)) = self.pending.take() {
                    let image = image_of(&read, 0);
                    let background = (read.len() > 1).then(|| image_of(&read, 1));
                    self.pool = read.recycle();
                    let image = image.map_err(CookError::failed)?;
                    if let Some(bg) = background {
                        self.tracker.set_background(bg.map_err(CookError::failed)?);
                    }
                    let dt =
                        self.last_frame.map_or(0.0, |t| arrived.saturating_duration_since(t).as_secs_f32());
                    self.last_frame = Some(arrived);
                    let outputs = self.analyse(cx, gpu, &image, dt)?.0;
                    self.outputs = Some(outputs.clone());
                    if self.redo {
                        // The picture or a param changed while this frame was read back: once
                        // more, since the picture may stand still from here on.
                        cx.waker().wake();
                    }
                    return Ok(Cooked::Outputs(outputs));
                }
            }
            ReadState::Failed => {
                self.pending = None;
                return Err(CookError::failed("the GPU could not read the picture back"));
            }
            ReadState::Waiting => {}
        }
        match &self.outputs {
            // The readback in flight wakes the node when it arrives.
            Some(_) => Ok(Cooked::Unchanged),
            None => Err(CookError::Pending),
        }
    }

    fn job_status(&self) -> Option<penumbra_graph::JobStatus> {
        (self.outputs.is_none() && self.pending.is_some())
            .then_some(penumbra_graph::JobStatus::Running { progress: None })
    }

    /// Captures count seconds, and in a recording those of the show.
    fn time_dependent(&self) -> Option<bool> {
        self.capturing.then_some(true)
    }
}

impl BlobTrack {
    /// A cook in `mode` `capture`.
    fn cook_capture(&mut self, cx: &CookContext<'_>, gpu: &Gpu, asked: &Asked) -> Result<Cooked, CookError> {
        // Stepped frames take as long as they take: only the show's clock counts them. In a live
        // show a capture goes on while the show is paused.
        let now = if cx.exact_frames() { cx.time().seconds() } else { self.epoch.elapsed().as_secs_f64() };
        let lit = |c: &Capture| matches!(c.light, Light::On { .. });
        let was_lit = lit(&self.capture);
        let up = cx.float("trigger")? > 0.5;
        let rose = up && self.capture.trigger == Some(false);
        self.capture.trigger = Some(up);
        let every = cx.float("every")?;
        let started = *self.capture.started.get_or_insert(now);
        // The clock can be set back (a show started over): `every` counts anew then.
        if started > now {
            self.capture.started = Some(now);
        }
        let due = every > 0.0 && now - started >= every;
        if asked.learn || ((asked.capture || rose || due) && self.capture.light == Light::Off) {
            // Learning starts over whatever is going on: its picture must be from after the call.
            self.capture.learn = asked.learn;
            self.capture.light = Light::On { since: now, passed: false };
            self.capture.started = Some(now);
            self.pending = None;
        }
        let step = match self.capture.light {
            // The clock was set back under a capture.
            Light::On { since, .. } if since > now => {
                self.capture.light = Light::On { since: now, passed: false };
                Step::Nothing
            }
            _ => {
                let new = cx.input_changed(0) && cx.input(0).is_some();
                self.capture.light.step(now, cx.float("wait")?, new)
            }
        };
        match step {
            Step::Nothing => {}
            Step::Read => {
                let src = cx.input_as::<Tex>(0).ok_or_else(|| waiting(cx))?;
                if let Err(e) = self.start(cx, gpu, src) {
                    self.capture.light = Light::Off;
                    self.failed(cx, "the picture could not be read back");
                    return Err(e);
                }
            }
            Step::GiveUp => {
                self.failed(cx, "no new camera picture came. The blobs are those of the capture before");
            }
        }
        let mut fresh = None;
        if self.capture.light == Light::Reading {
            let ready = match &self.pending {
                Some((read, _)) => crate::readback::wait(cx, gpu, read, wait_for(cx)),
                None => ReadState::Failed,
            };
            let late = self.pending.as_ref().is_some_and(|(_, started)| started.elapsed() > stale(cx));
            match ready {
                ReadState::Ready => {
                    self.capture.light = Light::Off;
                    if let Some((read, _)) = self.pending.take() {
                        fresh = Some(self.take(cx, gpu, read, now)?);
                    }
                }
                ReadState::Waiting if !late => {}
                _ => {
                    self.capture.light = Light::Off;
                    self.pending = None;
                    self.failed(cx, "the picture could not be read back");
                }
            }
        }
        if fresh.is_none() {
            fresh = self.look_again(cx, gpu)?;
        }
        if let Some(problem) = &self.capture.problem {
            cx.warn(format!("the last capture failed: {problem}"));
        }
        if self.capture.light != Light::Off || every > 0.0 {
            // The clock may stand still, and a still picture cooks nothing.
            cx.waker().wake();
        }
        let light = lit(&self.capture);
        if fresh.is_none() && light == was_lit && self.outputs.is_some() {
            return Ok(Cooked::Unchanged);
        }
        let mut outputs = match (fresh, &self.outputs) {
            (Some(o), _) => o,
            (None, Some(o)) => o.clone(),
            // The content binds to `light` before the first capture: black and no blobs.
            (None, None) => {
                self.analyse(cx, gpu, &Image::filled(16, 9, [0.0; 3]), 0.0).map(|(o, _)| o).inspect(|_| {
                    self.tracker.forget();
                })?
            }
        };
        if let Some(c) = outputs.get_mut(2) {
            *c = Data::new(DataKind::Chan, chans(&self.slots, &self.blobs, light, cx.rate().as_f64())?);
        }
        self.outputs = Some(outputs.clone());
        Ok(Cooked::Outputs(outputs))
    }

    /// Notes why a capture came to nothing; the results before it stay.
    fn failed(&mut self, cx: &CookContext<'_>, why: &str) {
        self.capture.problem = Some(why.to_string());
        if let Some(t) = cx.resource::<BlobTracks>() {
            t.finished(cx.node(), Err(why.to_string()));
        }
    }

    /// Looks at the picture `read` brought back, at `now`.
    fn take(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        read: PendingRead,
        now: f64,
    ) -> Result<Vec<Data>, CookError> {
        let image = image_of(&read, 0);
        let wired = (read.len() > 1).then(|| image_of(&read, 1));
        self.pool = read.recycle();
        let image = image.map_err(CookError::failed)?;
        if let Some(bg) = wired {
            self.tracker.set_background(bg.map_err(CookError::failed)?);
        } else if self.capture.learn {
            self.tracker.learn();
        } else if let Some(bg) = self.tracker.background()
            && (bg.width, bg.height) != (image.width, image.height)
        {
            // `size` changed since the background was learned. Learning anew would make what
            // stands there now part of it.
            let bg = bg.resized(image.width, image.height);
            self.tracker.set_background(bg);
        }
        self.capture.learn = false;
        let dt = self.capture.looked.map_or(0.0, |t| (now - t).max(0.0) as f32);
        self.capture.looked = Some(now);
        self.capture.problem = None;
        let (outputs, blobs) = self.analyse(cx, gpu, &image, dt)?;
        self.capture.held = Some((image, look(cx)?));
        if let Some(t) = cx.resource::<BlobTracks>() {
            t.finished(cx.node(), Ok(blobs));
        }
        Ok(outputs)
    }

    /// Looks at the captured picture again when a param of the detection changed since.
    fn look_again(&mut self, cx: &CookContext<'_>, gpu: &Gpu) -> Result<Option<Vec<Data>>, CookError> {
        if !cx.params_changed() {
            return Ok(None);
        }
        let now = look(cx)?;
        if self.capture.held.is_none() {
            // Nothing captured yet: the empty outputs once more, with the params as they are.
            self.outputs = None;
        }
        match self.capture.held.take() {
            Some((image, before)) if before != now => {
                let outputs = self.analyse(cx, gpu, &image, 0.0)?.0;
                self.capture.held = Some((image, now));
                Ok(Some(outputs))
            }
            held => {
                self.capture.held = held;
                Ok(None)
            }
        }
    }

    /// Shrinks the input on the GPU and starts reading it back; the node is woken when it
    /// arrives.
    fn start(&mut self, cx: &CookContext<'_>, gpu: &Gpu, src: &Tex) -> Result<(), CookError> {
        let (w, h) = src.size();
        let width = u32::try_from(cx.int("size")?).unwrap_or(320).clamp(16, w.max(16));
        let height = ((u64::from(width) * u64::from(h)) / u64::from(w.max(1))).clamp(1, 4096) as u32;
        let target = self.small.next(gpu, width, height, BLOB_TRACK)?;
        let pass = self.pass.get(gpu, pass)?;
        pass.render(
            gpu,
            &target,
            &PassInput { inputs: &[Some(src)], seconds: 0.0, frame: 0, param: &|_| None },
        )?;
        // A connected background is shrunk the same way and read back with the frame.
        let background = match cx.input_as::<Tex>(1) {
            Some(bg) => {
                let t = self.small_background.next(gpu, width, height, BLOB_TRACK)?;
                pass.render(
                    gpu,
                    &t,
                    &PassInput { inputs: &[Some(bg)], seconds: 0.0, frame: 0, param: &|_| None },
                )?;
                Some(t)
            }
            None => None,
        };
        let mut textures = vec![&target];
        textures.extend(background.as_ref());
        let waker = cx.waker();
        let read = gpu.read_async_notify(&textures, &mut self.pool, Some(Arc::new(move || waker.wake())))?;
        self.pending = Some((read, Instant::now()));
        Ok(())
    }

    /// The outputs for `image`, `dt` seconds after the one before, and how many blobs it shows.
    fn analyse(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        image: &Image,
        dt: f32,
    ) -> Result<(Vec<Data>, usize), CookError> {
        let mut s = settings(cx)?;
        if cx.input(1).is_some() {
            // The background comes from the input every frame; nothing to adapt.
            s.adapt = 0.0;
        }
        let blobs = self.tracker.update(image, dt, &s);
        let mut bytes = view(cx.text("show")?, image, &self.tracker, &blobs, s.threshold);
        let (w, h) = (image.width as u32, image.height as u32);
        let out = self.view.next(gpu, w, h, BLOB_TRACK)?;
        gpu.write_rgba16f(&out, &mut bytes)?;
        let slots = usize::try_from(cx.int("slots")?).unwrap_or(0);
        assign_slots(&mut self.slots, slots, &blobs);
        let outputs = vec![
            Data::new(DataKind::Tex, out),
            Data::new(DataKind::Table, table(&blobs)?),
            Data::new(DataKind::Chan, chans(&self.slots, &blobs, false, cx.rate().as_f64())?),
        ];
        let count = blobs.len();
        self.blobs = blobs;
        Ok((outputs, count))
    }
}

/// The params of an analysis now.
fn look(cx: &CookContext<'_>) -> Result<Look, CookError> {
    let slots = usize::try_from(cx.int("slots")?).unwrap_or(0);
    Ok((settings(cx)?, cx.text("show")?.to_string(), slots))
}

/// The readback's rows as RGB; the pass made them opaque.
fn image_of(read: &PendingRead, index: usize) -> Result<Image, String> {
    let (w, h) = read.size(index).ok_or("nothing was read back")?;
    let mut data = Vec::with_capacity(w as usize * h as usize);
    let mut halves = Vec::with_capacity(w as usize * 4);
    let mut floats = vec![0f32; w as usize * 4];
    read.rows(index, |row: &[u8]| -> Result<(), String> {
        halves.clear();
        halves.extend(row.as_chunks::<2>().0.iter().map(|b| f16::from_le_bytes(*b)));
        floats.resize(halves.len(), 0.0);
        // The slice conversion uses the CPU's half-float instructions where it has them.
        halves.convert_to_f32_slice(&mut floats);
        data.extend(floats.as_chunks::<4>().0.iter().map(|[r, g, b, _]| [*r, *g, *b]));
        Ok(())
    })
    .map_err(|e| match e {
        penumbra_gpu::RowsError::Gpu(e) => e.to_string(),
        penumbra_gpu::RowsError::Sink(e) => e,
    })?;
    Image::new(w as usize, h as usize, data).ok_or_else(|| "the readback has the wrong size".to_string())
}

/// Keeps each tracked blob in its slot, frees the slots of blobs gone and fills free slots
/// with new blobs, oldest (lowest id) first.
fn assign_slots(slots: &mut Vec<Option<u64>>, count: usize, blobs: &[Blob]) {
    slots.resize(count, None);
    for s in slots.iter_mut() {
        if s.is_some_and(|id| !blobs.iter().any(|b| b.id == id)) {
            *s = None;
        }
    }
    for b in blobs {
        if slots.contains(&Some(b.id)) {
            continue;
        }
        if let Some(free) = slots.iter_mut().find(|s| s.is_none()) {
            *free = Some(b.id);
        }
    }
}

fn table(blobs: &[Blob]) -> Result<Table, Error> {
    let mut rows = Vec::with_capacity(blobs.len() + 1);
    rows.push(COLUMNS.iter().map(|c| c.to_string()).collect());
    for b in blobs {
        let n = |v: f32| format!("{v:.4}");
        rows.push(vec![
            b.id.to_string(),
            n(b.x),
            n(b.y),
            n(b.left),
            n(b.top),
            n(b.width),
            n(b.height),
            format!("{:.5}", b.area),
            format!("{:.2}", b.age),
            n(b.vx),
            n(b.vy),
            n(b.color[0]),
            n(b.color[1]),
            n(b.color[2]),
            format!("{:.2}", b.angle),
            n(b.rect_width),
            n(b.rect_height),
        ]);
    }
    Table::new(rows)
}

fn chans(slots: &[Option<u64>], blobs: &[Blob], light: bool, rate: f64) -> Result<Chans, Error> {
    let mut channels = Vec::with_capacity(2 + SLOT_CHANNELS.len() * slots.len());
    channels.push(Channel { name: Name::new("count")?, samples: vec![blobs.len() as f64] });
    for (i, slot) in slots.iter().enumerate() {
        let b = slot.and_then(|id| blobs.iter().find(|b| b.id == id));
        let n = i + 1;
        let value = |f: fn(&Blob) -> f32| b.map_or(0.0, |b| f64::from(f(b)));
        let values = [
            b.map_or(0.0, |b| b.id as f64),
            value(|b| b.x),
            value(|b| b.y),
            value(|b| b.area),
            value(|b| b.angle),
            value(|b| b.rect_width),
            value(|b| b.rect_height),
        ];
        for (name, v) in SLOT_CHANNELS.iter().zip(values) {
            channels.push(Channel { name: Name::new(&format!("{name}{n}"))?, samples: vec![v] });
        }
    }
    channels.push(Channel { name: Name::new("light")?, samples: vec![f64::from(u8::from(light))] });
    Chans::new(rate, channels)
}

/// A colour per id, bright and far apart for neighbouring ids (golden-ratio hues).
fn id_color(id: u64) -> [f32; 3] {
    let hue = ((id as f64 * 0.618_034) % 1.0) as f32 * 6.0;
    let x = 1.0 - ((hue % 2.0) - 1.0).abs();
    match hue as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

/// The `out` picture as half-float RGBA rows.
fn view(show: &str, image: &Image, tracker: &Tracker, blobs: &[Blob], threshold: f32) -> Vec<u8> {
    let (w, h) = (image.width, image.height);
    let mask = tracker.mask();
    let value = tracker.value();
    let mut pixels: Vec<[f32; 3]> = match show {
        "mask" => mask.data.iter().map(|m| [f32::from(*m); 3]).collect(),
        "difference" => {
            let scale = 0.5 / threshold.max(1e-4);
            value.iter().map(|v| [(v * scale).clamp(0.0, 1.0); 3]).collect()
        }
        "background" => tracker.background().map_or_else(|| image.data.clone(), |b| b.data.clone()),
        _ => {
            let mut px: Vec<[f32; 3]> = image
                .data
                .iter()
                .zip(&mask.data)
                .map(|(c, m)| if *m != 0 { *c } else { c.map(|v| v * 0.3) })
                .collect();
            for b in blobs {
                outline(&mut px, w, h, b, id_color(b.id));
            }
            px
        }
    };
    pixels.resize(w * h, [0.0; 3]);
    let floats: Vec<f32> = pixels.iter().flat_map(|c| [c[0], c[1], c[2], 1.0]).collect();
    let mut halves = vec![f16::ZERO; floats.len()];
    halves.convert_from_f32_slice(&floats);
    halves.iter().flat_map(|h| h.to_le_bytes()).collect()
}

/// The blob's box, dimmer the turned rectangle that stands for it, and a cross at its centre.
fn outline(px: &mut [[f32; 3]], w: usize, h: usize, b: &Blob, color: [f32; 3]) {
    let to_px = |v: f32, n: usize| ((v * n as f32).max(0.0) as usize).min(n.saturating_sub(1));
    let (x0, y0) = (to_px(b.left, w), to_px(b.top, h));
    let (x1, y1) = (to_px(b.left + b.width, w), to_px(b.top + b.height, h));
    turned(px, w, h, b, color.map(|c| c * 0.45));
    let mut set = |x: usize, y: usize| {
        if let Some(p) = px.get_mut(y * w + x) {
            *p = color;
        }
    };
    for x in x0..=x1 {
        set(x, y0);
        set(x, y1);
    }
    for y in y0..=y1 {
        set(x0, y);
        set(x1, y);
    }
    let (cx, cy) = (to_px(b.x, w), to_px(b.y, h));
    for d in 0..4usize {
        set(cx.saturating_sub(d), cy);
        set((cx + d).min(w.saturating_sub(1)), cy);
        set(cx, cy.saturating_sub(d));
        set(cx, (cy + d).min(h.saturating_sub(1)));
    }
}

/// The outline of the blob's turned rectangle.
fn turned(px: &mut [[f32; 3]], w: usize, h: usize, b: &Blob, color: [f32; 3]) {
    let (fw, fh) = (w as f32, h as f32);
    let (s, c) = b.angle.to_radians().sin_cos();
    let (along, across) = (0.5 * b.rect_width * fw, 0.5 * b.rect_height * fh);
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0f32]].map(|[u, v]| {
        let (u, v) = (u * along, v * across);
        [b.x * fw + c * u + s * v, b.y * fh - s * u + c * v]
    });
    let ends = corners.iter().zip(corners.iter().cycle().skip(1));
    for ([x0, y0], [x1, y1]) in ends {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).ceil().clamp(1.0, 8192.0);
        for i in 0..=steps as usize {
            let t = i as f32 / steps;
            let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
            if x >= 0.0
                && y >= 0.0
                && x < fw
                && y < fh
                && let Some(p) = px.get_mut(y as usize * w + x as usize)
            {
                *p = color;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(id: u64) -> Blob {
        Blob {
            id,
            x: 0.5,
            y: 0.5,
            left: 0.4,
            top: 0.4,
            width: 0.2,
            height: 0.2,
            area: 0.04,
            angle: 30.0,
            rect_width: 0.2,
            rect_height: 0.1,
            color: [1.0; 3],
            age: 0.0,
            vx: 0.0,
            vy: 0.0,
        }
    }

    #[test]
    fn slots_stay_with_their_blob() {
        let mut slots = Vec::new();
        assign_slots(&mut slots, 3, &[blob(1), blob(2)]);
        assert_eq!(slots, [Some(1), Some(2), None]);
        assign_slots(&mut slots, 3, &[blob(2), blob(5)]);
        assert_eq!(slots, [Some(5), Some(2), None], "2 keeps slot 2, 5 takes the free slot 1");
        assign_slots(&mut slots, 1, &[blob(2), blob(5)]);
        assert_eq!(slots, [Some(5)]);
    }

    #[test]
    fn table_and_chans_have_their_columns() {
        let t = table(&[blob(3)]).unwrap();
        assert_eq!(t.rows()[0], COLUMNS.map(String::from));
        assert_eq!(t.rows()[1][0], "3");
        let c = chans(&[Some(3), None], &[blob(3)], true, 60.0).unwrap();
        assert_eq!(c.value(Some("count")), Some(1.0));
        assert_eq!(c.value(Some("x1")), Some(0.5));
        assert_eq!(c.value(Some("id2")), Some(0.0));
        assert_eq!(c.value(Some("light")), Some(1.0));
        assert_eq!((c.value(Some("angle1")), c.value(Some("angle2"))), (Some(30.0), Some(0.0)));
    }

    #[test]
    fn a_capture_looks_at_the_second_picture_after_the_wait() {
        let mut l = Light::On { since: 10.0, passed: false };
        // Pictures within the wait count for nothing, however many come.
        for now in [10.0, 10.1, 10.2, 10.24] {
            assert_eq!(l.step(now, 0.25, true), Step::Nothing);
            assert_eq!(l, Light::On { since: 10.0, passed: false });
        }
        assert_eq!(l.step(10.25, 0.25, false), Step::Nothing);
        assert_eq!(l.step(10.26, 0.25, true), Step::Nothing);
        assert_eq!(l.step(10.27, 0.25, false), Step::Nothing);
        assert_eq!(l.step(10.29, 0.25, true), Step::Read);
        assert_eq!(l, Light::Reading);
        // A camera that stands still ends the capture instead of an old picture being used.
        let mut l = Light::On { since: 10.0, passed: false };
        assert_eq!(l.step(12.2, 0.25, false), Step::Nothing);
        assert_eq!(l.step(12.3, 0.25, false), Step::GiveUp);
        assert_eq!(l, Light::Off);
        assert_eq!(l.step(20.0, 0.25, true), Step::Nothing);
    }

    #[test]
    fn the_view_has_the_picture_size() {
        let img = Image::filled(20, 10, [0.5; 3]);
        let tracker = Tracker::new();
        for show in ["overlay", "mask", "difference", "background"] {
            assert_eq!(view(show, &img, &tracker, &[blob(1)], 0.1).len(), 20 * 10 * 8, "{show}");
        }
    }
}
