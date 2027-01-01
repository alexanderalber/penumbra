//! The `format` param of nodes that render a picture: 8 bits, half floats or 32-bit floats per
//! channel, TouchDesigner's Pixel Format. The format is part of a pass's pipeline, so another
//! format means another compile; [`FormatPass`] runs that compile off the cook thread and keeps
//! rendering with the pass it has until then.

use std::sync::Arc;

use penumbra_core::{ParamSpec, Value};
use penumbra_gpu::{BYTE_FORMAT, FLOAT_FORMAT, FORMAT, Gpu, Pass, TextureFormat};
use penumbra_graph::{AsyncSlot, CookContext, CookError, JobStatus};

/// The param's name.
pub(crate) const NAME: &str = "format";

/// What every node's `format` doc starts with.
pub(crate) const DOC: &str = "Number format of the output, TouchDesigner's Pixel Format. 16f suits most pictures. 8 takes half the memory and clips values to 0 to 1. 32f takes twice the memory";

/// The `format` param, `doc` saying what it does on this node ([`DOC`] in most cases).
pub(crate) fn param(doc: &str) -> ParamSpec {
    let mut spec = ParamSpec::choice(NAME, &["8", "16f", "32f"])
        .more()
        .doc(doc)
        .choice_doc(
            "8",
            "8 bits per channel, sRGB-encoded so dark tones keep fine steps. Values below 0 and above 1 are clipped: brighter than white, negative values and data such as positions or displacement maps get lost",
        )
        .choice_doc("16f", "half floats, about 3 decimal digits, like every other picture")
        .choice_doc(
            "32f",
            "32-bit floats, about 7 decimal digits. A GPU that cannot filter 32-bit floats gets 16f and a warning",
        );
    spec.default = Value::Text("16f".to_string());
    spec
}

/// The texture format `format` asks for, where the GPU can render it. A GPU that cannot filter
/// or render 32-bit floats gets half floats, with a warning on the node.
pub(crate) fn asked(cx: &CookContext<'_>, gpu: &Gpu) -> Result<TextureFormat, CookError> {
    Ok(match cx.text(NAME)? {
        "8" => BYTE_FORMAT,
        "32f" if gpu.float_targets() => FLOAT_FORMAT,
        "32f" => {
            cx.warn("format 32f: this GPU cannot filter or render 32-bit floats, so the node writes 16f");
            FORMAT
        }
        _ => FORMAT,
    })
}

/// The name a user knows a texture format by.
fn label(format: TextureFormat) -> &'static str {
    if format == BYTE_FORMAT {
        "8"
    } else if format == FLOAT_FORMAT {
        "32f"
    } else {
        "16f"
    }
}

/// A built-in pass in the format its node asks for. The half-float pass comes from the GPU's
/// cache right away (node types compile it when they warm up). Another format compiles in a job;
/// until it is there, the pass the node had keeps rendering, in its own format.
#[derive(Default)]
pub(crate) struct FormatPass {
    current: Option<Arc<Pass>>,
    slot: AsyncSlot<Arc<Pass>>,
    /// The format of the compile started last.
    asked: Option<TextureFormat>,
}

impl FormatPass {
    /// The pass to render with now: of `format` once it has compiled. Render into targets of
    /// the returned pass's format.
    pub(crate) fn get(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        label: &str,
        source: &'static str,
        params: &[ParamSpec],
        format: TextureFormat,
    ) -> Result<Arc<Pass>, CookError> {
        if self.slot.poll() {
            self.current = self.slot.latest().cloned();
        }
        if let Some(p) = &self.current
            && p.format() == format
        {
            return Ok(p.clone());
        }
        if format == FORMAT || self.current.is_none() {
            let half = gpu.cached_pass(label, source, params)?;
            self.current = Some(half.clone());
            if format == FORMAT {
                // A compile of another format still running would replace it when done.
                self.slot = AsyncSlot::default();
                self.asked = None;
                return Ok(half);
            }
        }
        if self.asked != Some(format) {
            self.asked = Some(format);
            let gpu = gpu.clone();
            let label = label.to_string();
            let params = params.to_vec();
            self.slot.start(
                cx.spawn(move |_job| gpu.cached_pass_in(&label, source, &params, format).map_err(|e| e.0)),
            );
        }
        let Some(current) = self.current.clone() else {
            return Err(CookError::Pending);
        };
        if let Some(e) = self.slot.error() {
            cx.warn(format!(
                "format {}: {e}; the node writes {}",
                self::label(format),
                self::label(current.format())
            ));
        }
        Ok(current)
    }

    /// For a cook that renders without this pass: forgets a compile that runs or failed, which
    /// nobody would poll. [`FormatPass::get`] starts it again.
    pub(crate) fn rest(&mut self) {
        if self.job_status().is_some() {
            self.slot = AsyncSlot::default();
            self.asked = None;
        }
    }

    /// The compile's state while one runs or failed; `None` while the node needs none.
    pub(crate) fn job_status(&self) -> Option<JobStatus> {
        match self.slot.status() {
            JobStatus::Idle | JobStatus::Done => None,
            s => Some(s),
        }
    }
}
