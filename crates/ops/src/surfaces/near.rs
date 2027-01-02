//! Which pieces of an outline a pixel near it has to look at. The picture is cut into squares,
//! finer where the outline is dense, and each square lists the pieces that can be the nearest to one
//! of its pixels. So a pixel measures its distance to a few pieces, not to all of them, and the cost
//! of an outline of thousands of points stays near that of a plain quad.

use super::mesh::distance2;

/// A square with no more pieces than this is not cut further.
const FEW: usize = 8;
/// Squares of this side, in pixels, are not cut further.
const SMALL: f64 = 16.0;
/// Most pieces all squares of one outline list together (16 bytes each). Past it the smallest
/// square grows.
const MOST: usize = 1 << 18;
/// How far beyond its border a square is good for, in pixels: the shader finds the square of a
/// pixel in 32-bit floats.
const SLACK: f64 = 0.05;
/// The x of a piece that only counts for which side of the outline a pixel is on.
const FAR: f32 = 1e9;
/// Marks a square that is cut into four.
const CUT: u32 = 1 << 31;

/// The squares over an outline, as surfaces.wgsl walks them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Near {
    /// The top left corner of the whole, in pixels.
    pub origin: [f32; 2],
    /// Its side.
    pub side: f32,
    /// The squares, the whole one first. One that is cut: the index of its four parts (top left,
    /// top right, bottom left, bottom right) and the highest bit. Another: its first piece, and
    /// twice the number of pieces plus 1 where a pixel without any is inside.
    pub nodes: Vec<[u32; 2]>,
    /// Pieces from one point to another.
    pub pieces: Vec<[f32; 4]>,
}

/// What a square has to know of a piece of the outline.
#[derive(Clone, Copy)]
enum Piece {
    /// Near enough to be measured.
    Line([f32; 2], [f32; 2]),
    /// Somewhere to the right, from one y to another: a ray to the right crosses it.
    Right(f32, f32),
}

#[derive(Clone, Copy)]
struct Square {
    at: [f64; 2],
    side: f64,
}

/// What holds for all squares of one outline.
struct Rules {
    /// Distances up to this stay exact.
    reach: f64,
    /// Squares of this side are not cut further.
    small: f64,
    /// The right and lower end of what shows.
    end: [f64; 2],
}

/// The pieces that matter in one square, and whether a pixel that crosses none of them is inside.
#[derive(Default)]
struct List {
    pieces: Vec<Piece>,
    inside: bool,
}

impl List {
    /// Adds what lies to the right of the square, which spans `top` to `bottom`: nothing when it
    /// passes above or below, a change of side when it spans all of the square.
    fn right(&mut self, run: Option<(f32, f32)>, top: f64, bottom: f64) {
        let Some((a, b)) = run else { return };
        // The shader asks `y > pixel.y` of both ends.
        let over = |y: f32| f64::from(y) <= top;
        let under = |y: f32| f64::from(y) > bottom;
        if (over(a) && over(b)) || (under(a) && under(b)) {
            return;
        }
        if (over(a) && under(b)) || (under(a) && over(b)) {
            self.inside = !self.inside;
        } else {
            self.pieces.push(Piece::Right(a, b));
        }
    }
}

/// The list of `square` from the list `from` of a square around it. Distances up to `reach` stay
/// exact.
fn list(from: &List, square: Square, reach: f64) -> List {
    let half = square.side / 2.0;
    let middle = [square.at[0] + half, square.at[1] + half];
    let (top, bottom) = (square.at[1] - SLACK, square.at[1] + square.side + SLACK);
    let radius = (half + SLACK) * std::f64::consts::SQRT_2;
    let far: Vec<f64> = from
        .pieces
        .iter()
        .map(|p| match p {
            Piece::Line(a, b) => distance2(middle, a.map(f64::from), b.map(f64::from)),
            Piece::Right(..) => f64::INFINITY,
        })
        .collect();
    let nearest = far.iter().copied().fold(f64::INFINITY, f64::min).sqrt();
    // A piece farther from the middle than this is nowhere in the square the nearest one.
    let cut = (nearest + 2.0 * radius).min(reach + radius) + SLACK;
    let cut2 = cut * cut;
    let mut out = List { pieces: Vec::new(), inside: from.inside };
    // Pieces to the right that hang together count as one, from the first y to the last.
    let mut run: Option<(f32, f32)> = None;
    for (piece, far) in from.pieces.iter().zip(far) {
        let (ya, yb) = match *piece {
            Piece::Line(..) if far <= cut2 => {
                out.right(run.take(), top, bottom);
                out.pieces.push(*piece);
                continue;
            }
            Piece::Right(ya, yb) => (ya, yb),
            Piece::Line(a, b) => {
                // It does not touch the square, so over the square's height it lies on one side.
                if a[1] == b[1] {
                    // No ray to the right crosses it.
                    continue;
                }
                let (ya, yb) = (f64::from(a[1]), f64::from(b[1]));
                let (from, to) = (ya.min(yb).max(top), ya.max(yb).min(bottom));
                if from < to {
                    let t = ((from + to) / 2.0 - ya) / (yb - ya);
                    let x = f64::from(a[0]) + (f64::from(b[0]) - f64::from(a[0])) * t;
                    if x < middle[0] {
                        continue;
                    }
                }
                (a[1], b[1])
            }
        };
        run = match run {
            Some((first, last)) if last == ya => Some((first, yb)),
            _ => {
                out.right(run, top, bottom);
                Some((ya, yb))
            }
        };
    }
    out.right(run, top, bottom);
    out
}

impl Near {
    /// The squares over the closed `outline` in a picture of `size` pixels. Distances up to `reach`
    /// pixels inwards and 2 outwards are exact, larger ones at least as large as that.
    pub fn new(outline: &[[f32; 2]], size: (u32, u32), reach: f64) -> Self {
        // What shows, and a little around it.
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in outline {
            let p = p.map(f64::from);
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let at = lo.map(|v| v.max(0.0).floor() - 2.0);
        let end = [hi[0].min(f64::from(size.0)) + 2.0, hi[1].min(f64::from(size.1)) + 2.0];
        let wide = (end[0] - at[0]).max(end[1] - at[1]);
        if !wide.is_finite() || end[0] <= at[0] || end[1] <= at[1] {
            return Self { side: 1.0, nodes: vec![[0, 0]], ..Self::default() };
        }
        let mut side = SMALL;
        while side < wide {
            side *= 2.0;
        }
        let whole = Square { at, side };
        let ends = outline.iter().zip(outline.iter().cycle().skip(1));
        let all = List { pieces: ends.map(|(a, b)| Piece::Line(*a, *b)).collect(), inside: false };
        let all = list(&all, whole, reach);
        let mut rules = Rules { reach, small: SMALL, end };
        loop {
            let mut out = Self {
                origin: at.map(|v| v as f32),
                side: side as f32,
                nodes: vec![[0, 0]],
                ..Self::default()
            };
            if out.fill(0, &all, whole, &rules) || rules.small >= side {
                return out;
            }
            rules.small *= 2.0;
        }
    }

    /// Writes the square at `node` and its parts. False when the lists grew past [`MOST`].
    fn fill(&mut self, node: usize, list: &List, square: Square, rules: &Rules) -> bool {
        if square.at[0] >= rules.end[0] || square.at[1] >= rules.end[1] {
            // No pixel lies here. Its value stays that of an empty square.
            return true;
        }
        let first = self.nodes.len() as u32;
        let cut = list.pieces.len() > FEW && square.side > rules.small;
        let value = if cut {
            [first, CUT]
        } else {
            let first = self.pieces.len() as u32;
            self.pieces.extend(list.pieces.iter().map(|p| match *p {
                Piece::Line(a, b) => [a[0], a[1], b[0], b[1]],
                Piece::Right(a, b) => [FAR, a, FAR, b],
            }));
            [first, list.pieces.len() as u32 * 2 + u32::from(list.inside)]
        };
        if let Some(n) = self.nodes.get_mut(node) {
            *n = value;
        }
        if !cut {
            return self.pieces.len() <= MOST;
        }
        self.nodes.extend([[0, 0]; 4]);
        let side = square.side / 2.0;
        [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]].iter().enumerate().all(|(i, [x, y])| {
            let part = Square { at: [square.at[0] + x * side, square.at[1] + y * side], side };
            self.fill(first as usize + i, &self::list(list, part, rules.reach), part, rules)
        })
    }

    /// How far `p` is inside the outline (negative outside), as surfaces.wgsl finds it, and how many
    /// pieces that took.
    #[cfg(test)]
    pub fn depth(&self, p: [f32; 2]) -> (f32, usize) {
        let mut q = [(p[0] - self.origin[0]) / self.side, (p[1] - self.origin[1]) / self.side];
        if q.iter().any(|v| !(0.0..1.0).contains(v)) {
            return (-1e9, 0);
        }
        let mut node = self.nodes[0];
        while node[1] & CUT != 0 {
            let c = q.map(|v| u32::from(v >= 0.5));
            q = [q[0] * 2.0 - c[0] as f32, q[1] * 2.0 - c[1] as f32];
            node = self.nodes[(node[0] + c[0] + 2 * c[1]) as usize];
        }
        let n = (node[1] >> 1) as usize;
        let (mut d2, mut inside) = (1e18f32, node[1] & 1 != 0);
        for [ax, ay, bx, by] in &self.pieces[node[0] as usize..][..n] {
            let (e, q) = ([bx - ax, by - ay], [p[0] - ax, p[1] - ay]);
            let t = ((q[0] * e[0] + q[1] * e[1]) / (e[0] * e[0] + e[1] * e[1]).max(1e-12)).clamp(0.0, 1.0);
            let r = [q[0] - e[0] * t, q[1] - e[1] * t];
            d2 = d2.min(r[0] * r[0] + r[1] * r[1]);
            if (*ay > p[1]) != (*by > p[1]) && p[0] < ax + (p[1] - ay) / (by - ay) * (bx - ax) {
                inside = !inside;
            }
        }
        (if inside { d2.sqrt() } else { -d2.sqrt() }, n)
    }
}
