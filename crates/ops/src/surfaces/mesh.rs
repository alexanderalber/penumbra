//! Where the picture of a surface lands: its placement as a function, the triangles the node draws
//! and how many pixels of its input it can show.

use penumbra_calib::Homography;
use penumbra_gpu::MeshVertex;

use super::near::Near;
use super::{Kind, Surface, bend_at, bounds, inside, sub};
use crate::mapping;

/// Cells across and down a quad with a bent edge, at least: between the edges its picture is only
/// nearly in perspective.
const BENT_CELLS: usize = 16;
/// Cells across and down a path's box, at most.
const PATH_CELLS: usize = 32;
/// About how wide a cell of a path's box is, in pixels.
const PATH_CELL: f64 = 48.0;
/// Outlines of fewer pieces are drawn without telling inner cells from those at the edge.
const FEW: usize = 12;
/// How far the triangles reach beyond the outline, in pixels: half a pixel is needed for the
/// smooth edge.
const MARGIN: f64 = 1.5;
/// The smallest weight of a quad's perspective, relative to its middle: nearer to 0 the picture
/// passes through infinity.
const MIN_WEIGHT: f64 = 1e-6;

/// Why a surface cannot be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A quad's corners cross, fold over or lie on a line.
    Crossed,
    /// A path without an extent.
    Flat,
}

/// Where the points of a surface's picture land in the projector's picture.
#[derive(Clone, Debug)]
pub struct Placement {
    shape: Shape,
}

#[derive(Clone, Debug)]
enum Shape {
    Quad {
        homography: Homography,
        /// The homography's weight in the middle.
        middle: f64,
        /// Its weights at the corners.
        weights: [f64; 4],
        bends: Box<[Option<[[f64; 2]; 2]>; 4]>,
    },
    /// The box of a path: x, y, width, height.
    Box([f64; 4]),
}

impl Placement {
    /// For a picture of `size` pixels, which decides how finely a path's box is measured.
    pub fn new(s: &Surface, size: (u32, u32)) -> Result<Self, Problem> {
        if s.kind == Kind::Path {
            let b = s.bounds(size);
            return if b[2] > 1e-9 && b[3] > 1e-9 {
                Ok(Self { shape: Shape::Box(b) })
            } else {
                Err(Problem::Flat)
            };
        }
        let [a, b, c, d] = s.points.as_slice() else { return Err(Problem::Crossed) };
        let homography =
            Homography::square_to_quad([a.at, b.at, c.at, d.at]).map_err(|_| Problem::Crossed)?;
        let weight = |u: f64, v: f64| homography.apply_homogeneous([u, v])[2];
        let middle = weight(0.5, 0.5);
        let weights = [weight(0.0, 0.0), weight(1.0, 0.0), weight(1.0, 1.0), weight(0.0, 1.0)];
        // The weight is linear over the square, so its corners bound it.
        if !middle.is_finite() || !weights.iter().all(|w| w / middle > MIN_WEIGHT) {
            return Err(Problem::Crossed);
        }
        Ok(Self {
            shape: Shape::Quad {
                homography,
                middle,
                weights,
                bends: Box::new([a.bend, b.bend, c.bend, d.bend]),
            },
        })
    }

    /// Where the point `uv` of the surface's picture (0 to 1 from its top left) lands, in shares of
    /// the projector's picture.
    pub fn at(&self, uv: [f64; 2]) -> Option<[f64; 2]> {
        self.weighted(uv).map(|(p, _)| p)
    }

    /// The same with the weight of the perspective (1 in the middle).
    ///
    /// A quad's straight edges come from its homography. What the bends add to an edge is carried
    /// inwards, fading out towards the opposite edge (a Coons patch), so each edge lies exactly on
    /// its curve and the picture in between bends along.
    fn weighted(&self, uv: [f64; 2]) -> Option<([f64; 2], f64)> {
        let [u, v] = uv;
        match &self.shape {
            Shape::Box([x, y, w, h]) => Some(([x + u * w, y + v * h], 1.0)),
            Shape::Quad { homography, middle, weights: [w0, w1, w2, w3], bends } => {
                let [top, right, bottom, left] = **bends;
                let [x, y, w] = homography.apply_homogeneous(uv);
                let mut p = [x / w, y / w];
                // How far along its straight edge the perspective puts a share `t` of the picture.
                let along = |t: f64, from: f64, to: f64| t * to / ((1.0 - t) * from + t * to);
                for (bend, t, from, to, share) in [
                    (top, u, w0, w1, 1.0 - v),
                    (right, v, w1, w2, u),
                    (bottom, 1.0 - u, w2, w3, v),
                    (left, 1.0 - v, w3, w0, 1.0 - u),
                ] {
                    if bend.is_some() {
                        let d = bend_at(bend, along(t, *from, *to));
                        p = [p[0] + share * d[0], p[1] + share * d[1]];
                    }
                }
                let w = w / middle;
                (p.iter().all(|v| v.is_finite()) && w > 0.0).then_some((p, w))
            }
        }
    }
}

/// What the node draws of one surface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceMesh {
    /// Positions in the projector's clip space, homogeneous, and the point of the surface's picture
    /// (0 to 1; `part` and `turn` not applied).
    pub vertices: Vec<MeshVertex>,
    /// Triangles that lie inside the outline everywhere, farther from it than the edge reaches.
    pub core: Vec<u32>,
    /// The other triangles, a little beyond the outline. Their pixels measure the distance to it.
    pub edge: Vec<u32>,
    /// The outline in pixels, closed.
    pub outline: Vec<[f32; 2]>,
    /// The same by the squares a pixel finds its nearest pieces in.
    pub near: Near,
}

/// The triangles of `s` in a picture of `size` pixels, with an edge that reaches `band` pixels
/// inwards.
pub fn mesh(s: &Surface, size: (u32, u32), band: f64) -> Result<SurfaceMesh, Problem> {
    let placement = Placement::new(s, size)?;
    let px = [f64::from(size.0.max(1)), f64::from(size.1.max(1))];
    let to_px = |p: [f64; 2]| [p[0] * px[0], p[1] * px[1]];
    let mut out = SurfaceMesh::default();
    let vertex = |p: [f64; 2], w: f64, uv: [f64; 2]| MeshVertex {
        pos: [
            ((p[0] / px[0] * 2.0 - 1.0) * w) as f32,
            ((1.0 - p[1] / px[1] * 2.0) * w) as f32,
            0.0,
            w as f32,
        ],
        uv: uv.map(|v| v as f32),
    };
    // The cells' corners in pixels with their weights and places in the picture, row by row.
    let (mut grid, cols, rows) = (Vec::new(), cells(s, size).0, cells(s, size).1);
    let outline: Vec<[f64; 2]>;
    match &placement.shape {
        Shape::Quad { .. } => {
            for j in 0..=rows {
                for i in 0..=cols {
                    let uv = [i as f64 / cols as f64, j as f64 / rows as f64];
                    let (p, w) = placement.weighted(uv).ok_or(Problem::Crossed)?;
                    grid.push((to_px(p), w, uv));
                }
            }
            outline = rim(cols, rows).filter_map(|i| grid.get(i).map(|g| g.0)).collect();
        }
        Shape::Box([x, y, w, h]) => {
            outline = s.outline(size).into_iter().map(to_px).collect();
            // Only what shows, a little wider than the outline.
            let lo = [x * px[0] - MARGIN, y * px[1] - MARGIN].map(|v| v.max(-MARGIN));
            let hi = [
                ((x + w) * px[0] + MARGIN).min(px[0] + MARGIN),
                ((y + h) * px[1] + MARGIN).min(px[1] + MARGIN),
            ];
            if lo[0] >= hi[0] || lo[1] >= hi[1] {
                return Ok(out);
            }
            for j in 0..=rows {
                for i in 0..=cols {
                    let p = [
                        lo[0] + (hi[0] - lo[0]) * i as f64 / cols as f64,
                        lo[1] + (hi[1] - lo[1]) * j as f64 / rows as f64,
                    ];
                    grid.push((p, 1.0, [(p[0] / px[0] - x) / w, (p[1] / px[1] - y) / h]));
                }
            }
        }
    }
    out.vertices = grid.iter().map(|(p, w, uv)| vertex(*p, *w, *uv)).collect();
    let stride = cols + 1;
    let mut sides = Sides::new(&outline, cols);
    for j in 0..rows {
        for i in 0..cols {
            let a = j * stride + i;
            let corners = [a, a + 1, a + stride + 1, a + stride];
            let [a, b, c, d] = corners.map(|i| i as u32);
            let triangles = [a, b, c, a, c, d];
            if outline.len() <= FEW {
                out.edge.extend(triangles);
                continue;
            }
            let at: Vec<[f64; 2]> = corners.iter().filter_map(|i| grid.get(*i).map(|g| g.0)).collect();
            let middle = at.iter().fold([0.0; 2], |m, p| [m[0] + p[0] / 4.0, m[1] + p[1] / 4.0]);
            let radius = at.iter().map(|p| sub(*p, middle)).map(|d| d[0].hypot(d[1])).fold(0.0, f64::max);
            match sides.of(i, middle, radius + 1.0, radius + band.max(0.0) + 1.0) {
                Side::Inside => out.core.extend(triangles),
                // Nothing shows there.
                Side::Outside => {}
                Side::Edge => out.edge.extend(triangles),
            }
        }
    }
    if matches!(placement.shape, Shape::Quad { .. }) {
        seam(&mut out, &grid, cols, rows, vertex);
    }
    out.outline = outline.iter().map(|p| p.map(|v| v as f32)).collect();
    // The smooth edge needs half a pixel around the outline.
    out.near = Near::new(&out.outline, size, band.max(0.0) + MARGIN);
    Ok(out)
}

/// Where a cell lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// Inside, out of the edge's reach.
    Inside,
    /// Outside, where not even the smooth edge reaches.
    Outside,
    Edge,
}

/// A place whose distance to the outline is known.
#[derive(Clone, Copy)]
struct Known {
    at: [f64; 2],
    distance: f64,
    inside: bool,
}

/// Tells on which side of an outline the cells of a grid lie, asked row by row. Most cells follow
/// from a neighbour: whoever is 50 pixels from the outline is still 30 from it after 20 pixels.
struct Sides<'a> {
    outline: &'a [[f64; 2]],
    /// Per piece its start, its way to the next and 1 / length², so that a cell needs no division.
    pieces: Vec<([f64; 2], [f64; 2], f64)>,
    /// Per column, the last place measured there or taken over from the left.
    known: Vec<Option<Known>>,
    /// The piece that made the last edge cell one. The next one is probably near it too.
    hit: usize,
}

impl<'a> Sides<'a> {
    fn new(outline: &'a [[f64; 2]], cols: usize) -> Self {
        let pieces = outline.iter().zip(outline.iter().cycle().skip(1));
        let pieces = pieces.map(|(a, b)| {
            let e = sub(*b, *a);
            let length2 = e[0] * e[0] + e[1] * e[1];
            (*a, e, if length2 > 0.0 { 1.0 / length2 } else { 0.0 })
        });
        Self { outline, pieces: pieces.collect(), known: vec![None; cols], hit: 0 }
    }

    /// The cell around `p` in column `col`: inside when it is farther than `inner` from the outline,
    /// outside when farther than `outer`, which is not more than `inner`.
    fn of(&mut self, col: usize, p: [f64; 2], outer: f64, inner: f64) -> Side {
        let side = |distance: f64, inside: bool| match inside {
            true if distance > inner => Some(Side::Inside),
            false if distance > outer => Some(Side::Outside),
            _ => None,
        };
        let left = col.checked_sub(1).and_then(|c| self.known.get(c)).copied().flatten();
        for known in [self.known.get(col).copied().flatten(), left].into_iter().flatten() {
            let d = sub(p, known.at);
            // At least this far, and on the same side while that is above 0.
            let least = known.distance - d[0].hypot(d[1]);
            if least > 0.0
                && let Some(side) = side(least, known.inside)
            {
                self.keep(col, known);
                return side;
            }
        }
        let mut nearest = f64::INFINITY;
        let (before, from) = self.pieces.split_at_checked(self.hit).unwrap_or((&[], &self.pieces));
        for (k, (a, e, per_length2)) in (self.hit..).zip(from).chain((0..).zip(before)) {
            let q = sub(p, *a);
            let t = ((q[0] * e[0] + q[1] * e[1]) * per_length2).clamp(0.0, 1.0);
            let r = [q[0] - e[0] * t, q[1] - e[1] * t];
            let d2 = r[0] * r[0] + r[1] * r[1];
            if d2 <= outer * outer {
                self.hit = k;
                return Side::Edge;
            }
            nearest = nearest.min(d2);
        }
        let known = Known { at: p, distance: nearest.sqrt(), inside: inside(self.outline, p) };
        self.keep(col, known);
        side(known.distance, known.inside).unwrap_or(Side::Edge)
    }

    fn keep(&mut self, col: usize, known: Known) {
        if let Some(k) = self.known.get_mut(col) {
            *k = Some(known);
        }
    }
}

/// The squared distance from `p` to the line from `a` to `b`.
pub(super) fn distance2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (e, q) = (sub(b, a), sub(p, a));
    let length2 = e[0] * e[0] + e[1] * e[1];
    let t = if length2 > 0.0 { ((q[0] * e[0] + q[1] * e[1]) / length2).clamp(0.0, 1.0) } else { 0.0 };
    let r = [q[0] - e[0] * t, q[1] - e[1] * t];
    r[0] * r[0] + r[1] * r[1]
}

/// The columns and rows of cells `s` is divided into.
fn cells(s: &Surface, size: (u32, u32)) -> (usize, usize) {
    match s.kind {
        Kind::Quad => {
            let bent = (0..s.points.len()).filter(|k| s.is_bent(*k)).map(|k| s.steps(k, size)).max();
            let n = bent.map_or(1, |n| n.max(BENT_CELLS));
            (n, n)
        }
        Kind::Path => {
            if s.outline(size).len() <= FEW {
                return (1, 1);
            }
            let [_, _, w, h] = s.bounds(size);
            let n = |share: f64, side: u32| {
                ((share.min(1.0) * f64::from(side) / PATH_CELL).ceil() as usize).clamp(1, PATH_CELLS)
            };
            (n(w, size.0), n(h, size.1))
        }
    }
}

/// The grid points along the rim of `cols` x `rows` cells, from the top left along the top edge.
fn rim(cols: usize, rows: usize) -> impl Iterator<Item = usize> {
    let stride = cols + 1;
    (0..cols)
        .chain((0..rows).map(move |j| j * stride + cols))
        .chain((0..cols).map(move |i| rows * stride + cols - i))
        .chain((0..rows).map(move |j| (rows - j) * stride))
}

/// Strips of [`MARGIN`] pixels around a quad, whose pixels show its rim: the outer half of the
/// smooth edge. They come last, so where a hollow bend lays them over the quad, the quad wins. A
/// strong bend can turn a piece of the rim round, so that its strip lies inwards: of a bent quad
/// strips to the other side follow, which show only where nothing else does.
fn seam(
    out: &mut SurfaceMesh,
    grid: &[([f64; 2], f64, [f64; 2])],
    cols: usize,
    rows: usize,
    vertex: impl Fn([f64; 2], f64, [f64; 2]) -> MeshVertex,
) {
    let corner = |i: usize| grid.get(i).map_or([0.0; 2], |g| g.0);
    let stride = cols + 1;
    let corners = [corner(0), corner(cols), corner(rows * stride + cols), corner(rows * stride)];
    // Mirrored quads run the other way round.
    let turn = if area(&corners) < 0.0 { -1.0 } else { 1.0 };
    let rim: Vec<usize> = rim(cols, rows).collect();
    let bent = cols > 1 || rows > 1;
    for turn in [turn, -turn].into_iter().take(if bent { 2 } else { 1 }) {
        for (i, j) in rim.iter().zip(rim.iter().cycle().skip(1)) {
            let (Some(&(a, wa, ua)), Some(&(b, wb, ub))) = (grid.get(*i), grid.get(*j)) else { continue };
            let d = sub(b, a);
            let length = d[0].hypot(d[1]);
            if length < 1e-9 {
                continue;
            }
            let d = d.map(|v| v / length * MARGIN);
            let n = [d[1] * turn, -d[0] * turn];
            let first = out.vertices.len() as u32;
            // A little longer than its piece, so the corners are covered too.
            let (a, b) = (sub(a, d), [b[0] + d[0], b[1] + d[1]]);
            out.vertices.extend([
                vertex(a, wa, ua),
                vertex(b, wb, ub),
                vertex([b[0] + n[0], b[1] + n[1]], wb, ub),
                vertex([a[0] + n[0], a[1] + n[1]], wa, ua),
            ]);
            out.edge.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
    }
}

/// Twice the signed area; positive is clockwise with y down.
fn area(points: &[[f64; 2]]) -> f64 {
    points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum()
}

/// The resolution (across, down) the input of `s` needs so that one of its pixels covers about one
/// pixel of a picture that needs `size` pixels, as a mapper asks of its surface
/// ([`mapping::Mapping::surface_demand`]). `None` when nothing of it is in the picture.
pub fn demand(s: &Surface, size: (u32, u32)) -> Option<[f64; 2]> {
    let placement = Placement::new(s, size).ok()?;
    mapping::demand(|p| placement.at(s.turn.place(p)), s.part, [f64::from(size.0), f64::from(size.1)])
}

/// Width and height of the surface on screen in pixels: of a path its box, of a quad the means of
/// its opposite sides.
pub fn extent(s: &Surface, size: (u32, u32)) -> [f64; 2] {
    let px = |p: [f64; 2]| [p[0] * f64::from(size.0), p[1] * f64::from(size.1)];
    let side = |a: [f64; 2], b: [f64; 2]| {
        let d = sub(px(a), px(b));
        d[0].hypot(d[1])
    };
    match (s.kind, s.points.as_slice()) {
        (Kind::Quad, [a, b, c, d]) => {
            [(side(a.at, b.at) + side(d.at, c.at)) / 2.0, (side(a.at, d.at) + side(b.at, c.at)) / 2.0]
        }
        _ => {
            let [_, _, w, h] = bounds(&s.outline(size));
            px([w, h])
        }
    }
}
