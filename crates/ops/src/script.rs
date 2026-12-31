//! `script.python`: a Python script turning chans, tables and pictures into chans, a table, a
//! picture and a mesh. The Python side lives in `penumbra-script` and `pyhost`; this is the node.
//!
//! The script comes from `code` or, when set, from `file` (hot reloaded). Loading runs in a job,
//! so a slow import costs the show nothing; a version that fails to load leaves the last good
//! one running, with the error as a warning. Calls run on the cook thread, for at most
//! `timeout`; one stopped by the watchdog runs again after a pause that grows, and stays stopped
//! after several timeouts in a row until its code or `timeout` changes (see `retry`). Its module
//! stays loaded, so its globals are as the interrupted call left them.
//!
//! Pictures and meshes are numpy arrays on the Python side. A picture input is read back from
//! the GPU when its source made a new one, before the call (the cook waits a few milliseconds
//! for it, else the node cooks again once it is there, as `tex.blob_track` does). Python keeps
//! the array, so an unchanged picture crosses once. The `picture` and `mesh` outputs are made
//! only while something reads them, and hold the last one the script set.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use half::f16;
use half::slice::HalfFloatSliceExt;
use penumbra_core::{Chans, Curve, Error, ParamSpec, Table, Unit, Value};
use penumbra_gpu::geo::Model;
use penumbra_gpu::{Geo, PendingRead, ReadPool, ReadState, Tex, TexRing};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, FileWatch, FnNodeType, JobStatus, NodeDesc,
    NodeTypes, Operator,
};
use penumbra_mesh::{Material, Mesh, Range, Vertex};
use penumbra_script::{Call, InPicture, Load, Loaded, OutMesh, OutPicture, PictureArg, Samples, ScriptError};

mod prints;
mod retry;

use prints::Prints;
use retry::Timeouts;

/// The node's own params; a script's `PARAMS` may not reuse these names.
const FIXED: &[&str] = &["file", "code", "cook", "timeout", "values"];

/// The first picture input (`tex0`), after the chan and table inputs.
const TEX0: usize = 4;
/// Picture inputs.
const PICTURES: usize = 2;
/// The `picture` and `mesh` outputs.
const PICTURE: usize = 2;
const MESH: usize = 3;
/// Most pixels of a picture input: reading back more every frame would cost the show more
/// than the script. 2048 x 2048, so 1080p fits.
const MAX_IN_PIXELS: u64 = 1 << 22;
/// How long a cook waits for the readback of its picture inputs: a late one makes the call a
/// frame later rather than holding up the frame; up to [`STALE`] while the clock waits for
/// every frame.
const WAIT: Duration = Duration::from_millis(4);
/// A readback older than this is given up.
const STALE: Duration = Duration::from_secs(2);
const LABEL: &str = "script.python";

/// How the node's error starts while there is no Python to run.
pub const NO_PYTHON: &str = "Python is not available";

/// When the node recooks: `auto` every frame if the code mentions `time` or `frame`, else when
/// an input or a param changes; `every frame`; `on change`.
const COOK_MODES: [&str; 3] = ["auto", "every frame", "on change"];

/// Largest script file read.
const MAX_SOURCE_BYTES: u64 = 1 << 20;

/// What a new script node holds: a working example that explains the interface.
pub const DEFAULT_CODE: &str = r#"# cook(cx) runs when an input or a param changes, and every frame
# if the script mentions `time` or `frame` (the node's `cook` param decides otherwise).
# In:  cx.chans[0], cx.chans[1]   channels (name -> list of samples) or None
#      cx.tables[0], cx.tables[1] rows of text cells, or None
#      cx.pictures[0], cx.pictures[1] read-only numpy arrays (height, width, 4), or None
#      cx.params (the values of PARAMS), cx.time, cx.frame, cx.rate
# Out: cx.out[name] = a number or a list, cx.table.append([cells]), cx.warn(text)
#      cx.picture = an array, cx.mesh = dict(positions=..., indices=...) (numpy)

PARAMS = {"gain": (1.0, 0.0, 2.0)}

def cook(cx):
    a = cx.chans[0]
    cx.out["value"] = (a.value() if a else 0.0) * cx.params["gain"]
"#;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "script.python",
            "Runs Python code on channels, tables or pictures. Your `cook(cx)` function can produce channels, a table, a picture and a mesh.",
        )
        .param(
            ParamSpec::file("file", &["py"])
                .doc("A .py file used instead of `code`, relative to the project; reloads when saved"),
        )
        .param(
            ParamSpec::choice("cook", &COOK_MODES)
                .doc("When cook(cx) runs")
                .choice_doc("auto", "every frame if the code mentions `time` or `frame`, else as on change")
                .choice_doc("every frame", "every frame, for scripts that keep changing on their own")
                .choice_doc("on change", "only when an input or a param changes"),
        )
        .param(
            ParamSpec::float("timeout", 0.1)
                .clamp(0.001, 10.0)
                .range(0.01, 1.0)
                .curve(Curve::Log)
                .unit(Unit::Seconds)
                .doc("A call running longer than this is stopped. The node tries again after 1 s, then after longer and longer pauses. After 5 timeouts in a row it stays stopped until the script or `timeout` changes"),
        )
        .param(ParamSpec::text("code", DEFAULT_CODE).lines(14).code().doc("The script while `file` is empty"))
        .param(
            ParamSpec::choice("values", &["color", "data"])
                .doc("How the numbers in `cx.picture` and `cx.pictures` relate to the colours")
                .choice_doc(
                    "color",
                    "a picture: uint8 is sRGB (0 to 255), float is linear (0 to 1), alpha straight; inputs come as linear floats with straight alpha",
                )
                .choice_doc("data", "every channel as stored, for maps, positions and masks: no sRGB, no alpha applied"),
        )
        .input("chan0", DataKind::Chan)
        .input("chan1", DataKind::Chan)
        .input("table0", DataKind::Table)
        .input("table1", DataKind::Table)
        .input("tex0", DataKind::Tex)
        .input("tex1", DataKind::Tex)
        .describe_input("tex0", "A picture for cx.pictures[0] (read-only), read back to the CPU whenever the node before it makes a new one; at most 2048 x 2048 pixels, so shrink larger ones first")
        .describe_input("tex1", "A picture for cx.pictures[1], as tex0")
        .output("out", DataKind::Chan)
        .output("table", DataKind::Table)
        .output("picture", DataKind::Tex)
        .output("mesh", DataKind::Geo)
        .lazy_output("picture")
        .lazy_output("mesh")
        .describe_output("out", "The channels cook(cx) returns")
        .describe_output("table", "The table cook(cx) returns; bind a text or a choice param to one of its cells")
        .describe_output("picture", "The picture cook(cx) puts in cx.picture; holds the last one until the script sets another")
        .describe_output("mesh", "The mesh cook(cx) puts in cx.mesh; holds the last one until the script sets another")
        .extra_params(),
        || Box::new(Script::new()) as Box<dyn Operator>,
    ))
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Code(String),
    File(PathBuf),
}

struct Script {
    /// This node's module slot in the interpreter.
    key: u64,
    /// The load started last.
    generation: u64,
    /// The load to start again, by its generation (0: none): it was refused because another
    /// script held Python past its limit, which has ended since.
    load_again: Arc<AtomicU64>,
    slot: AsyncSlot<Loaded>,
    /// The import of numpy for a call that needs it.
    numpy: AsyncSlot<()>,
    /// The version the node runs, and its generation.
    current: Option<Loaded>,
    running: Option<u64>,
    source: Option<Source>,
    watch: Option<FileWatch>,
    /// Stopped by the watchdog.
    stopped: Option<Stopped>,
    timeouts: Timeouts,
    prints: Prints,
    /// The `cook` param as last seen: `Some(true)` every frame, `Some(false)` on change, `None`
    /// as the code says.
    every_frame: Option<bool>,
    /// The picture inputs as last read back.
    pictures: [Option<ReadPicture>; PICTURES],
    /// The generation the next picture read back gets.
    next_generation: u64,
    /// The generation of each input the Python side holds.
    sent: [Option<u64>; PICTURES],
    pending: Option<Pending>,
    pool: ReadPool,
    /// The `picture` output's textures, the last picture made, and the empty picture shown
    /// before the script sets one.
    ring: TexRing,
    picture: Option<Data>,
    blank: Option<Tex>,
    /// The last mesh made.
    mesh: Option<(Data, Arc<Model>)>,
    /// The last table made. Like the picture and the mesh it is handed out again while the
    /// script makes no other, so the nodes behind it rest.
    table: Option<Data>,
    /// What the last call showed, its warnings or its error: shown again while a readback is
    /// on its way.
    last: Option<Result<Vec<String>, String>>,
    /// The node failed for lack of a Python and has asked to be woken when one is chosen.
    waits_for_python: bool,
}

/// A script stopped by the watchdog.
struct Stopped {
    /// What the node shows.
    message: String,
    /// The `timeout` it ran into.
    at: f64,
    until: Until,
}

/// What a stopped script waits for.
enum Until {
    /// The end of the pause before the next try.
    Pause(Instant),
    /// The call ignored the watchdog and still holds Python. It began at the first time; the
    /// second is set once it has returned, and the pause starts there.
    Returned(Instant, Arc<OnceLock<Instant>>),
    /// Too many timeouts in a row: only a new version or another `timeout`.
    Changed,
}

/// A picture input as read back: what the script gets, the input's result it was read from,
/// and whether it was read as data.
struct ReadPicture {
    picture: InPicture,
    source: Data,
    data: bool,
}

/// A readback in flight: the inputs it holds, with the results they had, and when it started.
struct Pending {
    read: PendingRead,
    inputs: Vec<(usize, Data)>,
    started: Instant,
}

impl Script {
    fn new() -> Self {
        Self {
            key: penumbra_script::host().new_key(),
            generation: 0,
            load_again: Arc::default(),
            slot: AsyncSlot::new(),
            numpy: AsyncSlot::new(),
            current: None,
            running: None,
            source: None,
            watch: None,
            stopped: None,
            timeouts: Timeouts::default(),
            prints: Prints::default(),
            every_frame: None,
            pictures: [None, None],
            next_generation: 1,
            sent: [None; PICTURES],
            pending: None,
            pool: ReadPool::default(),
            ring: TexRing::new(),
            picture: None,
            blank: None,
            mesh: None,
            table: None,
            last: None,
            waits_for_python: false,
        }
    }

    /// Whether input `i` holds a read of `source` in the current mode.
    fn fresh(&self, i: usize, source: &Data, data: bool) -> bool {
        self.pictures.get(i).and_then(Option::as_ref).is_some_and(|r| r.source.same(source) && r.data == data)
    }

    /// Takes the finished readback into `self.pictures`, each with a new generation.
    fn take_read(&mut self, data: bool) -> Result<(), CookError> {
        let Some(pending) = self.pending.take() else { return Ok(()) };
        let mut result = Ok(());
        for (k, (i, source)) in pending.inputs.iter().enumerate() {
            match picture_of(&pending.read, k, data, self.next_generation) {
                Ok(picture) => {
                    self.next_generation += 1;
                    if let Some(slot) = self.pictures.get_mut(*i) {
                        *slot = Some(ReadPicture { picture, source: source.clone(), data });
                    }
                }
                Err(e) => result = Err(e),
            }
        }
        self.pool = pending.read.recycle();
        result.map_err(CookError::failed)
    }

    /// Makes `self.pictures` hold the connected picture inputs as they are now. `false` while a
    /// readback is still on its way (its waker brings the node back). An input counts as
    /// changed when its upstream node made a new result, whatever happens on the other inputs.
    fn read_pictures(&mut self, cx: &CookContext<'_>, data: bool) -> Result<bool, CookError> {
        let current: Vec<(usize, Data)> = (0..PICTURES)
            .filter_map(|i| cx.input(TEX0 + i).filter(|d| d.get::<Tex>().is_some()).map(|d| (i, d.clone())))
            .collect();
        for (i, p) in self.pictures.iter_mut().enumerate() {
            if !current.iter().any(|(k, _)| *k == i) {
                *p = None;
            }
        }
        if current.is_empty() {
            self.pending = None;
            self.pool.clear();
            return Ok(true);
        }
        let gpu = crate::gpu(cx)?;
        // One that arrived late is taken: reading the pictures again could take as long.
        let given_up = |p: &Pending| p.started.elapsed() > STALE && p.read.state() != ReadState::Ready;
        if self.pending.as_ref().is_some_and(given_up) {
            self.pending = None;
        }
        let exact = cx.exact_frames();
        let wait = if exact { STALE } else { WAIT };
        let mut waited = false;
        if let Some(p) = &self.pending {
            // A readback of results since replaced is only waited for while every frame counts.
            let current_read = p.inputs.iter().all(|(i, d)| current.iter().any(|(k, c)| k == i && c.same(d)));
            let state = if current_read || exact {
                waited = true;
                crate::readback::wait(cx, gpu, &p.read, wait)
            } else {
                p.read.state()
            };
            match state {
                ReadState::Ready => self.take_read(data)?,
                ReadState::Failed => {
                    self.pending = None;
                    return Err(CookError::failed("the GPU could not read the input picture back"));
                }
                ReadState::Waiting => return Ok(false),
            }
        }
        let stale: Vec<(usize, Data)> =
            current.iter().filter(|(i, d)| !self.fresh(*i, d, data)).cloned().collect();
        if stale.is_empty() {
            return Ok(true);
        }
        let mut textures = Vec::with_capacity(stale.len());
        for (i, d) in &stale {
            let Some(tex) = d.get::<Tex>() else { continue };
            let (w, h) = tex.size();
            if u64::from(w) * u64::from(h) > MAX_IN_PIXELS {
                return Err(CookError::failed(format!(
                    "tex{i}: {w} x {h} pixels is more than a script reads (2048 x 2048); shrink it first, with tex.resolution or tex.fit"
                )));
            }
            textures.push(tex);
        }
        let waker = cx.waker();
        let read = gpu.read_async_notify(&textures, &mut self.pool, Some(Arc::new(move || waker.wake())))?;
        self.pending = Some(Pending { read, inputs: stale, started: Instant::now() });
        // One wait per cook outside exact frames: a second one would hold up the frame twice.
        if waited && !exact {
            return Ok(false);
        }
        let Some(p) = &self.pending else { return Ok(false) };
        match crate::readback::wait(cx, gpu, &p.read, wait) {
            ReadState::Ready => {
                self.take_read(data)?;
                Ok(current.iter().all(|(i, d)| self.fresh(*i, d, data)))
            }
            ReadState::Failed => {
                self.pending = None;
                Err(CookError::failed("the GPU could not read the input picture back"))
            }
            ReadState::Waiting => Ok(false),
        }
    }

    /// Calls the script and makes the outputs; warnings go to `warnings`. Calls again with every
    /// picture's bytes when Python no longer holds one it was only named.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        cx: &CookContext<'_>,
        time: Option<(f64, i64)>,
        params: &BTreeMap<String, Value>,
        timeout: f64,
        data: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Cooked, CookError> {
        let host = penumbra_script::host();
        let name = cx.def().name.to_string();
        let mut resent = false;
        let started = Instant::now();
        let result = loop {
            let sent = self.sent;
            let pictures = self
                .pictures
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    r.as_ref().map(|r| PictureArg {
                        picture: &r.picture,
                        send: sent.get(i).copied().flatten() != Some(r.picture.generation),
                    })
                })
                .collect();
            let call = Call {
                key: self.key,
                generation: self.running.unwrap_or(0),
                time,
                rate: cx.rate().as_f64(),
                params,
                chans: vec![cx.input_as::<Chans>(0), cx.input_as::<Chans>(1)],
                tables: vec![cx.input_as::<Table>(2), cx.input_as::<Table>(3)],
                pictures,
                want_picture: cx.output_wanted(PICTURE),
                want_mesh: cx.output_wanted(MESH),
            };
            let waker = cx.waker();
            let r = host.call(&name, &call, Duration::from_secs_f64(timeout), Box::new(move || waker.wake()));
            match r {
                Err(ScriptError::Resend) if !resent => {
                    resent = true;
                    self.sent = [None; PICTURES];
                }
                r => break r,
            }
        };
        // What Python holds now: the pictures of a call that went through; after a failure,
        // nothing for sure.
        self.sent = match &result {
            Ok(_) => std::array::from_fn(|i| {
                self.pictures.get(i).and_then(Option::as_ref).map(|r| r.picture.generation)
            }),
            Err(_) => [None; PICTURES],
        };
        if matches!(result, Ok(_) | Err(ScriptError::Script(_))) {
            let before = self.timeouts.in_time();
            if before > 0 {
                log::info!("{name}: runs again (timeouts in a row before: {before})");
            }
        }
        match result {
            Ok(out) => {
                warnings.extend(out.warnings);
                self.prints.log(&name, &out.printed, out.left_out);
                let picture = self.picture_output(cx, out.picture, data, warnings)?;
                let mesh = self.mesh_output(cx, out.mesh, warnings)?;
                let table = match &self.table {
                    Some(last) if last.get::<Table>() == Some(&out.table) => last.clone(),
                    _ => self.table.insert(Data::new(DataKind::Table, out.table)).clone(),
                };
                Ok(Cooked::Outputs(vec![Data::new(DataKind::Chan, out.chans), table, picture, mesh]))
            }
            // Something else runs in Python right now; the waker brings this node back.
            Err(ScriptError::Busy) => Err(CookError::Pending),
            // The end of the job brings this node back.
            Err(ScriptError::NeedsNumpy) => {
                if !self.numpy.busy() {
                    self.numpy.start(cx.spawn(move |job| {
                        let host = penumbra_script::host();
                        host.load_numpy(&name, &|| job.cancelled()).map_err(|e| e.to_string())
                    }));
                }
                Err(CookError::Pending)
            }
            Err(e @ ScriptError::Timeout(_)) => {
                let now = Instant::now();
                Err(CookError::failed(self.pause(cx, &e.to_string(), timeout, now - started, now)))
            }
            Err(e @ ScriptError::Hung(_)) => {
                let returned = Arc::new(OnceLock::new());
                let (set, waker) = (returned.clone(), cx.waker());
                host.wake_when_unstuck(Box::new(move || {
                    set.set(Instant::now()).ok();
                    waker.wake();
                }));
                let message = e.to_string();
                let until = Until::Returned(started, returned);
                self.stopped = Some(Stopped { message: message.clone(), at: timeout, until });
                Err(CookError::failed(message))
            }
            Err(e) => Err(CookError::failed(e.to_string())),
        }
    }

    /// Stops the script after a call that held Python for `held`, until `now`, and failed with
    /// `error`: for a pause, or for good after too many in a row. The message to show.
    fn pause(
        &mut self,
        cx: &CookContext<'_>,
        error: &str,
        timeout: f64,
        held: Duration,
        now: Instant,
    ) -> String {
        let (message, until) = match self.timeouts.timed_out(held, now) {
            Some(pause) => {
                let waker = cx.waker();
                penumbra_script::host().wake_in(pause, Box::new(move || waker.wake()));
                let message = format!(
                    "{error}; tries again after a pause of {} (timeout {} in a row, at {} the node stays stopped)",
                    retry::spoken(pause),
                    self.timeouts.in_a_row(),
                    retry::TRIES
                );
                (message, Until::Pause(now + pause))
            }
            None => (
                format!(
                    "{error}; {} timeouts in a row, so the node stays stopped until the script or `timeout` changes",
                    retry::TRIES
                ),
                Until::Changed,
            ),
        };
        self.stopped = Some(Stopped { message: message.clone(), at: timeout, until });
        message
    }

    /// What to show if the script is stopped and may not run yet.
    fn still_stopped(&mut self, cx: &CookContext<'_>, timeout: f64) -> Option<String> {
        let stopped = self.stopped.take()?;
        if stopped.at != timeout {
            self.timeouts = Timeouts::default();
            return None;
        }
        match &stopped.until {
            Until::Pause(end) if Instant::now() >= *end => return None,
            Until::Returned(began, returned) => {
                if let Some(at) = returned.get() {
                    let held = at.saturating_duration_since(*began);
                    let error =
                        format!("a call held Python for {:.1} s and ignored the timeout", held.as_secs_f64());
                    return Some(self.pause(cx, &error, timeout, held, *at));
                }
            }
            Until::Pause(_) | Until::Changed => {}
        }
        let message = stopped.message.clone();
        self.stopped = Some(stopped);
        Some(message)
    }

    /// The `picture` output: `made` uploaded if the script set one, else the last picture.
    fn picture_output(
        &mut self,
        cx: &CookContext<'_>,
        made: Option<OutPicture>,
        data: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Data, CookError> {
        if !cx.output_wanted(PICTURE) {
            return Ok(Data::skipped(DataKind::Tex));
        }
        let gpu = crate::gpu(cx)?;
        if let Some(p) = made {
            let mut bytes = rgba16f(&p, data);
            let tex = self.ring.next(gpu, p.width, p.height, LABEL)?;
            gpu.write_rgba16f(&tex, &mut bytes)?;
            self.picture = Some(Data::new(DataKind::Tex, tex));
        }
        if let Some(d) = &self.picture {
            return Ok(d.clone());
        }
        warnings.push("cook(cx) set no cx.picture yet; the `picture` output is empty".into());
        let blank = match &self.blank {
            Some(t) => t.clone(),
            None => {
                let t = gpu.upload_rgba16f(1, 1, &mut [0; 8], LABEL)?;
                self.blank = Some(t.clone());
                t
            }
        };
        Ok(Data::new(DataKind::Tex, blank))
    }

    /// The `mesh` output: `made` uploaded if the script set one, else the last mesh.
    fn mesh_output(
        &mut self,
        cx: &CookContext<'_>,
        made: Option<OutMesh>,
        warnings: &mut Vec<String>,
    ) -> Result<Data, CookError> {
        if !cx.output_wanted(MESH) {
            return Ok(Data::skipped(DataKind::Geo));
        }
        if let Some(m) = made {
            let gpu = crate::gpu(cx)?;
            let mesh = mesh_of(m).map_err(|e| CookError::failed(format!("cx.mesh: {e}")))?;
            let (model, _) = Model::upload(gpu, mesh, LABEL)?;
            let model = Arc::new(model);
            self.mesh = Some((Data::new(DataKind::Geo, Geo::single(model.clone())), model));
        }
        match &self.mesh {
            Some((d, _)) => Ok(d.clone()),
            None => {
                warnings.push("cook(cx) set no cx.mesh yet; the `mesh` output is empty".into());
                Ok(Data::new(DataKind::Geo, Geo::default()))
            }
        }
    }

    fn start_load(&mut self, cx: &CookContext<'_>, source: &Source) {
        self.generation += 1;
        let (key, generation, running) = (self.key, self.generation, self.running);
        let source = source.clone();
        let (label, folder) = match &source {
            Source::Code(_) => (cx.def().name.to_string(), cx.resolve_path(".").ok()),
            Source::File(p) => (
                p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
                p.parent().map(PathBuf::from),
            ),
        };
        let (again, waker) = (self.load_again.clone(), cx.waker());
        self.slot.start(cx.spawn(move |job| {
            let text = match &source {
                Source::Code(code) => code.clone(),
                Source::File(p) => {
                    let len = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?.len();
                    if len > MAX_SOURCE_BYTES {
                        return Err(format!("{}: {len} bytes is too large for a script", p.display()));
                    }
                    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?
                }
            };
            let load =
                Load { key, generation, running, source: &text, label: &label, folder: folder.as_deref() };
            let host = penumbra_script::host();
            let loaded = host.load(&load, &|| job.cancelled()).map_err(|e| {
                if matches!(e, ScriptError::Stuck(_)) {
                    host.wake_when_unstuck(Box::new(move || {
                        again.fetch_max(generation, Ordering::AcqRel);
                        waker.wake();
                    }));
                }
                e.to_string()
            })?;
            #[cfg(test)]
            tests::loaded_in_python(&text);
            if let Some(p) = loaded.params.iter().find(|p| FIXED.contains(&p.name.as_str())) {
                return Err(format!("PARAMS: `{}` is a param of the node itself; pick another name", p.name));
            }
            Prints::default().log(&label, &loaded.printed, loaded.left_out);
            Ok(loaded)
        }));
    }

    /// The values of the script's declared params, checked against its declaration.
    fn params(cx: &CookContext<'_>, current: &Loaded) -> BTreeMap<String, Value> {
        for name in cx.def().params.keys() {
            let name = name.as_str();
            if !FIXED.contains(&name) && !current.params.iter().any(|p| p.name == name) {
                cx.warn(format!("the script declares no param `{name}`"));
            }
        }
        current
            .params
            .iter()
            .map(|spec| {
                let value = match cx.param(&spec.name).map(|v| spec.check(v)) {
                    Some(Ok(v)) => v,
                    Some(Err(e)) => {
                        cx.warn(format!("{e}; using the default"));
                        spec.default.clone()
                    }
                    None => spec.default.clone(),
                };
                (spec.name.clone(), value)
            })
            .collect()
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        self.prints.start_over();
        penumbra_script::host().forget(self.key);
    }
}

impl Operator for Script {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let host = penumbra_script::host();
        if let Some(e) = host.missing() {
            if !self.waits_for_python {
                self.waits_for_python = true;
                let waker = cx.waker();
                host.wake_on_install(Box::new(move || waker.wake()));
            }
            return Err(CookError::failed(format!("{NO_PYTHON}: {e}")));
        }
        self.waits_for_python = false;
        self.numpy.poll();
        if self.slot.poll() {
            self.current = self.slot.latest().cloned();
            // A slot holds the newest load only.
            self.running = Some(self.generation);
            self.stopped = None;
            self.timeouts = Timeouts::default();
            self.prints.start_over();
        }
        let file = cx.text("file")?.trim();
        let source = if file.is_empty() {
            Source::Code(cx.text("code")?.to_string())
        } else {
            Source::File(cx.resolve_path(file)?)
        };
        let changed_on_disk = self.watch.as_ref().is_some_and(FileWatch::take_changed);
        let again = self.load_again.swap(0, Ordering::AcqRel) == self.generation;
        if self.source.as_ref() != Some(&source) || changed_on_disk || again {
            self.watch = match &source {
                Source::File(p) if self.watch.as_ref().is_some_and(|w| w.path() == p) => self.watch.take(),
                Source::File(p) => Some(cx.watch_file(p)),
                Source::Code(_) => None,
            };
            self.start_load(cx, &source);
            self.source = Some(source);
        }

        if self.current.is_none() {
            return Err(match self.slot.error() {
                Some(e) => CookError::failed(e),
                None => CookError::Pending,
            });
        }
        if let Some(e) = self.slot.error() {
            cx.warn(format!("{e}\n(running the last version that loaded)"));
        }
        let timeout = cx.float("timeout")?;
        if self.stopped.is_some() && self.slot.busy() {
            // A new version on its way gets its chance once loaded.
            return Err(CookError::Pending);
        }
        if let Some(message) = self.still_stopped(cx, timeout) {
            return Err(CookError::failed(message));
        }
        let Some(current) = &self.current else { return Err(CookError::Pending) };

        let params = Self::params(cx, current);
        self.every_frame = match cx.text("cook")? {
            "every frame" => Some(true),
            "on change" => Some(false),
            _ => None,
        };
        // The time goes to a script that cooks every frame or reads it; one that reads it but
        // cooks on change sees the time of its last cook.
        let time = (current.uses_time || self.every_frame == Some(true)).then(|| {
            let t = cx.time();
            (t.seconds(), t.frame)
        });
        let data = cx.text("values")? == "data";
        if !self.read_pictures(cx, data)? {
            // While the readback is on its way the node shows what the last call showed.
            return match &self.last {
                Some(Ok(warnings)) => {
                    for w in warnings {
                        cx.warn(w.clone());
                    }
                    Ok(Cooked::Unchanged)
                }
                Some(Err(e)) => Err(CookError::failed(e.clone())),
                None => Err(CookError::Pending),
            };
        }
        let mut warnings = Vec::new();
        let result = self.run(cx, time, &params, timeout, data, &mut warnings);
        for w in &warnings {
            cx.warn(w.clone());
        }
        match &result {
            Ok(_) => self.last = Some(Ok(warnings)),
            Err(CookError::Failed(e)) => self.last = Some(Err(e.clone())),
            Err(CookError::Pending) => {}
        }
        result
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(if self.numpy.busy() { self.numpy.status() } else { self.slot.status() })
    }

    fn gpu_bytes(&self) -> u64 {
        let tex = self.ring.bytes() + self.blank.as_ref().map_or(0, Tex::bytes);
        tex + self.pool.bytes() + self.mesh.as_ref().map_or(0, |(_, m)| m.bytes())
    }

    fn trim(&mut self) {
        self.ring.trim();
        self.pool.clear();
    }

    fn time_dependent(&self) -> Option<bool> {
        self.every_frame.or_else(|| self.current.as_ref().map(|c| c.uses_time))
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        self.current.as_ref().map(|c| c.params.clone())
    }
}

/// Readback `index` as a script sees it: float32 RGBA as little-endian bytes, linear with
/// straight alpha (colour where alpha is 0 is lost), or as stored for `data`.
fn picture_of(read: &PendingRead, index: usize, data: bool, generation: u64) -> Result<InPicture, String> {
    let (w, h) = read.size(index).ok_or("nothing was read back")?;
    let mut bytes = vec![0u8; w as usize * h as usize * 16];
    let mut rows_out = bytes.chunks_exact_mut((w as usize * 16).max(1));
    let mut floats = vec![0f32; w as usize * 4];
    let mut halves = Vec::with_capacity(w as usize * 4);
    read.rows(index, |row: &[u8]| -> Result<(), String> {
        halves.clear();
        halves.extend(row.as_chunks::<2>().0.iter().map(|b| f16::from_le_bytes(*b)));
        floats.resize(halves.len(), 0.0);
        halves.convert_to_f32_slice(&mut floats);
        if !data {
            for px in floats.as_chunks_mut::<4>().0 {
                let a = px[3];
                let inv = if a > 0.0 { 1.0 / a } else { 0.0 };
                for c in px.iter_mut().take(3) {
                    *c *= inv;
                }
            }
        }
        let dst = rows_out.next().ok_or("the readback has too many rows")?;
        for (d, v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&floats) {
            *d = v.to_le_bytes();
        }
        Ok(())
    })
    .map_err(|e| match e {
        penumbra_gpu::RowsError::Gpu(e) => e.to_string(),
        penumbra_gpu::RowsError::Sink(e) => e,
    })?;
    if bytes.len() != w as usize * h as usize * 16 {
        return Err("the readback has the wrong size".into());
    }
    Ok(InPicture { width: w, height: h, generation, bytes })
}

/// Largest half float; brighter values are clipped there rather than becoming infinite.
const HALF_MAX: f32 = 65504.0;

/// A script's picture as the texture's bytes: little-endian half floats, RGBA, linear and
/// premultiplied (as stored for `data`). Grey fills red, green and blue; a missing alpha is 1.
/// One pass, a row at a time.
fn rgba16f(p: &OutPicture, data: bool) -> Vec<u8> {
    if let Samples::U8(s) = &p.samples
        && let Some(bytes) = rgba16f_u8(s, p.channels, data)
    {
        return bytes;
    }
    let (w, h) = (p.width as usize, p.height as usize);
    let channels = usize::from(p.channels).max(1);
    let colour: [f32; 256] = std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if data { v } else { penumbra_gpu::readback::srgb_to_linear(v) }
    });
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; w * h * 8];
    let mut values = vec![0f32; w * channels];
    let mut row = vec![0f32; w * 4];
    let mut halves = vec![f16::ZERO; w * 4];
    for (y, dst) in out.chunks_exact_mut(w * 8).enumerate() {
        // The row's samples as floats: 8-bit colour through sRGB, alpha (the fourth) linear.
        match &p.samples {
            Samples::U8(s) => {
                let src = s.get(y * w * channels..(y + 1) * w * channels).unwrap_or_default();
                for (k, (v, b)) in values.iter_mut().zip(src).enumerate() {
                    *v = if channels == 4 && k % 4 == 3 {
                        f32::from(*b) / 255.0
                    } else {
                        colour.get(usize::from(*b)).copied().unwrap_or(0.0)
                    };
                }
            }
            Samples::F32(s) => {
                let src = s.get(y * w * channels * 4..(y + 1) * w * channels * 4).unwrap_or_default();
                for (v, b) in values.iter_mut().zip(src.as_chunks::<4>().0) {
                    *v = f32::from_le_bytes(*b);
                }
            }
        }
        let px = row.as_chunks_mut::<4>().0;
        match channels {
            4 => px.iter_mut().zip(values.as_chunks::<4>().0).for_each(|(o, v)| *o = *v),
            3 => px.iter_mut().zip(values.as_chunks::<3>().0).for_each(|(o, v)| *o = [v[0], v[1], v[2], 1.0]),
            _ => px.iter_mut().zip(&values).for_each(|(o, g)| *o = [*g, *g, *g, 1.0]),
        }
        for o in px.iter_mut() {
            if !data {
                let a = o[3].clamp(0.0, 1.0);
                *o = [o[0] * a, o[1] * a, o[2] * a, a];
            }
            for v in o.iter_mut() {
                *v = v.clamp(-HALF_MAX, HALF_MAX);
            }
        }
        halves.convert_from_f32_slice(&row);
        for (b, h) in dst.as_chunks_mut::<2>().0.iter_mut().zip(&halves) {
            *b = h.to_le_bytes();
        }
    }
    out
}

/// [`rgba16f`] for 8-bit samples without transparency (or as data): half floats looked up
/// per sample. `None` when some pixel is transparent, which needs the arithmetic.
fn rgba16f_u8(s: &[u8], channels: u8, data: bool) -> Option<Vec<u8>> {
    if channels == 4 && !data && s.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
        return None;
    }
    let half: [[u8; 2]; 256] = std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        f16::from_f32(if data { v } else { penumbra_gpu::readback::srgb_to_linear(v) }).to_le_bytes()
    });
    // Alpha is never sRGB-encoded.
    let alpha: [[u8; 2]; 256] = std::array::from_fn(|i| f16::from_f32(i as f32 / 255.0).to_le_bytes());
    let h = |v: u8| half.get(usize::from(v)).copied().unwrap_or([0; 2]);
    let a = |v: u8| alpha.get(usize::from(v)).copied().unwrap_or([0; 2]);
    let one = f16::ONE.to_le_bytes();
    let pixel = |[r, g, b, a]: [[u8; 2]; 4]| [r[0], r[1], g[0], g[1], b[0], b[1], a[0], a[1]];
    let pixels = s.len() / usize::from(channels.max(1));
    let mut out = vec![0u8; pixels * 8];
    let dst = out.as_chunks_mut::<8>().0.iter_mut();
    match channels {
        4 => {
            dst.zip(s.as_chunks::<4>().0).for_each(|(o, p)| *o = pixel([h(p[0]), h(p[1]), h(p[2]), a(p[3])]))
        }
        3 => dst.zip(s.as_chunks::<3>().0).for_each(|(o, p)| *o = pixel([h(p[0]), h(p[1]), h(p[2]), one])),
        _ => dst.zip(s).for_each(|(o, g)| *o = pixel([h(*g), h(*g), h(*g), one])),
    }
    Some(out)
}

/// A script's mesh as a [`Mesh`] of one part. Normals as given; else, with indices, each
/// vertex gets the average of the triangles using it, weighted by their area (smooth where
/// vertices are shared); without indices, each triangle its own (flat).
fn mesh_of(m: OutMesh) -> Result<Mesh, Error> {
    let clean = |c: f32| if c.is_finite() { c } else { 0.0 };
    let n = m.positions.len();
    let vertices: Vec<Vertex> = (0..n)
        .map(|i| Vertex {
            position: m.positions.get(i).copied().unwrap_or_default(),
            normal: m.normals.as_ref().and_then(|v| v.get(i)).map_or([0.0; 3], |v| v.map(clean)),
            uv: m.uvs.as_ref().and_then(|v| v.get(i)).map_or([0.0; 2], |v| v.map(clean)),
        })
        .collect();
    let indices: Vec<u32> = match m.indices {
        Some(t) => t.into_iter().flatten().collect(),
        None => (0..u32::try_from(n).map_err(|_| Error::new("too many vertices"))?).collect(),
    };
    let count = u32::try_from(indices.len()).map_err(|_| Error::new("too many triangles"))?;
    let mut mesh = Mesh {
        vertices,
        indices,
        ranges: vec![Range { first: 0, count, part: 0, material: 0 }],
        parts: Arc::new(vec!["script".into()]),
        materials: Arc::new(vec![Material::plain("default", [1.0; 4])]),
        ..Mesh::default()
    };
    if m.normals.is_none() {
        // The same sum works for both cases: without indices, no vertex is shared.
        let mut sums = vec![[0f32; 3]; n];
        for t in mesh.indices.as_chunks::<3>().0 {
            let [p0, p1, p2] = t.map(|i| mesh.vertices.get(i as usize).map_or([0.0; 3], |v| v.position));
            let (u, v) = (sub(p1, p0), sub(p2, p0));
            // Twice the triangle's area long: larger triangles weigh more.
            let face = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            for i in t {
                if let Some(s) = sums.get_mut(*i as usize) {
                    *s = [s[0] + face[0], s[1] + face[1], s[2] + face[2]];
                }
            }
        }
        for (v, s) in mesh.vertices.iter_mut().zip(&sums) {
            v.normal = penumbra_mesh::normalize(*s);
        }
    }
    mesh.check()?;
    Ok(mesh)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::builtin_types;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use penumbra_core::{Chans, NodePath, ParamPath, Rate, ShowClock, Table, Value};
    use penumbra_graph::{Cooker, JobPool, JobStatus, Network, Op, Port};

    fn create(path: &str, kind: &str) -> Op {
        Op::Create { path: NodePath::parse(path).unwrap(), kind: kind.into(), params: Default::default() }
    }

    fn set(p: &str, v: impl Into<Value>) -> Op {
        Op::Set { param: ParamPath::parse(p).unwrap(), value: v.into() }
    }

    fn connect(from: &str, to: &str, input: u32) -> Op {
        Op::Connect { from: from.parse().unwrap(), output: 0, to: to.parse().unwrap(), input }
    }

    struct F {
        types: Arc<penumbra_graph::NodeTypes>,
        net: Arc<Network>,
        cooker: Cooker,
        clock: ShowClock,
    }

    impl F {
        fn new(ops: &[Op]) -> Self {
            let types = Arc::new(builtin_types().unwrap());
            let net = Arc::new(Network::new().apply(&types, ops).unwrap().network);
            let cooker = Cooker::new(types.clone(), Arc::new(JobPool::new(2).unwrap()));
            Self { types, net, cooker, clock: ShowClock::new(Rate::FPS_60, Default::default()) }
        }

        fn apply(&mut self, ops: &[Op]) {
            self.net = Arc::new(self.net.apply(&self.types, ops).unwrap().network);
        }

        /// Cooks `/s` until it has a new result or an error.
        fn cook(&mut self) -> Result<(Chans, Table), String> {
            let id = self.net.resolve(&"/s".parse().unwrap()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut owed = false;
            loop {
                // The engine polls once per frame; a readback's waker runs only then.
                if let Some(gpu) = self.cooker.resource::<penumbra_gpu::Gpu>() {
                    gpu.poll();
                }
                let before = self.cooker.status(id).map_or(0, |s| s.version);
                let ran = self.cooker.cook(&self.net, self.clock.now(), &[id], &[]).cooked.contains(&id);
                let status = self.cooker.status(id).unwrap();
                if let Some(e) = status.error {
                    return Err(e);
                }
                let loading = matches!(status.job, Some(JobStatus::Queued | JobStatus::Running { .. }));
                // The result counts once a pass leaves the node alone. A pass that ran it may have
                // met a load that finished meanwhile and is not taken yet, or Python busy with
                // another test's script: both bring the node back for another pass. A run that
                // made no result put it off, and the node is left alone until its waker runs:
                // the result is owed until a run makes one.
                if ran {
                    owed = status.version == before;
                }
                if !loading
                    && !ran
                    && !owed
                    && let (Some(c), Some(t)) = (
                        self.cooker.output(Port { node: id, output: 0 }).and_then(|d| d.get::<Chans>()),
                        self.cooker.output(Port { node: id, output: 1 }).and_then(|d| d.get::<Table>()),
                    )
                {
                    return Ok((c.clone(), t.clone()));
                }
                assert!(Instant::now() < deadline, "no result");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn warning(&self) -> Option<String> {
            let id = self.net.resolve(&"/s".parse().unwrap()).unwrap();
            self.cooker.status(id).unwrap().warning
        }
    }

    /// A load to hold back once Python has it: a text its source contains, the sender told when it
    /// is there, and the receiver it then waits for.
    type Held = (&'static str, mpsc::Sender<()>, mpsc::Receiver<()>);
    static HELD: Mutex<Option<Held>> = Mutex::new(None);

    /// Called by every load between Python's answer and the node getting it.
    pub(super) fn loaded_in_python(source: &str) {
        let held = {
            let mut held = penumbra_core::lock(&HELD);
            if !held.as_ref().is_some_and(|(marker, _, _)| source.contains(marker)) {
                return;
            }
            held.take()
        };
        if let Some((_, there, go)) = held {
            there.send(()).ok();
            go.recv_timeout(Duration::from_secs(20)).ok();
        }
    }

    #[test]
    fn a_table_that_stays_the_same_leaves_its_readers_alone() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        let code = "PARAMS = {'cell': 1.0, 'other': 1.0}\ndef cook(cx):\n    cx.out['v'] = cx.params['other']\n    cx.table.append([str(cx.params['cell'])])\n";
        let mut f = F::new(&script(code));
        let port = Port { node: f.net.resolve(&"/s".parse().unwrap()).unwrap(), output: 1 };
        f.cook().unwrap();
        let first = f.cooker.output(port).unwrap().clone();
        f.apply(&[set("/s.other", 2.0)]);
        assert_eq!(f.cook().unwrap().0.value(None), Some(2.0), "the script ran again");
        assert!(f.cooker.output(port).unwrap().same(&first));
        f.apply(&[set("/s.cell", 2.0)]);
        let (_, table) = f.cook().unwrap();
        assert_eq!(table.cell(0, 0), "2.0");
        assert!(!f.cooker.output(port).unwrap().same(&first));
    }

    /// Held by every test that runs scripts: they share the process's one Python thread, and a
    /// runaway script of one test makes the calls of the others fail while it lasts.
    pub(crate) static PYTHON: Mutex<()> = Mutex::new(());

    /// A `script.python` whose timeout a loaded machine does not reach.
    fn script(code: &str) -> [Op; 3] {
        [create("/s", "script.python"), set("/s.timeout", 10.0), set("/s.code", code)]
    }

    #[test]
    fn a_load_refused_while_python_is_stuck_is_made_once_it_is_free() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        // A sleep is C code: the watchdog cannot end it, so Python stays held for its length.
        let sleeper = "import time\ndef cook(cx):\n    time.sleep(3)\n";
        let mut f = F::new(&[create("/s", "script.python"), set("/s.timeout", 1.0), set("/s.code", sleeper)]);
        let e = f.cook().unwrap_err();
        assert!(e.contains("ignored the watchdog"), "{e}");
        f.apply(&[set("/s.code", "def cook(cx):\n    cx.out['ok'] = 1\n")]);
        let deadline = Instant::now() + Duration::from_secs(20);
        // Errors on the way are right: Python is stuck. They must not be the last word.
        loop {
            match f.cook() {
                Ok((c, _)) => {
                    assert_eq!(c.value(None), Some(1.0));
                    break;
                }
                Err(e) => assert!(Instant::now() < deadline, "the new code never loaded: {e}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_script_stopped_once_runs_again_with_its_state() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        // One call hangs, as a call does when the machine is busy with something else.
        // The script cooks on change, so nothing but the end of the pause brings the node back.
        let once = "PARAMS = {'hang': False}\nn = 0\nhung = False\ndef cook(cx):\n    global n, hung\n    n += 1\n    if cx.params['hang'] and not hung:\n        hung = True\n        while True: pass\n    cx.out['n'] = n\n";
        let mut f = F::new(&[create("/s", "script.python"), set("/s.timeout", 0.4), set("/s.code", once)]);
        // A loaded machine may stop a good call as well, so each result gets time for a retry.
        fn result(f: &mut F) -> f64 {
            let start = Instant::now();
            loop {
                match f.cook() {
                    Ok((c, _)) => return c.value(None).unwrap(),
                    Err(e) => assert!(start.elapsed() < Duration::from_secs(90), "never ran again: {e}"),
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let before = result(&mut f);
        f.apply(&[set("/s.hang", true)]);
        let start = Instant::now();
        let e = f.cook().unwrap_err();
        assert!(e.contains("tries again after a pause") || e.contains("ran past its timeout"), "{e}");
        let after = result(&mut f);
        assert!(start.elapsed() >= Duration::from_secs(4), "after {:?}", start.elapsed());
        assert!(after >= before + 2.0, "the script's globals were lost: {before}, then {after}");
    }

    #[test]
    fn a_reload_takes_over_code_and_declaration_together() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        let old = "PARAMS = {'gain': 1.0}\ndef cook(cx):\n    cx.out['v'] = cx.params['gain']\n";
        let new = "# held back\ndef cook(cx):\n    cx.out['v'] = 100.0 + cx.time * 0.0\n";
        let mut f = F::new(&script(old));
        assert_eq!(f.cook().unwrap().0.value(None), Some(1.0));

        let (there_tx, there) = mpsc::channel();
        let (go, go_rx) = mpsc::channel();
        *penumbra_core::lock(&HELD) = Some(("# held back", there_tx, go_rx));
        f.apply(&[set("/s.code", new)]);
        let id = f.net.resolve(&"/s".parse().unwrap()).unwrap();
        f.cooker.cook(&f.net, f.clock.now(), &[id], &[]);
        there.recv_timeout(Duration::from_secs(20)).expect("the new script never loaded");

        // Python has the new script, the node does not know yet: it runs the old one on, with the
        // params and without the time that one asked for.
        f.apply(&[set("/s.gain", 3.0)]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            f.cooker.cook(&f.net, f.clock.now(), &[id], &[]);
            assert_eq!(f.cooker.status(id).unwrap().error, None);
            let out = f.cooker.output(Port { node: id, output: 0 });
            let v = out.and_then(|d| d.get::<Chans>()).and_then(|c| c.value(None));
            // Another test's script may keep Python busy for a pass or two.
            if v == Some(3.0) {
                break;
            }
            assert_eq!(v, Some(1.0), "the old script gave this");
            assert!(Instant::now() < deadline, "the old script never ran again");
            std::thread::sleep(Duration::from_millis(1));
        }
        go.send(()).unwrap();
        assert_eq!(f.cook().unwrap().0.value(None), Some(100.0));
    }

    #[test]
    fn script_node_end_to_end() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        // The default code: input times gain.
        let mut f = F::new(&[
            create("/c", "chan.constant"),
            set("/c.value0", 0.5),
            create("/s", "script.python"),
            set("/s.timeout", 10.0),
            connect("/c", "/s", 0),
        ]);
        let (c, _) = f.cook().unwrap();
        assert_eq!(c.value(Some("value")), Some(0.5));
        // A declared param, set like any other.
        f.apply(&[set("/s.gain", 2.0)]);
        assert_eq!(f.cook().unwrap().0.value(None), Some(1.0));
        // Unknown params warn.
        f.apply(&[set("/s.nope", 1.0)]);
        f.cook().unwrap();
        assert!(f.warning().unwrap().contains("declares no param `nope`"));

        // Time, tables, a file with hot reload.
        let dir = penumbra_core::scratch::ScratchDir::new("script").unwrap();
        let file = dir.join("logic.py");
        std::fs::write(&file, "def cook(cx):\n    cx.out['f'] = cx.frame\n    cx.table.append(['a', 1])\n")
            .unwrap();
        let file_s = file.to_string_lossy().to_string();
        let mut f = F::new(&script(""));
        f.apply(&[set("/s.file", file_s.as_str())]);
        f.clock.advance(10);
        let (c, t) = f.cook().unwrap();
        assert_eq!(c.value(Some("f")), Some(10.0));
        assert_eq!(t.rows(), [vec!["a".to_string(), "1".into()]]);
        f.clock.advance(5);
        assert_eq!(f.cook().unwrap().0.value(None), Some(15.0), "time-dependent: recooks as time moves");

        // `cook`: a script that counts its calls runs every frame only when told to.
        let counter = "n = 0\ndef cook(cx):\n    global n\n    n += 1\n    cx.out['n'] = n\n";
        let mut f = F::new(&script(counter));
        assert_eq!(f.cook().unwrap().0.value(None), Some(1.0));
        f.clock.advance(1);
        assert_eq!(f.cook().unwrap().0.value(None), Some(1.0), "auto: no time in the code, no recook");
        f.apply(&[set("/s.cook", "every frame")]);
        let first = f.cook().unwrap().0.value(None).unwrap();
        f.clock.advance(1);
        assert_eq!(f.cook().unwrap().0.value(None), Some(first + 1.0), "every frame");
        let ticking = "def cook(cx):\n    cx.out['f'] = cx.frame\n";
        f.apply(&[set("/s.code", ticking), set("/s.cook", "on change")]);
        let at = f.cook().unwrap().0.value(None);
        f.clock.advance(3);
        assert_eq!(f.cook().unwrap().0.value(None), at, "on change: the time alone does not recook");

        // A runaway: stopped, with a pause of at least ten times its timeout before the next try,
        // which new code does not wait for. It leaves a mark in a file each time it runs, so a
        // second run shows.
        let runs = dir.join("runs.txt").to_string_lossy().replace('\\', "/");
        let runaway =
            format!("def cook(cx):\n    with open('{runs}', 'a') as f: f.write('x')\n    while True: pass\n");
        let mut f = F::new(&[
            create("/s", "script.python"),
            set("/s.timeout", 1.0),
            set("/s.code", runaway.as_str()),
        ]);
        let e = f.cook().unwrap_err();
        // On a loaded machine the script may be stopped only after the node has given up on it. That
        // it was stopped shows below either way: the next code runs in the same thread.
        assert!(e.contains("stopped after 1000 ms") || e.contains("ran past its timeout of 1000 ms"), "{e}");
        for _ in 0..3 {
            f.clock.advance(1);
            let e = f.cook().unwrap_err();
            assert!(e.contains("tries again") || e.contains("ran past its timeout"), "{e}");
        }
        f.apply(&[set("/s.code", "def cook(cx):\n    cx.out['ok'] = 1\n")]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match f.cook() {
                Ok((c, _)) => break assert_eq!(c.value(None), Some(1.0)),
                Err(e) => assert!(Instant::now() < deadline, "the next code never ran: {e}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let marks = std::fs::read_to_string(&runs).unwrap_or_default();
        assert!(marks.len() <= 1, "the stopped script ran {} times", marks.len());

        // A syntax error keeps the last good version running, with a warning.
        f.apply(&[set("/s.code", "def cook(cx)\n")]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while f.warning().is_none_or(|w| !w.contains("SyntaxError")) {
            assert!(Instant::now() < deadline);
            f.cook().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(f.warning().unwrap().contains("running the last version"));
    }

    fn halves(bytes: &[u8]) -> Vec<f32> {
        bytes.as_chunks::<2>().0.iter().map(|b| half::f16::from_le_bytes(*b).to_f32()).collect()
    }

    #[test]
    fn pictures_become_linear_premultiplied_half_floats() {
        use super::rgba16f;
        use penumbra_script::{OutPicture, Samples};
        let pic = |channels, samples| OutPicture { width: 2, height: 1, channels, samples };
        let near =
            |a: &[f32], b: &[f32]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 2e-3);
        // Opaque 8-bit (the lookup path): sRGB 128 is linear 0.216.
        let v = halves(&rgba16f(&pic(4, Samples::U8(vec![128, 0, 255, 255, 0, 0, 0, 255])), false));
        assert!(near(&v, &[0.216, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0]), "{v:?}");
        // Transparent 8-bit: premultiplied; alpha is not sRGB.
        let v = halves(&rgba16f(&pic(4, Samples::U8(vec![255, 255, 255, 51, 255, 0, 0, 0])), false));
        assert!(near(&v, &[0.2, 0.2, 0.2, 0.2, 0.0, 0.0, 0.0, 0.0]), "{v:?}");
        // Data: as stored, also where alpha is 0.
        let v = halves(&rgba16f(&pic(4, Samples::U8(vec![128, 0, 0, 0, 255, 0, 0, 0])), true));
        assert!(near(&v, &[0.502, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]), "{v:?}");
        // Grey and RGB fill in; floats are linear, alpha clamped to 0..1 for colour.
        let v = halves(&rgba16f(&pic(1, Samples::U8(vec![255, 0])), false));
        assert!(near(&v, &[1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0]), "{v:?}");
        let f32s = |v: &[f32]| Samples::F32(v.iter().flat_map(|x| x.to_le_bytes()).collect());
        let v = halves(&rgba16f(&pic(3, f32s(&[0.5, 2.0, 0.0, 0.25, 0.0, 0.0])), false));
        assert!(near(&v, &[0.5, 2.0, 0.0, 1.0, 0.25, 0.0, 0.0, 1.0]), "{v:?}");
        let v = halves(&rgba16f(&pic(4, f32s(&[1.0, 1.0, 1.0, 2.0, 1.0, 0.0, 0.0, 0.5])), false));
        assert!(near(&v, &[1.0, 1.0, 1.0, 1.0, 0.5, 0.0, 0.0, 0.5]), "{v:?}");
        // Brighter than half floats reach: clipped, not infinite (which the upload makes 0).
        let v = halves(&rgba16f(&pic(1, f32s(&[1e6, -1e6])), true));
        assert_eq!(v, [65504.0, 65504.0, 65504.0, 1.0, -65504.0, -65504.0, -65504.0, 1.0]);
    }

    #[test]
    fn meshes_get_normals() {
        use super::mesh_of;
        use penumbra_script::OutMesh;
        // Two triangles folded along a shared edge: the shared vertices get the average.
        let positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let m = mesh_of(OutMesh {
            positions: positions.clone(),
            indices: Some(vec![[0, 1, 2], [0, 3, 1]]),
            ..OutMesh::default()
        })
        .unwrap();
        let n0 = m.vertices[0].normal;
        let s = std::f32::consts::FRAC_1_SQRT_2;
        assert!((n0[1] - s).abs() < 1e-5 && (n0[2] - s).abs() < 1e-5, "{n0:?}");
        assert_eq!(m.vertices[2].normal, [0.0, 0.0, 1.0]);
        assert_eq!((m.triangle_count(), m.ranges.len(), m.parts.len()), (2, 1, 1));
        // Without indices every three vertices are a flat triangle.
        let m = mesh_of(OutMesh { positions: positions[..3].to_vec(), ..OutMesh::default() }).unwrap();
        assert!(m.vertices.iter().all(|v| v.normal == [0.0, 0.0, 1.0]));
        // Given normals stay (non-finite ones become 0).
        let m = mesh_of(OutMesh {
            positions: positions[..3].to_vec(),
            normals: Some(vec![[1.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            uvs: Some(vec![[0.5, 0.5]; 3]),
            ..OutMesh::default()
        })
        .unwrap();
        assert_eq!(m.vertices[1].normal, [0.0; 3]);
        assert_eq!(m.vertices[2].uv, [0.5, 0.5]);
    }

    #[test]
    fn script_node_pictures_and_meshes() {
        use penumbra_gpu::{AdapterChoice, Geo, Gpu, Tex};
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let _python = penumbra_core::lock(&PYTHON);
        let gpu = match Gpu::headless(AdapterChoice::Software) {
            Ok(g) => g,
            Err(e) if cfg!(windows) => panic!("WARP must exist on Windows: {e}"),
            Err(_) => return,
        };
        let code = r#"
import numpy as np
def cook(cx):
    p = cx.pictures[0]
    img = np.zeros((4, 8, 3), np.uint8)
    img[..., 0] = 255
    if p is not None:
        img[..., 1] = int(p[0, 0, 1] * 255 + 0.5)
        cx.out["h"] = p.shape[0]
    cx.picture = img
    cx.mesh = dict(positions=[[0, 0, 0], [1, 0, 0], [0, 1, 0]])
"#;
        let mut f = F::new(&[
            create("/c", "tex.constant"),
            set("/c.width", 5i64),
            set("/c.height", 3i64),
            set("/c.color", Value::Vec4([0.0, 1.0, 0.0, 1.0])),
            create("/s", "script.python"),
            set("/s.timeout", 10.0),
            set("/s.code", code),
            set("/s.values", "data"),
            Op::Connect { from: "/c".parse().unwrap(), output: 0, to: "/s".parse().unwrap(), input: 4 },
        ]);
        f.cooker.provide(gpu.clone());
        if let Err(e) = f.cook() {
            assert!(e.contains("pip install numpy"), "{e}");
            eprintln!("no numpy, skipped: {e}");
            return;
        }
        let id = f.net.resolve(&"/s".parse().unwrap()).unwrap();
        let shown = [Port { node: id, output: 2 }, Port { node: id, output: 3 }];
        let deadline = Instant::now() + Duration::from_secs(20);
        let (tex, geo) = loop {
            f.clock.advance(1);
            f.cooker.cook_showing(&f.net, f.clock.now(), &[id], &[], &shown);
            let out = |i| f.cooker.output(Port { node: id, output: i }).cloned();
            if let (Some(t), Some(g)) = (out(2), out(3))
                && let (Some(t), Some(g)) = (t.get::<Tex>(), g.get::<Geo>())
                && !g.items.is_empty()
            {
                break (t.clone(), g.clone());
            }
            assert!(Instant::now() < deadline, "no picture: {:?}", f.cooker.status(id).unwrap().error);
            gpu.poll();
            std::thread::sleep(Duration::from_millis(5));
        };
        let chans = f.cooker.output(Port { node: id, output: 0 }).unwrap().get::<Chans>().unwrap().clone();
        assert_eq!(chans.value(Some("h")), Some(3.0), "the input picture arrived");
        assert_eq!(tex.size(), (8, 4));
        let px = gpu.read(&tex).unwrap().get(0, 0).unwrap();
        assert!(
            (px[0] - 1.0).abs() < 1e-3 && (px[1] - 1.0).abs() < 1e-3 && px[2] == 0.0 && px[3] == 1.0,
            "{px:?}"
        );
        // A new input picture reaches the script: green 0.5 from the constant.
        f.apply(&[set("/c.color", Value::Vec4([0.0, 0.5, 0.0, 1.0]))]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            f.clock.advance(1);
            f.cooker.cook_showing(&f.net, f.clock.now(), &[id], &[], &shown);
            let t = f.cooker.output(Port { node: id, output: 2 }).and_then(|d| d.get::<Tex>().cloned());
            if let Some(t) = t
                && let Some(px) = gpu.read(&t).ok().and_then(|p| p.get(0, 0))
                && (px[1] - 128.0 / 255.0).abs() < 1e-2
            {
                break;
            }
            assert!(Instant::now() < deadline, "the new input did not arrive");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mesh = geo.items[0].model.mesh();
        assert_eq!(mesh.triangle_count(), 1);
        assert_eq!(mesh.vertices[0].normal, [0.0, 0.0, 1.0], "a triangle's own normal");

        // Colour: uint8 is sRGB, so 255 stays 1 and 0 stays 0, and a grey of 128 is about 0.216.
        let grey = "import numpy as np\ndef cook(cx):\n    cx.picture = np.full((2, 2), 128, np.uint8)\n";
        f.apply(&[set("/s.code", grey), set("/s.values", "color")]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            f.clock.advance(1);
            f.cooker.cook_showing(&f.net, f.clock.now(), &[id], &[], &shown);
            let t = f.cooker.output(Port { node: id, output: 2 }).and_then(|d| d.get::<Tex>().cloned());
            if let Some(t) = t
                && t.size() == (2, 2)
            {
                let px = gpu.read(&t).unwrap().get(1, 1).unwrap();
                assert!((px[0] - 0.216).abs() < 2e-3 && px[3] == 1.0, "{px:?}");
                break;
            }
            assert!(Instant::now() < deadline, "no grey: {:?}", f.cooker.status(id).unwrap().error);
            gpu.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        // The mesh output holds the last mesh: this script sets none.
        let held =
            f.cooker.output(Port { node: id, output: 3 }).and_then(|d| d.get::<Geo>().cloned()).unwrap();
        assert_eq!(held.items.len(), 1);

        // Errors from malformed arrays are node errors.
        let bad = "import numpy as np\ndef cook(cx):\n    cx.mesh = dict(positions=np.zeros((3, 3)), indices=[[0, 1, 7]])\n";
        f.apply(&[set("/s.code", bad)]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            f.clock.advance(1);
            f.cooker.cook_showing(&f.net, f.clock.now(), &[id], &[], &shown);
            if let Some(e) = f.cooker.status(id).unwrap().error {
                assert!(e.contains("index 7 is past the last vertex"), "{e}");
                break;
            }
            assert!(Instant::now() < deadline, "no error");
            gpu.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
