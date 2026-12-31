//! A finer copy of a mesh for a height map to move: many small triangles, and beside each vertex
//! what moves it. All vertices at one position move alike, along one direction and by the height
//! at one place of the picture, so hard edges, seams of the texture coordinates and poles stay
//! closed. Normals and texture coordinates stay each vertex's own: hard edges shade hard, and the
//! texture lies as on the mesh.

use std::collections::HashMap;

use crate::subdivide::{Joined, subdivide};
use crate::{Error, Limits, Mesh, Range, Vertex, cross, sub};

/// A vertex of a [`Relief`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReliefVertex {
    pub vertex: Vertex,
    /// Which way the height moves it; zero where the mesh gives no direction. Unit, but longer at
    /// hard edges ([`reaches`]).
    pub along: [f32; 3],
    /// Where in the picture its height is read.
    pub at: [f32; 2],
    /// How far its neighbours lie from it in the picture, across and down: the picture's detail
    /// below that cannot show in the shape.
    pub step: [f32; 2],
}

/// A mesh made ready to be moved by a height map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Relief {
    pub vertices: Vec<ReliefVertex>,
    pub indices: Vec<u32>,
    /// The mesh's ranges, in its order, over the finer triangles.
    pub ranges: Vec<Range>,
    /// Across and down: the texture coordinates of the whole mesh lie in one repeat of the
    /// picture, so its opposite edges need not mix. [`ReliefVertex::at`] then lies inside that
    /// repeat, never on its border.
    pub one_repeat: [bool; 2],
}

/// Longest [`ReliefVertex::along`]: at a sharp tip the faces would meet far out.
const MOST: f32 = 2.0;

/// Positions closer than this part of the mesh's size count as one: the two sides of a sphere's
/// seam differ by the rounding of a sine.
const SAME: f32 = 1e-6;

/// `mesh` with its triangles split into at most `budget` smaller ones of about even size, ready to
/// be moved. A mesh of more triangles than that is taken as it is. The mesh must be consistent
/// ([`Mesh::check`]).
pub fn relief(mesh: &Mesh, budget: usize) -> Result<Relief, Error> {
    let mut coarse = Mesh {
        vertices: mesh.vertices.clone(),
        indices: mesh.indices.clone(),
        ranges: mesh.ranges.clone(),
        ..Mesh::default()
    };
    weld(&mut coarse);
    let fine = split(&coarse, budget)?.unwrap_or(coarse);
    Ok(dress(&fine))
}

/// Gives positions that nearly coincide the same numbers. Before the split: whether an edge is
/// split, and where, depends on the exact positions of its ends.
fn weld(mesh: &mut Mesh) {
    let Some(b) = mesh.bounds() else { return };
    let size = b.size().into_iter().fold(0.0, f32::max);
    // Far from the origin the numbers themselves are coarser than that.
    let far = b.min.iter().chain(&b.max).fold(0.0f32, |m, v| m.max(v.abs()));
    let near = f64::from((size * SAME).max(far * f32::EPSILON));
    if !(near > 0.0 && near.is_finite()) {
        return;
    }
    // Cells several times as wide as `near`: whatever lies that near is in a position's own cell
    // or, close to its border, in the next one.
    let cell = 8.0 * near;
    let mut kept: HashMap<[i64; 3], Vec<[f32; 3]>> = HashMap::with_capacity(mesh.vertices.len());
    for v in &mut mesh.vertices {
        let p = v.position.map(f64::from);
        let low = p.map(|x| ((x - near) / cell).floor() as i64);
        let high = p.map(|x| ((x + near) / cell).floor() as i64);
        let mut found = None;
        'cells: for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    found = kept.get(&[x, y, z]).and_then(|there| {
                        there
                            .iter()
                            .find(|q| p.iter().zip(*q).all(|(a, b)| (a - f64::from(*b)).abs() <= near))
                    });
                    if found.is_some() {
                        break 'cells;
                    }
                }
            }
        }
        match found {
            Some(q) => v.position = *q,
            None => {
                kept.entry(p.map(|x| (x / cell).floor() as i64)).or_default().push(v.position);
            }
        }
    }
}

/// `mesh` split until its edges are about as long as `budget` triangles over its whole area allow;
/// `None` where it is that fine already.
fn split(mesh: &Mesh, budget: usize) -> Result<Option<Mesh>, Error> {
    if mesh.triangle_count() >= budget {
        return Ok(None);
    }
    let at = |i: u32| mesh.vertices.get(i as usize).map_or([0.0; 3], |v| v.position);
    let length = |v: [f32; 3]| v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    let (mut area, mut longest) = (0.0, 0.0f64);
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(at);
        let (u, v, w) = (sub(b, a), sub(c, a), sub(c, b));
        area += 0.5 * length(cross(u, v));
        longest = longest.max(length(u)).max(length(v)).max(length(w));
    }
    let limits = Limits { max_triangles: budget, ..Limits::default() };
    // Halving a right-angled triangle's longest edge halves its area. At the end that edge is
    // between 1 / sqrt(2) of the limit and the limit, and the triangle's area a quarter of its
    // square. So the shortest limit that can fit the budget is this one.
    let mut edge = (4.0 * area / budget as f64).sqrt();
    let mut grow = 1.19;
    // Slivers need more triangles than their area says; each try that fails stops before it takes
    // the memory.
    while edge > 0.0 && edge.is_finite() && edge < longest {
        match split_to(mesh, longest, edge, &limits) {
            Ok(finer) => return Ok(finer),
            Err(_) => edge *= grow,
        }
        grow = (grow * 1.05f64).min(2.0);
    }
    Ok(None)
}

/// `mesh`, whose longest edge is `longest`, with no edge longer than `edge`. The longest edges are
/// halved first, round by round: halving a triangle's short edges along with its long ones would
/// make slivers.
fn split_to(mesh: &Mesh, longest: f64, edge: f64, limits: &Limits) -> Result<Option<Mesh>, Error> {
    let mut out: Option<Mesh> = None;
    let mut most = longest;
    // An edge halved 30 times is a billionth of the mesh.
    for _ in 0..90 {
        most = (most * 0.75).max(edge);
        match subdivide(out.as_ref().unwrap_or(mesh), 1, Some(most), limits)? {
            Some(finer) => out = Some(finer),
            None if most <= edge => break,
            None => {}
        }
    }
    Ok(out)
}

/// Per position, how long its direction is: at a hard edge as long as it takes to reach the place
/// where the faces meet once each has moved by one, so a box stays a box; 1 on a smooth surface,
/// and where faces turn away from the direction. At most [`MOST`].
fn reaches(mesh: &Mesh, joined: &Joined) -> Vec<f32> {
    let mut least = vec![1.0f32; joined.places()];
    for (v, place) in mesh.vertices.iter().zip(&joined.place) {
        let Some(along) = joined.normal(*place) else { continue };
        let length = v.normal.iter().map(|x| x * x).sum::<f32>().sqrt();
        if let Some(l) = least.get_mut(*place as usize).filter(|_| length > 0.0) {
            *l = l.min(along.iter().zip(v.normal).map(|(a, n)| a * n).sum::<f32>() / length);
        }
    }
    least.into_iter().map(|l| if l > 0.0 { (1.0 / l).min(MOST) } else { 1.0 }).collect()
}

/// What moves each vertex, alike for all at one position.
fn dress(mesh: &Mesh) -> Relief {
    let joined = Joined::of(mesh);
    let reaches = reaches(mesh, &joined);
    // Each vertex's own neighbours in the picture.
    let mut steps = vec![[0.0f32; 2]; mesh.vertices.len()];
    for t in mesh.indices.as_chunks::<3>().0 {
        let uv = t.map(|i| mesh.vertices.get(i as usize).map_or([0.0; 2], |v| v.uv));
        let wide = |k: usize| {
            let of = |p: [f32; 2]| p.get(k).copied().unwrap_or(0.0);
            let [a, b, c] = uv.map(of);
            a.max(b).max(c) - a.min(b).min(c)
        };
        let (across, down) = (wide(0), wide(1));
        for i in t {
            if let Some(s) = steps.get_mut(*i as usize) {
                *s = [s[0].max(across), s[1].max(down)];
            }
        }
    }
    let repeat = [0, 1].map(|k| one_repeat(mesh, k));
    // Per position, what its first vertex says.
    let mut places: Vec<Option<ReliefVertex>> = vec![None; joined.places()];
    let vertices = mesh
        .vertices
        .iter()
        .zip(&joined.place)
        .zip(&steps)
        .map(|((v, place), step)| {
            let own = || {
                let inside = |uv: f32, repeat: Option<(f32, f32)>| {
                    repeat.map_or(uv, |(low, high)| uv.clamp(low, high))
                };
                let at = [inside(v.uv[0], repeat[0]), inside(v.uv[1], repeat[1])];
                // The two sides of a sheet cancel out: it moves as its first side says.
                let reach = reaches.get(*place as usize).copied().unwrap_or(1.0);
                let along = joined.normal(*place).map_or(v.normal, |n| n.map(|x| x * reach));
                ReliefVertex { vertex: *v, along, at, step: *step }
            };
            let first = match places.get_mut(*place as usize) {
                Some(slot) => *slot.get_or_insert_with(own),
                None => own(),
            };
            ReliefVertex { vertex: *v, ..first }
        })
        .collect();
    Relief {
        vertices,
        indices: mesh.indices.clone(),
        ranges: mesh.ranges.clone(),
        one_repeat: repeat.map(|r| r.is_some()),
    }
}

/// Where the texture coordinates `k` of all vertices lie in one repeat of the picture: that repeat,
/// a hair narrower, so that rounding down finds it from its far border too.
fn one_repeat(mesh: &Mesh, k: usize) -> Option<(f32, f32)> {
    let uv = |v: &Vertex| v.uv.get(k).copied().unwrap_or(0.0);
    let (low, high) =
        mesh.vertices.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(uv(v)), h.max(uv(v))));
    const SLACK: f32 = 1e-4;
    let first = (low + SLACK).floor();
    // Far from 0 a texture coordinate holds no place finer than the slack.
    (first.abs() < 512.0 && high <= first + 1.0 + SLACK).then_some((
        first + 0.1 * SLACK * (1.0 + first.abs()),
        first + 1.0 - 0.1 * SLACK * (1.0 + first.abs()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prim;

    fn shapes() -> Vec<(&'static str, Mesh)> {
        let far = prim::moved(prim::sphere(0.5, 24).unwrap(), [1000.0, -20.0, 3.0]);
        vec![
            ("plane", prim::plane([1.0, 1.0]).unwrap()),
            ("box", prim::cuboid([1.0; 3]).unwrap()),
            ("long box", prim::cuboid([20.0, 0.1, 0.2]).unwrap()),
            ("sphere", prim::sphere(0.5, 48).unwrap()),
            ("sphere far away", far),
            ("torus", prim::torus(1.0, 0.3, 32).unwrap()),
            ("cylinder", prim::cylinder(0.5, 2.0, 24, 1).unwrap()),
            ("cone", prim::cone(0.5, 1.0, 16, 1).unwrap()),
            ("disc", prim::disc(0.5, 32, 4).unwrap()),
        ]
    }

    type Key = [u32; 3];

    /// Edges that only one triangle has, by position.
    fn open_edges(r: &Relief, moved: impl Fn(&ReliefVertex) -> [f32; 3]) -> usize {
        let mut edges: HashMap<(Key, Key), i32> = HashMap::new();
        for t in r.indices.as_chunks::<3>().0 {
            let p = t.map(|i| moved(&r.vertices[i as usize]).map(|x| (x + 0.0).to_bits()));
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                if a != b {
                    *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
        }
        edges.values().filter(|n| **n % 2 != 0).count()
    }

    #[test]
    fn a_solid_moved_by_a_rough_picture_stays_closed() {
        // Any function of what the vertices at one position share.
        let moved = |v: &ReliefVertex| {
            let h = 0.2 * ((v.at[0] * 7919.0).sin() * (v.at[1] * 104.7).cos() + v.step[0] * 30.0);
            [0, 1, 2].map(|k| v.vertex.position[k] + h * v.along[k])
        };
        for (name, mesh) in shapes() {
            let r = relief(&mesh, 20_000).unwrap();
            let open = open_edges(&r, moved);
            if matches!(name, "plane" | "disc") {
                // Only the rim.
                assert_eq!(open, open_edges(&r, |v| v.vertex.position), "{name}");
            } else {
                assert_eq!(open, 0, "{name}");
            }
            for v in &r.vertices {
                let length = v.along.iter().map(|x| x * x).sum::<f32>().sqrt();
                assert!((1.0 - 1e-4..=MOST + 1e-4).contains(&length), "{name}: {v:?}");
                if matches!(name, "plane" | "disc" | "sphere" | "torus") {
                    assert!(length < 1.01, "{name}: {v:?}");
                }
            }
        }
    }

    #[test]
    fn the_budget_is_used_and_kept_whatever_the_shape() {
        for (name, mesh) in shapes() {
            for budget in [4096, 65_536] {
                let r = relief(&mesh, budget).unwrap();
                let n = r.indices.len() / 3;
                assert!(n <= budget && n * 3 > budget, "{name}: {n} of {budget}");
                assert_eq!(r.ranges.len(), mesh.ranges.len());
                // Even: the longest edge is not far above that of `n` even triangles.
                let edges = r.indices.as_chunks::<3>().0.iter().flat_map(|t| {
                    let p = t.map(|i| r.vertices[i as usize].vertex.position);
                    [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])]
                });
                let longest = edges.fold(0.0f32, |m, (a, b)| {
                    let d = sub(a, b);
                    m.max((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt())
                });
                let area: f32 = mesh
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| {
                        let p = t.map(|i| mesh.vertices[i as usize].position);
                        let c = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                        0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()
                    })
                    .sum();
                let even = (4.0 * area / n as f32).sqrt();
                // A long thin rectangle's two triangles are slivers, whose halves stay slivers.
                let most = if name == "long box" { 4.5 } else { 2.0 };
                assert!(longest < most * even, "{name}: {longest} against {even}");
            }
        }
    }

    #[test]
    fn a_fine_mesh_is_not_split_and_the_shading_data_stay() {
        let mesh = prim::sphere(0.5, 48).unwrap();
        let r = relief(&mesh, 100).unwrap();
        assert_eq!(r.indices, mesh.indices);
        for (a, b) in r.vertices.iter().zip(&mesh.vertices) {
            assert_eq!((a.vertex.normal, a.vertex.uv), (b.normal, b.uv));
        }
        // A box's edges keep the normals of both faces, and move along one direction.
        let r = relief(&prim::cuboid([1.0; 3]).unwrap(), 4096).unwrap();
        let on_edge = r.vertices.iter().filter(|v| {
            let p = v.vertex.position;
            p[0] == 0.5 && p[1] == -0.5 && p[2].abs() < 0.4
        });
        let normals: Vec<[f32; 3]> = on_edge
            .map(|v| {
                let d = v.along;
                assert!((d[0] - 1.0).abs() < 1e-4 && (d[1] + 1.0).abs() < 1e-4, "{d:?}");
                v.vertex.normal
            })
            .collect();
        assert!(normals.contains(&[1.0, 0.0, 0.0]) && normals.contains(&[0.0, -1.0, 0.0]));
        assert_eq!(r.one_repeat, [true, true]);
    }

    #[test]
    fn a_box_moved_evenly_is_a_larger_box() {
        let r = relief(&prim::cuboid([1.0; 3]).unwrap(), 4096).unwrap();
        for v in &r.vertices {
            let p = [0, 1, 2].map(|k| v.vertex.position[k] + 0.2 * v.along[k]);
            let far = p.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!((far - 0.7).abs() < 1e-4, "{v:?}");
        }
    }

    #[test]
    fn heights_are_read_inside_the_repeat_the_mesh_lies_in() {
        let with = |scale: f32, offset: f32| {
            let mut m = prim::plane([1.0, 1.0]).unwrap();
            for v in &mut m.vertices {
                v.uv = v.uv.map(|x| x * scale + offset);
            }
            relief(&m, 1000).unwrap()
        };
        for offset in [0.0, 3.0, -2.0] {
            let r = with(1.0, offset);
            assert_eq!(r.one_repeat, [true, true]);
            assert!(r.vertices.iter().all(|v| v.at.iter().all(|x| x.floor() == offset)), "{offset}");
        }
        // Several repeats, or one across a border: the picture goes on there.
        assert_eq!(with(3.0, 0.0).one_repeat, [false, false]);
        assert_eq!(with(1.0, 0.5).one_repeat, [false, false]);
        assert_eq!(with(0.3, 7.3).one_repeat, [true, true]);
    }

    /// `cargo test --release -p penumbra-mesh split_time -- --ignored --nocapture`
    #[test]
    #[ignore = "prints timings"]
    fn split_time() {
        for (name, mesh) in shapes() {
            for budget in [1 << 14, 1 << 16, 1 << 18, 1 << 20] {
                let start = std::time::Instant::now();
                let r = relief(&mesh, budget).unwrap();
                let ms = start.elapsed().as_secs_f64() * 1e3;
                let mib = (r.vertices.len() * 60 + r.indices.len() * 4) as f64 / f64::from(1 << 20);
                println!("{name}: {budget}: {} triangles, {ms:.1} ms, {mib:.1} MiB", r.indices.len() / 3);
            }
        }
    }
}
