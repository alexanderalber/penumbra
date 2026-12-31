//! The finer copies of models that a height map moves. A model on a wire keeps its triangles, and
//! a plane has two: the renderer splits a copy of its own ([`penumbra_mesh::relief`]), once per
//! model and fineness, on a thread beside the show. Until the copy is there a render draws the
//! model as it is, shaded by the height map; [`Finers::listen`] tells when it is.
//!
//! How fine a copy is depends on how many of them one render draws: a thousand boxes share the
//! triangles a single plane gets alone ([`rung`]).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use penumbra_core::{Error, lock};
use penumbra_mesh::{Range, relief};

use crate::Gpu;
use crate::geo::Model;
use crate::render::PipelineKey;

/// Bytes of one vertex: position, normal, uv, then the direction it moves in, where in the picture
/// its height is read, and how far its neighbours lie there.
pub(crate) const MOVED_BYTES: u64 = 60;
/// The most triangles of a copy, finest first.
const BUDGETS: [usize; 5] = [1 << 18, 1 << 16, 1 << 14, 1 << 12, 1 << 10];
/// The most triangles all moved surfaces of one render have together in each pass, as far as
/// coarser copies can keep to it.
const PER_RENDER: usize = 1 << 21;
/// The same where the processor draws in place of a GPU, and the most of one copy there.
const PER_RENDER_SOFTWARE: usize = 1 << 18;
const SOFTWARE: usize = 1 << 16;
/// A model is refined once it is this old. One that is replaced every frame is gone by then, and
/// nothing is split in vain.
const REST: Duration = Duration::from_millis(60);

/// A finer copy on the GPU.
pub(crate) struct Finer {
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    /// One per range of the model's mesh, in its order.
    pub(crate) ranges: Vec<Range>,
    /// See [`relief::Relief::one_repeat`].
    pub(crate) one_repeat: [bool; 2],
    /// How far along an axis a vertex moves at most where the height map says one: more than 1 at
    /// hard edges.
    reach: f32,
}

/// Called when a copy is there, or never will be.
pub(crate) type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
enum State {
    /// Nobody asked for it.
    #[default]
    None,
    Waiting(Vec<Listener>),
    Ready(Arc<Finer>),
    /// It could not be made and is not tried again.
    Failed,
}

/// The finer copies of one model, by their place in [`BUDGETS`].
pub(crate) struct Finers {
    states: Mutex<[State; BUDGETS.len()]>,
    /// The most triangles a copy gets.
    pub(crate) limit: usize,
}

impl Default for Finers {
    fn default() -> Self {
        Self { states: Mutex::default(), limit: usize::MAX }
    }
}

/// What a model draws with when it is to be moved.
pub(crate) enum Found {
    /// The copy asked for, or another one that will do until it is there (`exact` false).
    Copy { finer: Arc<Finer>, exact: bool },
    /// Nothing yet.
    Missing,
    /// It cannot be made.
    Failed,
}

/// Which copy `model` is drawn with where a render draws `copies` moved surfaces in all; `None`
/// where even the coarsest would be too much.
pub(crate) fn rung(model: &Model, copies: usize, software: bool) -> Option<usize> {
    let own = model.triangle_count();
    let (all, one) = if software { (PER_RENDER_SOFTWARE, SOFTWARE) } else { (PER_RENDER, usize::MAX) };
    let most = (all / copies.max(1)).min(one).min(model.finer.limit);
    // A model with more triangles than a budget is not split, whatever else would fit.
    BUDGETS.iter().position(|b| *b <= own || *b <= most)
}

impl Finers {
    /// No copies yet, of at most `limit` triangles.
    pub(crate) fn up_to(limit: usize) -> Self {
        Self { limit, ..Self::default() }
    }

    /// Whether a copy was refused by the GPU, and none was made since.
    pub(crate) fn failed(&self) -> bool {
        let states = lock(&self.states);
        states.iter().any(|s| matches!(s, State::Failed))
            && !states.iter().any(|s| matches!(s, State::Ready(_) | State::Waiting(_)))
    }

    /// The most [`Finer::reach`] of the copies made so far; 1 while there are none.
    pub(crate) fn reach(&self) -> f32 {
        let states = lock(&self.states);
        states.iter().fold(1.0, |m, s| if let State::Ready(f) = s { m.max(f.reach) } else { m })
    }

    pub(crate) fn bytes(&self) -> u64 {
        let states = lock(&self.states);
        let ready = states.iter().filter_map(|s| if let State::Ready(f) = s { Some(f) } else { None });
        ready.map(|f| f.vertices.size() + f.indices.size()).sum()
    }

    pub(crate) fn find(&self, rung: usize) -> Found {
        let states = lock(&self.states);
        let ready = |k: usize| match states.get(k) {
            Some(State::Ready(f)) => Some(f.clone()),
            _ => None,
        };
        if let Some(finer) = ready(rung) {
            return Found::Copy { finer, exact: true };
        }
        let failed = matches!(states.get(rung), Some(State::Failed));
        // Any coarser one meanwhile, or one step finer: that is four times the triangles, which
        // a GPU still draws. More could take it so long that the system resets it.
        let other = (rung + 1..BUDGETS.len()).chain(rung.checked_sub(1)).find_map(ready);
        match other {
            Some(finer) => Found::Copy { finer, exact: failed },
            None if failed => Found::Failed,
            None => Found::Missing,
        }
    }

    /// Whether the copy is still on its way.
    pub(crate) fn waits(&self, rung: usize) -> bool {
        matches!(lock(&self.states).get(rung), Some(State::None | State::Waiting(_)))
    }

    /// Calls `listener` when the copy is there or has failed: at once where that is so already.
    pub(crate) fn listen(&self, rung: usize, listener: Listener) {
        if let Some(State::Waiting(all)) = lock(&self.states).get_mut(rung) {
            all.push(listener);
            return;
        }
        listener();
    }

    /// Marks the copy as asked for. False where it was already.
    fn ask(&self, rung: usize) -> bool {
        match lock(&self.states).get_mut(rung) {
            Some(s @ State::None) => {
                *s = State::Waiting(Vec::new());
                true
            }
            _ => false,
        }
    }

    fn set(&self, rung: usize, made: Option<Finer>) {
        let old = match lock(&self.states).get_mut(rung) {
            Some(State::Ready(_)) | None => return,
            Some(s) => std::mem::replace(s, made.map_or(State::Failed, |f| State::Ready(Arc::new(f)))),
        };
        // Outside the lock: a listener may ask about the model.
        if let State::Waiting(listeners) = old {
            listeners.iter().for_each(|l| l());
        }
    }
}

/// A copy to make, and the pipelines the render that asked draws it with.
struct Task {
    model: Weak<Model>,
    rung: usize,
    keys: Vec<PipelineKey>,
    asked: Instant,
}

/// The copies still to make. One thread works them off and ends when there are none.
#[derive(Default)]
pub(crate) struct Refiner {
    queue: Mutex<(VecDeque<Task>, bool)>,
}

/// Has `model`'s copy made beside the show, unless it is made or on its way.
pub(crate) fn ask(gpu: &Gpu, model: &Arc<Model>, rung: usize, keys: &[PipelineKey]) {
    if !model.finer.ask(rung) {
        return;
    }
    let task = Task { model: Arc::downgrade(model), rung, keys: keys.to_vec(), asked: Instant::now() };
    {
        let mut queue = lock(&gpu.inner.refiner.queue);
        queue.0.push_back(task);
        if std::mem::replace(&mut queue.1, true) {
            return;
        }
    }
    let worker = gpu.clone();
    // Nobody waits for the thread: like the job threads it ends with the process.
    let started = std::thread::Builder::new().name("relief".into()).spawn(move || work(&worker));
    if let Err(e) = started {
        log::warn!("a height map cannot move its surface: no thread to split the model on: {e}");
        let tasks = {
            let mut queue = lock(&gpu.inner.refiner.queue);
            queue.1 = false;
            std::mem::take(&mut queue.0)
        };
        for t in tasks {
            if let Some(m) = t.model.upgrade() {
                m.finer.set(t.rung, None);
            }
        }
    }
}

fn work(gpu: &Gpu) {
    loop {
        let task = {
            let mut queue = lock(&gpu.inner.refiner.queue);
            match queue.0.pop_front() {
                Some(t) => t,
                None => {
                    queue.1 = false;
                    return;
                }
            }
        };
        std::thread::sleep(REST.saturating_sub(task.asked.elapsed()));
        let Some(model) = task.model.upgrade() else { continue };
        // Here, so the first moved frame does not wait for the shader compiler. One that fails is
        // reported by the render that needs it.
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            gpu.render_pipelines().and_then(|p| p.warm(gpu, &task.keys))
        }));
        if !matches!(built, Ok(Ok(()))) {
            log::warn!("a pipeline for a height map that moves its surface could not be built beforehand");
        }
        make(gpu, &model, task.rung);
    }
}

/// Makes `model`'s copy here and now. A failure is logged once and not tried again.
pub(crate) fn make(gpu: &Gpu, model: &Model, rung: usize) {
    if !model.finer.waits(rung) {
        return;
    }
    let budget = BUDGETS.get(rung).copied().unwrap_or(1);
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| refine(gpu, model, budget)))
        .unwrap_or_else(|_| Err(Error::new("splitting the model panicked")));
    if let Err(e) = &made {
        let triangles = model.triangle_count();
        log::warn!("a height map only shades a model of {triangles} triangles and does not move it: {e}");
    }
    model.finer.set(rung, made.ok());
}

fn refine(gpu: &Gpu, model: &Model, budget: usize) -> Result<Finer, Error> {
    let r = relief::relief(model.mesh(), budget)?;
    let bytes = r.vertices.len() as u64 * MOVED_BYTES;
    if bytes > gpu.device().limits().max_buffer_size {
        return Err(Error::new(format!("{} vertices exceed the GPU's largest buffer", r.vertices.len())));
    }
    let mut v = Vec::with_capacity(bytes as usize);
    for x in &r.vertices {
        let own = x.vertex.position.iter().chain(&x.vertex.normal).chain(&x.vertex.uv);
        for f in own.chain(&x.along).chain(&x.at).chain(&x.step) {
            v.extend_from_slice(&f.to_le_bytes());
        }
    }
    let buffer = |bytes: &[u8], usage: wgpu::BufferUsages| -> Result<wgpu::Buffer, Error> {
        let (b, error) = gpu.scoped(|| {
            let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("relief"),
                size: bytes.len() as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue().write_buffer(&b, 0, bytes);
            b
        });
        error.map_or(Ok(b), |e| Err(Error::new(format!("cannot upload the finer copy: {e}"))))
    };
    let reach = r.vertices.iter().flat_map(|v| v.along).fold(1.0f32, |m, x| m.max(x.abs()));
    Ok(Finer {
        vertices: buffer(&v, wgpu::BufferUsages::VERTEX)?,
        indices: buffer(bytemuck::cast_slice(&r.indices), wgpu::BufferUsages::INDEX)?,
        ranges: r.ranges,
        one_repeat: r.one_repeat,
        reach,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_copies_share_the_triangles_of_one() {
        let Some(gpu) = crate::testing::gpu() else { return };
        let model = |mesh| Model::upload(&gpu, mesh, "m").unwrap().0;
        let plane = model(penumbra_mesh::prim::plane([1.0, 1.0]).unwrap());
        assert_eq!((rung(&plane, 1, false), rung(&plane, 1, true)), (Some(0), Some(1)));
        for copies in [1, 8, 9, 100, 1000, 2048] {
            let budget = BUDGETS[rung(&plane, copies, false).unwrap()];
            assert!(budget * copies <= PER_RENDER, "{copies}: {budget}");
        }
        assert_eq!(rung(&plane, 2049, false), None, "too many to move at all");
        assert_eq!(rung(&plane.with_relief_of(1 << 14), 1, false), Some(2));
        // One that is fine already is drawn with its own triangles, however many copies there are.
        let fine = model(penumbra_mesh::prim::grid([1.0, 1.0], 64).unwrap());
        assert_eq!(BUDGETS[rung(&fine, 100_000, false).unwrap()], 1 << 12);
    }

    #[test]
    fn a_copy_that_cannot_be_made_is_not_tried_again() {
        let Some(gpu) = crate::testing::gpu() else { return };
        let mesh = penumbra_mesh::prim::plane([1.0, 1.0]).unwrap();
        let model = Model::upload(&gpu, mesh, "m").unwrap().0;
        let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        assert!(model.finer.ask(0) && !model.finer.ask(0));
        let count = called.clone();
        let listener: Listener = Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        model.finer.listen(0, listener.clone());
        crate::testing::REFUSES.with(|r| r.set(true));
        make(&gpu, &model, 0);
        crate::testing::REFUSES.with(|r| r.set(false));
        assert_eq!(called.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(model.finer.failed() && !model.finer.waits(0) && !model.finer.ask(0));
        assert!(matches!(model.finer.find(0), Found::Failed));
        model.finer.listen(0, listener);
        assert_eq!(called.load(std::sync::atomic::Ordering::Relaxed), 2, "told at once");
        make(&gpu, &model, 0);
        assert!(matches!(model.finer.find(0), Found::Failed));
    }
}
