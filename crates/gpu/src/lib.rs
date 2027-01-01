//! The GPU side of penumbra: one wgpu device shared by the cook thread, the UI and the projector
//! outputs; textures as they flow between `tex` nodes; fullscreen shader passes with declared
//! parameters; readback to the CPU for snapshots; image files; video planes, in and out.
//!
//! Conventions every `tex` node follows:
//! - textures are [`FORMAT`] (RGBA, 16-bit float), **linear light, premultiplied alpha**;
//!   values above 1 are allowed (HDR). Pictures loaded from files of 32-bit floats (the maps a
//!   scan writes) are [`FLOAT_FORMAT`] instead, so they keep the precision of a sub-pixel
//!   position, and so is the output of a pass compiled for it (simulation state,
//!   [`Pass::compile_in`]): every pass samples them like the others, and readback and copies
//!   turn them into [`FORMAT`] where they need it ([`Gpu::to_half`]). A node may also write
//!   [`BYTE_FORMAT`] (8 bits, sRGB-encoded by the hardware, still linear to every pass) to save
//!   memory, clamped to 0..1;
//! - texture coordinates have their origin at the **top left**, `y` pointing down (as wgpu and
//!   image files have it);
//! - a node's resolution is fixed (a parameter or its input's), never derived from downstream.
//!
//! Errors never panic: wgpu's default handler for errors outside an error scope panics, so
//! [`Gpu::new`] replaces it with one that logs and counts ([`Gpu::errors`]).

pub mod bc;
pub mod buffer;
pub mod canvas;
pub mod chain;
pub mod compute;
pub mod deferred;
pub mod environment;
pub mod expression;
pub(crate) mod finer;
pub mod geo;
pub mod header;
pub mod image;
pub mod layers;
pub(crate) mod loop_reads;
pub mod pass;
pub mod points;
pub mod projection;
pub mod readback;
pub mod render;
pub mod scatter;
pub mod shapes;
pub mod stack;
pub mod surfaces;
pub mod tex;
pub mod timing;
pub mod vblank;
pub mod video;
pub mod vram;
pub mod yuv;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

use penumbra_core::{Error, lock};

pub use buffer::{Buffer, BufferKey, BufferRead, BufferRing};
pub use canvas::{Canvas, Paint};
pub use chain::Chain;
pub use compute::{
    BufferSlot, Compute, DataBlock, Dispatch, KeptCompute, Medium, MediumShape, Out, Step, Target,
    VOLUME_FORMAT, Volume, VolumeRing,
};
pub use deferred::{Deferral, Done};
pub use geo::{Geo, Mat};
pub use pass::{Batch, Pass, PassInput};
pub use points::Points;
pub use projection::{MeshVertex, Projection};
pub use readback::{PendingRead, Pixels, ReadPool, ReadState, RowsError, encode_png_rgba8};
pub use render::Lights;
pub use scatter::{Scatter, ScatterDead, ScatterEdge, ScatterSettings, ScatterUnits};
pub use shapes::{STILL, ShapeMode, ShapePoly, Shapes, shape_random};
pub use stack::Stack;
pub use tex::{Tex, TexRing, texture_bytes, unique_bytes, view_bytes};
pub use timing::{GpuPass, GpuSpent, GpuTimes, TimingState};
pub use vblank::Vblank;
pub use vram::Vram;
pub use yuv::{MappedPlanes, PlaneLayout, YuvReader};

/// The type of [`FORMAT`] and its siblings, for crates that keep a format without using wgpu.
pub use wgpu::TextureFormat;

/// The format of the textures flowing between nodes, unless a node asked for [`FLOAT_FORMAT`]
/// or [`BYTE_FORMAT`].
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The format of a node's output that asked for 8 bits a channel: a quarter of the memory of
/// [`FLOAT_FORMAT`], half of [`FORMAT`]. The hardware encodes to sRGB on write and decodes on
/// read, so passes still see linear light. Values are clamped to 0..1, so HDR is lost. Compute
/// programs cannot write it (no storage binding for sRGB formats).
pub const BYTE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The formats a texture between nodes may have ([`Tex::new_in`], [`Pass::compile_in`]).
pub const FORMATS: [wgpu::TextureFormat; 3] = [BYTE_FORMAT, FORMAT, FLOAT_FORMAT];

/// The format of pictures loaded from files of 32-bit floats, where the device can filter it
/// ([`Gpu::float_textures`]). Half floats space their values 1/2048 apart between 0.5 and 1, so a
/// map position near the right edge of a 1920-pixel map would round by up to half a pixel.
pub const FLOAT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;

/// Copies a texture into one of another format the same size, texel by texel.
const HALF_COPY: &str = "@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    return textureLoad(in0, vec2i(v.pos.xy), 0);
}
";

/// How alpha travels to and from other programs (Spout, NDI), which exchange sRGB-encoded
/// colour: penumbra's own textures are always premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Alpha {
    /// Colour and alpha separate, as most programs expect.
    #[default]
    Straight,
    /// Colour multiplied by alpha (after encoding).
    Premultiplied,
    /// No transparency: sending composites over black, receiving ignores the alpha.
    Opaque,
}

impl Alpha {
    pub const NAMES: [&'static str; 3] = ["straight", "premultiplied", "opaque"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "straight" => Self::Straight,
            "premultiplied" => Self::Premultiplied,
            "opaque" => Self::Opaque,
            _ => return None,
        })
    }

    /// The value of the `ALPHA` override constant in the conversion shaders.
    pub fn shader_constant(self) -> f64 {
        match self {
            Self::Straight => 0.0,
            Self::Premultiplied => 1.0,
            Self::Opaque => 2.0,
        }
    }
}

/// Errors raised outside an error scope (see [`Gpu::errors`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ErrorLog {
    pub count: u64,
    pub last: Option<String>,
    /// Window surfaces that could not be reconfigured (resized) because another thread
    /// submitted work during wgpu's wait for an idle GPU. The window then stays black until it
    /// is resized again; the UI does that itself when this count grows.
    pub surface_configure_failures: u64,
}

/// Recognises wgpu-core's `ConfigureSurfaceError::GpuWaitTimeout` by its message (the error
/// type is not exported through wgpu).
fn is_surface_wait_failure(message: &str) -> bool {
    message.contains("Surface::configure") && message.contains("come idle")
}

/// GPU memory held through wgpu's allocator ([`Gpu::memory`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// Bytes in live allocations (textures, buffers).
    pub allocated: u64,
    /// Bytes in the memory blocks those come from, unused parts included.
    pub reserved: u64,
    pub allocations: u64,
    pub blocks: u64,
}

/// Which adapter [`Gpu::headless`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterChoice {
    /// The fast GPU (high-performance preference).
    Hardware,
    /// A software rasteriser: WARP on Windows (through DX12), lavapipe or similar elsewhere.
    /// Slow but the same everywhere, so golden images are blessed on it.
    Software,
}

struct Inner {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    errors: Arc<Mutex<ErrorLog>>,
    layouts: pass::Layouts,
    passes: Mutex<HashMap<u64, Arc<Pass>>>,
    video: Mutex<Option<Arc<video::Pipeline>>>,
    yuv: Mutex<Option<Arc<yuv::Pipeline>>>,
    compute: Mutex<Option<Arc<compute::Layouts>>>,
    computes: Mutex<compute::Cache>,
    bc: Mutex<Option<Arc<bc::Pipeline>>>,
    canvas: Mutex<Option<Arc<canvas::Pipelines>>>,
    render: Mutex<Option<Arc<render::Pipelines>>>,
    environment: Mutex<Option<Arc<environment::Pipelines>>>,
    stack: Mutex<Option<Arc<stack::Pipelines>>>,
    surfaces: Mutex<Option<Arc<surfaces::Kit>>>,
    /// Test aid: frame stacks fail as if out of memory past this many bytes (see
    /// [`Gpu::set_stack_limit`]).
    stack_limit: Mutex<Option<u64>>,
    /// Frame stack chunks asked for so far, created or not.
    stack_attempts: AtomicU64,
    lost: Arc<Lost>,
    /// Submissions and presents share it, surface configuration takes it alone (see
    /// [`Gpu::configure_surface`]).
    submit_lock: RwLock<()>,
    /// Until when submissions and presents wait (see [`Gpu::hold`]).
    held_until: Mutex<Option<Instant>>,
    /// The threads inside [`Gpu::quiet`]; submissions and presents from other threads wait
    /// while there is one.
    quiet: Mutex<Vec<std::thread::ThreadId>>,
    /// Render attachments that renderers of one size share (see [`render::Attachments`]).
    attachments: render::Attachments,
    /// Mip chains of the textures renderers sample (see [`render::Chains`]).
    chains: render::Chains,
    /// Models waiting for a finer copy (see [`finer`]).
    refiner: finer::Refiner,
    /// Passes recorded and not yet submitted (see [`deferred`]).
    deferred: Mutex<deferred::Deferred>,
    /// The input bind groups of every pass (see [`Gpu::sweep_bind_groups`]).
    input_groups: Mutex<Vec<std::sync::Weak<pass::InputGroups>>>,
    /// The buffer bind groups of every compute program (see [`Gpu::sweep_bind_groups`]).
    buffer_groups: Mutex<Vec<std::sync::Weak<compute::BufferGroups>>>,
    /// Calls of [`Gpu::poll`] so far.
    polls: AtomicU64,
    /// The count of [`Gpu::errors`] at the last of them.
    errors_seen: AtomicU64,
    /// Polls of the device that panicked inside wgpu (see [`poll_device`]).
    poll_panics: AtomicU64,
    /// When the last poll of the device began (see [`PollClock`]).
    poll_clock: Arc<PollClock>,
    /// The header that bounds no count, for points whose count the CPU knows (see
    /// [`points::Count`]).
    no_limit: Mutex<Option<Buffer>>,
    /// GPU time per node (see [`timing`]).
    timing: timing::Timing,
}

/// Whether the device is lost, why, and who wants to know (see [`Gpu::on_lost`]). Shared with
/// wgpu's device-lost callback, which must not hold the [`Inner`] that holds the device.
#[derive(Default)]
struct Lost {
    flag: AtomicBool,
    message: Mutex<Option<String>>,
    hooks: Mutex<Vec<LostHook>>,
}

/// Called once when the device is lost, with wgpu's message. It may run on any thread, inside
/// a wgpu call that holds the device's locks: it must not use the GPU.
pub type LostHook = Arc<dyn Fn(&str) + Send + Sync>;

impl Lost {
    /// Marks the device lost and calls the hooks; only the first call counts.
    fn mark(&self, message: &str) {
        if self.flag.swap(true, Ordering::AcqRel) {
            return;
        }
        log::error!("the GPU device is lost: {message}");
        *lock(&self.message) = Some(message.to_string());
        let hooks = lock(&self.hooks).clone();
        for hook in hooks {
            hook(message);
        }
    }
}

/// What a poll of the device came to.
enum Polled {
    Done,
    Failed(String),
    Panicked,
}

const POLL_PANICKED: &str = "the GPU poll panicked inside wgpu";

fn poll_raw(device: &wgpu::Device) -> Polled {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(test)]
        if testing::POLL_PANICS.get() {
            panic!("a poll made to panic by a test");
        }
        device.poll(wgpu::PollType::Poll)
    })) {
        Ok(Ok(_)) => Polled::Done,
        Ok(Err(e)) => Polled::Failed(e.to_string()),
        Err(_) => Polled::Panicked,
    }
}

/// One poll of `device`: runs the callbacks of the work the GPU has finished, never blocks.
/// wgpu-core asserts inside a poll when its own bookkeeping disagrees between threads; that
/// panic is caught here and becomes an error, so a show goes on. Polls of a [`Gpu`]'s device go
/// through [`Gpu::poll`] and the waits built on it; this is for code holding only the device.
pub fn poll_device(device: &wgpu::Device) -> Result<(), Error> {
    match poll_raw(device) {
        Polled::Done => Ok(()),
        Polled::Failed(e) => Err(Error::new(format!("GPU poll: {e}"))),
        Polled::Panicked => Err(Error::new(POLL_PANICKED)),
    }
}

/// When the last poll of a device began, for readbacks that give up on the GPU: a readback is
/// only failed by its age after a poll that began past its deadline and did not deliver it.
/// A finished readback nobody polled for a while is still delivered.
pub(crate) struct PollClock {
    base: Instant,
    /// Microseconds from `base` to the start of the last finished poll, plus one; 0 is none yet.
    last: AtomicU64,
}

impl PollClock {
    fn new() -> Self {
        Self { base: Instant::now(), last: AtomicU64::new(0) }
    }

    /// Records a poll that began at `began` and has finished, its callbacks included.
    fn polled(&self, began: Instant) {
        let micros =
            u64::try_from(began.saturating_duration_since(self.base).as_micros()).unwrap_or(u64::MAX);
        self.last.fetch_max(micros.saturating_add(1), Ordering::AcqRel);
    }

    /// Whether a poll that began after `deadline` has finished. The callbacks it ran are
    /// visible to the caller once this says yes.
    pub(crate) fn polled_after(&self, deadline: Instant) -> bool {
        match self.last.load(Ordering::Acquire) {
            0 => false,
            last => self.base.checked_add(Duration::from_micros(last - 1)).is_some_and(|t| t > deadline),
        }
    }
}

/// How long [`Gpu::poll_until`] polls without sleeping.
const POLL_AWAKE: Duration = Duration::from_millis(1);

/// Panics in a row after which a wait for the GPU gives up: a device whose every poll panics
/// (as after a loss on some drivers) would otherwise keep it busy until its timeout.
const MAX_POLL_PANICS: u32 = 3;

/// Every how many calls of [`Gpu::poll`] the input bind groups are swept (about once a second
/// at 60 frames a second).
const SWEEP_POLLS: u64 = 60;

/// The longest [`Gpu::hold`] keeps one submission waiting, however often it is renewed.
const MAX_HOLD: Duration = Duration::from_millis(400);

/// One submission at a time across every software device (WARP) in the process. WARP compiles
/// shaders while a submission runs. Two devices compiling at once can crash the whole process
/// inside `d3d10warp.dll` (seen with 10.0.26100.9711: a null read while it frees a pixel shader).
/// Only tests and headless tools run several WARP devices; hardware devices never wait here.
static SOFTWARE_SUBMIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The longest [`Gpu::quiet`] keeps one submission waiting. Longer than [`MAX_HOLD`]: under a
/// heavy load wgpu's wait for an idle GPU can take that long, and a submission going on before
/// the call ends fails the configure. Only a safety net; the call normally ends long before.
const MAX_QUIET: Duration = Duration::from_secs(2);

/// How often a submission held back by [`Gpu::quiet`] looks whether it may go on.
const QUIET_POLL: Duration = Duration::from_millis(1);

/// Notes the calling thread as inside [`Gpu::quiet`] for as long as it lives, also when the
/// call unwinds.
struct QuietGuard<'a>(&'a Mutex<Vec<std::thread::ThreadId>>);

impl<'a> QuietGuard<'a> {
    fn new(threads: &'a Mutex<Vec<std::thread::ThreadId>>) -> Self {
        lock(threads).push(std::thread::current().id());
        Self(threads)
    }
}

impl Drop for QuietGuard<'_> {
    fn drop(&mut self) {
        let me = std::thread::current().id();
        let mut threads = lock(self.0);
        if let Some(i) = threads.iter().position(|t| *t == me) {
            threads.swap_remove(i);
        }
    }
}

/// The device and queue plus what every pass needs. Cheap to clone; safe to use from any thread
/// (wgpu's device and queue are).
#[derive(Clone)]
pub struct Gpu {
    inner: Arc<Inner>,
}

impl Gpu {
    /// Wraps a device someone else created (eframe, in the app). Installs the error handler.
    pub fn new(adapter: wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let errors = Arc::new(Mutex::new(ErrorLog::default()));
        let sink = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            let message = e.to_string();
            log::error!("GPU error: {message}");
            let mut log = lock(&sink);
            log.count += 1;
            if is_surface_wait_failure(&message) {
                log.surface_configure_failures += 1;
            }
            log.last = Some(message);
        }));
        // Only a loss counts: `Destroyed` also arrives when the device is dropped at exit.
        let lost = Arc::new(Lost::default());
        let sink = Arc::downgrade(&lost);
        device.set_device_lost_callback(move |reason, message| {
            if reason == wgpu::DeviceLostReason::Unknown
                && let Some(lost) = sink.upgrade()
            {
                lost.mark(&message);
            }
        });
        let info = adapter.get_info();
        let layouts = pass::Layouts::new(&device);
        let timing = timing::Timing::new(&device);
        Self {
            inner: Arc::new(Inner {
                adapter,
                device,
                queue,
                info,
                errors,
                layouts,
                passes: Mutex::new(HashMap::new()),
                video: Mutex::new(None),
                yuv: Mutex::new(None),
                compute: Mutex::new(None),
                computes: Mutex::new(HashMap::new()),
                bc: Mutex::new(None),
                canvas: Mutex::new(None),
                render: Mutex::new(None),
                environment: Mutex::new(None),
                stack: Mutex::new(None),
                surfaces: Mutex::new(None),
                stack_limit: Mutex::new(None),
                stack_attempts: AtomicU64::new(0),
                lost,
                submit_lock: RwLock::new(()),
                held_until: Mutex::new(None),
                quiet: Mutex::new(Vec::new()),
                attachments: render::Attachments::default(),
                chains: render::Chains::default(),
                refiner: finer::Refiner::default(),
                deferred: Mutex::new(deferred::Deferred::default()),
                input_groups: Mutex::new(Vec::new()),
                buffer_groups: Mutex::new(Vec::new()),
                polls: AtomicU64::new(0),
                errors_seen: AtomicU64::new(0),
                poll_panics: AtomicU64::new(0),
                poll_clock: Arc::new(PollClock::new()),
                no_limit: Mutex::new(None),
                timing,
            }),
        }
    }

    /// A device without a window, for tests and headless tools. `backends` defaults to the
    /// platform's choice (DX12 on Windows, as in the app).
    pub fn headless(choice: AdapterChoice) -> Result<Self, Error> {
        Self::headless_without(choice, wgpu::Features::empty())
    }

    /// [`Gpu::headless`] without filtering of 32-bit floats even where the adapter has it: what
    /// penumbra does on a device that lacks it ([`Gpu::float_textures`], [`Gpu::float_targets`]),
    /// tried on one that has it.
    pub fn headless_without_float_filtering(choice: AdapterChoice) -> Result<Self, Error> {
        Self::headless_without(choice, wgpu::Features::FLOAT32_FILTERABLE)
    }

    /// [`Gpu::headless`] without blending into 32-bit floats even where the adapter has it: what
    /// penumbra does on a device that lacks it ([`Gpu::float_blending`]), tried on one that has it.
    pub fn headless_without_float_blending(choice: AdapterChoice) -> Result<Self, Error> {
        Self::headless_without(choice, wgpu::Features::FLOAT32_BLENDABLE)
    }

    /// [`Gpu::headless`] without timestamp queries even where the adapter has them: GPU time per
    /// node stays unsupported ([`Gpu::timing_state`]).
    pub fn headless_without_timestamps(choice: AdapterChoice) -> Result<Self, Error> {
        Self::headless_without(choice, TIMESTAMPS)
    }

    fn headless_without(choice: AdapterChoice, features: wgpu::Features) -> Result<Self, Error> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        desc.memory_budget_thresholds = vram::memory_thresholds();
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            desc.backends = wgpu::Backends::DX12;
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: choice == AdapterChoice::Software,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|e| Error::new(format!("no {choice:?} GPU adapter: {e}")))?;
        let mut wanted = device_descriptor(&adapter);
        wanted.required_features.remove(features);
        let (device, queue) = block_on(adapter.request_device(&wanted))
            .map_err(|e| Error::new(format!("cannot open the GPU device: {e}")))?;
        Ok(Self::new(adapter, device, queue))
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.inner.device
    }

    /// The queue, after the passes waiting to be submitted went out (see [`deferred`]): an
    /// upload through it lands after the passes recorded before it.
    pub fn queue(&self) -> &wgpu::Queue {
        self.flush();
        &self.inner.queue
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.inner.adapter
    }

    pub fn info(&self) -> &wgpu::AdapterInfo {
        &self.inner.info
    }

    /// Whether this is a software adapter (WARP on Windows) rather than a graphics card.
    pub fn software(&self) -> bool {
        self.inner.info.device_type == wgpu::DeviceType::Cpu
    }

    /// Adapter name and backend, e.g. `NVIDIA GeForce RTX 3090 (Dx12)`.
    pub fn name(&self) -> String {
        format!("{} ({:?})", self.inner.info.name, self.inner.info.backend)
    }

    /// Largest width or height of a texture.
    pub fn max_texture_size(&self) -> u32 {
        self.inner.device.limits().max_texture_dimension_2d
    }

    /// What wgpu's allocator holds on the GPU, where the backend reports it (DX12, Vulkan,
    /// Metal): `(allocated, reserved)` bytes and the number of allocations. Copies the whole
    /// report, so call it every few seconds, not every frame.
    pub fn memory(&self) -> Option<GpuMemory> {
        let r = self.inner.device.generate_allocator_report()?;
        Some(GpuMemory {
            allocated: r.total_allocated_bytes,
            reserved: r.total_reserved_bytes,
            allocations: r.allocations.len() as u64,
            blocks: r.blocks.len() as u64,
        })
    }

    /// wgpu's live allocations summed per label (the name a texture or buffer was created with),
    /// largest first: (label, bytes, count). Unlabelled ones share the empty label. Walks every
    /// allocation, so it is for a command, not for every frame.
    pub fn allocations_by_label(&self) -> Option<Vec<(String, u64, u64)>> {
        let r = self.inner.device.generate_allocator_report()?;
        let mut by: std::collections::HashMap<String, (u64, u64)> = std::collections::HashMap::new();
        for a in r.allocations {
            let e = by.entry(a.name).or_default();
            e.0 += a.size;
            e.1 += 1;
        }
        let mut v: Vec<(String, u64, u64)> =
            by.into_iter().map(|(name, (bytes, n))| (name, bytes, n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Some(v)
    }

    /// Dedicated video memory granted to and used by this process (DXGI, DX12 only). Cheap, but
    /// not free: call it when deciding an allocation, not every frame.
    pub fn vram(&self) -> Option<Vram> {
        vram::query(&self.inner.adapter)
    }

    /// Waits up to `timeout` for the GPU to finish the work submitted so far, so that memory
    /// of resources just dropped is really given back (wgpu frees it once the GPU is done with
    /// it). For a decision based on [`Gpu::vram`] right after letting something big go.
    pub fn settle(&self, timeout: Duration) {
        if let Err(e) = self.wait(timeout) {
            log::warn!("GPU settle: {e}");
        }
    }

    /// Why the device was lost, `None` while it works. After a loss nothing the GPU does is
    /// valid any more: textures read back are garbage and every call fails.
    pub fn lost(&self) -> Option<String> {
        if self.is_lost() { lock(&self.inner.lost.message).clone() } else { None }
    }

    pub fn is_lost(&self) -> bool {
        self.inner.lost.flag.load(Ordering::Acquire)
    }

    /// Calls `hook` when the device is lost (at once if it already is). See [`LostHook`].
    pub fn on_lost(&self, hook: LostHook) {
        lock(&self.inner.lost.hooks).push(hook.clone());
        if let Some(message) = self.lost() {
            hook(&message);
        }
    }

    /// Ends the device as if the driver had lost it: marks it lost with `why`, then destroys
    /// it, so every later use fails as after a real loss. For testing what the app does then.
    pub fn simulate_loss(&self, why: &str) {
        self.inner.lost.mark(why);
        self.inner.device.destroy();
    }

    /// Errors wgpu raised outside an error scope since the device was opened.
    pub fn errors(&self) -> ErrorLog {
        lock(&self.inner.errors).clone()
    }

    /// Blocks until everything submitted so far has finished on the GPU, for at most `timeout`.
    pub fn wait(&self, timeout: std::time::Duration) -> Result<(), Error> {
        self.flush();
        let done = Arc::new(AtomicBool::new(false));
        let set = done.clone();
        self.inner.queue.on_submitted_work_done(move || set.store(true, Ordering::Release));
        match self.poll_until(timeout, || done.load(Ordering::Acquire)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::new("the GPU did not finish its work in time")),
            Err(e) => Err(Error::new(format!("waiting for the GPU: {e}"))),
        }
    }

    /// Lets wgpu finish callbacks and free resources without waiting. The cook thread calls it
    /// once per frame.
    pub fn poll(&self) {
        if let Err(e) = self.poll_once() {
            log::warn!("{e}");
        }
        self.collect_timing();
        // A submission that failed outside an error scope took its passes with it.
        let errors = lock(&self.inner.errors).count;
        if self.inner.errors_seen.swap(errors, Ordering::Relaxed) != errors {
            self.inner.chains.doubt();
        }
        let polls = self.inner.polls.fetch_add(1, Ordering::Relaxed);
        if polls.is_multiple_of(SWEEP_POLLS) {
            self.sweep_bind_groups();
            self.inner.chains.sweep(polls);
        }
    }

    /// A new, empty set of input bind groups for a pass, swept with the others.
    pub(crate) fn input_groups(&self) -> std::sync::Arc<pass::InputGroups> {
        let groups = std::sync::Arc::new(pass::InputGroups::default());
        lock(&self.inner.input_groups).push(std::sync::Arc::downgrade(&groups));
        groups
    }

    /// A new, empty set of buffer bind groups for a compute program, swept with the others.
    pub(crate) fn buffer_groups(&self) -> std::sync::Arc<compute::BufferGroups> {
        let groups = std::sync::Arc::new(compute::BufferGroups::default());
        lock(&self.inner.buffer_groups).push(std::sync::Arc::downgrade(&groups));
        groups
    }

    /// Lets go of the bind groups whose textures or buffers are gone. A bind group holds the
    /// memory of what it binds, and a pass or program that no node runs any more would hold it
    /// forever.
    pub fn sweep_bind_groups(&self) {
        let compute = lock(&self.inner.compute).clone();
        if let Some(layouts) = compute {
            layouts.sweep();
        }
        lock(&self.inner.input_groups).retain(|weak| match weak.upgrade() {
            Some(groups) => {
                lock(&groups).retain(pass::InputGroup::alive);
                true
            }
            None => false,
        });
        lock(&self.inner.buffer_groups).retain(|weak| match weak.upgrade() {
            Some(groups) => {
                lock(&groups).retain(compute::BufferGroup::alive);
                true
            }
            None => false,
        });
    }

    /// A pass compiled once per process and shared (built-in nodes). Compiling takes from a few
    /// to a hundred milliseconds depending on the backend, so the app warms these up off the
    /// cook thread at startup.
    pub fn cached_pass(
        &self,
        label: &str,
        source: &str,
        params: &[penumbra_core::ParamSpec],
    ) -> Result<Arc<Pass>, Error> {
        self.cached_pass_in(label, source, params, FORMAT)
    }

    /// [`Gpu::cached_pass`] rendering into targets of `format` ([`Pass::compile_in`]).
    pub fn cached_pass_in(
        &self,
        label: &str,
        source: &str,
        params: &[penumbra_core::ParamSpec],
        format: wgpu::TextureFormat,
    ) -> Result<Arc<Pass>, Error> {
        let key = pass::cache_key_in(source, params, format);
        if let Some(p) = lock(&self.inner.passes).get(&key) {
            return Ok(p.clone());
        }
        // Compiled outside the lock; two threads racing compile twice, which is harmless.
        let compiled = Arc::new(Pass::compile_in(self, label, source, params, format)?);
        lock(&self.inner.passes).insert(key, compiled.clone());
        Ok(compiled)
    }

    /// Polls of the device that panicked inside wgpu and were caught.
    pub fn poll_panics(&self) -> u64 {
        self.inner.poll_panics.load(Ordering::Relaxed)
    }

    /// When the last poll of this device began, for readbacks judging their age.
    pub(crate) fn poll_clock(&self) -> Arc<PollClock> {
        self.inner.poll_clock.clone()
    }

    /// One poll of the device, recorded in the [`PollClock`]; a panic caught in it is counted.
    fn poll_counted(&self) -> Polled {
        let began = Instant::now();
        let polled = poll_raw(&self.inner.device);
        self.inner.poll_clock.polled(began);
        if let Polled::Panicked = polled {
            self.inner.poll_panics.fetch_add(1, Ordering::Relaxed);
        }
        polled
    }

    /// One poll of the device, counting a panic caught in it ([`poll_device`]).
    fn poll_once(&self) -> Result<(), Error> {
        match self.poll_counted() {
            Polled::Done => Ok(()),
            Polled::Failed(e) => Err(Error::new(format!("GPU poll: {e}"))),
            Polled::Panicked => Err(Error::new(POLL_PANICKED)),
        }
    }

    /// Polls the device until `done` says so or `timeout` is up, at least once. `Ok(false)` when
    /// time ran out. For [`POLL_AWAKE`] it only yields between polls: the wait for a small
    /// readback is over in a fraction of a millisecond, and the shortest sleep of Windows lasts
    /// longer than that. Then it sleeps, so a long wait does not keep a core busy. This is how
    /// penumbra waits for the GPU: wgpu's own blocking wait panics when its time runs out while
    /// another thread polls or submits. A lost device ends the wait at once with an error, and
    /// so do [`MAX_POLL_PANICS`] panicking polls in a row: nothing would arrive.
    pub(crate) fn poll_until(&self, timeout: Duration, done: impl Fn() -> bool) -> Result<bool, Error> {
        let start = Instant::now();
        let mut panics = 0u32;
        loop {
            if done() {
                return Ok(true);
            }
            if self.is_lost() {
                return Err(Error::new("the GPU device is lost"));
            }
            match self.poll_counted() {
                Polled::Done => panics = 0,
                // The callbacks of that poll are lost; the next poll goes on with the rest.
                Polled::Panicked => {
                    panics += 1;
                    if panics >= MAX_POLL_PANICS || self.is_lost() {
                        return Err(Error::new(POLL_PANICKED));
                    }
                }
                Polled::Failed(e) => return Err(Error::new(format!("GPU poll: {e}"))),
            }
            if done() {
                return Ok(true);
            }
            if start.elapsed() >= timeout {
                return Ok(false);
            }
            if start.elapsed() < POLL_AWAKE {
                // A moment between two polls, so other threads get at wgpu's locks.
                for _ in 0..64 {
                    std::hint::spin_loop();
                }
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_micros(250));
            }
        }
    }

    /// Submits command buffers, after the passes waiting (see [`deferred`]). Everything
    /// penumbra submits goes through here (not through the queue directly), so
    /// [`Gpu::configure_surface`] can keep submissions out while wgpu waits for an idle GPU.
    pub fn submit(&self, buffers: impl IntoIterator<Item = wgpu::CommandBuffer>) -> wgpu::SubmissionIndex {
        let _shared = self.shared();
        let _software =
            (self.inner.info.device_type == wgpu::DeviceType::Cpu).then(|| lock(&SOFTWARE_SUBMIT));
        self.submit_deferred(buffers)
    }

    /// Holds penumbra's submissions and presents back until `until`, at most [`MAX_HOLD`]
    /// each: for a window being resized. egui configures the editor's and the viewer window's
    /// surfaces itself, outside [`Gpu::configure_surface`]'s lock, and wgpu fails a configure
    /// when another thread submits while it waits for an idle GPU; with a heavy render cooking
    /// every frame that was nearly every resize. Outputs pause for as long.
    pub fn hold(&self, until: Instant) {
        let mut held = lock(&self.inner.held_until);
        if held.is_none_or(|h| h < until) {
            *held = Some(until);
        }
    }

    /// Runs `f` while penumbra's submissions and presents are held back, after those under way
    /// have finished: for a surface configure we cannot take the lock around, because the code
    /// doing it (eframe handling a resize) may itself run a frame that submits through this
    /// `Gpu`. The hold ends when `f` returns, so the cook thread waits only as long as the
    /// window work takes; a fixed hold after the event kept it from cooking (and the sound from
    /// being fed) for a quarter of a second each time a window opened. Submissions from other
    /// threads wait at most [`MAX_QUIET`]; those `f` makes itself go on at once.
    pub fn quiet<T>(&self, f: impl FnOnce() -> T) -> T {
        let _quiet = QuietGuard::new(&self.inner.quiet);
        drop(self.inner.submit_lock.write().unwrap_or_else(PoisonError::into_inner));
        f()
    }

    /// The shared side of the submit lock, taken once no hold is in force. The hold is looked
    /// at again under the lock: a submission that passed the wait just before
    /// [`Gpu::quiet`] began would otherwise slip through after it.
    fn shared(&self) -> RwLockReadGuard<'_, ()> {
        let start = Instant::now();
        loop {
            self.wait_for_hold(start);
            let shared = self.inner.submit_lock.read().unwrap_or_else(PoisonError::into_inner);
            match self.hold_left(Instant::now()) {
                Some((_, cap)) if start.elapsed() < cap => {}
                _ => return shared,
            }
        }
    }

    /// How long a submission should sleep before it looks at the holds again, and the longest
    /// the hold in force may keep it waiting; `None` when none is in force.
    fn hold_left(&self, now: Instant) -> Option<(Duration, Duration)> {
        let me = std::thread::current().id();
        if lock(&self.inner.quiet).iter().any(|t| *t != me) {
            return Some((QUIET_POLL, MAX_QUIET));
        }
        let until = (*lock(&self.inner.held_until))?;
        (until > now).then(|| (until.saturating_duration_since(now), MAX_HOLD))
    }

    /// Sleeps while a hold is in force, until the hold's longest wait since `start` is up.
    fn wait_for_hold(&self, start: Instant) {
        loop {
            let now = Instant::now();
            let Some((wait, cap)) = self.hold_left(now) else { return };
            let left = cap.saturating_sub(now.saturating_duration_since(start));
            if left.is_zero() {
                return;
            }
            std::thread::sleep(wait.min(left).min(Duration::from_millis(10)));
        }
    }

    /// Whether pictures of 32-bit floats load as [`FLOAT_FORMAT`] textures: the device filters
    /// them, as every pass's sampler does. Without it they load as [`FORMAT`].
    pub fn float_textures(&self) -> bool {
        self.device().features().contains(wgpu::Features::FLOAT32_FILTERABLE)
    }

    /// Whether passes can keep state in [`FLOAT_FORMAT`] textures ([`Pass::compile_in`]): the
    /// device filters 32-bit floats ([`Gpu::float_textures`]), so every pass may sample them,
    /// and renders into them. Without it a node asking for 32-bit floats writes [`FORMAT`].
    pub fn float_targets(&self) -> bool {
        self.float_textures()
            && self
                .inner
                .adapter
                .get_texture_format_features(FLOAT_FORMAT)
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
    }

    /// Whether compute shaders can write textures of `format` as storage. WebGPU guarantees it
    /// for [`FORMAT`] and [`FLOAT_FORMAT`]; asked of the adapter all the same.
    pub fn storage_writes(&self, format: wgpu::TextureFormat) -> bool {
        self.inner
            .adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
    }

    /// Whether passes can add into [`FLOAT_FORMAT`] targets by blending: [`Gpu::float_targets`]
    /// and the device blends 32-bit floats. Without it, sums that blend ([`scatter`]) are kept
    /// in [`FORMAT`].
    pub fn float_blending(&self) -> bool {
        self.float_targets() && self.device().features().contains(wgpu::Features::FLOAT32_BLENDABLE)
    }

    /// `tex` as a texture of [`FORMAT`]: itself when it is one, else a copy, rounded to half
    /// floats. For whatever copies texels rather than sampling them (readback, copies, mip chains).
    pub fn to_half(&self, tex: &Tex) -> Result<Tex, Error> {
        if tex.format() == FORMAT {
            return Ok(tex.clone());
        }
        let (w, h) = tex.size();
        let half = Tex::new(self, w, h, "half copy")?;
        let pass = self.cached_pass("half copy", HALF_COPY, &[])?;
        pass.render(
            self,
            &half,
            &PassInput { inputs: &[Some(tex)], seconds: 0.0, frame: 0, param: &|_: &str| None },
        )?;
        Ok(half)
    }

    /// Compiles the passes [`Gpu::copy`] converts between formats with, so the first conversion
    /// does not stall the thread that asks for it.
    pub fn warm_copies(&self) -> Result<(), Error> {
        for format in FORMATS {
            if format != FLOAT_FORMAT || self.float_targets() {
                self.cached_pass_in("format copy", HALF_COPY, &[], format)?;
            }
        }
        Ok(())
    }

    /// Copies `src` into `dst`, which must have the same size. A `src` of another format is
    /// converted on the way by a pass rendering into `dst` (rounded, or clamped to 0..1 for
    /// [`BYTE_FORMAT`]).
    pub fn copy(&self, src: &Tex, dst: &Tex) -> Result<(), Error> {
        if src.same(dst) {
            // wgpu refuses it, and the passes waiting in the same submission would be lost.
            return Ok(());
        }
        if src.format() != dst.format() {
            if src.size() != dst.size() {
                return Err(Error::new("cannot copy a texture into one of another format and size"));
            }
            let pass = self.cached_pass_in("format copy", HALF_COPY, &[], dst.format())?;
            return pass.render(
                self,
                dst,
                &PassInput { inputs: &[Some(src)], seconds: 0.0, frame: 0, param: &|_: &str| None },
            );
        }
        if src.size() != dst.size() {
            return Err(Error::new(format!(
                "cannot copy a {}x{} texture into a {}x{} one",
                src.width(),
                src.height(),
                dst.width(),
                dst.height()
            )));
        }
        let out = dst.writing();
        let mut encoder = self.encoder("copy");
        encoder.copy_texture_to_texture(
            src.source().as_image_copy(),
            out.texture().as_image_copy(),
            wgpu::Extent3d { width: src.width(), height: src.height(), depth_or_array_layers: 1 },
        );
        self.submit([encoder.finish()]);
        Ok(())
    }

    /// Presents a surface texture, under the same lock as [`Gpu::submit`].
    pub fn present(&self, frame: wgpu::SurfaceTexture) {
        let _shared = self.shared();
        self.inner.queue.present(frame);
    }

    /// Configures (resizes) a window surface. wgpu waits for the GPU to become idle first and
    /// fails with a timeout if another thread submits meanwhile (the black window after a
    /// resize). Our own submissions are held off by the lock; the editor's (eframe submits outside
    /// it) can still interfere, so a failure is retried a few times before it is reported.
    pub fn configure_surface(
        &self,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
    ) -> Result<(), Error> {
        let mut last = None;
        for _ in 0..4 {
            let _alone = self.inner.submit_lock.write().unwrap_or_else(PoisonError::into_inner);
            let ((), error) = self.scoped(|| surface.configure(&self.inner.device, config));
            match error {
                None => return Ok(()),
                Some(e) => last = Some(e),
            }
        }
        Err(Error::new(format!("cannot configure the surface: {}", last.unwrap_or_default())))
    }

    /// Runs `f` while no penumbra submission or present can start, for surface work done
    /// outside [`Gpu::configure_surface`] (eframe configuring a new window's surface). `f` must
    /// not submit through this `Gpu` itself: the lock is not reentrant.
    pub fn alone<T>(&self, f: impl FnOnce() -> T) -> T {
        let _alone = self.inner.submit_lock.write().unwrap_or_else(PoisonError::into_inner);
        f()
    }

    /// A uniform buffer holding `contents`, padded to wgpu's copy alignment. Not
    /// `DeviceExt::create_buffer_init`: that maps the buffer at creation and panics when the
    /// device cannot create it (out of GPU memory, as when another program holds the VRAM);
    /// here a failure goes to the error scope like any other.
    pub fn uniform_buffer(&self, label: &str, contents: &[u8]) -> wgpu::Buffer {
        let align = wgpu::COPY_BUFFER_ALIGNMENT as usize;
        let size = contents.len().next_multiple_of(align).max(align);
        let buffer = self.inner.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut padded = contents.to_vec();
        padded.resize(size, 0);
        self.inner.queue.write_buffer(&buffer, 0, &padded);
        buffer
    }

    pub(crate) fn layouts(&self) -> &pass::Layouts {
        &self.inner.layouts
    }

    /// Runs `f` inside validation and internal-error scopes and returns the first error raised.
    /// Native wgpu reports errors synchronously, so the scopes resolve at once.
    pub fn scoped<T>(&self, f: impl FnOnce() -> T) -> (T, Option<String>) {
        let device = &self.inner.device;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let out = f();
        #[cfg(not(test))]
        let mut error = None;
        #[cfg(test)]
        let mut error = testing::REFUSES.with(|r| r.get()).then(|| "refused for a test".to_string());
        // Scopes pop in reverse order.
        for pop in [internal.pop(), oom.pop(), validation.pop()] {
            if let Some(e) = poll_once(pop).flatten() {
                error.get_or_insert(e.to_string());
            }
        }
        (out, error)
    }
}

/// The features GPU time per node needs ([`timing`]): both or neither.
const TIMESTAMPS: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

/// What penumbra asks of a device: the adapter's texture size limit (up to 16384), up to 64
/// sampled textures per shader stage (frame stacks bind one array texture per chunk, see
/// [`stack`]), BC texture compression where the adapter has it (HAP, [`bc`]), filtering of
/// 32-bit float textures where it has that ([`FLOAT_FORMAT`]), blending into them where it has
/// that ([`scatter`]), up to 16 storage buffers per shader stage and storage buffers of up to
/// 1 GiB where the adapter allows (points keep each attribute in a buffer of its own,
/// [`points`]), timestamp queries inside encoders where it has them ([`timing`]), otherwise
/// wgpu's defaults. eframe gets the same in the app.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let mut limits = wgpu::Limits::default();
    let offered = adapter.limits();
    limits.max_texture_dimension_2d = offered.max_texture_dimension_2d.clamp(8192, 16384);
    limits.max_sampled_textures_per_shader_stage =
        offered.max_sampled_textures_per_shader_stage.clamp(limits.max_sampled_textures_per_shader_stage, 64);
    limits.max_storage_buffers_per_shader_stage =
        offered.max_storage_buffers_per_shader_stage.clamp(limits.max_storage_buffers_per_shader_stage, 16);
    const GIB: u64 = 1 << 30;
    limits.max_buffer_size = offered.max_buffer_size.clamp(limits.max_buffer_size, GIB);
    limits.max_storage_buffer_binding_size =
        offered.max_storage_buffer_binding_size.clamp(limits.max_storage_buffer_binding_size, GIB);
    let mut required_features = adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_BC
            | wgpu::Features::FLOAT32_FILTERABLE
            | wgpu::Features::FLOAT32_BLENDABLE);
    if adapter.features().contains(TIMESTAMPS) {
        required_features |= TIMESTAMPS;
    }
    wgpu::DeviceDescriptor {
        label: Some("penumbra"),
        required_limits: limits,
        required_features,
        ..Default::default()
    }
}

/// Polls a future once. Enough for wgpu's native futures, which are ready immediately.
fn poll_once<F: std::future::Future>(f: F) -> Option<F::Output> {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(f).poll(&mut cx) {
        std::task::Poll::Ready(v) => Some(v),
        std::task::Poll::Pending => None,
    }
}

/// Drives a future to completion on this thread. Only for wgpu's native futures, which resolve
/// immediately or after a short internal wait.
fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::cell::Cell;
    use std::sync::OnceLock;

    thread_local! {
        /// Makes every poll on this thread panic inside the caught region, as polls do on a
        /// device whose loss wgpu treats as fatal.
        pub static POLL_PANICS: Cell<bool> = const { Cell::new(false) };
        /// Makes every [`Gpu::scoped`] on this thread report an error, as creations do near the
        /// video memory limit.
        pub static REFUSES: Cell<bool> = const { Cell::new(false) };
    }

    /// One software device per test process. `None` where no software adapter exists; on Windows
    /// WARP always does, so there it is an error.
    pub fn gpu() -> Option<Gpu> {
        static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
        GPU.get_or_init(|| match Gpu::headless(AdapterChoice::Software) {
            Ok(g) => Some(g),
            Err(e) if cfg!(windows) => panic!("WARP must exist on Windows: {e}"),
            Err(e) => {
                eprintln!("skipping GPU tests: {e}");
                None
            }
        })
        .clone()
    }

    /// A member of a WGSL struct as naga lays it out.
    pub struct Member {
        pub name: String,
        pub offset: u32,
        /// The element count of a fixed-size array.
        pub len: Option<u32>,
    }

    fn parse(source: &str) -> naga::Module {
        naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)))
    }

    /// The size and members of struct `name` in `source`, for checking hand-packed uniforms
    /// against the shader.
    pub fn wgsl_struct(source: &str, name: &str) -> (u32, Vec<Member>) {
        let module = parse(source);
        let (members, span) = module
            .types
            .iter()
            .find_map(|(_, t)| match &t.inner {
                naga::TypeInner::Struct { members, span } if t.name.as_deref() == Some(name) => {
                    Some((members.clone(), *span))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no struct {name}"));
        let members = members
            .iter()
            .map(|m| {
                let len = match module.types[m.ty].inner {
                    naga::TypeInner::Array { size: naga::ArraySize::Constant(n), .. } => Some(n.get()),
                    _ => None,
                };
                Member { name: m.name.clone().unwrap_or_default(), offset: m.offset, len }
            })
            .collect();
        (span, members)
    }

    /// The member `name` of a [`wgsl_struct`].
    pub fn member<'a>(members: &'a [Member], name: &str) -> &'a Member {
        members.iter().find(|m| m.name == name).unwrap_or_else(|| panic!("no member {name}"))
    }

    /// The value of the `f32` constant `name` in `source`.
    pub fn wgsl_f32(source: &str, name: &str) -> f32 {
        let module = parse(source);
        let (_, c) = module
            .constants
            .iter()
            .find(|(_, c)| c.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no constant {name}"));
        match module.global_expressions[c.init] {
            naga::Expression::Literal(naga::Literal::F32(v)) => v,
            ref e => panic!("{name} is {e:?}"),
        }
    }

    /// The names of the global variables (bindings) in `source`.
    pub fn wgsl_globals(source: &str) -> Vec<String> {
        parse(source).global_variables.iter().filter_map(|(_, g)| g.name.clone()).collect()
    }

    /// The `f32` at byte `offset` of packed uniform bytes.
    pub fn f32_at(bytes: &[u8], offset: u32) -> f32 {
        let o = offset as usize;
        f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap())
    }

    /// The `u32` at byte `offset` of packed uniform bytes.
    pub fn u32_at(bytes: &[u8], offset: u32) -> u32 {
        let o = offset as usize;
        u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap())
    }
}

#[cfg(test)]
mod poll_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn a_quiet_call_holds_other_threads_submissions_only_while_it_runs() {
        use std::time::{Duration, Instant};
        // A device of its own: the hold must not slow the other tests' device.
        let Ok(gpu) = super::Gpu::headless(super::AdapterChoice::Software) else { return };
        let work = Duration::from_millis(120);
        let (started, began) = std::sync::mpsc::channel();
        let submitter = {
            let gpu = gpu.clone();
            std::thread::spawn(move || {
                let _ = began.recv();
                // The time is taken once the hold lets the submission pass. The submission itself
                // also waits for those of the other tests' software devices, which is not the hold.
                drop(gpu.shared());
                let passed = Instant::now();
                gpu.submit([]);
                passed
            })
        };
        let mut ended = Instant::now();
        gpu.quiet(|| {
            let _ = started.send(());
            std::thread::sleep(work);
            ended = Instant::now();
        });
        let passed = submitter.join().unwrap();
        // Held while the window work ran, and let go soon after it, not a fixed hold later.
        assert!(passed >= ended, "the submission did not wait");
        let late = passed.duration_since(ended);
        assert!(late < Duration::from_millis(60), "{late:?}");
        // Nothing of the hold is left once the call has returned.
        let t = Instant::now();
        drop(gpu.shared());
        assert!(t.elapsed() < Duration::from_millis(60), "{:?}", t.elapsed());
        gpu.submit([]);
        assert!(gpu.hold_left(Instant::now()).is_none());
        // What the window work submits itself goes on at once.
        let t = Instant::now();
        let own = gpu.quiet(|| {
            drop(gpu.shared());
            let own = t.elapsed();
            gpu.submit([]);
            own
        });
        assert!(own < Duration::from_millis(60), "{own:?}");
    }

    #[test]
    fn the_surface_wait_failure_is_recognised() {
        // As wgpu 30 formats it (after snapping the window with Win+Left).
        let message = "Validation Error\n\nCaused by:\n  In Surface::configure\n    \
                       Failed to wait for GPU to come idle before reconfiguring the Surface\n";
        assert!(super::is_surface_wait_failure(message));
        assert!(!super::is_surface_wait_failure("Validation Error\n  In Queue::submit\n"));
    }

    #[test]
    fn a_lost_device_is_reported_once_and_dropping_one_is_not_a_loss() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        // Devices of their own: the shared test device must stay alive.
        let Ok(gpu) = super::Gpu::headless(super::AdapterChoice::Software) else { return };
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        gpu.on_lost(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        assert!(!gpu.is_lost());
        gpu.simulate_loss("test");
        gpu.poll();
        assert_eq!(gpu.lost().as_deref(), Some("test"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Using the device afterwards fails quietly; the error handler logs it.
        let _ = super::Tex::new(&gpu, 4, 4, "after");

        let Ok(other) = super::Gpu::headless(super::AdapterChoice::Software) else { return };
        let late = Arc::new(AtomicU32::new(0));
        let seen = late.clone();
        other.on_lost(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        other.poll();
        drop(other);
        assert_eq!(late.load(Ordering::SeqCst), 0);
    }
}
