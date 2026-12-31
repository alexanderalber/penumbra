//! Passes recorded now and submitted later, together.
//!
//! A submission that carries work costs the CPU 60 to 75 microseconds on Direct3D 12, more than
//! recording a pass. So [`Pass::render`](crate::Pass::render) does not submit by itself while
//! its thread defers ([`Gpu::defer`]; the cook thread does for the whole cook pass): each pass
//! is recorded into a command buffer of its own (its errors still name its node) and waits in
//! the thread's list. Its uniforms go into a block of uniform memory of the list, written with
//! a single upload when the list goes out.
//!
//! A deferring thread still submits every [`FLUSH_AT`] passes, so the GPU works alongside.
//!
//! Order stays as recorded, across threads too. The waiting passes go out before anything else
//! reaches the queue: [`Gpu::submit`] puts them first, and [`Gpu::queue`] sends them before handing out the queue.
//! An upload into a texture that a waiting pass reads (a video frame, an image) therefore lands
//! after that pass, as it would without deferring. A readback submits, so it sees every pass
//! recorded before it. Sending them never waits for the GPU.
//!
//! Any thread's submission sends every thread's list: a thread that hands a texture to another
//! one (or lets it go, so another reuses it) can rely on the queue having seen its passes before
//! the other thread's work.
//!
//! Work that should go out now, without waiting for the end of the cook pass, goes through a
//! [`Batch`](crate::Batch) (a simulation that starts a long GPU job, say) or [`Gpu::submit`].
//! Either way [`Gpu::done`] tells without blocking when it has finished.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::ThreadId;

use penumbra_core::lock;

use crate::Gpu;

/// Bytes of one block of uniform memory. A pass takes three slots of 256 bytes or more, so a
/// block holds the uniforms of about 300 passes; a list of more uses a second block. A render of
/// many draws that needs more at once gets a larger block.
pub(crate) const BLOCK: u64 = 256 * 1024;

/// Bytes the first uniform (a pass's `pn`, a compute program's grid) is bound with. A pass's
/// `pn` carries the pass's number besides the size; a shorter one is padded with zeros.
pub(crate) const FRAME_BYTES: u64 = 32;

/// Passes a deferring thread collects before it submits them after all. Holding back every pass
/// of a cook pass leaves the GPU idle until the end, and a readback in the cook (`chan.from_tex`)
/// then waits for all of it; a submission every few passes keeps the GPU busy alongside. In a
/// project of 60 passes a frame 8 took 0.6 ms less per frame than holding all, and 4 about as
/// much as 8.
const FLUSH_AT: usize = 8;

/// Blocks kept for reuse after the list that used them went away, and the largest kept.
const SPARE: usize = 4;
const SPARE_BYTES: u64 = 4 << 20;

/// One buffer of uniform memory and the bytes waiting to be written into it. Reused after a
/// submission: a later upload into it is ordered after the passes that read it, since both go
/// through the one queue.
pub(crate) struct Block {
    buffer: wgpu::Buffer,
    staged: Vec<u8>,
    /// Bind groups of the pass globals over this buffer, by the size of the `params` uniform
    /// (the other two are [`FRAME_BYTES`] and 16 bytes). Dynamic offsets pick the slots.
    groups: HashMap<u64, wgpu::BindGroup>,
}

/// The passes one thread recorded and not yet submitted.
struct List {
    thread: ThreadId,
    /// How many [`Deferral`]s the thread holds; 0 for a thread that does not defer, whose
    /// list lives only until its pass is submitted.
    depth: u32,
    /// The blocks of the list; the waiting passes use the first `used`, the last of those
    /// still filling.
    blocks: Vec<Block>,
    used: usize,
    /// Each with its place in the order of recording, all threads' counted together.
    buffers: Vec<(u64, wgpu::CommandBuffer)>,
    /// What runs once the waiting buffers are submitted: a readback maps its staging buffer
    /// only after the copy into it went out.
    after: Vec<After>,
}

/// Work for after a submission.
pub(crate) type After = Box<dyn FnOnce() + Send>;

/// What waits to be submitted, by thread.
#[derive(Default)]
pub(crate) struct Deferred {
    lists: Vec<List>,
    spare: Vec<Block>,
    /// Command buffers recorded so far.
    recorded: u64,
}

impl Deferred {
    pub(crate) fn is_empty(&self) -> bool {
        self.lists.iter().all(|l| l.buffers.is_empty() && l.used == 0)
    }

    /// Command buffers waiting, of every thread.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.lists.iter().map(|l| l.buffers.len()).sum()
    }

    /// The list of `thread`, made when it has none; `None` only if that failed.
    fn list(&mut self, thread: ThreadId) -> Option<&mut List> {
        list_of(&mut self.lists, thread)
    }

    /// Lets go of the lists of threads that no longer defer and have nothing waiting.
    fn prune(&mut self) {
        let (gone, kept): (Vec<List>, Vec<List>) = std::mem::take(&mut self.lists)
            .into_iter()
            .partition(|l| l.depth == 0 && l.buffers.is_empty() && l.used == 0);
        self.lists = kept;
        for mut b in gone.into_iter().flat_map(|l| l.blocks) {
            if self.spare.len() < SPARE && b.buffer.size() <= SPARE_BYTES {
                b.staged.clear();
                self.spare.push(b);
            }
        }
    }
}

/// The list of `thread` among `lists`, made when it has none; `None` only if that failed.
fn list_of(lists: &mut Vec<List>, thread: ThreadId) -> Option<&mut List> {
    if !lists.iter().any(|l| l.thread == thread) {
        lists.push(List {
            thread,
            depth: 0,
            blocks: Vec::new(),
            used: 0,
            buffers: Vec::new(),
            after: Vec::new(),
        });
    }
    lists.iter_mut().find(|l| l.thread == thread)
}

/// Bytes that go up with the submission of the commands that read them ([`Gpu::record_staged`]).
#[derive(Clone)]
pub(crate) struct Staged {
    buffer: wgpu::Buffer,
    offset: u64,
}

impl Staged {
    /// `size` bytes from `at` on, to bind as a uniform. `at` counts in steps of the device's
    /// `min_uniform_buffer_offset_alignment`.
    pub(crate) fn uniform(&self, at: u64, size: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.buffer,
            offset: self.offset + at,
            size: wgpu::BufferSize::new(size),
        })
    }
}

/// Where a pass's three uniforms went, for `set_bind_group`.
pub(crate) struct Slots {
    pub group: wgpu::BindGroup,
    pub offsets: [u32; 3],
}

/// Keeps the passes of the thread that made it waiting until it is dropped (see
/// [`Gpu::defer`]).
pub struct Deferral<'a> {
    gpu: &'a Gpu,
    thread: ThreadId,
}

impl Drop for Deferral<'_> {
    fn drop(&mut self) {
        let last = {
            let mut d = lock(&self.gpu.inner.deferred);
            d.list(self.thread).is_none_or(|list| {
                list.depth = list.depth.saturating_sub(1);
                list.depth == 0
            })
        };
        if last {
            self.gpu.flush();
            lock(&self.gpu.inner.deferred).prune();
        }
    }
}

/// Whether work submitted before it was asked for has finished on the GPU ([`Gpu::done`]).
/// Cheap to clone and to ask.
#[derive(Clone, Debug)]
pub struct Done(Arc<AtomicBool>);

impl Done {
    /// Never waits. Turns true during a [`Gpu::poll`] (the cook thread polls once a frame)
    /// after the GPU finished.
    pub fn is_done(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Gpu {
    /// Lets the calling thread's passes wait and go out in one submission when the returned
    /// guard drops (or earlier, when anything submits or uses the queue). For a cook pass: one
    /// submission instead of one per pass. Guards nest; the outermost one submits.
    pub fn defer(&self) -> Deferral<'_> {
        let thread = std::thread::current().id();
        if let Some(list) = lock(&self.inner.deferred).list(thread) {
            list.depth += 1;
        }
        Deferral { gpu: self, thread }
    }

    /// Submits the passes waiting, of every thread, if any. Does not wait for the GPU.
    pub fn flush(&self) {
        if lock(&self.inner.deferred).is_empty() {
            return;
        }
        self.submit([]);
    }

    /// Sends what waits and tells when everything submitted so far has finished on the GPU,
    /// without blocking: for work spread over several frames that must not stall a cook pass.
    pub fn done(&self) -> Done {
        self.flush();
        let flag = Arc::new(AtomicBool::new(false));
        let set = flag.clone();
        self.inner.queue.on_submitted_work_done(move || set.store(true, Ordering::Release));
        Done(flag)
    }

    /// Records one pass: its uniforms go into a block, `record` fills a command encoder of its
    /// own, which waits in the thread's list. Returns the first error the recording raised; a
    /// pass that failed is not submitted. Submits at once unless this thread defers.
    pub(crate) fn record(
        &self,
        label: &str,
        parts: [&[u8]; 3],
        record: impl FnOnce(&mut wgpu::CommandEncoder, &Slots),
    ) -> Option<String> {
        self.record_many(label, &[parts], |encoder, slots| {
            if let Some(s) = slots.first() {
                record(encoder, s);
            }
        })
    }

    /// Records several passes into one command encoder, each with its own uniforms (`parts`,
    /// one entry per pass; `record` gets their slots in the same order). One encoder costs the
    /// CPU less than one per pass, which counts for a simulation's dozens of steps a frame.
    pub(crate) fn record_many(
        &self,
        label: &str,
        parts: &[[&[u8]; 3]],
        record: impl FnOnce(&mut wgpu::CommandEncoder, &[Slots]),
    ) -> Option<String> {
        self.record_then(label, parts, record, None)
    }

    /// Records commands without uniforms (a copy) into a command encoder of their own, which
    /// waits in the thread's list like a pass. `after` runs once they are submitted; it does
    /// not run when the recording failed. Returns the first error the recording raised.
    /// Submits at once unless this thread defers.
    pub(crate) fn record_commands(
        &self,
        label: &str,
        record: impl FnOnce(&mut wgpu::CommandEncoder),
        after: Option<After>,
    ) -> Option<String> {
        self.record_then(label, &[], |encoder, _| record(encoder), after)
    }

    /// [`Gpu::record_many`] with work for after the submission, as [`Gpu::record_commands`].
    pub(crate) fn record_then(
        &self,
        label: &str,
        parts: &[[&[u8]; 3]],
        record: impl FnOnce(&mut wgpu::CommandEncoder, &[Slots]),
        after: Option<After>,
    ) -> Option<String> {
        let place = |d: &mut Deferred, thread| {
            parts.iter().map(|p| self.slots(d, thread, *p)).collect::<Option<Vec<_>>>()
        };
        self.record_with(label, place, |encoder, slots| record(encoder, &slots), after)
    }

    /// Records commands that read `parts` as uniforms wherever they bind them: a render's lights, its
    /// draws. `record` gets where each part went, in the same order. They wait in the thread's list
    /// like a pass, and so do the errors, as with [`Gpu::record_commands`].
    pub(crate) fn record_staged(
        &self,
        label: &str,
        parts: &[&[u8]],
        record: impl FnOnce(&mut wgpu::CommandEncoder, &[Staged]),
    ) -> Option<String> {
        let place = |d: &mut Deferred, thread| self.stage(d, thread, parts);
        self.record_with(label, place, |encoder, staged| record(encoder, &staged), None)
    }

    /// Records into a command encoder of its own what `record` makes of the uniforms `place` put into
    /// the thread's list.
    fn record_with<T>(
        &self,
        label: &str,
        place: impl FnOnce(&mut Deferred, ThreadId) -> Option<T>,
        record: impl FnOnce(&mut wgpu::CommandEncoder, T),
        after: Option<After>,
    ) -> Option<String> {
        let thread = std::thread::current().id();
        let mut d = lock(&self.inner.deferred);
        let (buffer, error) = self.scoped(|| {
            let placed = place(&mut d, thread)?;
            let mut encoder = self.encoder(label);
            record(&mut encoder, placed);
            Some(encoder.finish_stamped())
        });
        d.recorded += 1;
        let place = d.recorded;
        let Some(list) = d.list(thread) else {
            if let Some((_, Some(stamp))) = buffer {
                self.void_stamp(stamp);
            }
            return Some("no list to record into".into());
        };
        // A buffer that failed is invalid; submitting it would raise the error again, on
        // whatever submits next.
        match (buffer, error) {
            (b, Some(e)) => {
                if let Some((_, Some(stamp))) = b {
                    self.void_stamp(stamp);
                }
                return Some(e);
            }
            (None, None) => return Some("there is no room for the pass's uniforms".into()),
            (Some((b, _)), None) => {
                list.buffers.push((place, b));
                list.after.extend(after);
            }
        }
        let defers = list.depth > 0 && list.buffers.len() < FLUSH_AT;
        drop(d);
        if !defers {
            let ((), error) = self.scoped(|| self.flush());
            if error.is_some() {
                self.inner.chains.doubt();
            }
            return error;
        }
        None
    }

    /// Stages the three uniforms at aligned offsets of the filling block of `thread`'s list (a
    /// new one when it is full) and returns the bind group over them. `None` when a new block is
    /// refused (near the video memory limit), or when they do not fit a block at all, which no
    /// declared set of parameters reaches.
    fn slots(&self, d: &mut Deferred, thread: ThreadId, parts: [&[u8]; 3]) -> Option<Slots> {
        let align = self.layouts().uniform_align;
        let mut sizes = parts.map(|p| p.len().max(16).next_multiple_of(16) as u64);
        sizes[0] = sizes[0].max(FRAME_BYTES);
        let need: u64 = sizes.iter().map(|s| s.next_multiple_of(align)).sum();
        if need > BLOCK {
            log::error!("pass uniforms of {need} bytes do not fit a block of {BLOCK}");
            return None;
        }
        let block = self.room(d, thread, need)?;
        let mut offsets = [0u32; 3];
        for ((offset, part), size) in offsets.iter_mut().zip(parts).zip(sizes) {
            let at = (block.staged.len() as u64).next_multiple_of(align);
            block.staged.resize(at as usize, 0);
            block.staged.extend_from_slice(part);
            block.staged.resize((at + size) as usize, 0);
            *offset = u32::try_from(at).ok()?;
        }
        let params = sizes[2];
        let group = match block.groups.get(&params) {
            Some(g) => g.clone(),
            None => {
                let g = self.globals_group(&block.buffer, params);
                block.groups.insert(params, g.clone());
                g
            }
        };
        Some(Slots { group, offsets })
    }

    /// Stages `parts` one after the other in one block of `thread`'s list. `None` as [`Gpu::slots`].
    fn stage(&self, d: &mut Deferred, thread: ThreadId, parts: &[&[u8]]) -> Option<Vec<Staged>> {
        let align = self.layouts().uniform_align;
        let need: u64 = parts.iter().map(|p| (p.len() as u64).next_multiple_of(align)).sum();
        let block = self.room(d, thread, need)?;
        let mut staged = Vec::with_capacity(parts.len());
        for part in parts {
            let offset = (block.staged.len() as u64).next_multiple_of(align);
            block.staged.resize(offset as usize, 0);
            block.staged.extend_from_slice(part);
            staged.push(Staged { buffer: block.buffer.clone(), offset });
        }
        let end = block.staged.len().next_multiple_of(16);
        block.staged.resize(end, 0);
        Some(staged)
    }

    /// The filling block of `thread`'s list, or the next one where that has no `need` bytes left.
    fn room<'a>(&self, d: &'a mut Deferred, thread: ThreadId, need: u64) -> Option<&'a mut Block> {
        let align = self.layouts().uniform_align;
        let Deferred { lists, spare, .. } = d;
        let list = list_of(lists, thread)?;
        let fits = |b: &Block| (b.staged.len() as u64).next_multiple_of(align) + need <= b.buffer.size();
        if list.used == 0 || !list.blocks.get(list.used - 1).is_some_and(fits) {
            let big = |b: &Block| b.buffer.size() >= need;
            let next = list.used + list.blocks.iter().skip(list.used).take_while(|b| !big(b)).count();
            if next >= list.blocks.len() {
                let block = match spare.iter().position(big) {
                    Some(k) => spare.swap_remove(k),
                    None => self.new_block(need)?,
                };
                list.blocks.push(block);
            }
            list.blocks.swap(list.used, next);
            list.used += 1;
        }
        list.blocks.get_mut(list.used - 1)
    }

    /// A block for at least `need` bytes. `None` when the GPU refuses the buffer. Blocks are handed on
    /// from pass to pass, so an invalid one would fail passes for as long as the app runs.
    fn new_block(&self, need: u64) -> Option<Block> {
        let (buffer, error) = self.scoped(|| {
            self.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass uniforms"),
                size: need.max(BLOCK).next_power_of_two(),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        if let Some(e) = error {
            log::error!("cannot create a block of pass uniforms: {e}");
            return None;
        }
        Some(Block { buffer, staged: Vec::new(), groups: HashMap::new() })
    }

    fn globals_group(&self, buffer: &wgpu::Buffer, params: u64) -> wgpu::BindGroup {
        let binding = |size: u64| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size),
            })
        };
        self.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass globals"),
            layout: &self.layouts().group0,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: binding(FRAME_BYTES) },
                wgpu::BindGroupEntry { binding: 1, resource: binding(16) },
                wgpu::BindGroupEntry { binding: 2, resource: binding(params) },
            ],
        })
    }

    /// Submits what waits, followed by `more`, in one submission: the uniform uploads are
    /// queued first, so they land before the passes that read them. The caller holds the
    /// shared side of the submit lock. The lists stay locked until the submission is done, so
    /// another thread's submission cannot overtake it.
    pub(crate) fn submit_deferred(
        &self,
        more: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> wgpu::SubmissionIndex {
        let mut d = lock(&self.inner.deferred);
        let mut buffers = Vec::new();
        let mut after = Vec::new();
        for list in &mut d.lists {
            after.append(&mut list.after);
            let used = std::mem::take(&mut list.used);
            for b in list.blocks.iter_mut().take(used) {
                if !b.staged.is_empty() {
                    self.inner.queue.write_buffer(&b.buffer, 0, &b.staged);
                    b.staged.clear();
                }
            }
            buffers.append(&mut list.buffers);
        }
        d.prune();
        // As they were recorded, whichever thread did: what one thread draws from a texture another
        // one wrote comes after the write.
        buffers.sort_by_key(|(place, _)| *place);
        let buffers = buffers.into_iter().map(|(_, b)| b).chain(more);
        let index = self.inner.queue.submit(buffers);
        drop(d);
        for f in after {
            f();
        }
        index
    }
}

#[cfg(test)]
mod tests {
    use penumbra_core::Value;

    use crate::{Pass, PassInput, Tex};

    /// A device of its own: a deferral on the shared test device would be flushed by the other
    /// tests' passes, and theirs would wait for its end.
    fn gpu() -> Option<crate::Gpu> {
        crate::Gpu::headless(crate::AdapterChoice::Software).ok()
    }

    const COPY: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
        return textureLoad(in0, vec2i(v.pos.xy), 0) * params.gain;
    }";

    fn half(x: f32) -> [u8; 2] {
        half::f16::from_f32(x).to_le_bytes()
    }

    fn filled(gpu: &crate::Gpu, x: f32) -> Tex {
        let mut bytes: Vec<u8> = (0..4 * 2 * 4).flat_map(|_| half(x)).collect();
        gpu.upload_rgba16f(4, 2, &mut bytes, "filled").unwrap()
    }

    #[test]
    fn an_upload_lands_after_the_passes_recorded_before_it() {
        let Some(gpu) = gpu() else { return };
        let pass =
            Pass::compile(&gpu, "copy", COPY, &[penumbra_core::ParamSpec::float("gain", 1.0)]).unwrap();
        let source = filled(&gpu, 1.0);
        let (before, after) =
            (Tex::new(&gpu, 4, 2, "before").unwrap(), Tex::new(&gpu, 4, 2, "after").unwrap());
        let none = |_: &str| None;
        {
            let _deferral = gpu.defer();
            let input = PassInput { inputs: &[Some(&source)], seconds: 0.0, frame: 0, param: &none };
            pass.render(&gpu, &before, &input).unwrap();
            assert!(!lock(&gpu.inner.deferred).is_empty(), "the pass waits");
            let mut bytes: Vec<u8> = (0..4 * 2 * 4).flat_map(|_| half(2.0)).collect();
            gpu.write_rgba16f(&source, &mut bytes).unwrap();
            pass.render(&gpu, &after, &input).unwrap();
        }
        assert!(lock(&gpu.inner.deferred).is_empty(), "the deferral's end submitted");
        assert_eq!(gpu.read(&before).unwrap().get(1, 1).unwrap(), [1.0; 4]);
        assert_eq!(gpu.read(&after).unwrap().get(1, 1).unwrap(), [2.0; 4]);
        assert_eq!(gpu.errors().count, 0);
    }

    use penumbra_core::lock;

    /// Near the video memory limit a block can be refused. The next pass gets a good one.
    #[test]
    fn a_refused_block_is_not_kept() {
        // A device of its own: the shared one has spare blocks.
        let Ok(gpu) = crate::Gpu::headless(crate::AdapterChoice::Software) else { return };
        crate::testing::REFUSES.with(|r| r.set(true));
        let refused = gpu.new_block(1).is_none();
        crate::testing::REFUSES.with(|r| r.set(false));
        assert!(refused && gpu.new_block(1).is_some());
        let pass =
            Pass::compile(&gpu, "copy", COPY, &[penumbra_core::ParamSpec::float("gain", 1.0)]).unwrap();
        let source = Tex::new(&gpu, 4, 2, "source").unwrap();
        let target = Tex::new(&gpu, 4, 2, "target").unwrap();
        let input = PassInput { inputs: &[Some(&source)], seconds: 0.0, frame: 0, param: &|_| None };
        crate::testing::REFUSES.with(|r| r.set(true));
        let failed = pass.render(&gpu, &target, &input);
        crate::testing::REFUSES.with(|r| r.set(false));
        assert!(failed.is_err());
        pass.render(&gpu, &target, &input).unwrap();
    }

    #[test]
    fn a_failing_pass_names_itself_and_the_others_go_out() {
        let Some(gpu) = gpu() else { return };
        let pass =
            Pass::compile(&gpu, "copy", COPY, &[penumbra_core::ParamSpec::float("gain", 1.0)]).unwrap();
        let source = filled(&gpu, 0.5);
        // Passes render into half floats; a target of 32-bit floats does not fit the pipeline.
        let wrong = Tex::new_float(&gpu, 4, 2, "wrong").unwrap();
        let (a, b) = (Tex::new(&gpu, 4, 2, "a").unwrap(), Tex::new(&gpu, 4, 2, "b").unwrap());
        let two = |name: &str| (name == "gain").then_some(Value::Float(2.0));
        let input = PassInput { inputs: &[Some(&source)], seconds: 0.0, frame: 0, param: &two };
        {
            let _deferral = gpu.defer();
            pass.render(&gpu, &a, &input).unwrap();
            let e = pass.render(&gpu, &wrong, &input).err().unwrap();
            assert!(e.0.starts_with("copy:"), "{e}");
            pass.render(&gpu, &b, &input).unwrap();
        }
        assert_eq!(gpu.read(&a).unwrap().get(0, 0).unwrap(), [1.0; 4]);
        assert_eq!(gpu.read(&b).unwrap().get(3, 1).unwrap(), [1.0; 4]);
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
    }

    #[test]
    fn many_passes_go_out_in_parts_and_keep_their_own_uniforms() {
        let Some(gpu) = gpu() else { return };
        let pass =
            Pass::compile(&gpu, "copy", COPY, &[penumbra_core::ParamSpec::float("gain", 1.0)]).unwrap();
        let source = filled(&gpu, 1.0);
        let n = 2 * (super::BLOCK / (3 * gpu.layouts().uniform_align)) as usize + 5;
        let targets: Vec<Tex> = (0..n).map(|_| Tex::new(&gpu, 4, 2, "t").unwrap()).collect();
        {
            let _deferral = gpu.defer();
            // A batch inside the cook pass collects the passes like the cook pass's deferral.
            let batch = crate::Batch::new(&gpu, "inner");
            for (i, t) in targets.iter().enumerate() {
                let gain = move |name: &str| (name == "gain").then_some(Value::Float(i as f64 / 8.0));
                let input = PassInput { inputs: &[Some(&source)], seconds: 0.0, frame: 0, param: &gain };
                pass.render(&gpu, t, &input).unwrap();
            }
            assert!(lock(&gpu.inner.deferred).lists.iter().all(|l| l.buffers.len() < super::FLUSH_AT));
            // A batch goes out when submitted, also inside the deferral.
            let done = batch.submit();
            assert!(lock(&gpu.inner.deferred).is_empty());
            let _ = done.is_done();
        }
        for (i, t) in targets.iter().enumerate().step_by(37) {
            let [r, ..] = gpu.read(t).unwrap().get(2, 1).unwrap();
            assert_eq!(r, half::f16::from_f32(i as f32 / 8.0).to_f32(), "pass {i}");
        }
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn a_readback_waits_with_the_passes_and_maps_once_they_went_out() {
        let Some(gpu) = gpu() else { return };
        let source = "@group(2) @binding(0) var<storage, read_write> out: array<u32>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {
    if id.x < arrayLength(&out) { out[id.x] = id.x + u32(params.k); }
}";
        let program =
            crate::Compute::compile(&gpu, "fill", source, &[penumbra_core::ParamSpec::int("k", 0)]).unwrap();
        let b = crate::Buffer::of::<u32>(&gpu, 4, "b").unwrap();
        let fill = |k: i64| {
            let param = move |n: &str| (n == "k").then_some(Value::Int(k));
            let d = crate::Dispatch {
                volumes: &[],
                pictures: &[],
                data: None,
                seconds: 0.0,
                frame: 0,
                param: &param,
            };
            let step = crate::Step { entry: "main", out: crate::Out::range(4), input: &d };
            program.run_with(&gpu, &[&b], &[step]).unwrap();
        };
        let deferral = gpu.defer();
        fill(10);
        let read = b.read_async(&gpu, None).unwrap();
        assert!(!lock(&gpu.inner.deferred).is_empty(), "the copy waits with the pass");
        gpu.poll();
        assert_eq!(read.state(), crate::ReadState::Waiting, "nothing maps before the copy went out");
        // Waiting for it sends what waits, inside the deferral too.
        assert_eq!(read.wait(&gpu, std::time::Duration::from_secs(10)), crate::ReadState::Ready);
        assert_eq!(read.get::<u32>().unwrap(), [10, 11, 12, 13]);
        // The next one reuses the staging buffer and sees the pass recorded before it.
        fill(20);
        let again = b.read_async(&gpu, Some(read)).unwrap();
        fill(30);
        drop(deferral);
        assert!(lock(&gpu.inner.deferred).is_empty());
        for _ in 0..500 {
            if again.state() != crate::ReadState::Waiting {
                break;
            }
            gpu.settle(std::time::Duration::from_millis(10));
            gpu.poll();
        }
        assert_eq!(again.get::<u32>().unwrap(), [20, 21, 22, 23]);
        assert_eq!(b.read::<u32>(&gpu).unwrap(), [30, 31, 32, 33]);
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
    }

    #[test]
    fn each_thread_defers_its_own_passes_and_a_submission_sends_all() {
        let Some(gpu) = gpu() else { return };
        let pass =
            Pass::compile(&gpu, "copy", COPY, &[penumbra_core::ParamSpec::float("gain", 1.0)]).unwrap();
        let source = filled(&gpu, 1.0);
        let mine = Tex::new(&gpu, 4, 2, "a").unwrap();
        let theirs = Tex::new(&gpu, 4, 2, "b").unwrap();
        let at_once = Tex::new(&gpu, 4, 2, "c").unwrap();
        let render = |target: &Tex| {
            let none = |_: &str| None;
            let input = PassInput { inputs: &[Some(&source)], seconds: 0.0, frame: 0, param: &none };
            pass.render(&gpu, target, &input).unwrap();
        };
        let deferral = gpu.defer();
        render(&mine);
        std::thread::scope(|s| {
            s.spawn(|| {
                // A thread of its own (a simulation) defers into a list of its own.
                let deferral = gpu.defer();
                render(&theirs);
                assert_eq!(lock(&gpu.inner.deferred).lists.len(), 2);
                drop(deferral);
                // Its end sent both threads' passes, without waiting for the GPU.
                assert!(lock(&gpu.inner.deferred).is_empty());
                // A thread that does not defer submits at once.
                render(&at_once);
                assert!(lock(&gpu.inner.deferred).is_empty());
            });
        });
        drop(deferral);
        assert!(lock(&gpu.inner.deferred).lists.is_empty(), "lists of threads done deferring go");
        for t in [&mine, &theirs, &at_once] {
            assert_eq!(gpu.read(t).unwrap().get(0, 0).unwrap(), [1.0; 4]);
        }
        let done = gpu.done();
        for _ in 0..500 {
            if done.is_done() {
                break;
            }
            gpu.settle(std::time::Duration::from_millis(10));
            gpu.poll();
        }
        assert!(done.is_done());
    }
}
