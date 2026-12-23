//! Receiving one source: a thread of its own finds the source, connects and keeps the newest
//! picture and the audio since the node last took it; the node uploads the picture when it
//! cooks. The cook thread never waits for the network.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use penumbra_core::lock;

use crate::convert::Picture;
use crate::directory;
use crate::ffi::{self, Bandwidth, Capture, ColorFormat, Recv, Source};

/// Most seconds of audio kept for the node; older samples are dropped.
pub const MAX_AUDIO_SECONDS: f64 = 0.5;
/// Least time between two wakes for audio alone (pictures wake at once).
const AUDIO_WAKE: Duration = Duration::from_millis(15);
/// How often the thread looks for a source not found yet.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// The longest pause before the thread tries again what the runtime refused. The pauses begin at
/// [`LOOK_EVERY`] and double.
const MAX_PAUSE: Duration = Duration::from_secs(4);

/// Audio taken from a receiver: one buffer per channel at `rate`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    pub rate: u32,
    pub channels: Vec<Vec<f32>>,
}

/// Where a receiver stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The source connected to (or being connected to), by its full name.
    pub source: Option<String>,
    pub connected: bool,
    /// Why there is no picture, when there is a reason.
    pub error: Option<String>,
    /// Frames per second as the sender states them.
    pub frame_rate: f64,
    pub frames: u64,
}

#[derive(Default)]
struct AudioQueue {
    rate: u32,
    channels: Vec<VecDeque<f32>>,
}

struct Shared {
    stop: AtomicBool,
    /// The newest picture not taken yet, replaced by every new one.
    picture: Mutex<Option<Picture>>,
    /// Buffers of taken pictures, to receive into again.
    spare: Mutex<Vec<Vec<u8>>>,
    audio: Mutex<AudioQueue>,
    want_audio: AtomicBool,
    status: Mutex<Status>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            stop: AtomicBool::new(false),
            picture: Mutex::new(None),
            spare: Mutex::new(Vec::new()),
            audio: Mutex::new(AudioQueue::default()),
            want_audio: AtomicBool::new(false),
            status: Mutex::new(Status::default()),
            wake: Box::new(wake),
        }
    }
}

/// One receiving node's connection. Dropping it ends the thread (within a tenth of a second,
/// without waiting for it).
pub struct Receiver {
    shared: Arc<Shared>,
}

impl Receiver {
    /// Starts receiving the source `wanted` names ([`directory::find`]); `wake` is called when
    /// a picture (or, while wanted, audio) arrives.
    pub fn new(
        wanted: &str,
        bandwidth: Bandwidth,
        name: &str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Receiver, String> {
        let ndi = ffi::runtime()?;
        let shared = Arc::new(Shared::new(wake));
        let thread = shared.clone();
        let (wanted, name) = (wanted.trim().to_string(), name.to_string());
        std::thread::Builder::new()
            .name("ndi receive".into())
            .spawn(move || run(ndi, &thread, &wanted, bandwidth, &name))
            .map_err(|e| format!("cannot start receiving: {e}"))?;
        Ok(Receiver { shared })
    }

    /// Whether audio is kept for [`Receiver::take_audio`]; off, arriving audio is dropped.
    pub fn want_audio(&self, on: bool) {
        let was = self.shared.want_audio.swap(on, Ordering::AcqRel);
        if was && !on {
            *lock(&self.shared.audio) = AudioQueue::default();
        }
    }

    /// The newest picture, if it arrived after the last one taken.
    pub fn take_picture(&self) -> Option<Picture> {
        lock(&self.shared.picture).take()
    }

    /// Hands a taken picture's buffer back to receive into.
    pub fn recycle(&self, picture: Picture) {
        let mut spare = lock(&self.shared.spare);
        if spare.len() < 2 {
            spare.push(picture.data);
        }
    }

    /// The audio since the last call; empty channels when none came.
    pub fn take_audio(&self) -> Audio {
        let mut q = lock(&self.shared.audio);
        let rate = q.rate;
        let channels = q.channels.iter_mut().map(|c| c.drain(..).collect()).collect();
        Audio { rate, channels }
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

fn set_status(shared: &Shared, f: impl FnOnce(&mut Status)) {
    f(&mut lock(&shared.status));
}

/// Finds the source and connects to it, for as long as that takes; `None` when told to stop.
fn connect<R>(
    shared: &Shared,
    wanted: &str,
    find: impl Fn() -> Result<Option<Source>, String>,
    create: impl Fn(&Source) -> Result<R, String>,
) -> Option<R> {
    let label = if wanted.is_empty() { "a source".to_string() } else { format!("`{wanted}`") };
    let mut pause = LOOK_EVERY;
    while !shared.stop.load(Ordering::Acquire) {
        let refused = match find() {
            Ok(Some(source)) => {
                set_status(shared, |s| {
                    s.source = Some(source.name.clone());
                    s.error = None;
                });
                match create(&source) {
                    Ok(r) => return Some(r),
                    Err(e) => e,
                }
            }
            Ok(None) => {
                let error = (!directory::settling()).then(|| format!("no NDI source {label} on the network"));
                set_status(shared, |s| s.error = error);
                std::thread::sleep(LOOK_EVERY);
                continue;
            }
            Err(e) => e,
        };
        set_status(shared, |s| s.error = Some(refused));
        (shared.wake)();
        let until = Instant::now() + pause;
        while !shared.stop.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(LOOK_EVERY.min(pause));
        }
        pause = (pause * 2).min(MAX_PAUSE);
    }
    None
}

fn run(ndi: &'static ffi::Ndi, shared: &Shared, wanted: &str, bandwidth: Bandwidth, name: &str) {
    let create = |source: &Source| Recv::new(ndi, source, bandwidth, ColorFormat::Fastest, name);
    let Some(recv) = connect(shared, wanted, || directory::find(wanted), create) else { return };
    (shared.wake)();
    let mut last_audio_wake = Instant::now();
    let mut last_check = Instant::now();
    while !shared.stop.load(Ordering::Acquire) {
        match recv.capture(100) {
            Capture::Video(frame) => {
                let Some(bytes) = frame.data() else {
                    let what = ffi::fourcc::name(frame.fourcc());
                    set_status(shared, |s| {
                        s.error = Some(format!(
                            "{}x{} {what} pictures are not taken",
                            frame.width(),
                            frame.height()
                        ));
                    });
                    (shared.wake)();
                    continue;
                };
                let mut data = lock(&shared.spare).pop().unwrap_or_default();
                data.clear();
                data.extend_from_slice(bytes);
                let picture = Picture {
                    width: frame.width(),
                    height: frame.height(),
                    fourcc: frame.fourcc(),
                    stride: frame.stride(),
                    data,
                    field: frame.is_field(),
                };
                let rate = frame.frame_rate();
                drop(frame);
                let old = lock(&shared.picture).replace(picture);
                if let Some(old) = old {
                    let mut spare = lock(&shared.spare);
                    if spare.len() < 2 {
                        spare.push(old.data);
                    }
                }
                set_status(shared, |s| {
                    s.connected = true;
                    s.error = None;
                    s.frame_rate = rate;
                    s.frames += 1;
                });
                (shared.wake)();
            }
            Capture::Audio(frame) => {
                if !shared.want_audio.load(Ordering::Acquire) {
                    continue;
                }
                let rate = frame.sample_rate();
                let n = frame.channels();
                {
                    let mut q = lock(&shared.audio);
                    if q.rate != rate || q.channels.len() != n {
                        *q = AudioQueue { rate, channels: vec![VecDeque::new(); n] };
                    }
                    let cap = (f64::from(rate.max(1)) * MAX_AUDIO_SECONDS) as usize;
                    for (c, queue) in q.channels.iter_mut().enumerate() {
                        if let Some(samples) = frame.channel(c) {
                            queue.extend(samples.iter().map(|v| if v.is_finite() { *v } else { 0.0 }));
                        }
                        let over = queue.len().saturating_sub(cap);
                        queue.drain(..over);
                    }
                }
                if last_audio_wake.elapsed() >= AUDIO_WAKE {
                    last_audio_wake = Instant::now();
                    (shared.wake)();
                }
            }
            Capture::Lost => set_status(shared, |s| s.connected = false),
            Capture::Nothing | Capture::Other => {}
        }
        if last_check.elapsed() >= Duration::from_millis(500) {
            last_check = Instant::now();
            let connected = recv.connected();
            set_status(shared, |s| s.connected = connected);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    #[test]
    fn a_receiver_the_runtime_refuses_is_tried_again() {
        let wakes = Arc::new(AtomicU32::new(0));
        let woken = wakes.clone();
        let shared = Arc::new(Shared::new(move || {
            woken.fetch_add(1, Ordering::Relaxed);
        }));
        let (thread, calls) = (shared.clone(), Arc::new((AtomicU32::new(0), AtomicU32::new(0))));
        let seen = calls.clone();
        // Looking fails once, then creating the receiver does; the third time works.
        let connecting = std::thread::spawn(move || {
            let find = || match seen.0.fetch_add(1, Ordering::Relaxed) {
                0 => Err("cannot look".to_string()),
                _ => Ok(Some(Source { name: "A (OBS)".into(), url: String::new() })),
            };
            let create = |_: &Source| match seen.1.fetch_add(1, Ordering::Relaxed) {
                0 => {
                    assert_eq!(lock(&thread.status).error, None);
                    Err("cannot connect".to_string())
                }
                _ => Ok(()),
            };
            connect(&thread, "", find, create)
        });
        let start = Instant::now();
        while !connecting.is_finished() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(connecting.is_finished(), "still connecting");
        assert_eq!(connecting.join().unwrap(), Some(()));
        assert_eq!((calls.0.load(Ordering::Relaxed), calls.1.load(Ordering::Relaxed)), (3, 2));
        assert_eq!(wakes.load(Ordering::Relaxed), 2, "the node shows each refusal");
        let st = lock(&shared.status).clone();
        assert_eq!((st.source.as_deref(), st.error), (Some("A (OBS)"), None));
    }

    #[test]
    fn a_receiver_dropped_while_it_waits_ends() {
        let shared = Shared::new(|| ());
        shared.stop.store(true, Ordering::Release);
        let got = connect(&shared, "", || Err("no".into()), |_| Ok(()));
        assert_eq!(got, None);
    }
}
