//! Splits a mesh's triangles into smaller ones without changing its surface: for displacement,
//! which moves only the vertices that are there.
//!
//! No cracks: whether an edge is split depends only on the positions of its two ends, and its
//! middle is computed the same from either side. Two triangles that share an edge by position
//! therefore split it alike, also where they have vertices of their own (a seam in the texture
//! coordinates, a hard edge).

use std::collections::HashMap;

use crate::{Error, Limits, Mesh, Range, Vertex, cross, face_normal, normalize, sub};

/// Most times [`subdivide`] halves an edge.
pub const MAX_LEVELS: u32 = 10;

/// `mesh` with its edges halved up to `levels` times: every edge, a triangle making four each
/// time, or with `max_edge` only the edges longer than that. Positions, normals and texture
/// coordinates in between are blended; parts, materials, images and the order of the triangles
/// stay, and so do the marks for edges inside polygons: an edge that is new inside a triangle is
/// marked where the mesh has marks. `None` when there is nothing to split.
///
/// More triangles or vertices than `limits` allow is an error, found before the memory for them
/// is taken.
pub fn subdivide(
    mesh: &Mesh,
    levels: u32,
    max_edge: Option<f64>,
    limits: &Limits,
) -> Result<Option<Mesh>, Error> {
    let levels = levels.min(MAX_LEVELS);
    if max_edge.is_none() {
        // The end is known from the start, so nothing is split in vain.
        fits((mesh.triangle_count() as u64) << (2 * levels), limits)?;
    }
    let mut out: Option<Mesh> = None;
    for _ in 0..levels {
        match split_once(out.as_ref().unwrap_or(mesh), max_edge, limits)? {
            Some(finer) => out = Some(finer),
            None => break,
        }
    }
    Ok(out)
}

fn fits(triangles: u64, limits: &Limits) -> Result<(), Error> {
    if triangles > limits.max_triangles as u64 {
        return Err(Error::new(format!(
            "splitting makes at least {triangles} triangles, more than the {} that fit: lower `levels` or raise `max_edge`",
            limits.max_triangles
        )));
    }
    Ok(())
}

/// One round: every edge to split is halved once.
fn split_once(mesh: &Mesh, max_edge: Option<f64>, limits: &Limits) -> Result<Option<Mesh>, Error> {
    let vertex = |i: u32| mesh.vertices.get(i as usize).copied().unwrap_or_default();
    let split = |a: u32, b: u32| match max_edge {
        None => true,
        Some(longest) => {
            let (a, b) = (vertex(a).position, vertex(b).position);
            let square = |k: usize| {
                let at = |p: [f32; 3]| p.get(k).copied().map_or(0.0, f64::from);
                (at(a) - at(b)).powi(2)
            };
            square(0) + square(1) + square(2) > longest * longest
        }
    };
    // Per triangle, which edges are split: bit k is the edge opposite corner k.
    let cuts: Vec<u8> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[a, b, c]| {
            u8::from(split(*b, *c)) | u8::from(split(*c, *a)) << 1 | u8::from(split(*a, *b)) << 2
        })
        .collect();
    let halves: u64 = cuts.iter().map(|c| u64::from(c.count_ones())).sum();
    if halves == 0 {
        return Ok(None);
    }
    let triangles = cuts.len() as u64 + halves;
    fits(triangles, limits)?;
    let marked = mesh.inner_edges.len() == cuts.len();
    let mut out = Mesh {
        vertices: mesh.vertices.clone(),
        indices: Vec::with_capacity(triangles as usize * 3),
        ranges: Vec::with_capacity(mesh.ranges.len()),
        parts: mesh.parts.clone(),
        materials: mesh.materials.clone(),
        images: mesh.images.clone(),
        inner_edges: Vec::with_capacity(if marked { triangles as usize } else { 0 }),
    };
    // The vertex in the middle of an edge, by the edge's two vertices.
    let mut middles: HashMap<(u32, u32), u32> = HashMap::with_capacity(halves as usize / 2);
    let mut middle = |vertices: &mut Vec<Vertex>, a: u32, b: u32| -> Result<u32, Error> {
        let key = (a.min(b), a.max(b));
        if let Some(m) = middles.get(&key) {
            return Ok(*m);
        }
        if vertices.len() >= limits.max_vertices {
            return Err(Error::new(format!(
                "splitting makes more than {} vertices: lower `levels` or raise `max_edge`",
                limits.max_vertices
            )));
        }
        let id = vertices.len() as u32;
        vertices.push(between(&vertex(key.0), &vertex(key.1)));
        middles.insert(key, id);
        Ok(id)
    };
    let mut each = mesh.indices.as_chunks::<3>().0.iter().zip(&cuts).enumerate();
    for r in &mesh.ranges {
        let first = out.indices.len() as u32;
        for (t, (corners, cut)) in each.by_ref().take(r.count as usize / 3) {
            // The triangle's corners, then the middles of the edges opposite them.
            let [a, b, c] = *corners;
            let mut halved = |k: u8, a: u32, b: u32| {
                if cut & (1 << k) != 0 { middle(&mut out.vertices, a, b) } else { Ok(0) }
            };
            let ids = [a, b, c, halved(0, b, c)?, halved(1, c, a)?, halved(2, a, b)?];
            let id = |p: usize| ids.get(p).copied().unwrap_or(0);
            let marks = mesh.inner_edges.get(t).copied().unwrap_or(0);
            let (pieces, count) = pieces(*cut, |a, b| {
                let (a, b) = (out.vertices.get(id(a) as usize), out.vertices.get(id(b) as usize));
                a.zip(b).map_or(0.0, |(a, b)| {
                    let d = sub(a.position, b.position);
                    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
                })
            });
            for piece in pieces.iter().take(count) {
                out.indices.extend(piece.map(id));
                if marked {
                    out.inner_edges.push(marks_of(*piece, marks));
                }
            }
        }
        out.ranges.push(Range { first, count: out.indices.len() as u32 - first, ..*r });
    }
    Ok(Some(out))
}

/// The vertex halfway between `a` and `b`; the same whichever comes first, up to the normal where
/// the two are opposite and none lies between them.
fn between(a: &Vertex, b: &Vertex) -> Vertex {
    // Halved before they are added, so large coordinates stay finite.
    let half = |a: f32, b: f32| 0.5 * a + 0.5 * b;
    let half3 = |a: [f32; 3], b: [f32; 3]| [half(a[0], b[0]), half(a[1], b[1]), half(a[2], b[2])];
    let normal = half3(a.normal, b.normal);
    let long = normal.iter().any(|n| n.abs() > 1e-6);
    Vertex {
        position: half3(a.position, b.position),
        normal: if long { normalize(normal) } else { a.normal },
        uv: [half(a.uv[0], b.uv[0]), half(a.uv[1], b.uv[1])],
    }
}

/// The triangles a triangle with the edges `cut` split falls into, turned as it is, and how many
/// they are. A number below 3 is a corner, 3 + k the middle of the edge opposite corner k.
/// `length` compares the two ways to cut the four-sided rest where two edges are split.
fn pieces(cut: u8, length: impl Fn(usize, usize) -> f32) -> ([[usize; 3]; 4], usize) {
    let none = [0; 3];
    // The corner `cut` singles out, and the two after it.
    let from = |k: usize| (k, (k + 1) % 3, (k + 2) % 3);
    match cut & 0b111 {
        0 => ([[0, 1, 2], none, none, none], 1),
        0b111 => ([[0, 5, 4], [5, 1, 3], [4, 3, 2], [3, 4, 5]], 4),
        one @ (0b001 | 0b010 | 0b100) => {
            let (a, b, c) = from(one.trailing_zeros() as usize);
            ([[a, b, 3 + a], [a, 3 + a, c], none, none], 2)
        }
        two => {
            let (a, b, c) = from((!two).trailing_zeros() as usize);
            let (ab, ac) = (3 + c, 3 + b);
            let tip = [a, ab, ac];
            if length(b, ac) <= length(ab, c) {
                ([tip, [ab, b, ac], [b, c, ac], none], 3)
            } else {
                ([tip, [ab, b, c], [ab, c, ac], none], 3)
            }
        }
    }
}

/// The marks of a piece ([`pieces`]) of a triangle marked `marks`: a piece's edge on one of the
/// triangle's edges keeps that one's mark, any other lies inside.
fn marks_of(piece: [usize; 3], marks: u8) -> u8 {
    // Whether a point of the triangle lies on the edge opposite corner k.
    let on = |p: usize, k: usize| p == 3 + k || (p < 3 && p != k);
    let [a, b, c] = piece;
    let mut out = 0;
    for (bit, (p, q)) in [(b, c), (c, a), (a, b)].into_iter().enumerate() {
        let inside = (0..3).find(|k| on(p, *k) && on(q, *k)).is_none_or(|k| marks & (1 << k) != 0);
        out |= u8::from(inside) << bit;
    }
    out
}

/// Gives all vertices at one position the same normal: the average of the corners there, weighted
/// by their angles. A surface moved along these normals stays closed at hard edges, and what was
/// flat or smooth away from them shades as before. A corner without a normal counts with its
/// triangle's. Where the normals cancel out (the two sides of a sheet) they stay.
pub fn join_normals(mesh: &mut Mesh) {
    let joined = Joined::of(mesh);
    for (v, p) in mesh.vertices.iter_mut().zip(&joined.place) {
        if let Some(n) = joined.normal(*p) {
            v.normal = n;
        }
    }
}

/// The positions of a mesh, each once, and the normals of the corners there added up.
pub(crate) struct Joined {
    /// Per vertex, the number of its position.
    pub(crate) place: Vec<u32>,
    /// Per position, the sum of the corners' normals times their angles, and that of the angles.
    sums: Vec<([f64; 3], f64)>,
}

impl Joined {
    pub(crate) fn of(mesh: &Mesh) -> Self {
        let mut places: HashMap<[u32; 3], u32> = HashMap::with_capacity(mesh.vertices.len());
        let place: Vec<u32> = mesh
            .vertices
            .iter()
            .map(|v| {
                let next = places.len() as u32;
                // Adding 0 turns -0 into 0.
                *places.entry(v.position.map(|x| (x + 0.0).to_bits())).or_insert(next)
            })
            .collect();
        let mut sums = vec![([0.0f64; 3], 0.0f64); places.len()];
        drop(places);
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.vertices.get(i as usize).copied().unwrap_or_default());
            let face = face_normal([a.position, b.position, c.position]);
            for (i, v, next, last) in [(t[0], a, b, c), (t[1], b, c, a), (t[2], c, a, b)] {
                let (u, w) =
                    (normalize(sub(next.position, v.position)), normalize(sub(last.position, v.position)));
                let across = cross(u, w);
                let across = (across[0] * across[0] + across[1] * across[1] + across[2] * across[2]).sqrt();
                let angle = f64::from(across.atan2(u[0] * w[0] + u[1] * w[1] + u[2] * w[2]));
                let normal = if v.normal == [0.0; 3] { face } else { v.normal };
                let Some((sum, weight)) = place.get(i as usize).and_then(|p| sums.get_mut(*p as usize))
                else {
                    continue;
                };
                for (s, n) in sum.iter_mut().zip(normal) {
                    *s += f64::from(n) * angle;
                }
                *weight += angle;
            }
        }
        Self { place, sums }
    }

    /// How many different positions there are.
    pub(crate) fn places(&self) -> usize {
        self.sums.len()
    }

    /// The average normal at position number `place`, unit; `None` where the normals cancel out.
    pub(crate) fn normal(&self, place: u32) -> Option<[f32; 3]> {
        let (sum, weight) = self.sums.get(place as usize)?;
        let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        (length > 1e-4 * weight).then(|| sum.map(|s| (s / length) as f32))
    }
}
