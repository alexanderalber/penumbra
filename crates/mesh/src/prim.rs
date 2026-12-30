//! Primitives: a box, a UV sphere, a plane (whole or split into a grid), a cylinder, a cone, a
//! torus and a disc. Each is one part named after it, with normals and texture coordinates (origin
//! top left). World z is up; the front is
//! -y (seen from a viewer standing at -y looking towards +y).

use crate::{Builder, Error, Limits, Mesh, Vertex};

/// Most segments around a sphere.
pub const MAX_SEGMENTS: u32 = 1024;

/// A box centred on the origin, `size` along x, y, z. Each face has the whole texture: the
/// sides upright (z up), going round like a label; the top seen from above with its upper edge
/// at +y, the bottom seen from below.
pub fn cuboid(size: [f32; 3]) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("box")?;
    let h = size.map(|s| 0.5 * s);
    // (normal, right, up) per face, seen from outside; right x up = normal.
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]),
    ];
    for (n, r, u) in faces {
        let corner = |s: f32, t: f32| -> [f32; 3] {
            [
                (n[0] + s * r[0] + t * u[0]) * h[0],
                (n[1] + s * r[1] + t * u[1]) * h[1],
                (n[2] + s * r[2] + t * u[2]) * h[2],
            ]
        };
        let mut ids = [0u32; 4];
        for (id, (s, t)) in ids.iter_mut().zip([(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]) {
            *id = b.vertex(Vertex {
                position: corner(s, t),
                normal: n,
                uv: [0.5 * (s + 1.0), 0.5 * (1.0 - t)],
            })?;
        }
        let [a, c1, c2, d] = ids;
        // Counter-clockwise seen from outside: top left, bottom left, bottom right.
        b.triangle([a, d, c2], part, 0)?;
        b.triangle([a, c2, c1], part, 0)?;
    }
    Ok(b.finish())
}

/// A UV sphere around the origin: `segments` around (at least 3), half as many rings. The
/// texture wraps around once, its top at the north pole (+z), its middle (u = 0.5) facing -y.
pub fn sphere(radius: f32, segments: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("sphere")?;
    let seg = segments.clamp(3, MAX_SEGMENTS);
    let rings = (seg / 2).max(2);
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        for s in 0..=seg {
            let u = s as f32 / seg as f32;
            let phi = u * std::f32::consts::TAU;
            // u = 0 faces +y, going round towards +x (counter-clockwise seen from outside).
            let n = [-theta.sin() * phi.sin(), theta.sin() * phi.cos(), theta.cos()];
            b.vertex(Vertex { position: n.map(|c| c * radius), normal: n, uv: [u, v] })?;
        }
    }
    let row = seg + 1;
    for r in 0..rings {
        for s in 0..seg {
            let a = r * row + s;
            let c = a + row;
            if r > 0 {
                b.triangle([a, c, a + 1], part, 0)?;
            }
            if r + 1 < rings {
                b.triangle([a + 1, c, c + 1], part, 0)?;
            }
        }
    }
    Ok(b.finish())
}

/// An upright rectangle in the xz plane facing -y, `size[0]` wide (x) and `size[1]` high (z),
/// centred on the origin: a wall seen from the front, the texture upright.
pub fn plane(size: [f32; 2]) -> Result<Mesh, Error> {
    grid(size, 1)
}

/// Most cells along each side of a [`grid`].
pub const MAX_CELLS: u32 = 1024;

/// [`plane`] split into `cells` by `cells` quads (1 to [`MAX_CELLS`]), the texture over the
/// whole. Each quad's diagonal is marked as inside its polygon, so a wireframe draws the grid's
/// lines, not its triangles.
pub fn grid(size: [f32; 2], cells: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("plane")?;
    let [w, h] = size;
    let n = cells.clamp(1, MAX_CELLS);
    let normal = [0.0, -1.0, 0.0];
    let row = n + 1;
    for j in 0..=n {
        let v = j as f32 / n as f32;
        for i in 0..=n {
            let u = i as f32 / n as f32;
            b.vertex(Vertex { position: [(u - 0.5) * w, 0.0, (0.5 - v) * h], normal, uv: [u, v] })?;
        }
    }
    for j in 0..n {
        for i in 0..n {
            let a = j * row + i;
            let (c1, d) = (a + 1, a + row);
            let c2 = d + 1;
            // Counter-clockwise seen from the front; the diagonal a-c2 lies opposite d, then c1.
            b.triangle([a, d, c2], part, 0)?;
            b.inner_edges(0b010);
            b.triangle([a, c2, c1], part, 0)?;
            b.inner_edges(0b100);
        }
    }
    Ok(b.finish())
}

/// A point per step around a circle of radius 1 and the first one again, counter-clockwise seen
/// from +z, starting at +y as [`sphere`] does. The last is the first to the bit, so what is built
/// on it closes without a gap.
fn circle(segments: u32) -> Vec<[f32; 2]> {
    let seg = segments.clamp(3, MAX_SEGMENTS);
    (0..=seg)
        .map(|s| {
            let phi = (s % seg) as f32 / seg as f32 * std::f32::consts::TAU;
            [0.0 - phi.sin(), phi.cos()]
        })
        .collect()
}

/// The triangles between `rows + 1` rows of `columns + 1` vertices each, from vertex `first` on,
/// the rows running down and the columns to the right seen from outside. Diagonals are marked as
/// inside their quad.
fn quads(b: &mut Builder<'_>, part: u32, first: u32, columns: u32, rows: u32) -> Result<(), Error> {
    for j in 0..rows {
        for i in 0..columns {
            let a = first + j * (columns + 1) + i;
            let d = a + columns + 1;
            b.triangle([a, d, d + 1], part, 0)?;
            b.inner_edges(0b010);
            b.triangle([a, d + 1, a + 1], part, 0)?;
            b.inner_edges(0b100);
        }
    }
    Ok(())
}

/// A flat round face of `radius` around `normal * offset`, its outline through the points `ring`
/// (counter-clockwise in the axes `right` and `up`, the last one the first again), split into
/// `rings` rings. The texture lies over it whole, as over a square around it. A wireframe draws
/// the rings and spokes, for one ring only the outline.
fn round_face(
    b: &mut Builder<'_>,
    part: u32,
    ring: &[[f32; 2]],
    rings: u32,
    radius: f32,
    offset: f32,
    [right, up, normal]: [[f32; 3]; 3],
) -> Result<(), Error> {
    let seg = ring.len().saturating_sub(1) as u32;
    let mut vertex = |[x, y]: [f32; 2], share: f32| {
        let (px, py) = (x * radius * share, y * radius * share);
        let at = |n: f32, r: f32, u: f32| n * offset + r * px + u * py;
        b.vertex(Vertex {
            position: [
                at(normal[0], right[0], up[0]),
                at(normal[1], right[1], up[1]),
                at(normal[2], right[2], up[2]),
            ],
            normal,
            uv: [0.5 + 0.5 * x * share, 0.5 - 0.5 * y * share],
        })
    };
    let middle = vertex([0.0; 2], 0.0)?;
    for r in 1..=rings {
        for p in ring.iter().take(seg as usize) {
            vertex(*p, r as f32 / rings as f32)?;
        }
    }
    for s in 0..seg {
        let next = (s + 1) % seg;
        b.triangle([middle, middle + 1 + s, middle + 1 + next], part, 0)?;
        if rings == 1 {
            b.inner_edges(0b110);
        }
        for r in 1..rings {
            let inner = middle + 1 + (r - 1) * seg;
            let outer = inner + seg;
            b.triangle([inner + s, outer + s, outer + next], part, 0)?;
            b.inner_edges(0b010);
            b.triangle([inner + s, outer + next, inner + next], part, 0)?;
            b.inner_edges(0b100);
        }
    }
    Ok(())
}

/// The axes of a face seen from above and from below, as [`cuboid`] turns its textures there, and
/// of one seen from the front.
const TOP: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const BOTTOM: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
const FRONT: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]];

/// `ring` as it looks from below: the same points, counter-clockwise in the axes [`BOTTOM`].
fn from_below(ring: &[[f32; 2]]) -> Vec<[f32; 2]> {
    ring.iter().rev().map(|[x, y]| [*x, 0.0 - y]).collect()
}

/// Refuses a shape past the [`Limits`] before any of it is built.
fn reserve(b: &mut Builder<'_>, vertices: u32, triangles: u32) -> Result<(), Error> {
    b.reserve_vertices(vertices as usize)?;
    b.reserve_triangles(triangles as usize)
}

/// An upright cylinder with both ends closed, `height` along z, centred on the origin:
/// `segments` around (at least 3), `cells` rows along the height and as many rings across each
/// end. The texture wraps around the side once as around a [`sphere`], its middle facing -y; each
/// end shows it whole, turned as on a [`cuboid`].
pub fn cylinder(radius: f32, height: f32, segments: u32, cells: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("cylinder")?;
    let ring = circle(segments);
    let (seg, rows) = (ring.len() as u32 - 1, cells.clamp(1, MAX_CELLS));
    reserve(&mut b, (seg + 1) * (rows + 1) + 2 * (seg * rows + 1), seg * (2 * rows + 2 * (2 * rows - 1)))?;
    for j in 0..=rows {
        let v = j as f32 / rows as f32;
        for (s, [x, y]) in ring.iter().enumerate() {
            b.vertex(Vertex {
                position: [x * radius, y * radius, (0.5 - v) * height],
                normal: [*x, *y, 0.0],
                uv: [s as f32 / seg as f32, v],
            })?;
        }
    }
    quads(&mut b, part, 0, seg, rows)?;
    round_face(&mut b, part, &ring, rows, radius, 0.5 * height, TOP)?;
    round_face(&mut b, part, &from_below(&ring), rows, radius, 0.5 * height, BOTTOM)?;
    Ok(b.finish())
}

/// An upright cone with its base closed, `height` along z, the tip at the top, the middle of its
/// height at the origin; `segments`, `cells` and the texture as for a [`cylinder`].
pub fn cone(radius: f32, height: f32, segments: u32, cells: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("cone")?;
    let ring = circle(segments);
    let (seg, rows) = (ring.len() as u32 - 1, cells.clamp(1, MAX_CELLS));
    reserve(&mut b, seg + (seg + 1) * rows + seg * rows + 1, 2 * seg * (2 * rows - 1))?;
    // The side leans back by the radius over the height; a cone of no size counts as upright.
    let slant = radius.hypot(height);
    let (out, rise) = if slant > 0.0 { (height / slant, radius / slant) } else { (1.0, 0.0) };
    // The tip once per segment, each looking the way the middle of its segment does.
    for s in 0..seg {
        let u = (s as f32 + 0.5) / seg as f32;
        let phi = u * std::f32::consts::TAU;
        b.vertex(Vertex {
            position: [0.0, 0.0, 0.5 * height],
            normal: [-phi.sin() * out, phi.cos() * out, rise],
            uv: [u, 0.0],
        })?;
    }
    for j in 1..=rows {
        let v = j as f32 / rows as f32;
        for (s, [x, y]) in ring.iter().enumerate() {
            b.vertex(Vertex {
                position: [x * radius * v, y * radius * v, (0.5 - v) * height],
                normal: [x * out, y * out, rise],
                uv: [s as f32 / seg as f32, v],
            })?;
        }
    }
    for s in 0..seg {
        b.triangle([s, seg + s, seg + s + 1], part, 0)?;
    }
    quads(&mut b, part, seg, seg, rows - 1)?;
    round_face(&mut b, part, &from_below(&ring), rows, radius, 0.5 * height, BOTTOM)?;
    Ok(b.finish())
}

/// A ring lying flat around the z axis, `radius` from the middle to its outer edge, its tube
/// `thickness` across (at most `radius`, which closes the hole): `segments` around, half as many
/// (at least 3) around the tube. The texture goes around the ring once, its middle (u = 0.5)
/// facing -y, and around the tube once from the hole over the top.
pub fn torus(radius: f32, thickness: f32, segments: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("torus")?;
    let ring = circle(segments);
    let seg = ring.len() as u32 - 1;
    let sides = (seg / 2).max(3);
    let tube = 0.5 * thickness.min(radius);
    for j in 0..=sides {
        // The row that closes the tube is the first again, to the bit.
        let psi = (1.0 - 2.0 * (j % sides) as f32 / sides as f32) * std::f32::consts::PI;
        let (rise, out) = psi.sin_cos();
        let around = radius - tube + tube * out;
        for (s, [x, y]) in ring.iter().enumerate() {
            b.vertex(Vertex {
                position: [x * around, y * around, tube * rise],
                normal: [x * out, y * out, rise],
                uv: [s as f32 / seg as f32, j as f32 / sides as f32],
            })?;
        }
    }
    quads(&mut b, part, 0, seg, sides)?;
    Ok(b.finish())
}

/// A round [`plane`]: upright in the xz plane, facing -y, centred on the origin, `segments`
/// around and `cells` rings from the middle to the edge. The texture lies over it whole, as over
/// a square around it.
pub fn disc(radius: f32, segments: u32, cells: u32) -> Result<Mesh, Error> {
    let limits = Limits::default();
    let mut b = Builder::new(&limits);
    let part = b.part("disc")?;
    let ring = circle(segments);
    let (seg, rings) = (ring.len() as u32 - 1, cells.clamp(1, MAX_CELLS));
    reserve(&mut b, seg * rings + 1, seg * (2 * rings - 1))?;
    round_face(&mut b, part, &ring, rings, radius, 0.0, FRONT)?;
    Ok(b.finish())
}

/// `mesh` with every position moved by `offset` (for building test scenes from primitives).
pub fn moved(mut mesh: Mesh, offset: [f32; 3]) -> Mesh {
    for v in &mut mesh.vertices {
        v.position = [v.position[0] + offset[0], v.position[1] + offset[1], v.position[2] + offset[2]];
    }
    mesh
}
