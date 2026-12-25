//! One output window, borderless fullscreen on its display (or a desktop window for a projector
//! with `window` on), presented from its own thread on the shared device (decided by
//! measurement), so vsync on one display blocks neither the editor nor another output.
//!
//! Every frame the thread waits for the display: for its vertical blank ([`Vblank`], Windows), then
//! for the next surface texture, which is free right after it. The texture alone would do while
//! the system hands the pictures straight to the display, but not while it composes the window:
//! then it may come free at the pace of another display. The thread then draws whatever the cook thread published
//! last. The window that paces the show clock first tells the engine ([`Engine::vsync`]) and
//! waits up to three quarters of a refresh period for the frame that cooks in response, so its
//! picture is one frame old; the others take the latest frame without waiting.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use penumbra_core::{NodeId, lock};
use penumbra_engine::{Engine, OUTPUT_WAIT};
use penumbra_gpu::{Gpu, Projection, Vblank};
use penumbra_ops::out::{Shows, TestClock, WindowInfo, item};
use winit::window::Window;

use crate::surface::{GIVE_UP, MAX_BACKOFF, Next, Upkeep};

/// Frame statistics, reset every [`REPORT`].
const REPORT: Duration = Duration::from_secs(1);
/// Missed frames are not counted this long after the window opens (the display mode settles).
const WARMUP: Duration = Duration::from_secs(1);
/// The longest wait for the display's vertical blank, in refresh periods. Past it the display
/// gives none, and the surface texture paces alone.
const VBLANK_WAIT: f64 = 1.5;
/// And never longer than this, whatever refresh rate the system claims: closing the window waits
/// for the thread.
const VBLANK_WAIT_MOST: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Stats {
    first: Option<Instant>,
    last_acquire: Option<Instant>,
    period_start: Option<Instant>,
    period_frames: u64,
    period_max: Duration,
    fps: f64,
    max_ms: f64,
    missed: u64,
    /// The last picture that reached the window, or would have if nothing covered it.
    picture: Option<Instant>,
    error: Option<String>,
}

impl Stats {
    fn frame(&mut self, now: Instant, refresh: Duration) {
        let first = *self.first.get_or_insert(now);
        if let Some(last) = self.last_acquire {
            let gap = now.saturating_duration_since(last);
            if gap > refresh.mul_f64(1.5) && now.saturating_duration_since(first) > WARMUP {
                self.missed += 1;
            }
            self.period_max = self.period_max.max(gap);
        }
        self.last_acquire = Some(now);
        self.period_frames += 1;
        let start = *self.period_start.get_or_insert(now);
        let span = now.saturating_duration_since(start);
        if span >= REPORT {
            self.fps = (self.period_frames.saturating_sub(1)) as f64 / span.as_secs_f64().max(1e-3);
            self.max_ms = self.period_max.as_secs_f64() * 1000.0;
            self.period_start = Some(now);
            self.period_frames = 1;
            self.period_max = Duration::ZERO;
        }
    }
}

/// What the event loop thread and the presentation thread share.
struct Shared {
    stop: AtomicBool,
    paces: AtomicBool,
    /// Physical size as `w << 32 | h`, from `Resized`.
    size: AtomicU64,
    /// The display's refresh period in nanoseconds. It changes under an open window when someone
    /// gives the display another mode of the same size.
    refresh: AtomicU64,
    /// The projector nodes shown in this window.
    nodes: Mutex<Vec<NodeId>>,
    stats: Mutex<Stats>,
}

impl Shared {
    fn refresh(&self) -> Duration {
        Duration::from_nanos(self.refresh.load(Ordering::Relaxed))
    }
}

/// The refresh period of a display, in nanoseconds.
fn refresh_ns(hz: f64) -> u64 {
    (1e9 / hz.clamp(1.0, 1000.0)).round() as u64
}

fn pack(w: u32, h: u32) -> u64 {
    (u64::from(w) << 32) | u64::from(h)
}

fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, (v & 0xffff_ffff) as u32)
}

pub struct OutputWindow {
    pub window: Arc<Window>,
    /// The display id it was opened for, and the OS name of that display.
    pub display: String,
    pub os_name: String,
    pub opened: Instant,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl OutputWindow {
    /// Starts presenting into `window` (already created fullscreen on its display).
    pub fn start(
        window: Arc<Window>,
        display: String,
        os_name: String,
        refresh_hz: f64,
        instance: &wgpu::Instance,
        gpu: Gpu,
        engine: Arc<Engine>,
    ) -> Result<Self, String> {
        let surface = instance.create_surface(Arc::clone(&window)).map_err(|e| format!("no surface: {e}"))?;
        let s = window.inner_size();
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            paces: AtomicBool::new(false),
            size: AtomicU64::new(pack(s.width, s.height)),
            refresh: AtomicU64::new(refresh_ns(refresh_hz)),
            nodes: Mutex::new(Vec::new()),
            stats: Mutex::new(Stats::default()),
        });
        let thread_shared = Arc::clone(&shared);
        let label = display.clone();
        // A desktop window has no display of its own.
        let mut vblank = Vblank::new(&os_name, || {
            if !penumbra_system::process::raise_thread_priority() {
                log::debug!("the thread that waits for the display runs at normal priority");
            }
        });
        let thread = std::thread::Builder::new()
            .name(format!("output {display}"))
            .spawn(move || {
                // It has to wake at the vsync and present before the next one, however busy
                // the machine is. It sleeps for nearly all of the frame.
                if !penumbra_system::process::favor_thread() {
                    log::debug!("output {label}: the thread runs at normal priority");
                }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    present_loop(&surface, &gpu, &engine, &thread_shared, vblank.as_mut())
                }));
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(e),
                    Err(_) => Some("the output thread panicked".to_string()),
                };
                if let Some(e) = error {
                    log::error!("output {label}: {e}");
                    lock(&thread_shared.stats).error = Some(e);
                }
            })
            .map_err(|e| format!("cannot start the output thread: {e}"))?;
        Ok(Self { window, display, os_name, opened: Instant::now(), shared, thread: Some(thread) })
    }

    pub fn resized(&self, width: u32, height: u32) {
        self.shared.size.store(pack(width, height), Ordering::Relaxed);
    }

    /// The display's refresh rate, as the system says it now.
    pub fn set_refresh(&self, hz: f64) {
        self.shared.refresh.store(refresh_ns(hz), Ordering::Relaxed);
    }

    pub fn set_nodes(&self, nodes: Vec<NodeId>) {
        let mut current = lock(&self.shared.nodes);
        if *current != nodes {
            *current = nodes;
        }
    }

    /// The projector nodes it shows.
    pub fn nodes(&self) -> Vec<NodeId> {
        lock(&self.shared.nodes).clone()
    }

    pub fn set_paces(&self, paces: bool) {
        self.shared.paces.store(paces, Ordering::Relaxed);
    }

    pub fn paces(&self) -> bool {
        self.shared.paces.load(Ordering::Relaxed)
    }

    /// Whether the thread has stopped (an error it reported, or a panic).
    pub fn failed(&self) -> Option<String> {
        lock(&self.shared.stats).error.clone()
    }

    /// When it last had a picture. A window that something covers completely may get none and
    /// counts as if it did.
    pub fn last_picture(&self) -> Option<Instant> {
        lock(&self.shared.stats).picture
    }

    pub fn info(&self) -> WindowInfo {
        let (w, h) = unpack(self.shared.size.load(Ordering::Relaxed));
        let stats = lock(&self.shared.stats);
        WindowInfo {
            display: self.display.clone(),
            size: [w, h],
            fps: stats.fps,
            missed: stats.missed,
            max_ms: stats.max_ms,
            paces: self.paces(),
            error: stats.error.clone(),
        }
    }

    /// Stops the thread and waits for it; the window closes when `self` is dropped.
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            log::error!("output {}: the thread panicked", self.display);
        }
    }
}

impl Drop for OutputWindow {
    fn drop(&mut self) {
        self.stop();
    }
}

fn present_loop(
    surface: &wgpu::Surface<'static>,
    gpu: &Gpu,
    engine: &Engine,
    shared: &Shared,
    mut vblank: Option<&mut Vblank>,
) -> Result<(), String> {
    let caps = surface.get_capabilities(gpu.adapter());
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .or_else(|| caps.formats.first().copied())
        .ok_or("the display's surface does not work with this GPU")?;
    let size = unpack(shared.size.load(Ordering::Relaxed));
    let (w, h) = (size.0.max(1), size.1.max(1));
    let mut config = surface
        .get_default_config(gpu.adapter(), w, h)
        .ok_or("the display's surface does not work with this GPU")?;
    config.format = format;
    config.present_mode = wgpu::PresentMode::Fifo;
    config.desired_maximum_frame_latency = 1;
    gpu.configure_surface(surface, &config).map_err(|e| e.0)?;
    let mut upkeep = Upkeep::new((w, h));
    let mut drawer = Projection::new(gpu);
    // What a projector showing its test pattern binds as its (unread) texture.
    let blank = penumbra_gpu::Tex::new(gpu, 1, 1, "blank").map_err(|e| e.to_string())?;
    log::info!("output: {}x{} {format:?}, Fifo", config.width, config.height);
    let mut last_pass = 0;
    // Frames presented, and since when (frames, late ones) a projector here shows the motion
    // pattern, which moves on by presented frames.
    let mut presented: u64 = 0;
    let mut motion: Option<(u64, u64)> = None;
    // The last configure error, for the message if the window is given up.
    let mut problem = String::new();
    while !shared.stop.load(Ordering::Relaxed) {
        match upkeep.next(unpack(shared.size.load(Ordering::Relaxed)), Instant::now()) {
            Next::Acquire => {}
            Next::Configure { size, wait } => {
                // Each attempt waits for the GPU to idle and holds off every other submission,
                // so retrying at full speed would stall the editor and the cook thread.
                std::thread::sleep(wait);
                (config.width, config.height) = size;
                let result = gpu.configure_surface(surface, &config);
                let first = upkeep.configured(size, result.is_ok(), Instant::now());
                if let Err(e) = result {
                    if first {
                        log::warn!("output: {}, trying again", e.0);
                    }
                    problem = e.0;
                }
                continue;
            }
            Next::Sleep => {
                std::thread::sleep(MAX_BACKOFF);
                continue;
            }
            Next::GiveUp => {
                let seconds = GIVE_UP.as_secs();
                return Err(format!("no picture for {seconds} s, a new window is needed: {problem}"));
            }
        }
        if let Some(v) = vblank.as_deref_mut() {
            v.wait(shared.refresh().mul_f64(VBLANK_WAIT).min(VBLANK_WAIT_MOST));
        }
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Lost => {
                if upkeep.lost(Instant::now()) {
                    log::warn!("output: the surface is lost, configuring it again");
                    problem = "the surface is lost".to_string();
                }
                continue;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                if upkeep.outdated() {
                    log::warn!("output: the surface stays outdated, retrying with backoff");
                }
                continue;
            }
            // Not configured, whatever the last configure said.
            wgpu::CurrentSurfaceTexture::Validation => {
                if upkeep.invalid(Instant::now()) {
                    log::warn!("output: the surface is not usable, configuring it again");
                    problem = "the surface is not usable".to_string();
                }
                continue;
            }
            other => {
                // Occluded (minimised, or covered on some systems) or a timeout: try again shortly.
                if matches!(other, wgpu::CurrentSurfaceTexture::Occluded) {
                    lock(&shared.stats).picture = Some(Instant::now());
                }
                log::debug!("output: no surface texture ({other:?})");
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        let now = Instant::now();
        let refresh = shared.refresh();
        let missed = {
            let mut stats = lock(&shared.stats);
            stats.frame(now, refresh);
            stats.missed
        };
        let out = if shared.paces.load(Ordering::Relaxed) {
            engine.vsync(now);
            engine.wait_output(last_pass, refresh.mul_f64(OUTPUT_WAIT))
        } else {
            engine.output()
        };
        last_pass = out.pass;
        let nodes = lock(&shared.nodes).clone();
        let shown = |p: &&penumbra_ops::out::ProjectorFrame| p.active && nodes.contains(&p.node);
        motion = if out.projectors.iter().filter(shown).any(|p| p.test == Some(Shows::Motion)) {
            Some(motion.unwrap_or((presented, missed)))
        } else {
            None
        };
        let (frames, late) =
            motion.map_or((0, 0), |(f, l)| (presented.saturating_sub(f), missed.saturating_sub(l)));
        let clock = TestClock { frame: frames, late, now };
        let (fw, fh) = (config.width as f32, config.height as f32);
        let items: Vec<_> = out
            .projectors
            .iter()
            .filter(shown)
            .filter_map(|p| {
                // A projector in a window fills it; `viewport` is a part of a display.
                let viewport = if p.window { [0.0, 0.0, 1.0, 1.0] } else { p.viewport };
                let [x, y, w, h] = viewport.map(|v| v.clamp(0.0, 1.0) as f32);
                item(p, &blank, [x * fw, y * fh, w * fw, h * fh], &clock)
            })
            .collect();
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        if let Err(e) = drawer.draw(gpu, &view, format, (config.width, config.height), false, &items) {
            // The pipeline did not build: nothing will ever draw, so stop and report.
            return Err(e.to_string());
        }
        drop(view);
        gpu.present(frame);
        presented += 1;
        lock(&shared.stats).picture = Some(Instant::now());
        if let Some(n) = upkeep.frame() {
            log::info!("output: surface back after {n} reconfigures");
        }
        // Which pass each projector shows, for measurements that wait for their change.
        engine.board().update(|b| {
            for p in out.projectors.iter().filter(|p| p.active && nodes.contains(&p.node)) {
                b.presented.insert(p.node, out.pass);
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refresh_period_follows_the_rate() {
        assert_eq!((refresh_ns(60.0), refresh_ns(165.0)), (16_666_667, 6_060_606));
        assert_eq!((refresh_ns(0.0), refresh_ns(f64::INFINITY)), (1_000_000_000, 1_000_000));
    }

    #[test]
    fn stats_count_missed_frames() {
        let start = Instant::now();
        let refresh = Duration::from_micros(16_667);
        let mut s = Stats::default();
        for i in 0..121u64 {
            // Frame 5 (warm-up, not counted) and frame 90 come two periods late.
            let extra = if i >= 90 {
                4
            } else if i >= 5 {
                2
            } else {
                0
            };
            s.frame(start + refresh * (i + extra) as u32, refresh);
        }
        assert_eq!(s.missed, 1);
        assert!(s.fps > 55.0 && s.fps < 61.0, "{}", s.fps);
        assert!(s.max_ms > 49.0, "{}", s.max_ms);
    }
}
