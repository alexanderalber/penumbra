//! The letters of the names in the alignment grid: every character a name may have, once, as
//! distances to its outline (surfaces.wgsl reads them), so a name is sharp at any size and slant.

use std::sync::OnceLock;

use effectcraft_text::kurbo::{Affine, PathEl, flatten};
use effectcraft_text::{ParagraphStyle, TextStyle};
use half::f16;
use penumbra_gpu::image::Decoded;
use penumbra_gpu::{Gpu, Tex};

/// The sheet as surfaces.wgsl has it: texels per cell, cells across and down, texels per em, and
/// where in its cell a letter starts on the baseline.
const CELL: usize = 64;
const CELLS: usize = 8;
const EM: f64 = 44.0;
const ORIGIN: [f64; 2] = [8.0, 44.0];

/// A line from one point to another.
type Segment = ([f64; 2], [f64; 2]);

struct Sheet {
    /// Distances in texels, positive inside.
    distances: Vec<f32>,
    /// Per letter, how far the next one is from it, in ems.
    advances: Vec<f32>,
}

/// The letters by cell.
fn alphabet() -> impl Iterator<Item = char> {
    ('A'..='Z').chain('a'..='z').chain('0'..='9').chain(['_'])
}

fn sheet() -> &'static Sheet {
    static SHEET: OnceLock<Sheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        let side = CELL * CELLS;
        let mut out = Sheet { distances: vec![-1.0; side * side], advances: Vec::new() };
        for (i, c) in alphabet().enumerate() {
            let (lines, advance) = outline(c);
            out.advances.push(advance);
            for y in 0..CELL {
                for x in 0..CELL {
                    let d = depth(&lines, [x as f64 + 0.5, y as f64 + 0.5]);
                    let at = (i / CELLS * CELL + y) * side + i % CELLS * CELL + x;
                    if let Some(t) = out.distances.get_mut(at) {
                        *t = d as f32;
                    }
                }
            }
        }
        out
    })
}

/// The outline of `c` in its cell, and its advance in ems.
fn outline(c: char) -> (Vec<Segment>, f32) {
    let style = TextStyle {
        family: super::super::DEFAULT_FONT.to_string(),
        style: "Regular".to_string(),
        size: EM as f32,
        ..TextStyle::default()
    };
    let layout =
        effectcraft_text::layout::layout_uncached(&c.to_string(), &style, &ParagraphStyle::default());
    let mut lines: Vec<Segment> = Vec::new();
    for g in &layout.glyphs {
        let path = Affine::translate((ORIGIN[0], ORIGIN[1])) * effectcraft_text::glyph_outline(g);
        let (mut start, mut last) = ([0.0; 2], [0.0; 2]);
        flatten(&path, 0.05, |el| match el {
            PathEl::MoveTo(p) => {
                start = [p.x, p.y];
                last = start;
            }
            PathEl::LineTo(p) => {
                lines.push((last, [p.x, p.y]));
                last = [p.x, p.y];
            }
            PathEl::ClosePath => {
                lines.push((last, start));
                last = start;
            }
            // Flattened: there are no curves.
            _ => {}
        });
    }
    let advance = layout.lines.first().map_or(0.5, |l| f64::from(l.width) / EM);
    (lines, advance as f32)
}

/// How far `p` is inside the outline (negative outside), by the winding rule; at most a cell.
fn depth(lines: &[Segment], p: [f64; 2]) -> f64 {
    let (mut best, mut winding) = (CELL as f64, 0);
    for (a, b) in lines {
        best = best.min(crate::surfaces::to_segment(p, *a, *b).0);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            winding += if b[1] > a[1] { 1 } else { -1 };
        }
    }
    if winding != 0 { best } else { -best }
}

/// The sheet on the GPU.
pub(super) fn upload(gpu: &Gpu) -> Result<Tex, penumbra_core::Error> {
    let side = (CELL * CELLS) as u32;
    let rgba = sheet().distances.iter().flat_map(|d| [f16::from_f32(*d); 4]).collect();
    gpu.upload(&Decoded { width: side, height: side, rgba, source: "letters".into() }, "surface names")
}

/// Per letter of `name` where it starts, in ems from the name's middle, and its cell; and the
/// name's width.
pub(super) fn place(name: &str) -> (Vec<[f32; 2]>, f32) {
    let mut out = Vec::with_capacity(name.len());
    let mut pen = 0.0f32;
    for c in name.chars() {
        let Some(cell) = alphabet().position(|a| a == c) else { continue };
        out.push([pen, cell as f32]);
        pen += sheet().advances.get(cell).copied().unwrap_or(0.5);
    }
    for l in &mut out {
        l[0] -= pen / 2.0;
    }
    (out, pen)
}

/// Draws the sheet ahead of the first grid.
pub(super) fn warm_up() {
    sheet();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_of_a_name_has_ink_inside_its_cell() {
        let s = sheet();
        for (i, c) in alphabet().enumerate() {
            let at = |x: usize, y: usize| {
                s.distances[(i / CELLS * CELL + y) * CELL * CELLS + i % CELLS * CELL + x]
            };
            let most = (0..CELL * CELL).map(|k| at(k % CELL, k / CELL)).fold(f32::MIN, f32::max);
            assert!(most > 0.5 && most < 12.0, "{c}: {most}");
            let rim = (0..CELL).flat_map(|k| [at(k, 0), at(k, CELL - 1), at(0, k), at(CELL - 1, k)]);
            assert!(rim.fold(f32::MIN, f32::max) < -1.0, "{c} is cut off");
            assert!((0.1..1.2).contains(&s.advances[i]), "{c}: {}", s.advances[i]);
        }
        let (letters, width) = place("Wi_1");
        assert_eq!(letters.len(), 4);
        assert!((letters[0][0] + width / 2.0).abs() < 1e-6 && letters[3][0] < width / 2.0);
    }
}
