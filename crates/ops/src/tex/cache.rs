//! `tex.cache`: keeps the last frames of its input on the GPU and outputs one of them, `index`
//! frames back. While recording it takes a frame whenever the show time moves or the input
//! changes; copies stay on the GPU, capped by a memory budget. The frames are kept in the
//! `format` asked for, converted on the way in where the input has another.

use std::collections::VecDeque;

use penumbra_core::{Error, ParamSpec, Tick, Unit};
use penumbra_gpu::{Gpu, Tex, TextureFormat};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator, StateItem,
};

use super::{gpu, waiting};
use crate::on_gpu;

const KIND: &str = "tex.cache";
/// Most bytes one cache holds (a 1080p frame is about 16 MB, a 4K frame 66 MB).
const BUDGET: u64 = 2 << 30;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let format = super::format::param(&format!(
        "{}. 8 keeps twice the frames in the same memory. A held 32f simulation state needs 32f here too",
        super::format::DOC
    ));
    types.register(FnNodeType::new(
        NodeDesc::new(KIND, "Delays a picture by a set number of frames. Use `index` to choose how far back to look. Turn off `record` to freeze the stored frames.")
            .stateful()
            .param(
                ParamSpec::int("length", 30)
                    .clamp(1.0, 1000.0)
                    .range(1.0, 240.0)
                    .unit(Unit::Frames)
                    .doc("Frames kept (at most 2 GiB of them)"),
            )
            .param(
                ParamSpec::int("index", 0)
                    .clamp(0.0, 999.0)
                    .range(0.0, 239.0)
                    .unit(Unit::Frames)
                    .doc("How many frames back the output is; 0 is the newest"),
            )
            .param(ParamSpec::bool("record", true).doc("Take new frames; off holds what is kept"))
            .param(ParamSpec::bool("persist", true).more().doc(
                "While not recording, keep the held frames in the state snapshots, so they survive a restart",
            ))
            .param(format)
            .input("in", DataKind::Tex)
            .output("out", DataKind::Tex),
        || {
            Box::new(Cache {
                frames: VecDeque::new(),
                spare: Vec::new(),
                out: None,
                tick: None,
                record: true,
                persist: true,
            }) as Box<dyn Operator>
        },
    )
    .warm_up(on_gpu(|gpu| gpu.warm_copies())))
}

/// Textures kept to write into beside the frames: the one handed out last, which others may
/// still read, and the one before.
const SPARE: usize = 2;

struct Cache {
    /// Newest first.
    frames: VecDeque<Tex>,
    /// Frames that left, written into again once nobody else holds them.
    spare: Vec<Tex>,
    /// The frame handed out last. As nobody writes into a texture others hold, the same texture
    /// is the same picture.
    out: Option<Data>,
    tick: Option<Tick>,
    record: bool,
    persist: bool,
}

impl Cache {
    /// Takes a copy of `src` in `format` as the newest frame.
    fn take(&mut self, gpu: &Gpu, src: &Tex, length: usize, format: TextureFormat) -> Result<(), CookError> {
        let (w, h) = src.size();
        self.frames.retain(|t| t.size() == (w, h));
        self.frames.truncate(length);
        if self.frames.len() == length {
            self.spare.extend(self.frames.pop_back());
        }
        self.spare.retain(|t| t.size() == (w, h) && t.format() == format);
        // Never one that somebody holds: an output may be showing it, and in a feedback loop
        // `src` itself can be the oldest frame.
        let free = self.spare.iter().position(|t| !t.shared());
        let slot = match free.map(|i| self.spare.swap_remove(i)) {
            Some(t) => t,
            None => Tex::new_in(gpu, w, h, format, KIND)?,
        };
        if self.spare.len() > SPARE {
            self.spare.remove(0);
        }
        gpu.copy(src, &slot)?;
        self.frames.push_front(slot);
        Ok(())
    }

    /// Brings every frame into `format`: after `format` changed while the cache holds, and after
    /// a restart, since a state file gives back frames of 8 bits as half floats.
    fn convert(&mut self, gpu: &Gpu, format: TextureFormat) -> Result<(), CookError> {
        for frame in self.frames.iter_mut().filter(|t| t.format() != format) {
            let (w, h) = frame.size();
            let converted = Tex::new_in(gpu, w, h, format, KIND)?;
            gpu.copy(frame, &converted)?;
            *frame = converted;
        }
        Ok(())
    }
}

impl Operator for Cache {
    fn gpu_bytes(&self) -> u64 {
        penumbra_gpu::unique_bytes(self.frames.iter().chain(&self.spare))
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        self.record = cx.bool("record")?;
        self.persist = cx.bool("persist")?;
        let wanted = usize::try_from(cx.int("length")?).unwrap_or(1).max(1);
        let format = super::format::asked(cx, gpu)?;
        let src = cx.input_as::<Tex>(0);
        let mut length = wanted;
        if let Some(src) = src {
            let pixel = u64::from(format.block_copy_size(None).unwrap_or(8));
            let frame = u64::from(src.width()) * u64::from(src.height()) * pixel;
            let fits = usize::try_from(BUDGET / frame.max(1)).unwrap_or(usize::MAX).max(1);
            if fits < wanted {
                cx.warn(format!(
                    "{wanted} frames of {}x{} exceed 2 GiB; keeping {fits}",
                    src.width(),
                    src.height()
                ));
                length = fits;
            }
        }
        if self.record {
            let tick = cx.time().tick;
            let due = self.tick != Some(tick) || cx.inputs_changed() || self.frames.is_empty();
            self.tick = Some(tick);
            if due && let Some(src) = src {
                self.take(gpu, src, length, format)?;
            }
        }
        if !self.record {
            self.spare.clear();
        }
        self.frames.truncate(length);
        self.convert(gpu, format)?;
        let Some(last) = self.frames.len().checked_sub(1) else { return Err(waiting(cx)) };
        let index = usize::try_from(cx.int("index")?).unwrap_or(0).min(last);
        let frame = self.frames.get(index).cloned().ok_or_else(|| waiting(cx))?;
        if self.out.as_ref().and_then(|d| d.get::<Tex>()).is_some_and(|t| t.same(&frame)) {
            // Holding still: what follows need not cook, nor read the picture back again.
            return Ok(Cooked::Unchanged);
        }
        let out = Data::new(DataKind::Tex, frame);
        self.out = Some(out.clone());
        Ok(Cooked::Outputs(vec![out]))
    }

    fn time_dependent(&self) -> Option<bool> {
        Some(self.record)
    }

    /// Only a held cache (not recording) is kept: a recording one refills by itself within
    /// `length` frames, and writing up to 2 GiB of it every snapshot would be a waste.
    fn save_state(&self) -> Option<Vec<StateItem>> {
        if self.record || !self.persist || self.frames.is_empty() {
            return None;
        }
        Some(self.frames.iter().map(|t| StateItem::Data(Data::new(DataKind::Tex, t.clone()))).collect())
    }

    fn restore_state(&mut self, items: Vec<StateItem>) -> Result<(), String> {
        let mut frames = VecDeque::with_capacity(items.len());
        for item in &items {
            match item {
                StateItem::Data(d) => match d.get::<Tex>() {
                    Some(t) => frames.push_back(t.clone()),
                    None => return Err("a cache keeps textures only".into()),
                },
                StateItem::Bytes(_) => return Err("a cache keeps textures only".into()),
            }
        }
        if frames.is_empty() {
            return Err("no frames".into());
        }
        self.frames = frames;
        Ok(())
    }
}
