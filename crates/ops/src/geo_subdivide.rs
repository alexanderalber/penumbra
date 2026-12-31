//! `geo.subdivide`: a mesh split into smaller triangles, its surface as it was. A material program
//! moves the vertices that are there, and a box has 24.
//!
//! The split runs on the CPU in a job off the cook thread, once per change of a model or a param:
//! a million triangles take a moment. Meanwhile the last result stays; under exact frames the
//! cook waits. A job that runs is never thrown away: a newer request starts when it has ended. A
//! model that changes every frame (an animated file) is therefore split again and again, one job
//! at a time, and shows late by as long as a job takes, but never half done.
//!
//! Placements and materials are not part of a job: they are the input's at every cook.

use std::collections::HashMap;
use std::sync::Arc;

use penumbra_core::{Error, ParamSpec, Unit};
use penumbra_gpu::geo::{Item, Mat4, Model};
use penumbra_gpu::{Geo, Gpu};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDesc, NodeTypes,
    Operator,
};
use penumbra_mesh::Limits;
use penumbra_mesh::subdivide::{MAX_LEVELS, join_normals, subdivide};

use crate::{gpu, waiting};

/// Choices of `normals`.
pub const NORMALS: [&str; 2] = ["keep", "smooth"];

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "geo.subdivide",
            "Splits the triangles of a model into smaller ones. The shape stays the same. Use it before a `mat.shader` that moves the surface, which needs many vertices. A height map splits the model by itself.",
        )
        .param(
            ParamSpec::int("levels", 3)
                .clamp(0.0, f64::from(MAX_LEVELS))
                .range(0.0, 6.0)
                .doc("How many times each edge is halved. Every level makes four triangles of one: 3 makes 64. 0 passes the geometry through"),
        )
        .param(
            ParamSpec::float("max_edge", 0.0)
                .clamp(0.0, 1e6)
                .range(0.0, 1.0)
                .unit(Unit::Metres)
                .doc("Splits only edges longer than this, up to `levels` times. Large faces get more triangles, small ones stay. 0 splits every edge"),
        )
        .param(
            ParamSpec::choice("normals", &NORMALS)
                .doc("Which way the vertices face, for the shading and for a material that moves them")
                .choice_doc("keep", "as in the model. A hard edge, as on a box, tears open when a material moves the surface")
                .choice_doc("smooth", "one direction for all vertices at the same place. Hard edges stay closed when the surface moves, and their shading gets a little rounder"),
        )
        .input("in", DataKind::Geo)
        .describe_input("in", "The geometry to split. Sprites and lines pass through as they are")
        .output("out", DataKind::Geo)
        .describe_output("out", "The same geometry with more triangles; parts, materials, texture coordinates and placement stay"),
        || Box::new(Subdivide::default()) as Box<dyn Operator>,
    ))
}

/// How the models are split.
#[derive(Clone, Copy, PartialEq)]
struct How {
    levels: u32,
    max_edge: Option<f64>,
    smooth: bool,
}

/// A model to split. `scale`: how much its placement stretches it, the largest of the items that
/// show it; 1 where no length is asked for, so a model that grows is not split again.
#[derive(Clone)]
struct Source {
    model: Arc<Model>,
    scale: f32,
}

impl Source {
    fn same(&self, other: &Source) -> bool {
        Arc::ptr_eq(&self.model, &other.model) && self.scale == other.scale
    }
}

#[derive(Clone)]
struct Request {
    how: How,
    sources: Vec<Source>,
}

impl PartialEq for Request {
    fn eq(&self, other: &Self) -> bool {
        self.how == other.how
            && self.sources.len() == other.sources.len()
            && self.sources.iter().zip(&other.sources).all(|(a, b)| a.same(b))
    }
}

/// The models split, by the id of the model they were made from, and the items as they were when
/// they were asked for: an input whose models have changed since shows as it was then.
struct Made {
    how: How,
    models: HashMap<u64, (Source, Arc<Model>)>,
    items: Vec<Item>,
}

impl Made {
    /// `items` with their models split; `None` where one of the models was not split here.
    fn applied(&self, items: &[Item]) -> Option<Vec<Item>> {
        items
            .iter()
            .map(|item| {
                if !splits(item) {
                    return Some(item.clone());
                }
                let (_, made) = self.models.get(&item.model.id)?;
                Some(Item { model: made.clone(), ..item.clone() })
            })
            .collect()
    }
}

/// Whether an item is a surface to split: sprites and lines are drawn on a square of their own.
fn splits(item: &Item) -> bool {
    !item.instances.as_ref().is_some_and(|i| i.world_sized())
}

/// The models of `items` that are split, each once.
fn sources(items: &[Item], measured: bool) -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    // Where each model is in `out`, by its id.
    let mut at = HashMap::new();
    for item in items.iter().filter(|i| splits(i)) {
        let scale = if measured { stretch(&item.world) } else { 1.0 };
        let k = *at.entry(item.model.id).or_insert(out.len());
        match out.get_mut(k) {
            Some(s) => s.scale = s.scale.max(scale),
            None => out.push(Source { model: item.model.clone(), scale }),
        }
    }
    out
}

/// The most `m` stretches a length in any direction, turned or not. Rounded to `f32`, so a model
/// that only turns keeps its number.
fn stretch(m: &Mat4) -> f32 {
    let [[a, b, c, _], [d, e, f, _], [g, h, i, _], _] = *m;
    // The square root of the largest eigenvalue of the transpose times the matrix, by the closed
    // formula for a symmetric 3 x 3 matrix.
    let (xx, yy, zz) = (a * a + d * d + g * g, b * b + e * e + h * h, c * c + f * f + i * i);
    let (xy, xz, yz) = (a * b + d * e + g * h, a * c + d * f + g * i, b * c + e * f + h * i);
    let mean = (xx + yy + zz) / 3.0;
    let (xx, yy, zz) = (xx - mean, yy - mean, zz - mean);
    let p = ((xx * xx + yy * yy + zz * zz + 2.0 * (xy * xy + xz * xz + yz * yz)) / 6.0).sqrt();
    let largest = if p > 1e-12 * mean {
        let det = xx * (yy * zz - yz * yz) - xy * (xy * zz - yz * xz) + xz * (xy * yz - yy * xz);
        let angle = (0.5 * det / (p * p * p)).clamp(-1.0, 1.0).acos() / 3.0;
        mean + 2.0 * p * angle.cos()
    } else {
        mean
    };
    let s = largest.max(0.0).sqrt() as f32;
    if s.is_finite() { s } else { 1.0 }
}

/// Splits every model of `request`; one that `before` holds already is taken from there. All
/// models together stay within the [`Limits`] of one mesh.
fn make(gpu: &Gpu, request: &Request, items: Vec<Item>, before: Option<&Made>) -> Result<Made, Error> {
    let how = request.how;
    let mut limits = Limits::default();
    let mut models = HashMap::with_capacity(request.sources.len());
    for source in &request.sources {
        let known = before
            .filter(|b| b.how == how)
            .and_then(|b| b.models.get(&source.model.id))
            .filter(|(s, _)| s.same(source))
            .map(|(_, m)| m.clone());
        let made = match known {
            Some(m) => m,
            None => {
                let mesh = source.model.mesh();
                // Squashed to nothing, no edge is longer than any length.
                let longest = how.max_edge.map(|e| e / f64::from(source.scale));
                let mut finer = subdivide(mesh, how.levels, longest, &limits)?;
                if how.smooth {
                    join_normals(finer.get_or_insert_with(|| mesh.clone()));
                }
                match finer {
                    Some(finer) => Arc::new(source.model.with_mesh(gpu, finer)?),
                    None => source.model.clone(),
                }
            }
        };
        // What stays as it was takes nothing.
        if !Arc::ptr_eq(&made, &source.model) {
            let mesh = made.mesh();
            limits.max_triangles = limits.max_triangles.saturating_sub(mesh.triangle_count());
            limits.max_vertices = limits.max_vertices.saturating_sub(mesh.vertices.len());
        }
        models.insert(source.model.id, (source.clone(), made));
    }
    let made = Made { how, models, items: Vec::new() };
    let items = made.applied(&items).unwrap_or(items);
    Ok(Made { items, ..made })
}

#[derive(Default)]
struct Subdivide {
    slot: AsyncSlot<Arc<Made>>,
    asked: Option<Request>,
}

impl Operator for Subdivide {
    fn gpu_bytes(&self) -> u64 {
        self.slot.latest().map_or(0, |m| {
            let made = m.models.values().filter(|(s, made)| !Arc::ptr_eq(&s.model, made));
            made.map(|(_, made)| made.own_bytes()).sum()
        })
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(self.slot.status())
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let Some(input) = cx.input_as::<Geo>(0) else { return Err(waiting(cx)) };
        let levels = u32::try_from(cx.int("levels")?).unwrap_or(0).min(MAX_LEVELS);
        let out = |items: Vec<Item>| {
            Ok(Cooked::Outputs(vec![Data::new(
                DataKind::Geo,
                Geo { items, removed: input.removed.clone(), preview: None },
            )]))
        };
        if levels == 0 {
            *self = Self::default();
            return out(input.items.clone());
        }
        let max_edge = Some(cx.float("max_edge")?).filter(|e| *e > 0.0);
        let request = Request {
            how: How { levels, max_edge, smooth: cx.text("normals")? == "smooth" },
            sources: sources(&input.items, max_edge.is_some()),
        };
        let passed = input.items.iter().filter(|i| !splits(i)).count();
        if passed > 0 {
            cx.warn(format!("{passed} items drawn as sprites or lines pass through as they are"));
        }
        let exact = cx.exact_frames();
        let mut fresh = self.slot.poll();
        // A job that runs is never thrown away: a newer request starts when it has ended.
        if self.asked.as_ref() != Some(&request) {
            if exact {
                fresh |= crate::pts::program::finish(&mut self.slot);
            }
            if !self.slot.busy() {
                self.asked = Some(request.clone());
                let (gpu, items, before) = (gpu.clone(), input.items.clone(), self.slot.latest().cloned());
                self.slot.start(cx.spawn(move |_job| {
                    make(&gpu, &request, items, before.as_deref()).map(Arc::new).map_err(|e| e.0)
                }));
            }
        }
        if exact {
            fresh |= crate::pts::program::finish(&mut self.slot);
        }
        if let Some(e) = self.slot.error().filter(|_| !self.slot.busy()) {
            return Err(CookError::failed(e.to_string()));
        }
        let Some(made) = self.slot.latest() else { return Err(CookError::Pending) };
        match made.applied(&input.items) {
            Some(items) => out(items),
            // The input has moved on while the job ran: what it was then, all of it.
            None if fresh => out(made.items.clone()),
            None => Ok(Cooked::Unchanged),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::{ordered, trs};
    use penumbra_gpu::geo::mul;

    #[test]
    fn the_stretch_of_a_placement_does_not_depend_on_its_turn() {
        for k in 0..100 {
            let turn = [f64::from(k) * 7.3, f64::from(k) * 3.1, f64::from(k) * 11.7];
            assert_eq!(stretch(&trs([5.0, 0.0, 1.0], turn, [1.0; 3])), 1.0);
            assert_eq!(stretch(&trs([0.0; 3], turn, [0.001; 3])), 0.001);
            let uneven = stretch(&ordered("rst", [0.0; 3], turn, [2.0, -3.0, 0.5]));
            assert!((uneven - 3.0).abs() < 1e-5, "{uneven}");
        }
        // Two uneven scales with a turn between them: 2 along x, then 2 along what was x.
        let a = trs([0.0; 3], [0.0, 0.0, 90.0], [2.0, 1.0, 1.0]);
        let b = trs([0.0; 3], [0.0; 3], [1.0, 2.0, 1.0]);
        assert!((stretch(&mul(&b, &a)) - 4.0).abs() < 1e-5);
        assert_eq!(stretch(&trs([0.0; 3], [0.0; 3], [0.0; 3])), 0.0);
    }
}
