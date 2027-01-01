//! `tex.text`: text laid out and rasterised on the CPU with `effectcraft-text` (shaping, bidi,
//! bundled OFL fonts plus the system's) and tiny-skia, off the cook thread, then placed and
//! tinted by a GPU pass. What shapes the letters (the text, font, size, spacing, outline, the box
//! they have to fit) rasterises again; position and colours are uniforms, so binding them to channels costs one pass per frame. While a
//! new size rasterises, the last raster is drawn scaled to it, so dragging `size` follows the
//! pointer every frame and sharpens a frame later.

use std::sync::{Arc, LazyLock, Once, OnceLock};

use effectcraft_text::kurbo::{Affine, BezPath, PathEl, Shape};
use effectcraft_text::{Align, Layout, ParagraphStyle, TextStyle};
use half::f16;
use penumbra_core::{Curve, Error, ParamSpec, Unit, Value};
use penumbra_gpu::image::Decoded;
use penumbra_gpu::{Gpu, PassInput, Tex, TexRing};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDef, NodeDesc,
    NodeTypes, Operator,
};

use crate::on_gpu;
use crate::pts::program::finish;

/// Longest text rasterised. Layout time grows with the square of a line's length
/// (measured: 16k characters 0.2 s, 200k 62 s).
pub const MAX_CHARS: usize = 4096;
/// Largest font size in pixels.
pub const MAX_SIZE: f64 = 2000.0;
/// Smallest font size in pixels.
const MIN_SIZE: f64 = 1.0;
/// Letter spacing allowed, in ems.
const SPACING: (f64, f64) = (-1.0, 10.0);
/// Line spacing allowed, in parts of the usual distance.
const LINE_SPACING: (f64, f64) = (0.0, 10.0);
/// Widest outline, in ems.
const MAX_OUTLINE: f64 = 1.0;
/// The distance from line to line at line spacing 1, in ems.
const LEADING: f32 = 1.2;
/// The size text is measured at; its measures grow in step with the size.
const MEASURE: f64 = 100.0;
/// How close the automatic size comes to the largest one that fits.
const SIZE_STEP: f64 = 1.001;

/// The node kind.
pub const TEXT: &str = "tex.text";
/// The `font` param's default, bundled.
pub const DEFAULT_FONT: &str = "Inter";

const SOURCE: &str = include_str!("text.wgsl");

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(TEXT, "Writes text into a picture, in an installed font or a bundled one")
            .param(
                ParamSpec::text("text", "Text")
                    .multiline()
                    .doc("What is written. Line breaks are kept; align sets how the lines line up. Bind it to a table cell, or to a channel with a format like `{.1} m`"),
            )
            .param(
                ParamSpec::float("size", 100.0)
                    .clamp(MIN_SIZE, MAX_SIZE)
                    .range(4.0, 500.0)
                    .curve(Curve::Log)
                    .unit(Unit::Pixels)
                    .doc("Font size in pixels of the output picture (the font's em, a little more than a capital's height)")
                    .applies_when("fit", &["off", "wrap"]),
            )
            .param(
                ParamSpec::choice("fit", &["off", "wrap", "size", "wrap_size"])
                    .doc("Whether the text adapts to `box`")
                    .choice_doc("off", "lines break only where the text does, and `size` sets the size")
                    .choice_doc("wrap", "lines also break between words at the width of `box`. A single word wider than that sticks out")
                    .choice_doc("size", "the largest size at which the text fits into `box`. Lines break only where the text does")
                    .choice_doc("wrap_size", "the largest size at which the text fits into `box` with lines broken between words"),
            )
            .param(
                ParamSpec::vec2("box", [0.9, 0.9])
                    .clamp(0.0, 1.0)
                    .doc("Width and height the text may take, in image sizes; with wrap only the width counts. The box lies around `position`, or beside it with align left or right. An outline reaches over its edge. A number keeps its size as long as it has as many digits")
                    .applies_when("fit", &["wrap", "size", "wrap_size"]),
            )
            .param(
                ParamSpec::color("color", [1.0, 1.0, 1.0, 1.0])
                    .doc("Colour of the text, linear RGBA with straight alpha; the rest is transparent"),
            )
            .param(
                ParamSpec::vec2("position", [0.5, 0.5])
                    .range(0.0, 1.0)
                    .doc("Where the text's anchor sits, in image sizes; 0, 0 is the top left"),
            )
            .param(
                ParamSpec::choice("align", &["center", "left", "right"])
                    .doc("How the lines line up with each other, and which point of the block sits at position")
                    .choice_doc("center", "centred; the block's centre at position")
                    .choice_doc("left", "flush left; the block's left edge at position")
                    .choice_doc("right", "flush right; the block's right edge at position"),
            )
            .param(
                ParamSpec::text("font", DEFAULT_FONT)
                    .doc("Family name; Inter, JetBrains Mono, Noto Serif are bundled"),
            )
            .param(
                ParamSpec::text("style", "Regular")
                    .doc("Style within the family: Regular, Bold, Italic, Light, ... The menu lists the family's styles"),
            )
            .param(
                ParamSpec::float("spacing", 0.0)
                    .range(-0.2, 1.0)
                    .clamp(SPACING.0, SPACING.1)
                    .doc("Letter spacing in ems: 0.1 adds a tenth of the font size after each letter. Letters that join, as in Arabic, stay joined; only the gaps between words grow"),
            )
            .param(
                ParamSpec::float("line_spacing", 1.0)
                    .range(0.5, 3.0)
                    .clamp(LINE_SPACING.0, LINE_SPACING.1)
                    .doc("Distance from line to line; 1 is 1.2 times the font size"),
            )
            .param(
                ParamSpec::float("outline", 0.0)
                    .range(0.0, 0.2)
                    .clamp(0.0, MAX_OUTLINE)
                    .doc("Width of a line around the letters, in ems: 0.05 is a twentieth of the font size. It lies outside the letters and has round corners. 0 draws none"),
            )
            .param(
                ParamSpec::color("outline_color", [0.0, 0.0, 0.0, 1.0])
                    .doc("Colour of the outline, linear RGBA with straight alpha. For hollow letters set the alpha of `color` to 0")
                    .applies_above_zero("outline"),
            )
            .param(super::width_param().more())
            .param(super::height_param().more())
            .param(super::keep_size())
            .param(super::format::param(super::format::DOC))
            .output("out", DataKind::Tex),
        || Box::new(Text::default()) as Box<dyn Operator>,
    )
    .warm_up(on_gpu(warm_up)))
}

/// Font families with their styles (weight order), sorted by family, for the param panel's
/// menus and `text.fonts`. The first call starts the system font scan on its own thread, so a
/// slow disk never stalls the UI; `None` until that scan is done.
pub fn families() -> Option<&'static [(String, Vec<String>)]> {
    static LIST: OnceLock<Vec<(String, Vec<String>)>> = OnceLock::new();
    static START: Once = Once::new();
    if let Some(list) = LIST.get() {
        return Some(list);
    }
    START.call_once(|| {
        let spawned = std::thread::Builder::new().name("font scan".into()).spawn(|| {
            LIST.get_or_init(effectcraft_text::families);
        });
        if let Err(e) = spawned {
            log::warn!("cannot start the font scan: {e}");
        }
    });
    LIST.get().map(Vec::as_slice)
}

/// The params the placing pass declares.
fn pass_params() -> Vec<ParamSpec> {
    vec![
        ParamSpec::color("color", [1.0, 1.0, 1.0, 1.0]),
        ParamSpec::color("outline_color", [0.0, 0.0, 0.0, 1.0]),
        ParamSpec::vec2("position", [0.5, 0.5]),
        ParamSpec::vec2("anchor", [0.0, 0.0]),
        ParamSpec::float("scale", 1.0),
    ]
}

/// Compiles the placing pass ahead of its first use.
fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    pass(gpu).map(|_| ())
}

fn pass(gpu: &Gpu) -> Result<Arc<penumbra_gpu::Pass>, Error> {
    gpu.cached_pass(TEXT, SOURCE, &PASS_PARAMS)
}

static PASS_PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(pass_params);

/// How the text adapts to its box, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fit {
    Off,
    /// Lines break at this width.
    Wrap(f64),
    /// The largest size that fits this width and height, `wrap` with lines broken at the width.
    Size {
        size: [f64; 2],
        wrap: bool,
    },
}

/// What a raster depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    text: String,
    font: String,
    style: String,
    /// In pixels; 0 while the box decides.
    size: f64,
    align: String,
    fit: Fit,
    spacing: f64,
    line_spacing: f64,
    outline: f64,
}

/// Rasterised text: in alpha the coverage of the letters, in the colour channels that of the
/// letters with their outline. Where the anchor lies in it (pixels), and the font size it was laid
/// out at.
struct Raster {
    tex: Tex,
    anchor: [f64; 2],
    size: f64,
    missing_font: bool,
    /// The text is larger than its box even at the smallest size.
    too_long: bool,
}

#[derive(Default)]
struct Text {
    pass: super::format::FormatPass,
    slot: AsyncSlot<Arc<Raster>>,
    key: Option<Key>,
    current: Option<Arc<Raster>>,
    ring: TexRing,
}

impl Operator for Text {
    fn gpu_bytes(&self) -> u64 {
        self.ring.bytes()
            + penumbra_gpu::unique_bytes(self.slot.latest().into_iter().chain(&self.current).map(|r| &r.tex))
    }

    fn trim(&mut self) {
        self.ring.trim();
    }

    fn sets_size(&self, _def: &NodeDef, _desc: &NodeDesc) -> bool {
        true
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = super::gpu(cx)?;
        if self.slot.poll() {
            self.current = self.slot.latest().cloned();
        }
        let (w, h) = (super::side(cx, "width")?, super::side(cx, "height")?);
        let share = match cx.param("box") {
            Some(Value::Vec2(b)) => *b,
            _ => [1.0; 2],
        };
        let pixels = [share[0] * f64::from(w), share[1] * f64::from(h)];
        let fit = match cx.text("fit")? {
            "wrap" => Fit::Wrap(pixels[0]),
            "size" => Fit::Size { size: pixels, wrap: false },
            "wrap_size" => Fit::Size { size: pixels, wrap: true },
            _ => Fit::Off,
        };
        let automatic = matches!(fit, Fit::Size { .. });
        let key = Key {
            text: cx.text("text")?.to_string(),
            font: cx.text("font")?.to_string(),
            style: cx.text("style")?.to_string(),
            size: if automatic { 0.0 } else { cx.float("size")? },
            align: cx.text("align")?.to_string(),
            fit,
            spacing: cx.float("spacing")?,
            line_spacing: cx.float("line_spacing")?,
            outline: cx.float("outline")?,
        };
        // One raster in flight; a newer key waits for it rather than replacing it. Replacing
        // dropped every result while a slider dragged `size`, so nothing showed until the drag
        // stopped. The job's end cooks the node again, which starts the next one.
        // Exact frames wait for the raster, so a recording or a stepped run has the text at once:
        // for one under way first, then for the one this frame asks for.
        let exact = cx.exact_frames();
        if self.key.as_ref() != Some(&key) {
            if exact && finish(&mut self.slot) {
                self.current = self.slot.latest().cloned();
            }
            if !self.slot.busy() {
                self.key = Some(key.clone());
                let gpu = gpu.clone();
                self.slot.start(cx.spawn(move |_job| rasterise(&gpu, &key).map(Arc::new)));
            }
        }
        if exact && finish(&mut self.slot) {
            self.current = self.slot.latest().cloned();
        }
        let Some(raster) = self.current.clone() else {
            return Err(match self.slot.error() {
                Some(e) => CookError::failed(e),
                None => CookError::Pending,
            });
        };
        if let Some(e) = self.slot.error() {
            cx.warn(format!("{e} (showing the last text that worked)"));
        }
        if raster.missing_font {
            cx.warn(format!("font `{}` not found; using Inter", cx.text("font")?));
        }
        if raster.too_long {
            cx.warn(format!("the text does not fit into `box`, not even {MIN_SIZE} pixel high"));
        }
        let format = super::format::asked(cx, gpu)?;
        let pass = self.pass.get(cx, gpu, TEXT, SOURCE, &PASS_PARAMS, format)?;
        let target = self.ring.next_in(gpu, w, h, pass.format(), "tex.text")?;
        let anchor = Value::Vec2(raster.anchor);
        // A size that the box decides is known once its raster is there.
        let size = if automatic { raster.size } else { cx.float("size")?.clamp(MIN_SIZE, MAX_SIZE) };
        let scale = Value::Float(if raster.size > 0.0 { size / raster.size } else { 1.0 });
        let param = |name: &str| match name {
            "anchor" => Some(anchor.clone()),
            "scale" => Some(scale.clone()),
            _ => cx.param(name).cloned(),
        };
        let inputs = [Some(&raster.tex)];
        pass.render(gpu, &target, &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param })?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn job_status(&self) -> Option<JobStatus> {
        self.pass.job_status().or_else(|| Some(self.slot.status()))
    }
}

/// A value kept in `min..=max`, `otherwise` in place of one that is no number.
fn kept(v: f64, (min, max): (f64, f64), otherwise: f64) -> f64 {
    if v.is_finite() { v.clamp(min, max) } else { otherwise }
}

/// Whether the letters of the script `c` belongs to join: a gap would tear a word apart.
fn joins(c: char) -> bool {
    matches!(c as u32,
        // Arabic with its supplements, Syriac, N'Ko, Mandaic, Mongolian, Phags-pa, Rohingya.
        0x0600..=0x077F | 0x07C0..=0x07FF | 0x0840..=0x08FF | 0x1800..=0x18AF | 0xA840..=0xA87F
        | 0xFB50..=0xFDFF | 0xFE70..=0xFEFE | 0x10D00..=0x10D3F)
}

/// Whether `c` only changes the character before it: a joiner, an accent, a variant selector.
fn attaches(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x200C..=0x200D | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF)
}

/// The extent of laid-out lines, and where they stand.
#[derive(Clone, Copy, Debug)]
struct Block {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Block {
    fn fits(&self, [w, h]: [f64; 2]) -> bool {
        // A little slack for the rounding of 32-bit positions.
        self.right - self.left <= w * 1.0001 + 0.01 && self.bottom - self.top <= h * 1.0001 + 0.01
    }
}

/// What decides a layout, apart from the text, the size and the width.
struct Setter<'a> {
    key: &'a Key,
    align: Align,
    spacing: f64,
    line_spacing: f64,
}

impl<'a> Setter<'a> {
    fn new(key: &'a Key) -> Self {
        let align = match key.align.as_str() {
            "left" => Align::Left,
            "right" => Align::Right,
            _ => Align::Center,
        };
        Self {
            key,
            align,
            spacing: kept(key.spacing, SPACING, 0.0),
            line_spacing: kept(key.line_spacing, LINE_SPACING, 1.0),
        }
    }

    /// `text` in lines, broken at `width` if there is one, and its extent. The extent leaves out
    /// the letter spacing after the last letter of a line, which would push the text off centre.
    fn lay(&self, text: &str, size: f64, width: Option<f64>) -> (Layout, Block) {
        let plain = TextStyle {
            family: self.key.font.clone(),
            style: self.key.style.clone(),
            size: size as f32,
            leading: Some(size as f32 * LEADING * self.line_spacing as f32),
            ..TextStyle::default()
        };
        let gap = self.spacing * size;
        let mut runs: Vec<(std::ops::Range<usize>, TextStyle)> = Vec::new();
        if self.spacing != 0.0 {
            // A ligature is one letter to the layout and would keep its parts together.
            let spaced =
                TextStyle { tracking: (self.spacing * 1000.0) as f32, ligatures: false, ..plain.clone() };
            let mut joined = None;
            for (i, c) in text.char_indices() {
                let end = i + c.len_utf8();
                match runs.last_mut() {
                    Some((range, _)) if attaches(c) || joined == Some(joins(c)) => range.end = end,
                    _ => {
                        joined = Some(joins(c));
                        runs.push((i..end, if joins(c) { plain.clone() } else { spaced.clone() }));
                    }
                }
            }
        }
        if runs.is_empty() {
            runs.push((0..text.len(), plain));
        }
        // Lines may be as much wider as the gap after their last letter. With joined letters in the
        // text, a line may have no gap there.
        let spare = if text.contains(joins) { 0.0 } else { gap };
        let width = width.map(|w| (w + spare).max(1.0) as f32);
        let para = ParagraphStyle { align: self.align, width, ..ParagraphStyle::default() };
        let layout = effectcraft_text::layout::layout_rich_uncached(text, &runs, std::slice::from_ref(&para));

        // Line boxes for the vertical extent (stable while the letters change), the lines'
        // content for the horizontal one.
        let top = layout.lines.first().map_or(0.0, |l| f64::from(l.baseline - l.ascent));
        let bottom = layout.lines.last().map_or(0.0, |l| f64::from(l.baseline + l.descent));
        let left = layout.lines.iter().map(|l| f64::from(l.x)).fold(f64::INFINITY, f64::min);
        // Whether the letter at the right end has a gap after it. In text that runs both ways it is
        // not the last one of the line's text.
        let ends_in_gap = |l: &effectcraft_text::layout::Line| {
            let visible = l.range.start + text.get(l.range.clone()).unwrap_or_default().trim_end().len();
            let glyphs = layout.glyphs.get(l.glyphs.clone()).unwrap_or_default();
            let last = glyphs.iter().filter(|g| g.cluster < visible).max_by(|a, b| a.x.total_cmp(&b.x));
            let letter = last.and_then(|g| text.get(g.cluster..)?.chars().next());
            letter.is_some_and(|c| !joins(c))
        };
        let right = layout
            .lines
            .iter()
            .map(|l| {
                let end = f64::from(l.x + l.width);
                if gap != 0.0 && ends_in_gap(l) { end - gap } else { end }
            })
            .fold(f64::NEG_INFINITY, f64::max);
        let (left, right) = if left <= right { (left, right) } else { (0.0, 0.0) };
        (layout, Block { left, top, right, bottom })
    }

    /// `text` with every digit replaced by the font's widest one. A size found for it holds for
    /// any number with as many digits, so a counter does not change its size with each digit.
    fn widest_digits(&self, text: &str) -> String {
        if !text.contains(|c: char| c.is_ascii_digit()) {
            return text.to_string();
        }
        let width = |d: char| {
            let (_, b) = self.lay(&d.to_string(), MEASURE, None);
            b.right - b.left
        };
        let widest =
            ('0'..='9').map(|d| (d, width(d))).fold(('0', 0.0), |a, b| if b.1 > a.1 { b } else { a });
        text.chars().map(|c| if c.is_ascii_digit() { widest.0 } else { c }).collect()
    }

    /// The largest size at which `text` fits into `size`, [`MIN_SIZE`] if none does.
    fn largest(&self, text: &str, size: [f64; 2], wrap: bool) -> f64 {
        // Unwrapped, the extent grows in step with the size.
        let (layout, b) = self.lay(text, MEASURE, None);
        let limit = |room: f64, needs: f64| if needs > 0.0 { MEASURE * room / needs } else { MAX_SIZE };
        let unwrapped =
            limit(size[0], b.right - b.left).min(limit(size[1], b.bottom - b.top)).clamp(MIN_SIZE, MAX_SIZE);
        if !wrap {
            return unwrapped;
        }
        // Wrapped, more lines or wider words only ever come with a larger size, so halving the
        // range finds the end of those that fit. What fits in one piece fits wrapped as well, and
        // one line of it is the least height there is.
        let line = layout.lines.first().map_or(0.0, |l| f64::from(l.ascent + l.descent));
        let mut low = unwrapped;
        let mut high = limit(size[1], line).clamp(low, MAX_SIZE);
        while high / low > SIZE_STEP {
            let middle = (low * high).sqrt();
            if self.lay(text, middle, Some(size[0])).1.fits(size) {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    }

    /// The text at its final size, with that size and whether it fits its box.
    fn set(&self) -> (Layout, Block, f64, bool) {
        let text = &self.key.text;
        let (size, wrap) = match self.key.fit {
            Fit::Off | Fit::Wrap(_) => {
                let size = kept(self.key.size, (MIN_SIZE, MAX_SIZE), MIN_SIZE);
                let width = if let Fit::Wrap(w) = self.key.fit { Some(w) } else { None };
                let (layout, block) = self.lay(text, size, width);
                return (layout, block, size, true);
            }
            Fit::Size { size, wrap } => (size, wrap),
        };
        let width = wrap.then_some(size[0]);
        let mut found = self.largest(&self.widest_digits(text), size, wrap);
        let (mut layout, mut block) = self.lay(text, found, width);
        if !block.fits(size) {
            // Digits whose spacing depends on their neighbours can come out wider after all.
            found = found.min(self.largest(text, size, wrap));
            (layout, block) = self.lay(text, found, width);
        }
        let fits = block.fits(size);
        (layout, block, found, fits)
    }
}

/// Lays out and fills the text into a texture just large enough to hold it.
fn rasterise(gpu: &Gpu, key: &Key) -> Result<Raster, String> {
    if key.text.chars().count() > MAX_CHARS {
        return Err(format!("the text is longer than {MAX_CHARS} characters"));
    }
    let resolved = effectcraft_text::resolve(&key.font, &key.style);
    let setter = Setter::new(key);
    let (layout, Block { left, top, right, bottom }, size, fits) = setter.set();
    let outline = kept(key.outline, (0.0, MAX_OUTLINE), 0.0) * size;

    let mut path = BezPath::new();
    for g in &layout.glyphs {
        let glyph = Affine::translate((f64::from(g.x), f64::from(g.y))) * effectcraft_text::glyph_outline(g);
        path.extend(glyph.elements().iter().copied());
    }
    let ink = if path.elements().is_empty() { None } else { Some(path.bounding_box()) };
    let pad = 2.0 + outline.ceil();
    let x0 = ink.map_or(left, |r| r.x0.min(left)).floor() - pad;
    let y0 = ink.map_or(top, |r| r.y0.min(top)).floor() - pad;
    let x1 = ink.map_or(right, |r| r.x1.max(right)).ceil() + pad;
    let y1 = ink.map_or(bottom, |r| r.y1.max(bottom)).ceil() + pad;
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return Err("the text has no finite extent".into());
    }
    let max = f64::from(gpu.max_texture_size());
    let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    if w > max || h > max {
        return Err(format!("the text needs {w} x {h} pixels, more than the GPU allows ({max})"));
    }
    // Bounded by the GPU limit just checked.
    let (w, h) = (w as u32, h as u32);
    let blank = || tiny_skia::Mask::new(w, h).ok_or("cannot allocate the text mask");
    let shift = tiny_skia::Transform::from_translate(-x0 as f32, -y0 as f32);
    let mut letters = blank()?;
    let mut line = None;
    if let Some(p) = to_skia(&path) {
        letters.fill_path(&p, tiny_skia::FillRule::Winding, true, shift);
        // A stroke along every contour, twice as wide as the outline: its inner half lies under the
        // letters. Filled by itself, since contours running against each other would cancel out.
        let stroke = tiny_skia::Stroke {
            width: (outline * 2.0) as f32,
            line_join: tiny_skia::LineJoin::Round,
            line_cap: tiny_skia::LineCap::Round,
            ..tiny_skia::Stroke::default()
        };
        if outline > 0.0
            && let Some(p) = p.stroke(&stroke, 1.0)
        {
            let mut mask = blank()?;
            mask.fill_path(&p, tiny_skia::FillRule::Winding, true, shift);
            fill_gaps(&mut mask, &letters, outline);
            line = Some(mask);
        }
    }
    let share = |c: u8| f32::from(c) / 255.0;
    let rgba: Vec<f16> = match &line {
        None => letters
            .data()
            .iter()
            .flat_map(|&c| {
                let c = f16::from_f32(share(c));
                [c, c, c, c]
            })
            .collect(),
        Some(line) => letters
            .data()
            .iter()
            .zip(line.data())
            .flat_map(|(&letter, &line)| {
                let (letter, line) = (share(letter), share(line));
                let both = f16::from_f32(letter + line * (1.0 - letter));
                [both, both, both, f16::from_f32(letter)]
            })
            .collect(),
    };
    let decoded = Decoded { width: w, height: h, rgba, source: "text".into() };
    let tex = gpu.upload(&decoded, "tex.text raster").map_err(|e| e.0)?;
    let ax = match setter.align {
        Align::Left => left,
        Align::Right => right,
        _ => (left + right) / 2.0,
    };
    let ay = (top + bottom) / 2.0;
    let size = f64::from(size as f32);
    Ok(Raster { tex, anchor: [ax - x0, ay - y0], size, missing_font: resolved.missing, too_long: !fits })
}

/// Fills what the stroke leaves open inside an outline wider than a dot or a hole of a letter.
/// There the stroke's inner edge has passed the middle and come out on the other side, and runs
/// against the outer edge, so that a ring around the dot counts as outside. Every pixel well within
/// `outline` of a letter belongs to it; the outermost pixel, with its soft edge, is the stroke's.
///
/// The distance is exact (Felzenszwalb and Huttenlocher): along the columns first, then per row the
/// nearest of what the columns found, kept as the lower envelope of a parabola for each. It takes
/// the same time for any text and any outline.
fn fill_gaps(line: &mut tiny_skia::Mask, letters: &tiny_skia::Mask, outline: f64) {
    let w = letters.width() as usize;
    // Distance up or down to the next pixel a letter covers.
    let mut column: Vec<f32> =
        letters.data().iter().map(|c| if *c >= 64 { 0.0 } else { f32::INFINITY }).collect();
    let mut above = vec![f32::INFINITY; w];
    for row in column.chunks_exact_mut(w) {
        for (d, a) in row.iter_mut().zip(&mut above) {
            *d = d.min(*a + 1.0);
            *a = *d;
        }
    }
    above.fill(f32::INFINITY);
    for row in column.chunks_exact_mut(w).rev() {
        for (d, a) in row.iter_mut().zip(&mut above) {
            *d = d.min(*a + 1.0);
            *a = *d;
        }
    }
    struct Nearest {
        x: f64,
        /// The square of its column's distance.
        square: f64,
        /// From where on it is the nearest.
        from: f64,
    }
    let mut nearest: Vec<Nearest> = Vec::new();
    for (row, covered) in column.chunks_exact(w).zip(line.data_mut().chunks_exact_mut(w)) {
        nearest.clear();
        for (x, d) in row.iter().enumerate().filter(|(_, d)| f64::from(**d) < outline) {
            let (x, square) = (x as f64, f64::from(*d).powi(2));
            let mut from = f64::NEG_INFINITY;
            while let Some(last) = nearest.last() {
                let meet = (square + x * x - last.square - last.x * last.x) / (2.0 * (x - last.x));
                if meet > last.from {
                    from = meet;
                    break;
                }
                nearest.pop();
            }
            nearest.push(Nearest { x, square, from });
        }
        let mut rest = nearest.iter().peekable();
        let Some(mut here) = rest.next() else { continue };
        for (x, c) in covered.iter_mut().enumerate() {
            let x = x as f64;
            while let Some(next) = rest.next_if(|n| n.from <= x) {
                here = next;
            }
            if *c < 255 {
                let d = ((x - here.x).powi(2) + here.square).sqrt();
                *c = (*c).max(((outline - d).clamp(0.0, 1.0) * 255.0) as u8);
            }
        }
    }
}

pub(super) fn to_skia(path: &BezPath) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    // Non-finite coordinates would poison the fill; such a glyph is dropped instead.
    let f = |x: f64| if x.is_finite() { Some(x as f32) } else { None };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => pb.move_to(f(p.x)?, f(p.y)?),
            PathEl::LineTo(p) => pb.line_to(f(p.x)?, f(p.y)?),
            PathEl::QuadTo(a, p) => pb.quad_to(f(a.x)?, f(a.y)?, f(p.x)?, f(p.y)?),
            PathEl::CurveTo(a, b, p) => pb.cubic_to(f(a.x)?, f(a.y)?, f(b.x)?, f(b.y)?, f(p.x)?, f(p.y)?),
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str, fit: Fit) -> Key {
        Key {
            text: text.into(),
            font: DEFAULT_FONT.into(),
            style: "Regular".into(),
            size: 50.0,
            align: "center".into(),
            fit,
            spacing: 0.0,
            line_spacing: 1.0,
            outline: 0.0,
        }
    }

    fn size_of(text: &str, size: [f64; 2], wrap: bool) -> (f64, bool, usize) {
        let key = key(text, Fit::Size { size, wrap });
        let (layout, _, found, fits) = Setter::new(&key).set();
        (found, fits, layout.lines.len())
    }

    #[test]
    fn the_automatic_size_is_the_largest_that_fits() {
        let words = "The quick brown fox jumps over the lazy dog and runs on";
        for wrap in [false, true] {
            for size in [[600.0, 300.0], [200.0, 900.0], [1500.0, 80.0]] {
                let (found, fits, lines) = size_of(words, size, wrap);
                assert!(fits, "{size:?} {wrap}: {found}");
                assert!(wrap || lines == 1);
                let larger = key(words, Fit::Off);
                let width = wrap.then_some(size[0]);
                let (_, block) = Setter::new(&larger).lay(words, found * 1.01, width);
                assert!(!block.fits(size), "{size:?} {wrap}: 1 % more than {found} fits too");
            }
        }
        let (one_line, _, _) = size_of(words, [600.0, 300.0], false);
        let (wrapped, _, lines) = size_of(words, [600.0, 300.0], true);
        assert!(wrapped > 2.0 * one_line && lines > 2, "{one_line} {wrapped} in {lines} lines");
    }

    #[test]
    fn a_number_keeps_its_size_while_its_digits_change() {
        for (wrap, box_size) in [(false, [500.0, 400.0]), (true, [300.0, 200.0])] {
            let sizes: Vec<f64> = ["11:11:11 Uhr", "08:45:30 Uhr", "20:00:00 Uhr", "17:17:17 Uhr"]
                .iter()
                .map(|t| size_of(t, box_size, wrap).0)
                .collect();
            assert!(sizes.windows(2).all(|p| p[0] == p[1]), "{wrap}: {sizes:?}");
        }
        assert!(size_of("9", [100.0, 1000.0], false).0 > size_of("10", [100.0, 1000.0], false).0);
    }

    #[test]
    fn every_text_gets_a_size() {
        let endless = "x".repeat(MAX_CHARS);
        let many = "word ".repeat(MAX_CHARS / 5);
        let breaks = "\n".repeat(MAX_CHARS);
        let texts = ["", " ", "\t\n ", &endless, &many, &breaks, "\u{200d}\u{301}", "\u{0}\u{fffd}"];
        for text in texts {
            for size in [[1280.0, 720.0], [0.0, 0.0], [1.0, 16384.0], [16384.0, 16384.0]] {
                for wrap in [false, true] {
                    let (found, _, _) = size_of(text, size, wrap);
                    assert!((MIN_SIZE..=MAX_SIZE).contains(&found), "{:.20} {size:?}: {found}", text);
                }
            }
        }
        assert!(!size_of(&endless, [640.0, 360.0], true).1, "one endless word is too long");
        assert!(size_of(&many, [640.0, 360.0], true).1);
    }

    #[test]
    fn spacing_opens_letters_and_lines_and_leaves_joined_scripts_whole() {
        let lay = |text: &str, spacing: f64, line_spacing: f64| {
            let k = Key { spacing, line_spacing, ..key(text, Fit::Off) };
            Setter::new(&k).lay(text, 100.0, None)
        };
        let (plain, spaced) = (lay("Word", 0.0, 1.0).1, lay("Word", 0.2, 1.0).1);
        // Three gaps between four letters, and the text stays centred.
        let wider = (spaced.right - spaced.left) - (plain.right - plain.left);
        assert!((wider - 60.0).abs() < 0.1, "{wider}");
        // Arabic letters keep their places inside a word.
        let xs = |spacing: f64| lay("\u{633}\u{644}\u{627}\u{645}", spacing, 1.0);
        let ((a, ab), (b, bb)) = (xs(0.0), xs(0.5));
        assert!((ab.right - ab.left - (bb.right - bb.left)).abs() < 1e-3);
        assert!(a.glyphs.iter().zip(&b.glyphs).all(|(a, b)| a.id == b.id && (a.x - b.x).abs() < 1e-3));
        // Text that runs both ways: the gap left out is the one after the letter at the right end,
        // whichever end of the text that is. So there the extent ends as it does without spacing.
        let arabic = "\u{633}\u{644}\u{627}\u{645}";
        for text in [format!("{arabic} abc"), format!("abc {arabic}"), format!("abc {arabic} def")] {
            let past_the_last = |spacing: f64| {
                let (l, b) = lay(&text, spacing, 1.0);
                b.right - l.glyphs.iter().map(|g| f64::from(g.x)).fold(f64::NEG_INFINITY, f64::max)
            };
            let (plain, spaced) = (past_the_last(0.0), past_the_last(0.3));
            assert!((plain - spaced).abs() < 0.1, "{text}: {plain} {spaced}");
            // And no line is wider than its box.
            let k = Key { spacing: 0.3, ..key(&format!("{text} {text} {text}"), Fit::Off) };
            for width in (200..900).step_by(7) {
                let (_, b) = Setter::new(&k).lay(&k.text, 50.0, Some(f64::from(width)));
                assert!(b.right - b.left < f64::from(width) + 0.1, "{text} in {width}: {b:?}");
            }
        }
        let baselines = |k: f64| {
            let (l, _) = lay("a\nb\nc", 0.0, k);
            l.lines.iter().map(|l| l.baseline.round()).collect::<Vec<_>>()
        };
        assert_eq!(baselines(1.0), [0.0, 120.0, 240.0]);
        assert_eq!(baselines(2.0), [0.0, 240.0, 480.0]);
        // Right to left, emoji with joiners, accents: whatever the spacing, it is laid out.
        for text in ["\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc", "\u{1f469}\u{200d}\u{1f680} ok", "e\u{301}a\u{308}"]
        {
            for spacing in [-1.0, -0.1, 0.3, 10.0] {
                let (_, b) = lay(text, spacing, 1.0);
                assert!([b.left, b.right, b.top, b.bottom].iter().all(|v| v.is_finite()));
            }
        }
    }
}
