//! A model drawn in pieces looks as it does whole.

use std::sync::Arc;

use penumbra_mesh::{Mesh, prim};

use super::relief_tests::{front_view, lights, look, matte};
use super::*;
use crate::geo::{Faces, Geo, Model, Wire};

const SIDE: u32 = 128;

/// Four boxes side by side, each a part.
fn boxes() -> Mesh {
    let mut mesh = Mesh::default();
    for k in 0..4 {
        let at = [k as f32 * 0.45 - 0.7, 0.0, k as f32 * 0.2 - 0.3];
        mesh.append(&prim::moved(prim::cuboid([0.4, 0.3, 0.5]).unwrap(), at));
    }
    mesh
}

#[test]
fn a_model_in_pieces_looks_like_the_whole() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = Arc::new(Model::upload(&gpu, boxes(), "boxes").unwrap().0);
    let split = |m: &Arc<Model>, group: &dyn Fn(u32) -> u32| m.split(group).into_values().collect::<Vec<_>>();
    // Two pieces, and one of them again in two.
    let halves = split(&model, &|p| p % 2);
    let mut pieces = split(&halves[1], &|p| p);
    pieces.push(halves[0].clone());
    assert_eq!(pieces.iter().map(|p| p.triangle_count()).collect::<Vec<_>>(), [12, 12, 24]);
    assert_eq!(pieces[0].mesh().ranges[0].part, 1, "the part keeps its id");
    assert!(Arc::ptr_eq(&split(&model, &|_| 7)[0], &model), "all together is the model itself");
    let wire = Wire { width: 2.0, polygons: true, faces: Faces::Open, fill: [0.0; 4] };
    for (name, wire) in [("faces", None), ("wireframe", Some(wire))] {
        let material = Arc::new(Material { wire, ..matte() });
        let shoot = |models: &[Arc<Model>]| {
            let items = models.iter().flat_map(|m| Geo::single(m.clone()).items);
            let items = items.map(|i| crate::geo::Item { material: Some(material.clone()), ..i }).collect();
            let color = Tex::new(&gpu, SIDE, SIDE, "colour").unwrap();
            let data = Tex::new(&gpu, SIDE, SIDE, "data").unwrap();
            let geo = Geo { items, preview: None };
            Renderer::new()
                .render(&gpu, &geo, &lights(), &front_view(), &look(), None, &color, Some(&data))
                .unwrap();
            (gpu.read(&color).unwrap(), gpu.read(&data).unwrap())
        };
        let (whole, cut) = (shoot(std::slice::from_ref(&model)), shoot(&pieces));
        assert!(whole.0.data.iter().any(|p| p[0] > 0.1), "{name}: something is drawn");
        assert!(whole.0.data == cut.0.data, "{name}: the picture");
        assert!(whole.1.data == cut.1.data, "{name}: the data output");
    }
}

#[test]
fn new_vertices_for_a_piece_do_not_draw_with_the_wholes_indices() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = Arc::new(Model::upload(&gpu, boxes(), "boxes").unwrap().0);
    let piece = model.split(|p| p).remove(&2).unwrap();
    let posed = piece.with_vertices(&gpu, piece.mesh().vertices.clone()).unwrap();
    assert_eq!(posed.indices.size(), 36 * 4);
    assert_eq!((posed.runs[0].range.first, posed.triangle_count()), (0, 12));
    assert!(!posed.takes_relief(), "its vertices are new every frame");
}

/// Milliseconds on the processor for what an animated file with picked parts does in each frame, and
/// for the first look at a piece's mesh. 200 parts, 500,000 triangles.
#[test]
#[ignore = "prints timings"]
fn splitting_time() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let mut mesh = Mesh::default();
    let ball = prim::sphere(0.5, 50).unwrap();
    for k in 0..200 {
        mesh.append(&prim::moved(ball.clone(), [k as f32, 0.0, 0.0]));
    }
    println!("{} triangles", mesh.triangle_count());
    let vertices = mesh.vertices.clone();
    let model = Arc::new(Model::upload(&gpu, mesh, "balls").unwrap().0);
    let time = |name: &str, f: &mut dyn FnMut()| {
        let mut ms: Vec<f64> = (0..20)
            .map(|_| {
                let start = std::time::Instant::now();
                f();
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{name}: {:.3} ms", ms[10]);
    };
    time("new vertices, as every frame before", &mut || {
        model.with_vertices(&gpu, vertices.clone()).unwrap();
    });
    time("one part and the rest", &mut || assert_eq!(model.split(|p| u32::from(p == 7)).len(), 2));
    time("every part on its own", &mut || assert_eq!(model.split(|p| p).len(), 200));
    time("the mesh of all but one part", &mut || {
        model.split(|p| u32::from(p == 7))[&0].mesh();
    });
}
