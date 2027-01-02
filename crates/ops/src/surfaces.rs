//! The surfaces of `tex.surface_mapper`, as pure data: outlines in one projector's picture, each
//! showing one input. No GPU, no UI; the node draws from here and an editor edits through here.
//!
//! **A surface here is one face of the object** projected on (a wall, a window, a sign). Positions
//! are shares of the projector's picture: (0, 0) top left, (1, 1) bottom right.
//!
//! One surface per line, back to front; `#` starts a comment:
//!
//! ```text
//! # NAME quad|path inN  x,y[~dx,dy~dx,dy] ...  [part x,y w,h] [mirror] [turn 90|180|270] [soft s] [off]
//! wall quad in0 0.5,0.15 0.9,0.27 0.9,0.85 0.5,0.93 part 0.3,0 0.7,1 soft 0.012
//! sign quad in3 0.1,0.6~0,0.03~0,0.03 0.4,0.6 0.4,0.8 0.1,0.8 mirror turn 90 off
//! ```
//!
//! - A `quad` has four corners (top left, top right, bottom right, bottom left of its picture), a
//!   `path` three points or more.
//! - The suffix of a point bends the edge that starts there. The edge is a cubic Bezier curve whose
//!   two handles are given as offsets from the points at 1/3 and 2/3 of the straight edge, so a
//!   bend goes along when a corner moves, and no suffix is a straight edge.
//! - `part` is the part of the input shown (x, y, width, height in input sizes), `soft` the width
//!   of the soft edge inwards in picture heights, `off` hides the surface.
//! - `mirror` shows that part mirrored left to right, `turn` turns it clockwise. They apply in the order
//!   they stand in. [`line`] always writes `mirror` first, so each of the eight ways a picture can lie
//!   on a surface ([`Turn`]) has one spelling.
//!
//! **Reading:** [`parse`] the text into [`Surface`]s; [`visible_inputs`] reads only which
//! inputs they show.
//!
//! **Editing:** one surface is changed through its methods ([`Surface::set_point`],
//! [`Surface::bend_through`], [`Surface::insert_point`], ...) or its fields (`input`, `part`,
//! `turn`, `soft`, `off`, `name`) inside [`edit`], which writes the surface back and leaves every other
//! line as it was typed. [`add`], [`duplicate`], [`delete`] and [`reorder`] change which lines
//! there are. They take the text and give the new one, and an error leaves the caller with the text
//! it had. Surfaces are named by their index in [`parse`]'s list.
//!
//! **On screen:** [`Surface::outline`] is the line to draw, [`Surface::controls`] an edge's Bezier
//! points (handles included), [`Surface::nearest_edge`] finds where to insert a point, [`hit`] the
//! surface under the pointer, [`colors`] gives each its colour, and [`Placement`] where a point of its picture
//! lands.

mod mesh;
mod near;
mod text;
pub(crate) mod turn;

pub use mesh::{Placement, Problem, SurfaceMesh, demand, extent, mesh};
pub use near::Near;
pub use text::{
    Order, add, delete, duplicate, edit, line, parse, reorder, to_text, unique_name, visible_inputs,
};
pub use turn::Turn;

use crate::shapes::PALETTE;

/// Most surfaces of one node. The drawing numbers them in 8 bits.
pub const MAX_SURFACES: usize = 200;
/// Most points of one path.
pub const MAX_POINTS: usize = 1024;
/// Most points of all surfaces together.
pub const MAX_ALL_POINTS: usize = 8192;
/// Coordinates are kept within this many picture sizes of the top left corner.
pub const MAX_COORD: f64 = 4.0;
/// Inputs a surface can show (`in0` to `in63`).
pub const MAX_INPUTS: usize = penumbra_graph::MAX_RUN;
/// Smallest width and height of a `part`, in input sizes.
const MIN_PART: f64 = 1e-4;
/// A bend whose handles are off the straight edge by less than this is none: the text keeps five
/// decimals.
const NO_BEND: f64 = 5e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Four corners; its picture goes into them in perspective.
    Quad,
    /// An outline of points; its picture is stretched over the outline's bounding box.
    Path,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Quad => "quad",
            Kind::Path => "path",
        }
    }
}

/// A point of an outline and the bend of the edge that starts there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub at: [f64; 2],
    /// The Bezier handles as offsets from the points at 1/3 and 2/3 of the straight edge.
    pub bend: Option<[[f64; 2]; 2]>,
}

impl Point {
    pub fn new(at: [f64; 2]) -> Self {
        Self { at, bend: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub name: String,
    pub kind: Kind,
    /// The index of the input shown.
    pub input: usize,
    pub points: Vec<Point>,
    /// The part of the input shown: x, y, width, height in input sizes.
    pub part: [f64; 4],
    /// How that part lies on the surface.
    pub turn: Turn,
    /// Width of the soft edge, inwards, in picture heights.
    pub soft: f64,
    pub off: bool,
}

/// Where a point of the screen is nearest to an outline ([`Surface::nearest_edge`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnEdge {
    /// The edge, by the point it starts at.
    pub edge: usize,
    /// The place along it, 0 to 1 (the Bezier curve's parameter).
    pub t: f64,
    /// How far away it is, in pixels.
    pub distance: f64,
}

fn add2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn clamp2(p: [f64; 2]) -> [f64; 2] {
    p.map(|v| if v.is_finite() { v.clamp(-MAX_COORD, MAX_COORD) } else { 0.0 })
}

/// The bend that gives the edge from `a` to `b` the handles `c1` and `c2`.
fn bend_of(a: [f64; 2], c1: [f64; 2], c2: [f64; 2], b: [f64; 2]) -> Option<[[f64; 2]; 2]> {
    tidy([sub(c1, lerp(a, b, 1.0 / 3.0)), sub(c2, lerp(a, b, 2.0 / 3.0))])
}

/// A bend within bounds; `None` when it bends nothing.
fn tidy(bend: [[f64; 2]; 2]) -> Option<[[f64; 2]; 2]> {
    let bend = bend.map(clamp2);
    bend.iter().flatten().any(|v| v.abs() >= NO_BEND).then_some(bend)
}

/// What a bend adds to the straight edge at `t`.
fn bend_at(bend: Option<[[f64; 2]; 2]>, t: f64) -> [f64; 2] {
    let Some([a, b]) = bend else { return [0.0; 2] };
    let (wa, wb) = (3.0 * (1.0 - t) * (1.0 - t) * t, 3.0 * (1.0 - t) * t * t);
    [wa * a[0] + wb * b[0], wa * a[1] + wb * b[1]]
}

impl Surface {
    /// A quad over the box `x, y, width, height`, showing all of `input`.
    pub fn quad(name: &str, input: usize, [x, y, w, h]: [f64; 4]) -> Self {
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        Self { kind: Kind::Quad, ..Self::path(name, input, &corners) }
    }

    /// A path through `points`, showing all of `input`.
    pub fn path(name: &str, input: usize, points: &[[f64; 2]]) -> Self {
        Self {
            name: name.to_string(),
            kind: Kind::Path,
            input,
            points: points.iter().map(|p| Point::new(clamp2(*p))).collect(),
            part: [0.0, 0.0, 1.0, 1.0],
            turn: Turn::default(),
            soft: 0.0,
            off: false,
        }
    }

    /// The start and end of edge `k`.
    fn ends(&self, k: usize) -> Option<([f64; 2], [f64; 2])> {
        let a = self.points.get(k)?;
        let b = self.points.get(k + 1).or(self.points.first())?;
        Some((a.at, b.at))
    }

    fn bend(&self, k: usize) -> Option<[[f64; 2]; 2]> {
        self.points.get(k).and_then(|p| p.bend)
    }

    /// Whether edge `k` is bent.
    pub fn is_bent(&self, k: usize) -> bool {
        self.bend(k).is_some()
    }

    /// Edge `k` as a cubic Bezier curve: start, two handles, end. Of a straight edge the handles
    /// lie on it, a third from each end.
    pub fn controls(&self, k: usize) -> Option<[[f64; 2]; 4]> {
        let (a, b) = self.ends(k)?;
        let [da, db] = self.bend(k).unwrap_or_default();
        Some([a, add2(lerp(a, b, 1.0 / 3.0), da), add2(lerp(a, b, 2.0 / 3.0), db), b])
    }

    /// The point of edge `k` at `t` (0 to 1).
    pub fn edge_point(&self, k: usize, t: f64) -> Option<[f64; 2]> {
        let (a, b) = self.ends(k)?;
        Some(add2(lerp(a, b, t), bend_at(self.bend(k), t)))
    }

    /// How many straight pieces edge `k` is drawn with in a picture of `size` pixels: off the
    /// curve by about a tenth of a pixel at most, until the piece limit of a sharp bend.
    fn steps(&self, k: usize, size: (u32, u32)) -> usize {
        let Some(bend) = self.bend(k) else { return 1 };
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let reach = bend.iter().map(|b| (b[0] * w).hypot(b[1] * h)).fold(0.0, f64::max);
        // Paths of very many points share what the shader can walk per pixel.
        let most = (4096 / self.points.len().max(1)).clamp(2, 64);
        ((15.0 * reach).sqrt().ceil() as usize).clamp(8.min(most), most)
    }

    /// The outline as a closed polygon (the last point is not repeated), fine enough for a picture
    /// of `size` pixels.
    pub fn outline(&self, size: (u32, u32)) -> Vec<[f64; 2]> {
        let mut out = Vec::with_capacity(self.points.len());
        for k in 0..self.points.len() {
            let n = self.steps(k, size);
            out.extend((0..n).filter_map(|i| self.edge_point(k, i as f64 / n as f64)));
        }
        out
    }

    /// x, y, width, height of the box around the outline.
    pub fn bounds(&self, size: (u32, u32)) -> [f64; 4] {
        bounds(&self.outline(size))
    }

    /// Whether the corners of a quad cross or fold over: no picture fits into them, and the node
    /// keeps the shape it had. A mirrored quad is fine.
    pub fn is_crossed(&self) -> bool {
        self.kind == Kind::Quad && Placement::new(self, (1920, 1080)).is_err()
    }

    /// Whether the outline encloses `p` (by the even-odd rule, as it is drawn).
    pub fn contains(&self, p: [f64; 2], size: (u32, u32)) -> bool {
        inside(&self.outline(size), p)
    }

    /// The point of the outline nearest to `p`, by pixels of a picture of `size`.
    pub fn nearest_edge(&self, p: [f64; 2], size: (u32, u32)) -> Option<OnEdge> {
        let px = |p: [f64; 2]| [p[0] * f64::from(size.0), p[1] * f64::from(size.1)];
        let p = px(p);
        let mut best: Option<OnEdge> = None;
        for k in 0..self.points.len() {
            let n = self.steps(k, size);
            for i in 0..n {
                let at = |i: usize| self.edge_point(k, i as f64 / n as f64).map(px);
                let (Some(a), Some(b)) = (at(i), at(i + 1)) else { continue };
                let (d, t) = to_segment(p, a, b);
                if best.is_none_or(|o| d < o.distance) {
                    best = Some(OnEdge { edge: k, t: (i as f64 + t) / n as f64, distance: d });
                }
            }
        }
        best
    }

    /// Moves the whole surface by `d`. At the coordinate limit it stops as a whole and keeps its
    /// shape.
    pub fn move_by(&mut self, d: [f64; 2]) {
        let room = |axis: usize, d: f64| {
            let all = self.points.iter().filter_map(|p| p.at.get(axis).copied());
            let lo = all.clone().fold(f64::INFINITY, f64::min);
            let hi = all.fold(f64::NEG_INFINITY, f64::max);
            let d = if d.is_finite() && lo <= hi { d } else { 0.0 };
            d.min((MAX_COORD - hi).max(0.0)).max((-MAX_COORD - lo).min(0.0))
        };
        let d = [room(0, d[0]), room(1, d[1])];
        for p in &mut self.points {
            p.at = clamp2(add2(p.at, d));
        }
    }

    /// Moves corner or point `i` to `p`; the bends beside it go along.
    pub fn set_point(&mut self, i: usize, p: [f64; 2]) {
        if let Some(q) = self.points.get_mut(i) {
            q.at = clamp2(p);
        }
    }

    /// Moves handle `handle` (0 or 1) of edge `k` to `p`; a straight edge becomes a bent one.
    pub fn set_handle(&mut self, k: usize, handle: usize, p: [f64; 2]) {
        let Some([a, mut c1, mut c2, b]) = self.controls(k) else { return };
        match handle {
            0 => c1 = clamp2(p),
            1 => c2 = clamp2(p),
            _ => return,
        }
        self.set_bend(k, bend_of(a, c1, c2, b));
    }

    /// Bends edge `k` so that its middle lies at `p`; both handles move alike.
    pub fn bend_through(&mut self, k: usize, p: [f64; 2]) {
        let Some(mid) = self.edge_point(k, 0.5) else { return };
        // At the middle both handles weigh 3/8.
        let d = sub(clamp2(p), mid).map(|v| v * 4.0 / 3.0);
        let [a, b] = self.bend(k).unwrap_or_default();
        self.set_bend(k, tidy([add2(a, d), add2(b, d)]));
    }

    /// Makes edge `k` straight.
    pub fn straighten(&mut self, k: usize) {
        self.set_bend(k, None);
    }

    fn set_bend(&mut self, k: usize, bend: Option<[[f64; 2]; 2]>) {
        if let Some(p) = self.points.get_mut(k) {
            p.bend = bend;
        }
    }

    /// Turns or mirrors the picture as one sees it in a picture of `size` pixels: also on a quad whose
    /// own corners lie turned or mirrored there.
    pub fn turn_picture(&mut self, by: Turn, size: (u32, u32)) {
        let lies = self.lies(size);
        self.turn = self.turn.then(lies).then(by).then(lies.inverse());
    }

    /// How the corners of a quad lie, to the nearest quarter turn: the top left one at the top left, or
    /// turned or mirrored from there.
    fn lies(&self, size: (u32, u32)) -> Turn {
        let (Kind::Quad, [a, b, c, d]) = (self.kind, self.points.as_slice()) else { return Turn::default() };
        let px = |v: [f64; 2]| [v[0] * f64::from(size.0), v[1] * f64::from(size.1)];
        let across = px(add2(sub(b.at, a.at), sub(c.at, d.at)));
        let down = px(add2(sub(d.at, a.at), sub(c.at, b.at)));
        let mirrored = across[0] * down[1] < across[1] * down[0];
        // A mirrored picture's top edge runs to the left before it turns.
        let along = if mirrored { across.map(|v| -v) } else { across };
        let quarters = (along[1].atan2(along[0]) / std::f64::consts::FRAC_PI_2).round() as i32;
        let turned = Turn::by(quarters.rem_euclid(4) as u32 * 90).unwrap_or_default();
        if mirrored { Turn::MIRROR_LEFT_RIGHT.then(turned) } else { turned }
    }

    /// Puts a point into edge `k` of a path at `t`, leaving the line as it is, and returns the
    /// point's index. `None` for a quad, at the point limit and at the edge's ends.
    pub fn insert_point(&mut self, k: usize, t: f64) -> Option<usize> {
        if self.kind != Kind::Path || self.points.len() >= MAX_POINTS || !(t > 0.0 && t < 1.0) {
            return None;
        }
        let bent = self.is_bent(k);
        let [a, c1, c2, b] = self.controls(k)?;
        // De Casteljau: the two halves of the curve.
        let (p, q, r) = (lerp(a, c1, t), lerp(c1, c2, t), lerp(c2, b, t));
        let (x, y) = (lerp(p, q, t), lerp(q, r, t));
        let m = lerp(x, y, t);
        let (first, second) = if bent { (bend_of(a, p, x, m), bend_of(m, y, r, b)) } else { (None, None) };
        self.set_bend(k, first);
        self.points.insert(k + 1, Point { at: clamp2(m), bend: second });
        Some(k + 1)
    }

    /// Removes corner or point `i` and joins its two edges into one, which keeps their directions at
    /// the ends. A quad becomes a path: its picture then fills the box around the outline and lies as
    /// one saw it on the quad, in a picture of `size` pixels. False with three points.
    pub fn delete_point(&mut self, i: usize, size: (u32, u32)) -> bool {
        let n = self.points.len();
        if n <= 3 || i >= n {
            return false;
        }
        self.turn = self.turn.then(self.lies(size));
        self.kind = Kind::Path;
        let before = (i + n - 1) % n;
        let joined = match (self.controls(before), self.controls(i)) {
            (Some([a, p, x, m]), Some([_, y, r, b])) if self.is_bent(before) || self.is_bent(i) => {
                // The place the point had on the joined curve, exact for a point put in before.
                let (l, k) = (sub(m, x), sub(y, m));
                let (l, k) = (l[0].hypot(l[1]), k[0].hypot(k[1]));
                let t = if l + k > 1e-9 { (l / (l + k)).clamp(0.1, 0.9) } else { 0.5 };
                let c1 = add2(a, sub(p, a).map(|v| v / t));
                let c2 = add2(b, sub(r, b).map(|v| v / (1.0 - t)));
                bend_of(a, c1, c2, b)
            }
            _ => None,
        };
        self.set_bend(before, joined);
        self.points.remove(i);
        true
    }

    /// Everything within its bounds, whatever an edit wrote into the fields.
    fn tidied(mut self) -> Self {
        for p in &mut self.points {
            p.at = clamp2(p.at);
            p.bend = p.bend.and_then(tidy);
        }
        self.input = self.input.min(MAX_INPUTS - 1);
        self.soft = if self.soft.is_finite() { self.soft.clamp(0.0, 1.0) } else { 0.0 };
        let [x, y, w, h] = self.part.map(|v| if v.is_finite() { v } else { 0.0 });
        let (x, y) = (x.clamp(0.0, 1.0 - MIN_PART), y.clamp(0.0, 1.0 - MIN_PART));
        // At the right and lower border rounding leaves a little less than the smallest part.
        let within = |v: f64, at: f64| v.clamp(MIN_PART, (1.0 - at).max(MIN_PART));
        self.part = [x, y, within(w, x), within(h, y)];
        self
    }
}

/// The surface at `p`: the topmost visible one, else the topmost hidden one.
pub fn hit(surfaces: &[Surface], p: [f64; 2], size: (u32, u32)) -> Option<usize> {
    [false, true].into_iter().find_map(|off| {
        surfaces.iter().enumerate().rev().find(|(_, s)| s.off == off && s.contains(p, size)).map(|(i, _)| i)
    })
}

/// The colour of each surface in the grid and in the editor (sRGB). It follows from the name: a word
/// picks a place in the palette and a number at its end counts on from there, so `window_1`,
/// `window_2`, ... all differ, and a surface keeps its colour when others come, go or change places.
/// Only one that would look like the surface before it in the list takes the next colour.
pub fn colors(surfaces: &[Surface]) -> Vec<[f32; 3]> {
    let mut before = None;
    let color = |s: &Surface| {
        let (stem, number) = text::numbered(&s.name);
        // FNV-1a: the same in every run, as a hasher of the standard library need not be.
        let hash = stem.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let place = |more: u32| {
            (hash ^ (hash >> 16)).wrapping_add(number).wrapping_add(more) as usize % PALETTE.len()
        };
        let i = if before == Some(place(0)) { place(1) } else { place(0) };
        before = Some(i);
        PALETTE.get(i).copied().unwrap_or([1.0; 3])
    };
    surfaces.iter().map(color).collect()
}

fn bounds(points: &[[f64; 2]]) -> [f64; 4] {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in points {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    if points.is_empty() { [0.0; 4] } else { [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]] }
}

/// Whether the closed polygon `outline` encloses `p`, by the even-odd rule.
pub fn inside(outline: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    inside
}

/// The distance from `p` to the line from `a` to `b`, and where along it that is (0 to 1).
pub(crate) fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
    let (e, q) = (sub(b, a), sub(p, a));
    let length2 = e[0] * e[0] + e[1] * e[1];
    let t = if length2 > 0.0 { ((q[0] * e[0] + q[1] * e[1]) / length2).clamp(0.0, 1.0) } else { 0.0 };
    ((q[0] - e[0] * t).hypot(q[1] - e[1] * t), t)
}

#[cfg(test)]
pub(crate) mod tests;
