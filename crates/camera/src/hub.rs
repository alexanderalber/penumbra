//! The camera hub: one capture thread per camera and mode the network wants, the newest frame
//! of each, and the hand-over to whoever shows it.
//!
//! - **Streams** are wanted by the network ([`Hub::set_wanted`]: a device pattern and a mode
//!   text per `tex.video_in` node). Each gets a thread that opens the camera, reads frames as
//!   they come, and after an error reopens it two seconds later. Reading blocks until the camera
//!   delivers, so it happens on a thread of its own; a stream that is no longer wanted ends after
//!   its next frame and is never waited for, except briefly at shutdown. A driver may never come
//!   back out of a read, as after the camera was unplugged. Such a reader is given up
//!   ([`GIVE_UP`]) and the camera opened again beside it, a few times for each camera.
//! - **Frames** replace each other: a stream keeps only the newest ([`Hub::latest`]), because a
//!   live picture wants the freshest frame, not every frame. [`Hub::watch`] calls back when one
//!   arrives, at most once until the watcher acknowledges.
//! - [`Hub::feed`] puts a frame into a stream without a camera, for tests and tools.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use penumbra_core::lock;
use serde::{Deserialize, Serialize};

use crate::backend::{self, Capture, Opened, Sample};
use crate::frame::CameraFrame;
use crate::mode::{DeviceInfo, Mode, ModeInfo, Wanted, pick};

/// How long a stream waits before it tries a camera again.
pub const RETRY: Duration = Duration::from_secs(2);
/// How long shutdown waits for capture threads (one may be blocked in a read that never ends).
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
/// The window the frame rate is measured over.
const RATE_WINDOW: Duration = Duration::from_secs(2);
/// A camera that has sent no frame for this long, or for four of its frame intervals if
/// those are longer, has stopped: the status says so, and the stream opens it again where
/// the camera still answers.
pub const STALL: Duration = Duration::from_secs(5);

/// How long a camera may take from its opening to its first frame: some need several seconds to
/// start, and one that is opened again too soon never gets there.
pub const FIRST_FRAME: Duration = Duration::from_secs(15);
/// How much longer than that a read or an opening may take before its thread is given up. Long,
/// because a camera that is only slow would lose its progress.
pub const GIVE_UP: Duration = Duration::from_secs(30);
/// Readers of one camera that nobody waits for any more (given up, or of a stream that is no longer
/// wanted) and that may sit in its driver at the same time. With as many, no stream opens the camera
/// until one comes back.
const MAX_STUCK: usize = 4;
/// How often a stream's status is looked at for a camera that has stopped.
const LOOK: Duration = Duration::from_millis(250);

/// When an open camera at `fps` counts as stopped.
fn stall_after(fps: f64) -> Duration {
    let frames = if fps > 0.0 { Duration::try_from_secs_f64(4.0 / fps).unwrap_or(STALL) } else { STALL };
    STALL.max(frames)
}

/// What a node asks for: a camera by part of its name (empty: the first) and a mode text
/// (see [`Wanted::parse`]; empty: the largest, fastest).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Key {
    pub device: String,
    pub mode: String,
}

impl Key {
    pub fn new(device: &str, mode: &str) -> Self {
        Self { device: device.trim().to_string(), mode: mode.trim().to_string() }
    }

    fn label(&self) -> String {
        let d = if self.device.is_empty() { "first camera" } else { self.device.as_str() };
        if self.mode.is_empty() { d.to_string() } else { format!("{d} {}", self.mode) }
    }
}

/// Settings for all streams. Not stored: every start has the defaults (`video_in.config`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Off closes every camera (the wants are kept for when it is on again).
    pub enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// A stream as it stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StreamStatus {
    pub key: Key,
    /// The camera opened.
    pub device: Option<String>,
    /// The mode it runs in, as a label (`1920x1080@60 NV12`).
    pub mode: Option<String>,
    pub open: bool,
    pub error: Option<String>,
    /// Frames received since the stream was made.
    pub frames: u64,
    /// Times the camera was opened.
    pub opens: u64,
    /// Frames the camera's timestamps say were lost before they reached penumbra.
    pub dropped: u64,
    /// Frames per second arriving, measured over the last two seconds.
    pub fps: f64,
    /// Milliseconds from the camera's timestamp to the capture thread having the frame,
    /// smoothed; `None` when the camera's clock is not the system's.
    pub delay_ms: Option<f64>,
    /// Milliseconds the capture thread spends rearranging a frame, smoothed.
    pub copy_ms: Option<f64>,
    /// Milliseconds since the last frame.
    pub since_frame_ms: Option<f64>,
    /// The modes of the camera opened.
    pub modes: Vec<ModeInfo>,
    /// Fed by [`Hub::feed`], not by a camera.
    pub fed: bool,
}

#[derive(Default)]
struct Meter {
    /// When the thread began to open the camera, then when it was open.
    opened: Option<Instant>,
    /// When the camera counts as stopped at its mode's frame rate ([`stall_after`]).
    stall: Duration,
    arrivals: VecDeque<Instant>,
    last_stamp: Option<i64>,
    delay: Option<f64>,
    copy: Option<f64>,
}

/// An open camera: the system's, or a stand-in in the tests.
trait Camera {
    /// May never return.
    fn read(&mut self) -> Result<Option<Sample>, String>;
}

impl Camera for Capture {
    fn read(&mut self) -> Result<Option<Sample>, String> {
        Capture::read(self)
    }
}

type Open = dyn Fn(&str, &Wanted) -> Result<(Box<dyn Camera>, Opened), String> + Send + Sync;
/// Lists the cameras' names, in the system's order.
type Names = dyn Fn() -> Result<Vec<String>, String> + Send + Sync;

struct Stream {
    key: Key,
    latest: Mutex<Option<Arc<CameraFrame>>>,
    status: Mutex<StreamStatus>,
    meter: Mutex<Meter>,
    stop: AtomicBool,
}

impl Meter {
    /// How long the camera has kept its next frame waiting, and how long it may.
    fn waiting(&self, now: Instant) -> Option<(Duration, Duration)> {
        let stall = self.stall.max(STALL);
        let last = self.arrivals.back().copied().filter(|a| self.opened.is_none_or(|o| *a >= o));
        let (since, most) = match last {
            Some(t) => (t, stall),
            // Not a frame since it was opened.
            None => (self.opened?, stall.max(FIRST_FRAME)),
        };
        Some((now.saturating_duration_since(since), most))
    }

    /// How long the camera has kept its next frame waiting, when that is too long.
    fn stalled(&self, now: Instant) -> Option<Duration> {
        self.waiting(now).filter(|(waited, most)| waited > most).map(|(waited, _)| waited)
    }

    /// Whether the thread that reads the camera is given up.
    fn hopeless(&self, now: Instant) -> bool {
        self.waiting(now).is_some_and(|(waited, most)| waited > most + GIVE_UP)
    }
}

impl Stream {
    fn new(key: &Key, fed: bool) -> Self {
        Self {
            key: key.clone(),
            latest: Mutex::new(None),
            status: Mutex::new(StreamStatus { key: key.clone(), fed, ..StreamStatus::default() }),
            meter: Mutex::new(Meter::default()),
            stop: AtomicBool::new(false),
        }
    }

    /// Takes a frame in: counts it, measures it, makes it the newest.
    fn put(&self, mut frame: CameraFrame, stamp: Option<i64>, fps: f64, copy_ms: Option<f64>) {
        let mut dropped = 0;
        {
            let mut m = lock(&self.meter);
            let now = frame.arrived;
            m.arrivals.push_back(now);
            while m.arrivals.front().is_some_and(|t| now.saturating_duration_since(*t) > RATE_WINDOW) {
                m.arrivals.pop_front();
            }
            if let (Some(s), Some(prev)) = (stamp, m.last_stamp)
                && fps > 0.0
            {
                let periods = (s - prev) as f64 * fps / 1e7;
                if periods > 1.5 && periods < 1e6 {
                    // `as`: a rounded, bounded count.
                    dropped = periods.round() as u64 - 1;
                }
            }
            if stamp.is_some() {
                m.last_stamp = stamp;
            }
            let smooth = |old: Option<f64>, new: f64| Some(old.map_or(new, |old| old + 0.1 * (new - old)));
            if let Some(d) = frame.delay_ms {
                m.delay = smooth(m.delay, d);
            }
            if let Some(c) = copy_ms {
                m.copy = smooth(m.copy, c);
            }
        }
        let mut st = lock(&self.status);
        st.frames += 1;
        st.dropped += dropped;
        frame.sequence = st.frames;
        drop(st);
        *lock(&self.latest) = Some(Arc::new(frame));
    }
}

/// A thread that reads a camera.
struct Reader {
    /// The thread itself keeps it as long as it runs.
    stream: Weak<Stream>,
    given_up: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Reader {
    /// Whether this one, which nobody waits for any more, is in the driver of the camera `s` wants.
    /// A camera is known by its name once it was open, and before that by what was asked for.
    /// `means` is the name of the camera `s` would open now, when that was looked up.
    fn in_the_way_of(&self, s: &Stream, means: Option<&str>) -> bool {
        let Some(stream) = self.stream.upgrade() else { return false };
        if !self.given_up.load(Ordering::Acquire) && !stream.stop.load(Ordering::Acquire) {
            return false;
        }
        let (mine, wanted) = (stream.key.device.to_lowercase(), s.key.device.to_lowercase());
        let device = lock(&stream.status).device.clone();
        if let (Some(device), Some(means)) = (&device, means) {
            return device == means;
        }
        if mine == wanted {
            return true;
        }
        let Some(device) = device else { return false };
        let other = lock(&s.status).device.clone();
        match other {
            Some(other) => other == device,
            None => !wanted.is_empty() && device.to_lowercase().contains(&wanted),
        }
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;
type Entry = (Arc<Stream>, Option<JoinHandle<()>>);
/// A watcher: stream key, id, whether a callback is pending, the callback.
type Watcher = (Key, u64, Arc<AtomicBool>, Wake);

struct Inner {
    config: Mutex<Config>,
    wanted: Mutex<BTreeSet<Key>>,
    streams: Mutex<BTreeMap<Key, Entry>>,
    watches: Mutex<Vec<Watcher>>,
    next_id: AtomicU64,
    open: Arc<Open>,
    names: Arc<Names>,
    /// Every reader that has not ended, also of streams that are gone.
    readers: Arc<Mutex<Vec<Reader>>>,
}

/// The camera hub, shared by the engine, the nodes and the commands (clones share it).
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

/// Keeps a [`Hub::watch`] callback registered; dropping it unregisters.
pub struct Watch {
    key: Key,
    id: u64,
    pending: Arc<AtomicBool>,
    hub: Weak<Inner>,
}

impl Watch {
    /// Allows the next callback (call before looking at the newest frame).
    pub fn ack(&self) {
        self.pending.store(false, Ordering::Release);
    }

    pub fn key(&self) -> &Key {
        &self.key
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(inner) = self.hub.upgrade() {
            lock(&inner.watches).retain(|(_, id, _, _)| *id != self.id);
        }
    }
}

fn wake(inner: &Inner, key: &Key) {
    let watches: Vec<Wake> = lock(&inner.watches)
        .iter()
        .filter(|(k, _, pending, _)| k == key && !pending.swap(true, Ordering::AcqRel))
        .map(|(_, _, _, w)| w.clone())
        .collect();
    for w in watches {
        w();
    }
}

/// The cameras of this machine and their modes (asks the system and opens each camera
/// briefly: tens of milliseconds, not for every frame). A camera a stream holds open may not
/// list its modes; [`Hub::devices`] fills them in from the stream.
pub fn devices() -> Result<Vec<DeviceInfo>, String> {
    backend::devices()
}

impl Hub {
    pub fn new() -> Self {
        let open = Arc::new(|device: &str, wanted: &Wanted| {
            let (camera, opened) = Capture::open(device, wanted)?;
            Ok((Box::new(camera) as Box<dyn Camera>, opened))
        });
        Self::opening(open, Arc::new(backend::names))
    }

    /// A hub whose cameras `open` opens and `names` lists.
    fn opening(open: Arc<Open>, names: Arc<Names>) -> Self {
        Self {
            inner: Arc::new(Inner {
                config: Mutex::new(Config::default()),
                wanted: Mutex::new(BTreeSet::new()),
                streams: Mutex::new(BTreeMap::new()),
                watches: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
                open,
                names,
                readers: Arc::default(),
            }),
        }
    }

    pub fn config(&self) -> Config {
        lock(&self.inner.config).clone()
    }

    /// Changes the settings; off closes every camera, on opens what is wanted.
    pub fn set_config(&self, config: Config) {
        *lock(&self.inner.config) = config;
        self.apply();
    }

    /// The streams the network wants.
    pub fn set_wanted(&self, keys: &[Key]) {
        let keys: BTreeSet<Key> = keys.iter().map(|k| Key::new(&k.device, &k.mode)).collect();
        {
            let mut wanted = lock(&self.inner.wanted);
            if *wanted == keys {
                return;
            }
            *wanted = keys;
        }
        self.apply();
    }

    pub fn wanted(&self) -> Vec<Key> {
        lock(&self.inner.wanted).iter().cloned().collect()
    }

    fn apply(&self) {
        let wanted = if self.config().enabled { lock(&self.inner.wanted).clone() } else { BTreeSet::new() };
        let mut streams = lock(&self.inner.streams);
        let gone: Vec<Key> = streams
            .iter()
            .filter(|(k, (s, _))| !wanted.contains(*k) && !lock(&s.status).fed)
            .map(|(k, _)| k.clone())
            .collect();
        let mut touched = Vec::new();
        for key in gone {
            if let Some((s, _thread)) = streams.remove(&key) {
                // Not joined: the thread ends after its current read, and the cook thread
                // never waits for a camera.
                s.stop.store(true, Ordering::Release);
            }
            touched.push(key);
        }
        for key in wanted {
            if streams.contains_key(&key) {
                continue;
            }
            let s = Arc::new(Stream::new(&key, false));
            let (inner, stream) = (Arc::downgrade(&self.inner), s.clone());
            let (open, names) = (self.inner.open.clone(), self.inner.names.clone());
            let readers = self.inner.readers.clone();
            let thread = std::thread::Builder::new()
                .name(format!("camera {}", key.label()))
                .spawn(move || run(&inner, &stream, &open, &*names, &readers));
            let thread = match thread {
                Ok(t) => Some(t),
                Err(e) => {
                    lock(&s.status).error = Some(format!("cannot start a thread: {e}"));
                    None
                }
            };
            touched.push(key.clone());
            streams.insert(key, (s, thread));
        }
        drop(streams);
        for key in touched {
            wake(&self.inner, &key);
        }
    }

    fn stream(&self, key: &Key) -> Option<Arc<Stream>> {
        lock(&self.inner.streams).get(key).map(|(s, _)| s.clone())
    }

    /// The newest frame of stream `key`, if it has one.
    pub fn latest(&self, key: &Key) -> Option<Arc<CameraFrame>> {
        lock(&self.stream(key)?.latest).clone()
    }

    pub fn stream_status(&self, key: &Key) -> Option<StreamStatus> {
        let s = self.stream(key)?;
        Some(status_of(&s))
    }

    pub fn status(&self) -> Vec<StreamStatus> {
        let streams: Vec<Arc<Stream>> = lock(&self.inner.streams).values().map(|(s, _)| s.clone()).collect();
        streams.iter().map(|s| status_of(s)).collect()
    }

    /// [`devices`], with the modes of cameras this hub holds open taken from their streams.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>, String> {
        let mut list = devices()?;
        let status = self.status();
        for d in &mut list {
            if !d.modes.is_empty() {
                continue;
            }
            if let Some(st) =
                status.iter().find(|s| s.device.as_deref() == Some(d.name.as_str()) && !s.modes.is_empty())
            {
                d.modes = st.modes.clone();
                d.error = None;
            }
        }
        Ok(list)
    }

    /// Calls `wake` when a frame arrives on stream `key` or it opens, closes or fails, at most
    /// once until [`Watch::ack`]. Works before the stream exists.
    pub fn watch(&self, key: &Key, wake: Wake) -> Watch {
        let key = Key::new(&key.device, &key.mode);
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let pending = Arc::new(AtomicBool::new(false));
        lock(&self.inner.watches).push((key.clone(), id, pending.clone(), wake));
        Watch { key, id, pending, hub: Arc::downgrade(&self.inner) }
    }

    /// Puts a frame into stream `key` as if a camera had sent it (for tests and tools).
    pub fn feed(&self, key: &Key, frame: CameraFrame) {
        let key = Key::new(&key.device, &key.mode);
        let s = {
            let mut streams = lock(&self.inner.streams);
            match streams.get(&key) {
                Some((s, _)) => s.clone(),
                None => {
                    let s = Arc::new(Stream::new(&key, true));
                    streams.insert(key.clone(), (s.clone(), None));
                    s
                }
            }
        };
        {
            let mut st = lock(&s.status);
            if !st.open {
                st.open = true;
                st.opens += 1;
            }
            st.mode = Some(format!("{}x{} {}", frame.width, frame.height, frame.format.name()));
        }
        s.put(frame, None, 0.0, None);
        wake(&self.inner, &key);
    }

    /// Makes stream `key` one of a camera opened `ago` that has sent nothing yet (for tests).
    #[doc(hidden)]
    pub fn feed_silence(&self, key: &Key, ago: Duration) {
        let key = Key::new(&key.device, &key.mode);
        let s = Arc::new(Stream::new(&key, false));
        lock(&s.status).open = true;
        lock(&s.meter).opened = Instant::now().checked_sub(ago);
        let (inner, stream) = (Arc::downgrade(&self.inner), s.clone());
        let thread = std::thread::Builder::new().spawn(move || watch_stalls(&inner, &stream)).ok();
        lock(&self.inner.streams).insert(key, (s, thread));
    }

    /// Closes every camera (at shutdown) and waits briefly for the threads.
    pub fn shutdown(&self) {
        let all = std::mem::take(&mut *lock(&self.inner.streams));
        let threads: Vec<JoinHandle<()>> = all
            .into_values()
            .filter_map(|(s, t)| {
                s.stop.store(true, Ordering::Release);
                t
            })
            .collect();
        let until = Instant::now() + SHUTDOWN_WAIT;
        for t in threads {
            while !t.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !t.is_finished() {
                log::warn!("a camera thread is still reading; left behind");
                continue;
            }
            if t.join().is_err() {
                log::error!("a camera thread panicked");
            }
        }
    }
}

fn status_of(s: &Stream) -> StreamStatus {
    let mut st = lock(&s.status).clone();
    let m = lock(&s.meter);
    let now = Instant::now();
    let recent: Vec<&Instant> =
        m.arrivals.iter().filter(|t| now.saturating_duration_since(**t) <= RATE_WINDOW).collect();
    st.fps = match (recent.first(), recent.last()) {
        (Some(a), Some(b)) if recent.len() > 1 => {
            let span = b.saturating_duration_since(**a).as_secs_f64();
            if span > 0.0 { (recent.len() - 1) as f64 / span } else { 0.0 }
        }
        _ => 0.0,
    };
    st.delay_ms = m.delay;
    st.copy_ms = m.copy;
    let since = m.arrivals.back().map(|t| now.saturating_duration_since(*t));
    st.since_frame_ms = since.map(|d| d.as_secs_f64() * 1000.0);
    // A camera whose read never comes back cannot report itself; the status does.
    if let Some(since) = m.stalled(now)
        && !st.fed
        && st.error.is_none()
    {
        let what = if st.open { "the camera has sent no frame" } else { "the camera has not opened" };
        st.error = Some(format!("{what} for {:.0} s", since.as_secs_f64()));
    }
    st
}

/// Tells the watchers of `s` when its camera stops or comes back, which its own thread cannot
/// while it is blocked in a read. Ends with the stream.
fn watch_stalls(inner: &Weak<Inner>, s: &Stream) {
    let mut was = false;
    while !s.stop.load(Ordering::Acquire) {
        let Some(hub) = inner.upgrade() else { return };
        let stalled = lock(&s.meter).stalled(Instant::now()).is_some();
        if stalled != was {
            was = stalled;
            wake(&hub, &s.key);
        }
        drop(hub);
        std::thread::sleep(LOOK);
    }
}

/// The stream thread: has the camera opened and read, again after trouble.
fn run(inner: &Weak<Inner>, s: &Arc<Stream>, open: &Arc<Open>, names: &Names, readers: &Mutex<Vec<Reader>>) {
    let stopped = || s.stop.load(Ordering::Acquire);
    let (hub, stream) = (inner.clone(), s.clone());
    let watching =
        std::thread::Builder::new().name("camera watch".into()).spawn(move || watch_stalls(&hub, &stream));
    if let Err(e) = watching {
        log::warn!("camera `{}`: a camera that stops may go unnoticed: {e}", s.key.label());
    }
    while !stopped() {
        let trouble = supervise(inner, s, open, names, readers);
        {
            let mut st = lock(&s.status);
            st.open = false;
            if let Some(e) = trouble {
                if st.error.as_deref() != Some(e.as_str()) {
                    log::warn!("camera `{}`: {e}", s.key.label());
                }
                st.error = Some(e);
            }
        }
        if let Some(i) = inner.upgrade() {
            wake(&i, &s.key);
        }
        let until = Instant::now() + RETRY;
        while !stopped() && Instant::now() < until {
            std::thread::sleep(TICK);
        }
    }
}

/// Has one opening of the camera read on a thread of its own, one of `readers`, until it ends or
/// does not come back out of the driver. The error, if any.
fn supervise(
    inner: &Weak<Inner>,
    s: &Arc<Stream>,
    open: &Arc<Open>,
    names: &Names,
    readers: &Mutex<Vec<Reader>>,
) -> Option<String> {
    let given_up = Arc::new(AtomicBool::new(false));
    let (done, ended) = channel();
    let asked = Instant::now();
    let mut means: Option<Option<String>> = None;
    let mut readers = loop {
        let mut all = lock(readers);
        all.retain(|r| !r.thread.is_finished());
        let named = means.as_ref().and_then(Option::as_deref);
        if all.iter().filter(|r| r.in_the_way_of(s, named)).count() < MAX_STUCK {
            break all;
        }
        drop(all);
        if means.is_none() {
            // Part of a name may stand for several cameras: which one would be opened?
            let list = names().unwrap_or_default();
            means = Some(pick(&list, &s.key.device).and_then(|i| list.get(i).cloned()));
            continue;
        }
        // Readers of a camera that works are done after their next frame.
        if asked.elapsed() > RETRY {
            return Some("the camera's driver no longer answers; restart penumbra".to_string());
        }
        if s.stop.load(Ordering::Acquire) {
            return None;
        }
        std::thread::sleep(TICK);
    };
    lock(&s.meter).opened = Some(Instant::now());
    let reader = {
        let (inner, s, open, given_up) = (inner.clone(), s.clone(), open.clone(), given_up.clone());
        std::thread::Builder::new().name("camera read".into()).spawn(move || {
            let trouble = catch_unwind(AssertUnwindSafe(|| capture(&inner, &s, &*open, &given_up)))
                .unwrap_or_else(|_| Some("the camera thread panicked".to_string()));
            done.send(trouble).ok();
        })
    };
    match reader {
        Ok(thread) => readers.push(Reader { stream: Arc::downgrade(s), given_up: given_up.clone(), thread }),
        Err(e) => return Some(format!("cannot start a thread: {e}")),
    }
    drop(readers);
    loop {
        match ended.recv_timeout(LOOK) {
            Ok(trouble) => return trouble,
            Err(RecvTimeoutError::Disconnected) => return Some("the camera thread ended".to_string()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if lock(&s.meter).hopeless(Instant::now()) {
            given_up.store(true, Ordering::Release);
            let again = !s.stop.load(Ordering::Acquire);
            return again
                .then(|| "the camera's driver does not answer; opening the camera again".to_string());
        }
    }
}

/// One opening of the camera, read until it fails, the stream stops or `given_up` says that
/// another one has taken over. The error, if any.
fn capture(inner: &Weak<Inner>, s: &Arc<Stream>, open: &Open, given_up: &AtomicBool) -> Option<String> {
    let wanted = match Wanted::parse(&s.key.mode) {
        Ok(w) => w,
        Err(e) => return Some(e),
    };
    let (mut cam, opened) = match open(&s.key.device, &wanted) {
        Ok(c) => c,
        Err(e) => return Some(e),
    };
    if given_up.load(Ordering::Acquire) {
        return None;
    }
    let mode: Mode = opened.mode;
    {
        let mut st = lock(&s.status);
        st.device = Some(opened.device.clone());
        st.mode = Some(mode.label());
        st.modes = opened.modes.iter().map(Mode::info).collect();
        st.open = true;
        st.error = None;
        st.opens += 1;
    }
    log::info!("camera `{}`: {} in {}", s.key.label(), opened.device, mode.label());
    let stall = stall_after(mode.fps());
    let mut last_frame = Instant::now();
    {
        let mut m = lock(&s.meter);
        m.last_stamp = None;
        m.opened = Some(last_frame);
        m.stall = stall;
    }
    if let Some(i) = inner.upgrade() {
        wake(&i, &s.key);
    }
    let mut most = stall.max(FIRST_FRAME);
    while !s.stop.load(Ordering::Acquire) {
        let read = cam.read();
        if given_up.load(Ordering::Acquire) {
            return None;
        }
        match read {
            Ok(Some(sample)) => {
                last_frame = Instant::now();
                most = stall;
                let (sx, sy) = mode.format.shift();
                let frame = CameraFrame {
                    width: mode.width,
                    height: mode.height,
                    format: mode.format,
                    y: sample.planes.y,
                    cb: sample.planes.cb,
                    cr: sample.planes.cr,
                    shift: (sx, sy),
                    matrix: sample.matrix,
                    full_range: sample.full_range,
                    sequence: 0,
                    arrived: Instant::now(),
                    delay_ms: sample.delay_ms,
                };
                s.put(frame, sample.stamp, mode.fps(), Some(sample.copy_ms));
                let i = inner.upgrade()?;
                wake(&i, &s.key);
            }
            // Gaps only: a camera that reports them but no frame for long is opened again.
            Ok(None) if last_frame.elapsed() > most => {
                return Some(format!(
                    "the camera sent no frame for {:.0} s",
                    last_frame.elapsed().as_secs_f64()
                ));
            }
            Ok(None) => {}
            Err(e) => return Some(e),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Matrix, PixelFormat};

    fn frame(w: u32, h: u32) -> CameraFrame {
        CameraFrame {
            width: w,
            height: h,
            format: PixelFormat::Nv12,
            y: vec![16; (w * h) as usize],
            cb: vec![128; (w * h / 4) as usize],
            cr: vec![128; (w * h / 4) as usize],
            shift: (1, 1),
            matrix: Matrix::Bt709,
            full_range: false,
            sequence: 0,
            arrived: Instant::now(),
            delay_ms: Some(20.0),
        }
    }

    #[test]
    fn a_camera_counts_as_stopped_after_five_seconds_or_four_frames() {
        assert_eq!(stall_after(30.0), STALL);
        assert_eq!(stall_after(0.0), STALL);
        assert_eq!(stall_after(0.5), Duration::from_secs(8));
    }

    #[test]
    fn a_camera_without_a_first_frame_says_so() {
        let hub = Hub::new();
        let key = Key::new("silent", "");
        // A slow camera gets its time.
        hub.feed_silence(&key, FIRST_FRAME - Duration::from_secs(5));
        assert_eq!(hub.stream_status(&key).unwrap().error, None);

        let key = Key::new("dead", "");
        let (woken, wakes) = std::sync::mpsc::channel();
        let _watch = hub.watch(
            &key,
            Arc::new(move || {
                woken.send(()).ok();
            }),
        );
        hub.feed_silence(&key, FIRST_FRAME + Duration::from_secs(1));
        let error = hub.stream_status(&key).unwrap().error.unwrap();
        assert!(error.contains("no frame for 16 s"), "{error}");
        wakes.recv_timeout(Duration::from_secs(10)).expect("the node is not told");
        hub.shutdown();
    }

    #[test]
    fn a_camera_opened_again_gets_time_for_its_first_frame() {
        let now = Instant::now();
        let at = |s: u64| now + Duration::from_secs(s);
        let mut m = Meter { opened: Some(at(0)), ..Meter::default() };
        m.arrivals.push_back(at(2));
        assert_eq!(m.stalled(at(7)), None);
        assert_eq!(m.stalled(at(8)), Some(Duration::from_secs(6)), "it had sent frames");
        m.opened = Some(at(10));
        assert_eq!(m.stalled(at(25)), None);
        assert_eq!(m.stalled(at(26)), Some(Duration::from_secs(16)));
        // One frame in four seconds: 16 s for four of them.
        let slow = Meter { opened: Some(at(0)), stall: stall_after(0.25), ..Meter::default() };
        assert_eq!(slow.stalled(at(16)), None);
        assert!(slow.stalled(at(17)).is_some());
    }

    /// A camera whose first `stuck` readers never come back, until the sender of `release` is
    /// dropped; the later ones deliver frames.
    struct Unplugged {
        stuck: bool,
        release: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
    }

    impl Camera for Unplugged {
        fn read(&mut self) -> Result<Option<Sample>, String> {
            if self.stuck {
                lock(&self.release).recv().ok();
            }
            std::thread::sleep(Duration::from_millis(10));
            let f = frame(4, 2);
            Ok(Some(Sample {
                planes: crate::frame::Planes { y: f.y, cb: f.cb, cr: f.cr },
                matrix: f.matrix,
                full_range: false,
                stamp: None,
                delay_ms: None,
                copy_ms: 0.0,
            }))
        }
    }

    /// A hub of such cameras, how often one was opened, and what lets the stuck ones go.
    fn unplugged(stuck: u64) -> (Hub, Arc<AtomicU64>, std::sync::mpsc::Sender<()>) {
        cameras(&["cam"], "", stuck)
    }

    /// [`unplugged`] with the cameras `names`, of which only the one called `dead` gets stuck (empty:
    /// each).
    fn cameras(
        names: &'static [&'static str],
        dead: &'static str,
        stuck: u64,
    ) -> (Hub, Arc<AtomicU64>, std::sync::mpsc::Sender<()>) {
        let (hold, release) = channel();
        let release = Arc::new(Mutex::new(release));
        let opens = Arc::new(AtomicU64::new(0));
        let count = opens.clone();
        let open = move |pattern: &str, _: &Wanted| {
            let device = pick(names, pattern).and_then(|i| names.get(i)).unwrap_or(&"cam");
            let stuck = (dead.is_empty() || dead == *device) && count.fetch_add(1, Ordering::Relaxed) < stuck;
            let mode = Mode { index: 0, width: 4, height: 2, rate: (30, 1), format: PixelFormat::Nv12 };
            let opened = Opened { device: device.to_string(), mode, modes: vec![mode] };
            Ok((Box::new(Unplugged { stuck, release: release.clone() }) as Box<dyn Camera>, opened))
        };
        let list = move || Ok(names.iter().map(|n| n.to_string()).collect());
        let hub = Hub::opening(Arc::new(open), Arc::new(list));
        (hub, opens, hold)
    }

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "waited in vain for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Lets the camera of `key` have waited for its next frame for minutes.
    fn age(hub: &Hub, key: &Key) {
        lock(&hub.stream(key).unwrap().meter).opened =
            Instant::now().checked_sub(STALL + FIRST_FRAME + GIVE_UP);
    }

    #[test]
    fn a_camera_whose_read_never_returns_is_opened_again() {
        let (hub, opens, hold) = unplugged(1);
        let key = Key::new("cam", "");
        hub.set_wanted(std::slice::from_ref(&key));
        until("the first opening", || hub.stream_status(&key).is_some_and(|s| s.open));
        age(&hub, &key);
        until("the reader to be given up", || {
            hub.stream_status(&key).and_then(|s| s.error).is_some_and(|e| e.contains("opening the camera"))
        });
        until("frames again", || hub.latest(&key).is_some());
        let st = hub.stream_status(&key).unwrap();
        assert!(st.open && st.error.is_none(), "{st:?}");
        assert_eq!((st.opens, opens.load(Ordering::Relaxed)), (2, 2));
        // The first read comes back late: its frame and its end change nothing.
        drop(hold);
        std::thread::sleep(Duration::from_millis(100));
        let st = hub.stream_status(&key).unwrap();
        assert!(st.open && st.error.is_none() && st.opens == 2, "{st:?}");
        hub.shutdown();
    }

    #[test]
    fn a_driver_that_never_answers_keeps_a_bounded_number_of_threads() {
        let (hub, opens, hold) = unplugged(u64::MAX);
        let key = Key::new("cam", "");
        hub.set_wanted(std::slice::from_ref(&key));
        for n in 1..=MAX_STUCK as u64 {
            until("an opening", || hub.stream_status(&key).is_some_and(|s| s.open && s.opens == n));
            age(&hub, &key);
            until("the reader to be given up", || !hub.stream_status(&key).unwrap().open);
        }
        until("the advice", || {
            hub.stream_status(&key).and_then(|s| s.error).is_some_and(|e| e.contains("restart penumbra"))
        });
        assert_eq!(opens.load(Ordering::Relaxed), MAX_STUCK as u64);
        // A driver that comes back frees the way.
        drop(hold);
        until("frames", || hub.latest(&key).is_some());
        hub.shutdown();
    }

    #[test]
    fn a_stream_made_anew_does_not_start_the_limit_over() {
        let (hub, opens, hold) = unplugged(u64::MAX);
        let key = Key::new("cam", "");
        let most = MAX_STUCK as u64;
        // Wanted and not wanted in turn, sooner than a reader is given up.
        for _ in 0..3 * most {
            let before = opens.load(Ordering::Relaxed);
            hub.set_wanted(std::slice::from_ref(&key));
            let start = Instant::now();
            while opens.load(Ordering::Relaxed) == before && start.elapsed() < Duration::from_millis(300) {
                std::thread::sleep(Duration::from_millis(5));
            }
            hub.set_wanted(&[]);
        }
        assert_eq!(opens.load(Ordering::Relaxed), most, "each stream started its own count");
        // The same camera under another part of its name and in another mode says why it waits.
        let other = Key::new("CA", "@30");
        hub.set_wanted(std::slice::from_ref(&other));
        until("the reason", || {
            hub.stream_status(&other).and_then(|s| s.error).is_some_and(|e| e.contains("driver"))
        });
        assert_eq!(opens.load(Ordering::Relaxed), most);
        // Another camera is not held up.
        let healthy = Key::new("another", "");
        hub.set_wanted(&[other.clone(), healthy.clone()]);
        until("the other camera", || hub.stream_status(&healthy).is_some_and(|s| s.open));
        // A driver that comes back frees the way.
        drop(hold);
        until("frames", || hub.latest(&other).is_some());
        hub.shutdown();
    }

    #[test]
    fn a_stuck_camera_does_not_hold_up_one_whose_name_is_part_of_its_name() {
        let (hub, opens, hold) = cameras(&["USB Camera Pro", "USB Camera"], "USB Camera Pro", u64::MAX);
        let pro = Key::new("camera pro", "");
        hub.set_wanted(std::slice::from_ref(&pro));
        for n in 1..=MAX_STUCK as u64 {
            until("an opening", || hub.stream_status(&pro).is_some_and(|s| s.open && s.opens == n));
            age(&hub, &pro);
            until("the reader to be given up", || !hub.stream_status(&pro).unwrap().open);
        }
        let plain = Key::new("usb camera", "");
        // Means the stuck one: the first with it in its name.
        let part = Key::new("USB", "");
        hub.set_wanted(&[pro, plain.clone(), part.clone()]);
        until("the other camera", || hub.latest(&plain).is_some());
        until("the reason", || {
            hub.stream_status(&part).and_then(|s| s.error).is_some_and(|e| e.contains("driver"))
        });
        assert_eq!(opens.load(Ordering::Relaxed), MAX_STUCK as u64, "the stuck one is not opened again");
        drop(hold);
        hub.shutdown();
    }

    #[test]
    fn the_newest_frame_wins_and_watchers_wake_once() {
        let hub = Hub::new();
        let key = Key::new(" cam ", "");
        let count = Arc::new(AtomicU64::new(0));
        let c = count.clone();
        let w = hub.watch(
            &key,
            Arc::new(move || {
                c.fetch_add(1, Ordering::Relaxed);
            }),
        );
        assert!(hub.latest(&key).is_none());
        hub.feed(&key, frame(4, 2));
        hub.feed(&key, frame(8, 4));
        assert_eq!(count.load(Ordering::Relaxed), 1);
        let f = hub.latest(&Key::new("cam", "")).unwrap();
        assert_eq!((f.width, f.sequence), (8, 2));
        w.ack();
        hub.feed(&key, frame(4, 2));
        assert_eq!(count.load(Ordering::Relaxed), 2);
        let st = hub.stream_status(&key).unwrap();
        assert!(st.fed && st.open);
        assert_eq!((st.frames, st.opens), (3, 1));
        assert_eq!(st.delay_ms, Some(20.0));
        drop(w);
        hub.feed(&key, frame(4, 2));
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn gaps_in_the_cameras_timestamps_count_as_dropped() {
        let s = Stream::new(&Key::default(), true);
        // 60 fps: a period is 166_667 units of 100 ns.
        for stamp in [0, 166_667, 333_333, 833_333, 1_000_000] {
            s.put(frame(2, 2), Some(stamp), 60.0, None);
        }
        assert_eq!(lock(&s.status).dropped, 2);
    }

    #[test]
    fn a_stream_without_a_camera_reports_why() {
        let hub = Hub::new();
        let key = Key::new("no such camera anywhere", "");
        hub.set_wanted(std::slice::from_ref(&key));
        let until = Instant::now() + Duration::from_secs(10);
        while hub.stream_status(&key).and_then(|s| s.error).is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let st = hub.stream_status(&key).unwrap();
        assert!(!st.open);
        assert!(st.error.is_some(), "{st:?}");
        hub.set_wanted(&[]);
        assert!(hub.stream_status(&key).is_none());
        hub.shutdown();
    }
}
