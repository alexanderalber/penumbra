//! `tex.ramp`: colours at positions (keys) or a palette, blended in between, along a direction,
//! around the centre or out from it. The keys become a lookup row on the CPU, uploaded when they
//! change; `ramp.wgsl` spreads it over the picture.

use std::sync::{Arc, LazyLock};

use half::f16;
use penumbra_core::{Error, ParamSpec, Value};
use penumbra_gpu::{Gpu, Pass, PassInput, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDef, NodeDesc, NodeTypes,
    Operator,
};

use super::format::FormatPass;
use super::{gpu, keep_size, side};
use crate::on_gpu;

const KIND: &str = "tex.ramp";
const SOURCE: &str = include_str!("ramp.wgsl");
/// Texels of the lookup row: finer than 8-bit output can tell apart.
const LUT: usize = 1024;
/// Most keys; a ramp with more is a picture, better made as one.
const MAX_KEYS: usize = 256;
/// Most repeats: several to a pixel on any picture.
const MAX_REPEAT: f64 = 16384.0;

fn desc() -> NodeDesc {
    NodeDesc::new(
        KIND,
        "Draws a colour gradient with stops you can position. Choose a straight gradient, concentric rings or a sweep around the centre.",
    )
    .param(super::width_param())
    .param(super::height_param())
    .param(keep_size())
    .param(ParamSpec::text("keys", "0 0 0 0 1\n1 1 1 1 1").multiline().doc(
        "One key per line: position (0 to 1), then r g b and optionally a (linear, straight alpha; \
             1 when left out)",
    ))
    .param(ParamSpec::palette("palette", "").doc(
        "A palette or colormap instead of the keys, its colours spread evenly from 0 to 1 (a name, hex colours, or a number from a channel); empty uses the keys",
    ))
    .param(
        ParamSpec::bool("steps", false)
            .doc("With a palette: equal bands, one per colour, instead of blending between them"),
    )
    .param(
        ParamSpec::choice("shape", &["horizontal", "vertical", "radial", "circular"])
            .doc("How the key positions 0 to 1 lie on the picture")
            .choice_doc("horizontal", "left (0) to right (1)")
            .choice_doc("vertical", "bottom (0) to top (1)")
            .choice_doc("radial", "the centre (0) out to the middle of the top edge (1), in rings")
            .choice_doc("circular", "once around the centre, counter-clockwise from the right (0)"),
    )
    .param(
        ParamSpec::float("repeat", 1.0)
            .range(1.0, 20.0)
            .clamp(0.0, MAX_REPEAT)
            .doc("How many times the ramp fits on that way. Above 1 it is shorter, and `extend` fills the rest. With circular, a whole number closes without an extra edge (an even one with mirror). Repeats finer than a pixel turn into their average colour"),
    )
    .param(ParamSpec::float("phase", 0.0).range(0.0, 1.0).doc(
        "Moves the colours along, 1 by the length of one ramp: to the right, up, outwards or counter-clockwise. With extend repeat, 1 looks like 0 again, with mirror 2 does. With circular, the picture turns, and a `phase` as large as `repeat` is one full turn. Bind a channel that keeps rising for a steady flow",
    ))
    .param(
        ParamSpec::choice("extend", &["hold", "repeat", "mirror"])
            .doc("What follows past the ends of the ramp")
            .choice_doc("hold", "the first and the last colour continue")
            .choice_doc("repeat", "the ramp again. Where its end meets the next start there is an edge, unless both have the same colour")
            .choice_doc("mirror", "the ramp backwards, then forwards again, without an edge"),
    )
    .param(
        ParamSpec::vec2("center", [0.5, 0.5])
            .range(0.0, 1.0)
            .doc("The middle of the rings or of the sweep, in picture sizes: 0, 0 is the top left, 0.5, 0.5 the centre")
            .applies_when("shape", &["radial", "circular"]),
    )
    .output("out", DataKind::Tex)
}

/// The pass's params: the node's without `format`, which is the pipeline's.
static PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| desc().params);

fn pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass(KIND, SOURCE, &PARAMS)
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let format = super::format::param(&format!(
        "{}. In 8, a soft ramp across a large picture can show faint bands",
        super::format::DOC
    ));
    types.register(
        FnNodeType::new(desc().param(format), || {
            Box::new(Ramp {
                pass: FormatPass::default(),
                lut: None,
                palettes: Default::default(),
                out: TexRing::new(),
            }) as Box<dyn Operator>
        })
        .warm_up(on_gpu(warm_up)),
    )
}

fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    pass(gpu).map(|_| ())
}

/// A position and its colour (linear, straight alpha).
type Key = (f64, [f64; 4]);

/// Parses `keys`, sorted by position (stable, so equal positions make a hard step in the order
/// written).
fn keys(text: &str) -> Result<Vec<Key>, String> {
    let mut keys = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let numbers: Result<Vec<f64>, _> = line
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::parse)
            .collect();
        let numbers = numbers.map_err(|_| format!("line {}: numbers only, `pos r g b a`", i + 1))?;
        let key = match numbers.as_slice() {
            [p, r, g, b] => (*p, [*r, *g, *b, 1.0]),
            [p, r, g, b, a] => (*p, [*r, *g, *b, *a]),
            _ => return Err(format!("line {}: write `pos r g b` or `pos r g b a`", i + 1)),
        };
        if !key.0.is_finite() || key.1.iter().any(|v| !v.is_finite()) {
            return Err(format!("line {}: not a finite number", i + 1));
        }
        keys.push(key);
        if keys.len() > MAX_KEYS {
            return Err(format!("more than {MAX_KEYS} keys"));
        }
    }
    if keys.is_empty() {
        return Err("no keys: write one per line, `pos r g b a`".into());
    }
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(keys)
}

/// The colour at `t`: the keys' colours blended linearly (straight alpha), held beyond the
/// first and the last.
fn at(keys: &[Key], t: f64) -> [f64; 4] {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return [0.0; 4] };
    if t <= first.0 {
        return first.1;
    }
    for pair in keys.windows(2) {
        if let [(p0, c0), (p1, c1)] = pair
            && t <= *p1
        {
            let f = if p1 > p0 { (t - p0) / (p1 - p0) } else { 1.0 };
            let mut c = *c0;
            for (v, end) in c.iter_mut().zip(c1) {
                *v += (end - *v) * f;
            }
            return c;
        }
    }
    last.1
}

/// The lookup row of `colour` (0..1 to linear RGBA, straight alpha) as half-float RGBA bytes,
/// premultiplied.
fn row(colour: impl Fn(f64) -> [f64; 4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(LUT * 8);
    for i in 0..LUT {
        let c = colour(i as f64 / (LUT - 1) as f64);
        let a = c[3].clamp(0.0, 1.0);
        for v in [c[0] * a, c[1] * a, c[2] * a, a] {
            // Half floats reach 65504; brighter keys are clipped there.
            bytes.extend(f16::from_f64(v.clamp(-65504.0, 65504.0)).to_le_bytes());
        }
    }
    bytes
}

/// `phase` as the shader takes it, brought into a small range where the picture repeats, so a
/// phase that has run for days still moves smoothly in the shader's 32-bit numbers. Around the
/// centre it is the part of a turn that the picture is rotated by.
fn phase(phase: f64, repeat: f64, shape: &str, extend: &str) -> f64 {
    let p = match (shape, extend) {
        ("circular", _) if repeat > 0.0 => (phase / repeat).rem_euclid(1.0),
        ("circular", _) => 0.0,
        // Further than every repeat is off the picture either way.
        (_, "hold") => phase.clamp(-2.0 * MAX_REPEAT, 2.0 * MAX_REPEAT),
        _ => phase.rem_euclid(2.0),
    };
    if p.is_finite() { p } else { 0.0 }
}

struct Ramp {
    pass: FormatPass,
    /// What the row last uploaded was made from (the keys text, or the palette), and the row.
    lut: Option<(String, Tex)>,
    palettes: crate::palette::Palettes,
    out: TexRing,
}

impl Operator for Ramp {
    fn gpu_bytes(&self) -> u64 {
        self.out.bytes() + self.lut.as_ref().map_or(0, |(_, t)| t.bytes())
    }

    fn trim(&mut self) {
        self.out.trim();
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let text = cx.text("keys")?;
        let palette = match cx.param("palette") {
            Some(v) => {
                self.palettes.resolve(cx, v).map_err(|e| CookError::failed(format!("`palette`: {e}")))?
            }
            None => None,
        };
        let steps = cx.bool("steps")?;
        // The palette as text, so the row is only made again when its colours change.
        let made_from = match &palette {
            Some(p) => format!("palette {steps} {}", p.hex().join(" ")),
            None => format!("keys {text}"),
        };
        let lut = match &self.lut {
            Some((t, lut)) if *t == made_from => lut.clone(),
            _ => {
                let mut bytes = match &palette {
                    Some(p) if steps => row(|t| p.band(t)),
                    Some(p) => row(|t| p.at(t)),
                    None => {
                        let keys = keys(text).map_err(|e| CookError::failed(format!("`keys`: {e}")))?;
                        row(|t| at(&keys, t))
                    }
                };
                let lut = gpu.upload_rgba16f(LUT as u32, 1, &mut bytes, KIND)?;
                self.lut = Some((made_from, lut.clone()));
                lut
            }
        };
        let (w, h) = (side(cx, "width")?, side(cx, "height")?);
        let format = super::format::asked(cx, gpu)?;
        let pass = self.pass.get(cx, gpu, KIND, SOURCE, &PARAMS, format)?;
        let target = self.out.next_in(gpu, w, h, pass.format(), KIND)?;
        let moved = phase(cx.float("phase")?, cx.float("repeat")?, cx.text("shape")?, cx.text("extend")?);
        let param = |name: &str| match name {
            "phase" => Some(Value::Float(moved)),
            _ => cx.param(name).cloned(),
        };
        let input = PassInput { inputs: &[Some(&lut)], seconds: 0.0, frame: 0, param: &param };
        pass.render(gpu, &target, &input)?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn sets_size(&self, _: &NodeDef, _: &NodeDesc) -> bool {
        true
    }

    fn job_status(&self) -> Option<JobStatus> {
        self.pass.job_status()
    }
}

#[cfg(test)]
mod tests {
    use super::{at, keys, phase};

    #[test]
    fn a_phase_stays_small_however_long_it_ran() {
        for extend in ["repeat", "mirror"] {
            let p = phase(1e9 + 0.25, 3.0, "horizontal", extend);
            assert!((p - 0.25).abs() < 1e-6, "{p}");
        }
        assert_eq!(phase(-0.25, 3.0, "radial", "mirror"), 1.75);
        assert_eq!(phase(-7.5, 3.0, "vertical", "hold"), -7.5);
        // A quarter turn is one of four repeats.
        assert_eq!(phase(9.0, 4.0, "circular", "hold"), 0.25);
        for shape in ["horizontal", "circular"] {
            for extend in ["hold", "repeat", "mirror"] {
                for (v, repeat) in [(f64::NAN, 1.0), (f64::INFINITY, 1.0), (1e308, 1e-300), (1.0, 0.0)] {
                    assert!(phase(v, repeat, shape, extend).is_finite(), "{v} {repeat} {shape} {extend}");
                }
            }
        }
    }

    #[test]
    fn keys_parse_sort_and_blend() {
        let k = keys("# sky\n1 1 1 1\n0, 0, 0, 0, 0\n\n0.5 1 0 0 1").unwrap();
        assert_eq!(k.iter().map(|k| k.0).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
        assert_eq!(at(&k, 0.25), [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(at(&k, -1.0), [0.0; 4]);
        assert_eq!(at(&k, 2.0), [1.0; 4]);
        assert!(keys("").is_err());
        assert!(keys("0 1 1").is_err());
        assert!(keys("0 a b c").is_err());
        assert!(keys("NaN 1 1 1").is_err());
    }
}
