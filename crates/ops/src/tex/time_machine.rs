//! `tex.time_machine`: keeps the last frames of its input and shows, per pixel, one from as far
//! back as a second picture (the map) says: black is now, white is `length` frames ago. The
//! frames live in a [`Stack`] on the GPU, which can be kept smaller (resolution, 8 bits, every
//! n-th frame) where memory runs out before the wanted length.
//!
//! How many frames are kept is decided once per shape (input size, `scale`, `precision`,
//! `budget`) and wanted number of frames (`length`, `step`): the wanted number, cut to the
//! budget, to what the GPU has free and to what one stack holds ([`plan`]). A shorter `length`
//! keeps the stack and its frames, and so does a longer one up to what was asked for before.
//! Only a request for more frames than the stack holds and than was asked for makes a new one,
//! so a bound `length` does not drop the frames on every cook. A refused allocation is not
//! retried on every cook either; asking for gigabytes the GPU does not have, frame after
//! frame, is what drives a driver into suspending the device.

use std::time::Duration;

use penumbra_core::{Curve, Error, ParamSpec, Unit};
use penumbra_gpu::stack::{Look, MAX_FRAMES, Precision};
use penumbra_gpu::{Gpu, Stack, Tex, TexRing, Vram};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use super::{gpu, waiting};
use crate::on_gpu;

const KIND: &str = "tex.time_machine";
const MAX_STEP: i64 = 16;
const GIB: f64 = (1u64 << 30) as f64;
/// Share of the memory the GPU grants penumbra that the automatic budget takes.
const AUTO_SHARE: u64 = 2;
/// The automatic budget where the GPU does not say what it grants (not DX12).
const AUTO_FALLBACK: u64 = 2 << 30;
/// GPU memory left for everything else when a stack is sized by what is free: a tenth of the
/// budget, at least this much.
const MIN_RESERVE: u64 = 512 << 20;
/// How long a new stack waits for the old one's memory to come back.
const SETTLE: Duration = Duration::from_secs(2);

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let longest = f64::from(MAX_FRAMES) * MAX_STEP as f64;
    types.register(
        FnNodeType::new(
            NodeDesc::new(
                KIND,
                "Delays each pixel by an amount set by a map. Black shows the current frame and white goes back `length` frames. Use a gradient for a slit-scan effect.",
            )
            .stateful()
            .param(
                ParamSpec::int("length", 120)
                    .clamp(1.0, longest)
                    .range(1.0, 1800.0)
                    .curve(Curve::Log)
                    .unit(Unit::Frames)
                    .doc("How far back white reaches, in input frames (a camera at 30 fps: 600 are 20 s)"),
            )
            .param(
                ParamSpec::float("offset", 0.0)
                    .clamp(0.0, longest)
                    .range(0.0, 600.0)
                    .unit(Unit::Frames)
                    .doc("Frames back added everywhere; without a map, the delay of the whole picture"),
            )
            .param(ParamSpec::bool("blend", true).doc(
                "Mixes the two frames nearest to the map's value. Off takes the nearer frame alone: sharper, \
                 but a smooth map shows steps",
            ))
            .param(ParamSpec::float("scale", 1.0).clamp(0.05, 1.0).range(0.1, 1.0).doc(
                "Resolution of the kept frames relative to the input; 0.5 needs a quarter of the memory",
            ))
            .param(
                ParamSpec::choice("precision", &["16bit", "8bit"])
                    .doc("How the kept frames are stored")
                    .choice_doc("16bit", "as they come")
                    .choice_doc("8bit", "in half the memory, with values above 1 clipped"),
            )
            .param(ParamSpec::int("step", 1).clamp(1.0, MAX_STEP as f64).range(1.0, 8.0).doc(
                "Keeps only every n-th input frame: n times the length in the same memory. Between kept \
                 frames the picture is blended, and fast motion smears",
            ))
            .param(ParamSpec::bool("record", true).doc("Take new frames; off holds what is kept"))
            .param(
                ParamSpec::float("budget", 0.0)
                    .clamp(0.0, 64.0)
                    .range(0.0, 20.0)
                    .more()
                    .special(0.0, "automatic")
                    .doc(
                        "Most GPU memory the kept frames take, in GiB; automatic: half of what the GPU \
                         grants penumbra. Over the budget or over what the GPU has free, fewer frames \
                         are kept, with a warning",
                    ),
            )
            .input("in", DataKind::Tex)
            .input("map", DataKind::Tex)
            .describe_input("map", "Per pixel, how far back: black is now, white `length` frames ago; unconnected: `offset` alone")
            .output("out", DataKind::Tex),
            || Box::new(TimeMachine::default()) as Box<dyn Operator>,
        )
        .warm_up(on_gpu(warm_up)),
    )
}

fn warm_up(gpu: &penumbra_gpu::Gpu) -> Result<(), Error> {
    gpu.stack_pipelines().map(|_| ())
}

/// What cut the number of kept frames below the wanted one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    /// Nothing: all wanted frames fit.
    Wanted,
    /// The `budget` param.
    Budget,
    /// The automatic budget (`budget` 0).
    Auto,
    /// What the GPU has free.
    Free,
    /// What one stack holds at this frame size.
    Capacity,
}

/// How many frames to keep and why not more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    frames: u64,
    limit: Limit,
}

/// The frames to keep: `wanted`, cut to `budget` bytes (`auto` says whose), to `free` bytes
/// where known, and to `capacity` frames; at least one. Frames are `per` bytes each.
fn plan(wanted: u64, per: u64, budget: u64, auto: bool, free: Option<u64>, capacity: u64) -> Plan {
    let per = per.max(1);
    let fits = |bytes: u64| (bytes / per).max(1);
    let budget_limit = if auto { Limit::Auto } else { Limit::Budget };
    let mut best = Plan { frames: wanted.max(1), limit: Limit::Wanted };
    let candidates = [
        Some((fits(budget), budget_limit)),
        free.map(|f| (fits(f), Limit::Free)),
        Some((capacity.max(1), Limit::Capacity)),
    ];
    for (frames, limit) in candidates.into_iter().flatten() {
        if frames < best.frames {
            best = Plan { frames, limit };
        }
    }
    best
}

/// The shape a stack was sized for. While it stays the same, neither the size nor a refused
/// allocation is looked at again, unless more frames are wanted ([`Asked::renew`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    size: (u32, u32),
    precision: Precision,
    budget: f64,
}

/// What the current stack was made for: its shape and the frames asked for then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Asked {
    shape: Shape,
    frames: u64,
}

impl Asked {
    /// Whether `wanted` frames of `shape` need a new stack, where the current one holds `held`
    /// frames (`None`: making it failed). A stack that holds the wanted frames stays. So does
    /// one cut below an earlier, larger request, since asking again would be cut the same way.
    /// After a failure only a smaller request is tried again.
    fn renew(this: Option<Self>, shape: Shape, wanted: u64, held: Option<u64>) -> bool {
        let Some(asked) = this.filter(|a| a.shape == shape) else { return true };
        match held {
            Some(held) => wanted > held && wanted > asked.frames,
            None => wanted < asked.frames,
        }
    }
}

#[derive(Default)]
struct TimeMachine {
    stack: Option<Stack>,
    asked: Option<Asked>,
    /// Why the stack holds fewer frames than were asked for.
    why: Option<String>,
    /// Why no stack could be made for the current shape.
    failed: Option<String>,
    ring: TexRing,
    /// The input frame taken last; the same frame again is not taken twice.
    input: Option<Data>,
    /// New input frames seen while recording, for `step`.
    seen: u64,
}

impl TimeMachine {
    /// Drops the old stack and makes one for `wanted` frames of `shape`, noting why it holds
    /// fewer or why it failed.
    fn reshape(&mut self, gpu: &Gpu, shape: Shape, wanted: u64) {
        // The old frames go first, so their memory is free for the new ones.
        if self.stack.take().is_some() {
            gpu.settle(SETTLE);
        }
        self.asked = Some(Asked { shape, frames: wanted });
        self.why = None;
        self.failed = None;
        let (sw, sh) = shape.size;
        let per = Stack::bytes_for(sw, sh, 1, shape.precision).max(1);
        let capacity = match Stack::capacity(gpu, sw, sh, shape.precision) {
            Ok(c) => u64::from(c),
            Err(e) => {
                self.failed = Some(e.0);
                return;
            }
        };
        let vram = gpu.vram();
        let auto = shape.budget <= 0.0;
        let budget = match (auto, vram) {
            (true, Some(v)) => v.budget / AUTO_SHARE,
            (true, None) => AUTO_FALLBACK,
            (false, _) => (shape.budget * GIB) as u64,
        };
        let free = vram.map(|v| v.creatable(reserve(&v)));
        let plan = plan(wanted, per, budget, auto, free, capacity);
        let frames = u32::try_from(plan.frames).unwrap_or(MAX_FRAMES);
        let again = "tried again when the input size, scale, precision or budget changes";
        match Stack::new(gpu, sw, sh, frames, shape.precision) {
            Ok(stack) => {
                let kept = u64::from(stack.frames());
                if kept < wanted {
                    let why = match (stack.shortfall(), plan.limit) {
                        (Some(_), _) => format!(
                            "the GPU refused more memory after {kept} frames ({again}, or for a longer length)"
                        ),
                        (None, Limit::Budget) => format!("the budget is {:.1} GiB", budget as f64 / GIB),
                        (None, Limit::Auto) => match vram {
                            Some(v) => format!(
                                "the automatic budget is {:.1} GiB, half of the {:.1} GiB the GPU grants",
                                budget as f64 / GIB,
                                v.budget as f64 / GIB
                            ),
                            None => format!("the automatic budget is {:.1} GiB", budget as f64 / GIB),
                        },
                        (None, Limit::Free) => {
                            format!("the GPU has {:.1} GiB free for it", free.unwrap_or(0) as f64 / GIB)
                        }
                        (None, Limit::Capacity | Limit::Wanted) => {
                            format!("one stack holds at most {capacity} frames of this size")
                        }
                    };
                    self.why = Some(why);
                }
                if let Some(s) = stack.shortfall() {
                    log::warn!("{KIND}: {s}");
                }
                self.stack = Some(stack);
            }
            Err(e) => {
                log::warn!("{KIND}: {e}");
                self.failed = Some(format!("{e} ({again}, or for a shorter length)"));
            }
        }
    }
}

/// The warning for a stack of `kept` frames of `shape` where `wanted` were wanted.
fn shortage(shape: Shape, kept: u64, wanted: u64, step: u64, why: &str) -> String {
    let (sw, sh) = shape.size;
    let per = Stack::bytes_for(sw, sh, 1, shape.precision).max(1);
    let gib = |n: u64| n.saturating_mul(per) as f64 / GIB;
    let bits = if shape.precision == Precision::Byte { 8 } else { 16 };
    format!(
        "white reaches {} frames back: keeping {kept} of {wanted} frames of {sw}x{sh} at {bits} bit \
         ({:.1} of the {:.1} GiB wanted) because {why}. A lower scale, 8bit or a larger step keep more",
        kept.saturating_sub(1).saturating_mul(step),
        gib(kept),
        gib(wanted)
    )
}

/// GPU memory left to the rest of the app when sizing by what is free.
fn reserve(v: &Vram) -> u64 {
    (v.budget / 10).max(MIN_RESERVE)
}

impl Operator for TimeMachine {
    fn gpu_bytes(&self) -> u64 {
        self.ring.bytes() + self.stack.as_ref().map_or(0, Stack::bytes)
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let data = cx.input(0).ok_or_else(|| waiting(cx))?;
        let src = data.get::<Tex>().ok_or_else(|| CookError::failed("not a texture"))?;
        let (w, h) = src.size();
        let scale = cx.float("scale")?.clamp(0.05, 1.0);
        let side = |s: u32| ((f64::from(s) * scale).round() as u32).max(1);
        let precision = if cx.text("precision")? == "8bit" { Precision::Byte } else { Precision::Half };
        let step = cx.int("step")?.clamp(1, MAX_STEP) as u64;
        let length = u64::try_from(cx.int("length")?).unwrap_or(1).max(1);
        let budget = cx.float("budget")?.clamp(0.0, 64.0);

        // Stored frames for `length` input frames back, plus the newest.
        let wanted = length.div_ceil(step) + 1;
        let shape = Shape { size: (side(w), side(h)), precision, budget };
        let held = self.stack.as_ref().map(|s| u64::from(s.frames()));
        if Asked::renew(self.asked, shape, wanted, held) {
            self.reshape(gpu, shape, wanted);
        }
        if let Some(e) = &self.failed {
            return Err(CookError::failed(e.clone()));
        }
        let Some(stack) = self.stack.as_mut() else { return Err(waiting(cx)) };
        let kept = u64::from(stack.frames());
        if kept < wanted {
            let why = self.why.as_deref().unwrap_or("the GPU refused more memory");
            cx.warn(shortage(shape, kept, wanted, step, why));
        }

        if cx.bool("record")? {
            let new = !self.input.as_ref().is_some_and(|d| d.same(data));
            if new || stack.count() == 0 {
                if new {
                    self.seen += 1;
                }
                if stack.count() == 0 || (self.seen - 1).is_multiple_of(step) {
                    stack.push(gpu, src)?;
                }
                self.input = Some(data.clone());
            }
        }

        let frames = stack.frames();
        let look = Look {
            reach: (length as f64 / step as f64).min(f64::from(frames.saturating_sub(1))) as f32,
            offset: (cx.float("offset")? / step as f64) as f32,
            blend: cx.bool("blend")?,
        };
        let target = self.ring.next(gpu, w, h, KIND)?;
        stack.read(gpu, cx.input_as::<Tex>(1), &target, look)?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;

    #[test]
    fn the_plan_takes_the_tightest_limit() {
        let hd = 16 * MB;
        // The user's case: 801 frames of 1080p want 12.5 GiB.
        assert_eq!(plan(801, hd, 4 * GB, false, None, 512), Plan { frames: 256, limit: Limit::Budget });
        assert_eq!(
            plan(801, hd, 11 * GB, true, Some(20 * GB), 512),
            Plan { frames: 512, limit: Limit::Capacity }
        );
        assert_eq!(plan(801, hd, 11 * GB, true, Some(2 * GB), 512), Plan { frames: 128, limit: Limit::Free });
        assert_eq!(plan(801, hd, 2 * GB, true, Some(20 * GB), 512), Plan { frames: 128, limit: Limit::Auto });
        assert_eq!(
            plan(121, hd, 4 * GB, false, Some(20 * GB), 512),
            Plan { frames: 121, limit: Limit::Wanted }
        );
        // Never zero, even with nothing free or a frame larger than the budget.
        assert_eq!(plan(10, hd, 0, false, Some(0), 512).frames, 1);
        assert_eq!(plan(0, 0, 0, false, None, 0).frames, 1);
    }

    #[test]
    fn a_changing_length_keeps_the_stack_until_more_is_needed() {
        let shape = Shape { size: (640, 360), precision: Precision::Half, budget: 0.0 };
        let asked = Some(Asked { shape, frames: 121 });
        // Nothing made yet, or another shape: a new stack.
        assert!(Asked::renew(None, shape, 121, None));
        let wider = Shape { size: (1280, 720), ..shape };
        assert!(Asked::renew(asked, wider, 121, Some(121)));
        // A bound length moving below what the stack holds keeps it.
        for wanted in [1, 60, 120, 121] {
            assert!(!Asked::renew(asked, shape, wanted, Some(121)), "{wanted}");
        }
        // More than it holds and than was asked for: a new one.
        assert!(Asked::renew(asked, shape, 122, Some(121)));
        // A stack cut to 64 by the budget stays while the request does not grow past 121.
        assert!(!Asked::renew(asked, shape, 100, Some(64)));
        assert!(Asked::renew(asked, shape, 200, Some(64)));
        // After a failure only a smaller request is tried again.
        assert!(!Asked::renew(asked, shape, 121, None));
        assert!(!Asked::renew(asked, shape, 500, None));
        assert!(Asked::renew(asked, shape, 60, None));
    }
}
