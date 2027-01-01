//! `tex.math`: a picture from one typed WGSL expression, worked out per pixel, such as
//! `abs(in0.rgb - in1.rgb)`. It covers what TouchDesigner's Function and Math TOPs do, where
//! `tex.shader` would need a file.
//!
//! The names are those of `tex.shader` and `pts.math`, with one difference to a shader: `in0` is
//! the input's colour at the pixel, and `in0(place)` its colour at another place. The expression
//! stands in a generated pass as it was typed, every character at its place, so that an error can
//! name the place in it: the names it uses are declared before it, in the scope of `main`.
//!
//! It compiles off the cook thread. One that does not compile leaves the last good one running,
//! with the message as the node's warning.

use std::ops::Range;
use std::sync::Arc;

use penumbra_core::{Error, ParamSpec};
use penumbra_gpu::pass::INPUTS;
use penumbra_gpu::{FLOAT_FORMAT, Gpu, Pass, PassInput, TexRing, TextureFormat};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, Density, FnNodeType, JobStatus, NodeDef,
    NodeDesc, NodeTypes, Operator,
};

use crate::expression::{check, wrong};

const KIND: &str = "tex.math";

/// The node's numbers an expression can name.
const VALUES: [&str; 4] = ["a", "b", "c", "d"];

/// Names an expression can use, and what each stands for in `main`. Only those it uses are
/// declared, so a pass that reads no time is one that does not change over time.
const NAMES: [(&str, &str); 10] = [
    ("uv", "v.uv"),
    ("pixel", "floor(v.pos.xy)"),
    ("resolution", "pn.resolution"),
    ("aspect", "pn.resolution.x / pn.resolution.y"),
    ("time", "pn_time.seconds"),
    ("frame", "i32(pn_time.frame)"),
    ("a", "params.a"),
    ("b", "params.b"),
    ("c", "params.c"),
    ("d", "params.d"),
];

/// What an expression can use of the `pn_` names every shader has. The ones that take a picture are
/// left out: some of them run long loops for a number out of range.
const SHARED: [&str; 10] = [
    "pn_noise",
    "pn_noise_at",
    "pn_value_noise",
    "pn_value_noise_at",
    "pn_cycle",
    "pn_drift",
    "pn_hash",
    "pn_luma",
    "pn_unpremultiply",
    "pn_time",
];

/// The `let` that holds the expression's value.
const VALUE: &str = "pn_value";

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let mut desc = NodeDesc::new(
        KIND,
        "Calculates every pixel with a WGSL expression: the difference of two pictures, a vignette, a pattern without any input. For the difference, wire two pictures and set `expression` to `abs(in0.rgb - in1.rgb)`.",
    )
    .param(
        ParamSpec::text("expression", "in0").lines(2).doc(
            "A WGSL expression, worked out once per pixel. in0 to in7 are the inputs' colours at the pixel, linear, with premultiplied alpha. in0(uv + vec2f(0.1, 0.0)) reads in0 at another place. Where that magnifies a part, res.optimize does not notice and may make in0 too small: turn on keep_size on the node that makes the picture. Other names: uv (0 to 1 from the top left), pixel (whole numbers from 0), resolution, aspect (width / height), time, frame, rand(k) and rand3(k) (by pixel), a, b, c and d, pn_noise and the other helpers of tex.shader that take no picture, and WGSL's functions: sin, clamp, mix, smoothstep, length, ... One number gives grey. One to three numbers keep in0's alpha and are opaque without in0; with two, blue is 0. Four numbers set alpha too. So in0 - in1 has alpha 0 for two opaque pictures: write in0.rgb - in1.rgb",
        ),
    );
    for (name, doc) in VALUES.iter().zip([
        "A number the expression reads as a. Bind it to a channel to steer the expression",
        "A number the expression reads as b",
        "A number the expression reads as c",
        "A number the expression reads as d",
    ]) {
        desc = desc.param(ParamSpec::float(name, 0.0).range(-1.0, 1.0).more().doc(doc));
    }
    types.register(FnNodeType::new(
        desc.param(super::width_param().doc(
            "Width of the output in pixels while no input is wired. With inputs, the output has the size of the first wired one. res.optimize may change it unless keep_size is on",
        ))
        .param(super::height_param().doc(
            "Height of the output in pixels while no input is wired. res.optimize may change it unless keep_size is on",
        ))
        .param(super::keep_size())
        .param(
            super::extend("hold")
                .more()
                .doc("What in0(place) reads beyond the input's edges, for every input"),
        )
        .param(super::format::param(&format!(
            "{}. A result below 0 or above 1 survives only in 16f and 32f",
            super::format::DOC
        )))
        .input_run_of(
            "in",
            DataKind::Tex,
            INPUTS,
            1,
            "The pictures the expression reads as in0 to in7. One of another size is stretched over the output. An unwired one reads as transparent black",
        )
        .output("out", DataKind::Tex),
        || Box::new(Math::default()) as Box<dyn Operator>,
    ))
}

/// A word of an expression.
struct Word<'a> {
    text: &'a str,
    at: Range<usize>,
    /// Whether a bracket follows: a function.
    called: bool,
}

/// The names in `code`: no numbers, and no members after a dot.
fn words(code: &str) -> Vec<Word<'_>> {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found = Vec::new();
    let mut rest = 0;
    // The last character that was no space.
    let mut last = ' ';
    while let Some(c) = code.get(rest..).and_then(|r| r.chars().next()) {
        if !part(c) {
            if !c.is_whitespace() {
                last = c;
            }
            rest += c.len_utf8();
            continue;
        }
        let tail = code.get(rest..).unwrap_or("");
        let end = rest + tail.find(|c: char| !part(c)).unwrap_or(tail.len());
        if !c.is_ascii_digit() && last != '.' {
            let called = code.get(end..).is_some_and(|r| r.trim_start().starts_with('('));
            found.push(Word { text: code.get(rest..end).unwrap_or(""), at: rest..end, called });
        }
        last = 'a';
        rest = end;
    }
    found
}

/// An expression ready to compile.
struct Prepared {
    /// The pass up to the expression, the expression, and what comes after it for `main` to end.
    before: String,
    code: String,
    helpers: String,
    /// The inputs the expression itself names.
    reads: u64,
}

/// `expression` made ready, or why it cannot be one.
fn prepare(expression: &str, format: TextureFormat) -> Result<Prepared, Error> {
    let mut code = check(expression)?;
    let mut before = String::from("@fragment\nfn main(v: PnVertex) -> @location(0) vec4f {\n");
    let mut helpers = String::new();
    let mut reads = 0u64;
    let mut declared: Vec<String> = Vec::new();
    let mut elsewhere: Vec<(usize, usize)> = Vec::new();
    for w in words(&code) {
        let name = w.text;
        if name.starts_with("texture") {
            return Err(wrong(
                expression,
                w.at.start,
                &format!(
                    "`{name}` is for shaders; here in0 is the colour at the pixel and in0(place) the colour elsewhere"
                ),
            ));
        }
        if name.starts_with("pn_") && !SHARED.contains(&name) {
            return Err(wrong(
                expression,
                w.at.start,
                &format!("an expression cannot use `{name}`. It can use {}", SHARED.join(", ")),
            ));
        }
        let input = name
            .strip_prefix("in")
            .and_then(|k| k.parse::<usize>().ok())
            .filter(|k| *k < INPUTS && name.len() == 3);
        let (key, line) = if let Some(k) = input {
            reads |= 1 << k;
            if w.called {
                elsewhere.push((w.at.start, k));
                continue;
            }
            (name, format!("    let {name} = pn_pixel({name}, v);\n"))
        } else if let Some((_, is)) = NAMES.iter().find(|(n, _)| *n == name) {
            (name, format!("    let {name} = {is};\n"))
        } else if name == "rand" || name == "rand3" {
            ("rand", "    pn_here = vec2u(v.pos.xy);\n".to_string())
        } else {
            continue;
        };
        if !declared.iter().any(|d| d == key) {
            declared.push(key.to_string());
            before.push_str(&line);
        }
    }
    // `in0(` becomes `at0(`, a function: `in0` is the texture's name in the pass. It is as long, so
    // nothing moves.
    let mut made = [false; INPUTS];
    for (at, k) in elsewhere {
        code.replace_range(at..at + 2, "at");
        if let Some(m) = made.get_mut(k)
            && !*m
        {
            *m = true;
            helpers.push_str(&format!(
                "fn at{k}(place: vec2f) -> vec4f {{\n    return pn_extend(in{k}, place, params.extend);\n}}\n"
            ));
        }
    }
    before.push_str(&format!("    let {VALUE} = (\n"));
    // The largest number the format holds; 8 bits stop at 1 by themselves.
    let most = if format == FLOAT_FORMAT { "3.4e38" } else { "65504.0" };
    helpers.push_str(&format!("const PN_MOST: f32 = {most};\n{HELPERS}"));
    Ok(Prepared { before, code, helpers, reads })
}

const HELPERS: &str = "
var<private> pn_here: vec2u;

fn rand3(k: u32) -> vec3f {
    // 24 bits each, every value exactly a float below 1.
    return vec3f(pn_hash(vec3u(pn_here, k)) >> vec3u(8u)) * (1.0 / 16777216.0);
}

fn rand(k: u32) -> f32 {
    return rand3(k).x;
}

// The alpha of a result that has none of its own.
fn pn_alpha(v: PnVertex) -> f32 {
    if (params.pn_has0 == 0u) {
        return 1.0;
    }
    return pn_pixel(in0, v).a;
}

// 0 where x is no number, and never infinite: either would spread through a blur and stay in a
// feedback loop for ever. Told by the bits: a compiler may assume there is no NaN.
fn pn_sound(x: f32) -> f32 {
    let bounded = clamp(x, -PN_MOST, PN_MOST);
    return select(bounded, 0.0, (bitcast<u32>(x) & 0x7fffffffu) > 0x7f800000u);
}
";

impl Prepared {
    /// The pass whose `main` returns `result`, and where the expression stands in it.
    fn source(&self, result: &str) -> (String, Range<usize>) {
        let start = self.before.len();
        let source = format!(
            "{}{}\n    );\n    let pn_c = {result};\n    return vec4f(pn_sound(pn_c.r), pn_sound(pn_c.g), pn_sound(pn_c.b), pn_sound(pn_c.a));\n}}\n{}",
            self.before, self.code, self.helpers
        );
        (source, start..start + self.code.len())
    }

    /// Compiles the pass; an error names its place in `expression`, the text as typed.
    fn compile(&self, gpu: &Gpu, expression: &str, format: TextureFormat) -> Result<Pass, Error> {
        let params = pass_params();
        let (probe, place) = self.source("vec4f(0.0)");
        let n = penumbra_gpu::expression::width(&probe, &params, VALUE).map_err(|p| {
            // The functions of inputs under the names the user knows.
            let message =
                (0..INPUTS).fold(p.message, |m, k| m.replace(&format!("`at{k}`"), &format!("`in{k}`")));
            match p.at {
                // After the expression: something is missing at its end.
                Some(at) => {
                    let end = expression.trim_end().len();
                    wrong(expression, at.start.saturating_sub(place.start).min(end), &message)
                }
                None => Error::new(message),
            }
        })?;
        let result = match n {
            1 => format!("vec4f(vec3f(f32({VALUE})), pn_alpha(v))"),
            2 => format!("vec4f(vec2f({VALUE}), 0.0, pn_alpha(v))"),
            3 => format!("vec4f(vec3f({VALUE}), pn_alpha(v))"),
            _ => format!("vec4f({VALUE})"),
        };
        Pass::compile_in(gpu, KIND, &self.source(&result).0, &params, format)
    }
}

/// What the pass reads as `params`.
fn pass_params() -> Vec<ParamSpec> {
    let mut all: Vec<ParamSpec> = VALUES.iter().map(|v| ParamSpec::float(v, 0.0)).collect();
    all.push(super::extend("hold"));
    all.push(ParamSpec::bool("pn_has0", false));
    all
}

#[derive(Clone)]
struct Compiled {
    pass: Arc<Pass>,
    /// The inputs the expression names.
    reads: u64,
}

#[derive(Default)]
struct Math {
    slot: AsyncSlot<Compiled>,
    current: Option<Compiled>,
    /// The expression and the format looked at last.
    asked: Option<(String, TextureFormat)>,
    /// Why that expression was not given to the compiler.
    refused: Option<String>,
    ring: TexRing,
}

impl Operator for Math {
    fn gpu_bytes(&self) -> u64 {
        self.ring.bytes()
    }

    fn trim(&mut self) {
        self.ring.trim();
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        if self.slot.poll() {
            self.current = self.slot.latest().cloned();
        }
        let gpu = super::gpu(cx)?;
        let expression = cx.text("expression")?;
        let format = super::format::asked(cx, gpu)?;
        // `a` to `d`, the inputs, their sizes and the time need no new compile.
        if self.asked.as_ref().is_none_or(|(e, f)| e != expression || *f != format) {
            self.asked = Some((expression.to_string(), format));
            match prepare(expression, format) {
                Ok(prepared) => {
                    self.refused = None;
                    let (gpu, text) = (gpu.clone(), expression.to_string());
                    self.slot.start(cx.spawn(move |_job| {
                        let pass = prepared.compile(&gpu, &text, format).map_err(|e| e.0)?;
                        Ok(Compiled { pass: Arc::new(pass), reads: prepared.reads })
                    }));
                }
                Err(e) => self.refused = Some(e.0),
            }
        }
        // Exact frames wait for the compile, so a recording has the same frames on every machine.
        if cx.exact_frames() && crate::pts::program::finish(&mut self.slot) {
            self.current = self.slot.latest().cloned();
        }
        let problem = self.refused.as_deref().or(self.slot.error());
        let Some(current) = &self.current else {
            return Err(problem.map_or(CookError::Pending, CookError::failed));
        };
        if let Some(e) = problem {
            cx.warn(format!("{e}\n(showing the last expression that compiled)"));
        }

        let inputs = super::inputs(cx);
        let wired = |k: usize| cx.def().inputs.get(k).is_some_and(Option::is_some);
        let first = (0..INPUTS).find(|k| wired(*k));
        // A wired input whose node has no picture yet but will have one is waited for. One whose
        // node failed reads as transparent black, as in `tex.shader`.
        let coming = |k: usize| {
            inputs.get(k).is_some_and(Option::is_none)
                && wired(k)
                && !cx.input_stuck(k)
                && (current.pass.uses_input(k) || Some(k) == first)
        };
        if (0..INPUTS).any(coming) {
            return Err(CookError::Pending);
        }
        let (w, h) = match first {
            // Its node failed: no size to take, and none of its own to make up.
            Some(k) => inputs.get(k).copied().flatten().ok_or(CookError::Pending)?.size(),
            None if current.reads != 0 => {
                return Err(CookError::failed(
                    "the expression reads an input and none is wired. Connect a picture, or write one without inputs, such as vec3f(uv, 0.5)",
                ));
            }
            None => (super::side(cx, "width")?, super::side(cx, "height")?),
        };
        let (seconds, frame) = if current.pass.uses_time() {
            let t = cx.time();
            (t.seconds(), t.frame)
        } else {
            (0.0, 0)
        };
        let has0 = inputs.first().is_some_and(Option::is_some);
        let param = |name: &str| match name {
            "pn_has0" => Some(penumbra_core::Value::Bool(has0)),
            _ => cx.param(name).cloned(),
        };
        // The compiled pass's format: until another one has compiled, the old one.
        let target = self.ring.next_in(gpu, w, h, current.pass.format(), KIND)?;
        current.pass.render(gpu, &target, &PassInput { inputs: &inputs, seconds, frame, param: &param })?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(self.slot.status())
    }

    fn time_dependent(&self) -> Option<bool> {
        Some(self.current.as_ref().is_some_and(|c| c.pass.uses_time()))
    }

    fn reads_inputs(&self) -> u64 {
        self.current.as_ref().map_or(0, |c| c.reads)
    }

    fn density(&self, _def: &NodeDef, _desc: &NodeDesc, _input: usize) -> Density {
        Density::SAME
    }

    fn sets_size(&self, def: &NodeDef, _desc: &NodeDesc) -> bool {
        def.inputs.iter().all(Option::is_none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_names_used_are_declared() {
        let p = prepare("in0.rgb * a + in1(uv).rgb + color.time * 1.5e3", penumbra_gpu::FORMAT).unwrap();
        assert_eq!(p.reads, 0b11);
        assert_eq!(p.code, "in0.rgb * a + at1(uv).rgb + color.time * 1.5e3");
        for (name, there) in [("in0", true), ("in1", false), ("a", true), ("uv", true), ("time", false)] {
            assert_eq!(p.before.contains(&format!("let {name} =")), there, "{name}");
        }
        assert!(p.helpers.contains("fn at1(") && !p.helpers.contains("fn at0("));
        let e = |text: &str| prepare(text, penumbra_gpu::FORMAT).err().unwrap().0;
        assert!(e("textureLoad(in0, vec2i(pixel), 0)").contains("character 1: `textureLoad` is for shaders"));
        assert!(e("1.0 + pn_resample(1)").contains("character 7: an expression cannot use `pn_resample`"));
        assert!(e("uv.x; discard").contains("`;` has no place"));
    }

    /// The deepest expressions the check lets through, compiled on a thread with half the stack of
    /// a job's. Too deep a one ends the test process, as it would end the app.
    #[test]
    fn no_expression_overflows_the_stack() {
        let Some(gpu) = crate::tex::tests::gpu() else { return };
        // What goes before, what is repeated, what is in the middle, and what closes it.
        let shapes = [
            ("", "!", "(a > 0.0)", ""),
            ("", "- ", "a", ""),
            ("", "*", "a", ""),
            ("", "& ", "a", ""),
            ("", "-*", "a", ""),
            ("", "-& ~!*", "a", ""),
            ("", "- /* - */\n", "a", ""),
            ("", "a+", "a", ""),
            ("", "a*", "a", ""),
            ("", "a<b||", "a<b", ""),
            ("", "1u^", "1u", ""),
            ("uv", ".xy", "", ""),
            ("uv", "[0]", "", ""),
            ("", "abs(", "a", ")"),
            ("", "abs(- - - - -", "a", ")"),
            ("", "max(a,- - - - -", "a", ")"),
            ("", "(a+a+a+a+a+", "a", ")"),
            ("", "in0[", "0", "]"),
            ("", "vec2<", "f32", ">"),
            ("", "vec2<f32,- - - - -", "a", ">"),
            ("", "vec2<f32>(- - -", "a", ")"),
        ];
        for (head, unit, middle, close) in shapes {
            let text = |n: usize| format!("{head}{}{middle}{}", unit.repeat(n), close.repeat(n));
            let (mut passes, mut fails) = (0, 4096);
            while fails - passes > 1 {
                let n = (passes + fails) / 2;
                if check(&text(n)).is_ok() { passes = n } else { fails = n }
            }
            assert!(passes > 20, "{unit}: {passes}");
            let (gpu, text) = (gpu.clone(), text(passes));
            std::thread::Builder::new()
                .stack_size(penumbra_graph::JOB_STACK / 2)
                .spawn(move || {
                    if let Ok(p) = prepare(&text, penumbra_gpu::FORMAT) {
                        // Whether it compiles is the compiler's to say.
                        let _ = p.compile(&gpu, &text, penumbra_gpu::FORMAT);
                    }
                })
                .unwrap()
                .join()
                .unwrap();
        }
    }
}
