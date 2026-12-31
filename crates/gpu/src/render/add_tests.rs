//! Materials that add their colour to what lies behind them, on WARP.

use super::relief_tests::{front_view, item, look, matte, plane, ramp, scaled};
use super::*;
use crate::geo::{Faces, IDENTITY, Item, Mat4, Wire, mul};

const SIDE: u32 = 64;

fn at(y: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[1][3] = y;
    m
}

fn glow(level: f32) -> Material {
    Material { color: [level, level, level, 1.0], add: true, ..Material::constant() }
}

fn solid(level: f32) -> Material {
    Material { add: false, ..glow(level) }
}

/// The colour and the data in the middle of the picture.
fn middle(gpu: &Gpu, items: Vec<Item>, look: &Look) -> ([f32; 4], [f32; 4]) {
    let color = Tex::new(gpu, SIDE, SIDE, "colour").unwrap();
    let data = Tex::new(gpu, SIDE, SIDE, "data").unwrap();
    let mut r = Renderer::new();
    r.relief_at_once(true);
    let geo = Geo { items, preview: None };
    r.render(gpu, &geo, &[], &front_view(), look, None, &color, Some(&data)).unwrap();
    assert!(!r.waits());
    let mid = |t: &Tex| gpu.read(t).unwrap().get(SIDE / 2 + 5, SIDE / 2 + 3).unwrap();
    (mid(&color), mid(&data))
}

fn near(got: [f32; 4], want: [f32; 4]) {
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "{got:?} not {want:?}");
}

#[test]
fn a_material_adds_its_colour_whatever_the_order() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let p = plane(&gpu, |uv| uv);
    for ys in [[0.0, 1.0], [1.0, 0.0]] {
        let items = vec![item(&p, at(ys[0]), glow(0.3)), item(&p, at(ys[1]), glow(0.2))];
        let (color, data) = middle(&gpu, items, &look());
        // Light covers nothing: neither the alpha nor the data output knows of it.
        near(color, [0.5, 0.5, 0.5, 0.0]);
        near(data, [0.0; 4]);
    }
    let behind = vec![item(&p, at(0.0), glow(0.3)), item(&p, at(1.0), solid(0.2))];
    near(middle(&gpu, behind, &look()).0, [0.5, 0.5, 0.5, 1.0]);
    let hidden = vec![item(&p, at(1.0), glow(0.3)), item(&p, at(0.0), solid(0.2))];
    near(middle(&gpu, hidden, &look()).0, [0.2, 0.2, 0.2, 1.0]);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn a_surface_moved_by_its_height_map_adds_where_it_stands() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let p = plane(&gpu, |uv| uv);
    // White all over: the whole plane comes 1 m towards the viewer.
    let map = ramp(&gpu, 0.0, 0.0, 1.0);
    let raised = Material { height_map: Some(map), height: 1.0, moved: true, ..glow(0.3) };
    let wall = || item(&p, mul(&at(-0.5), &scaled(2.0, 1.0, 2.0)), solid(0.2));
    near(middle(&gpu, vec![item(&p, at(0.0), glow(0.3)), wall()], &look()).0, [0.2, 0.2, 0.2, 1.0]);
    near(middle(&gpu, vec![item(&p, at(0.0), raised), wall()], &look()).0, [0.5, 0.5, 0.5, 1.0]);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn only_what_shows_the_material_adds() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let p = plane(&gpu, |uv| uv);
    // Its parts, uvs and normals are whole surfaces.
    let parts = Look { surface: Surface::Parts, ..look() };
    let (color, _) = middle(&gpu, vec![item(&p, at(0.0), glow(0.3))], &parts);
    assert!(color[3] > 0.99, "{color:?}");
    // Hidden faces hide the lines behind them, so they are no light.
    let wire = Wire { width: 2.0, polygons: true, faces: Faces::Hidden, fill: [0.0; 4] };
    let hidden = Material { wire: Some(wire), ..glow(0.3) };
    let lines = Material {
        wire: Some(Wire { faces: Faces::Filled, fill: [0.4, 0.4, 0.4, 1.0], ..wire }),
        ..glow(0.3)
    };
    near(middle(&gpu, vec![item(&p, at(0.0), hidden)], &look()).0, [0.0; 4]);
    near(middle(&gpu, vec![item(&p, at(0.0), lines)], &look()).0, [0.4, 0.4, 0.4, 0.0]);
    // Lit materials add what the lights leave: nothing without a light.
    let dark = Material { add: true, ..matte() };
    near(middle(&gpu, vec![item(&p, at(0.0), dark)], &look()).0, [0.0; 4]);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}
