//! Material programs on WARP.

use std::sync::Arc;

use super::*;
use crate::geo::{IDENTITY, Item, Model};

fn model(gpu: &Gpu, mesh: penumbra_mesh::Mesh) -> Arc<Model> {
    Arc::new(Model::upload(gpu, mesh, "model").unwrap().0)
}

fn item(model: &Arc<Model>, world: Mat4, part: u32, material: Material) -> Item {
    Item {
        model: model.clone(),
        world,
        part_offset: part,
        material: Some(Arc::new(material)),
        instances: None,
        copy: crate::geo::CopyLook::default(),
    }
}

fn moved(x: f64, y: f64, z: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[0][3] = x;
    m[1][3] = y;
    m[2][3] = z;
    m
}

/// Seen along +y from y = -10: x right, z up, 2 m across, depth over y from -10 to 10.
fn front_view() -> View {
    let clip = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.05, 0.0, 0.5], [0.0, 0.0, 0.0, 1.0]];
    View {
        clip_from_world: clip,
        view_z: [0.0, 1.0, 0.0, 10.0],
        eye: [0.0, -10.0, 0.0],
        parallel: true,
        sprites_to_eye: false,
    }
}

fn look(antialias: bool) -> Look {
    Look {
        surface: Surface::Material,
        shade_all: false,
        background: [0.0; 4],
        cull: false,
        antialias,
        overlay: None,
        shadow_size: 256,
        ao: Some(Ao { radius: 0.3, strength: 1.0 }),
    }
}

fn lights() -> Vec<Light> {
    let sun = Light {
        kind: LightKind::Directional,
        direction: [0.4, 1.0, -0.3],
        shadows: true,
        ..Light::ambient([0.8, 0.8, 0.8])
    };
    vec![Light::ambient([0.2; 3]), sun, Light::point([0.5, -2.0, 0.5], [0.3, 0.3, 0.3])]
}

/// A wall, a red pbr box before it, a see-through blue ball and a phong slab: shadows, tint,
/// occlusion, sorting.
fn scene(gpu: &Gpu) -> Geo {
    let wall = model(gpu, penumbra_mesh::prim::plane([1.8, 1.8]).unwrap());
    let cube = model(gpu, penumbra_mesh::prim::cuboid([0.5, 0.5, 0.5]).unwrap());
    let ball = model(gpu, penumbra_mesh::prim::sphere(0.25, 24).unwrap());
    let phong = |c: [f32; 4]| Material {
        shading: Shading::Phong,
        color: c,
        specular: [0.5; 3],
        shininess: 24.0,
        ..Material::constant()
    };
    let pbr = Material {
        shading: Shading::Pbr,
        color: [0.8, 0.1, 0.1, 1.0],
        metallic: 0.3,
        roughness: 0.4,
        ..Material::constant()
    };
    let glass = Material { color: [0.2, 0.4, 1.0, 0.5], ..phong([0.2, 0.4, 1.0, 0.5]) };
    let items = vec![
        item(&wall, moved(0.0, 1.0, 0.0), 0, phong([0.8, 0.8, 0.8, 1.0])),
        item(&cube, moved(-0.3, 0.0, 0.1), 1, pbr),
        item(&ball, moved(0.45, -0.5, -0.3), 2, glass),
        item(
            &cube,
            moved(0.4, 0.3, 0.4),
            3,
            Material { emit: [0.1, 0.0, 0.2], ..phong([0.3, 0.9, 0.3, 1.0]) },
        ),
    ];
    Geo { items, ..Geo::default() }
}

/// The colour and data pictures of `geo` at 96 x 96.
fn render(gpu: &Gpu, geo: &Geo, antialias: bool) -> (crate::Pixels, crate::Pixels) {
    let color = Tex::new(gpu, 96, 96, "colour").unwrap();
    let data = Tex::new(gpu, 96, 96, "data").unwrap();
    Renderer::new()
        .render(gpu, geo, &lights(), &front_view(), &look(antialias), None, &color, Some(&data))
        .unwrap();
    (gpu.read(&color).unwrap(), gpu.read(&data).unwrap())
}

/// A program ready for renders with and without antialiasing.
fn compile(gpu: &Gpu, source: &str, params: &[penumbra_core::ParamSpec]) -> Arc<MaterialProgram> {
    let program =
        MaterialProgram::compile(gpu, "test.wgsl", source, params).unwrap_or_else(|e| panic!("{}", e.0));
    program.prepare(gpu, false).unwrap();
    Arc::new(program)
}

/// `material` with `program`, its params at their defaults but `values`.
fn with(
    material: Material,
    program: &Arc<MaterialProgram>,
    values: &[(&str, penumbra_core::Value)],
    pictures: [Option<Tex>; PICTURES],
) -> Material {
    let values: Vec<(String, penumbra_core::Value)> =
        values.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
    let param = move |name: &str| values.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    Material { program: Some(ProgramUse::new(program.clone(), &param, pictures, 1.5, 3)), ..material }
}

/// Unlit, no shadows, no occlusion.
fn flat() -> Look {
    Look { shadow_size: 0, ao: None, ..look(false) }
}

fn draw(gpu: &Gpu, geo: &Geo, lights: &[Light], look: &Look) -> (crate::Pixels, crate::Pixels) {
    let color = Tex::new(gpu, 96, 96, "colour").unwrap();
    let data = Tex::new(gpu, 96, 96, "data").unwrap();
    Renderer::new().render(gpu, geo, lights, &front_view(), look, None, &color, Some(&data)).unwrap();
    (gpu.read(&color).unwrap(), gpu.read(&data).unwrap())
}

/// The pixel at world x and z on the front view.
fn at(px: &crate::Pixels, x: f64, z: f64) -> [f32; 4] {
    px.get(((x + 1.0) * 48.0) as u32, ((1.0 - z) * 48.0) as u32).unwrap()
}

fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

#[test]
fn a_program_without_hooks_draws_as_its_material() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let program = compile(&gpu, "// nothing of its own\n", &[]);
    assert!(!program.moves_vertices() && !program.has_surface());
    let builtin = scene(&gpu);
    let mut programmed = builtin.clone();
    for item in &mut programmed.items {
        let m = item.material.as_deref().cloned().unwrap();
        item.material = Some(Arc::new(with(m, &program, &[], Default::default())));
    }
    for aa in [false, true] {
        let want = render(&gpu, &builtin, aa);
        let got = render(&gpu, &programmed, aa);
        assert!(want.0.data == got.0.data, "colour, antialias {aa}");
        assert!(want.1.data == got.1.data, "data, antialias {aa}");
    }
    assert!(!program.building(), "every pipeline was there: the program drew, not the fallback");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

const TINTED: &str = "// @param tint color = [1, 0, 0, 1]
fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    let picture = textureSample(pic0, pn_repeat, s.uv);
    o.color = vec4f(params.tint.rgb * picture.rgb, 1.0);
    o.lighting = PN_UNLIT;
    return o;
}
";

#[test]
fn pn_surface_gives_the_colour_from_params_and_pictures() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let params = [penumbra_core::ParamSpec::color("tint", [1.0, 0.0, 0.0, 1.0])];
    let program = compile(&gpu, TINTED, &params);
    assert!(program.has_surface() && program.uses_picture(0) && !program.uses_picture(1));
    let wall = model(&gpu, penumbra_mesh::prim::plane([1.0, 1.0]).unwrap());
    let half: Vec<u8> = [0.5f32, 0.25, 1.0, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let picture = gpu.upload_rgba32f(1, 1, &half, "picture").unwrap();
    // A phong material: the program says unlit, so no light is needed.
    let base = Material { shading: Shading::Phong, ..Material::constant() };
    let tint = penumbra_core::Value::Vec4([0.5, 1.0, 0.25, 1.0]);
    let m = with(base, &program, &[("tint", tint)], [Some(picture), None, None, None]);
    let geo = Geo { items: vec![item(&wall, IDENTITY, 0, m)], ..Geo::default() };
    let (color, data) = draw(&gpu, &geo, &[], &flat());
    assert!(near(at(&color, 0.0, 0.0), [0.25, 0.25, 0.25, 1.0]), "{:?}", at(&color, 0.0, 0.0));
    assert_eq!(at(&color, 0.8, 0.8)[3], 0.0, "beside the wall");
    // The data output keeps its content: uv, part + 1, distance.
    let d = at(&data, 0.0, 0.0);
    let want = [0.5, 0.5, 1.0, 10.0];
    assert!(d.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02), "{d:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

const MOVED: &str = "// @param shift vec3 = [0, 0, 0]
fn pn_vertex(v: PnModelVertex) -> PnModelVertex {
    var o = v;
    o.position = v.position + params.shift + vec3f(0.0, 0.0, f32(v.instance) * 0.25);
    return o;
}
";

/// A wall at y = 1 lit by a sun from the front left (its light moves 1 m right per metre in
/// depth), and before it at y = 0 a square of 0.4 m at x = -0.5 with `material`.
fn shadow_scene(gpu: &Gpu, material: Material) -> (Geo, Vec<Light>) {
    let wall = model(gpu, penumbra_mesh::prim::plane([2.0, 2.0]).unwrap());
    let square = model(gpu, penumbra_mesh::prim::plane([0.4, 0.4]).unwrap());
    let grey = Material { shading: Shading::Phong, color: [0.5, 0.5, 0.5, 1.0], ..Material::constant() };
    let items =
        vec![item(&wall, moved(0.0, 1.0, 0.0), 0, grey), item(&square, moved(-0.5, 0.0, 0.0), 1, material)];
    let sun = Light {
        kind: LightKind::Directional,
        direction: [1.0, 1.0, 0.0],
        shadows: true,
        ..Light::ambient([1.0; 3])
    };
    (Geo { items, ..Geo::default() }, vec![sun])
}

fn shadowed(look: &Look) -> Look {
    Look { shadow_size: 512, ..*look }
}

#[test]
fn pn_vertex_moves_the_shape_its_shadow_and_its_depth() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let params = [penumbra_core::ParamSpec::vec3("shift", [0.0; 3])];
    let program = compile(&gpu, MOVED, &params);
    assert!(program.moves_vertices() && !program.has_surface());
    let white = Material::constant();
    let shift = penumbra_core::Value::Vec3([0.3, -0.5, 0.0]);
    let (still, lights) = shadow_scene(&gpu, with(white.clone(), &program, &[], Default::default()));
    let (shifted, _) = shadow_scene(&gpu, with(white, &program, &[("shift", shift)], Default::default()));
    let look = shadowed(&flat());
    let (a, a_data) = draw(&gpu, &still, &lights, &look);
    let (b, b_data) = draw(&gpu, &shifted, &lights, &look);
    // The square: white where it stands, the wall where it stood.
    assert!(near(at(&a, -0.5, 0.0), [1.0; 4]), "{:?}", at(&a, -0.5, 0.0));
    assert!(near(at(&b, -0.2, 0.0), [1.0; 4]), "{:?}", at(&b, -0.2, 0.0));
    assert!(at(&b, -0.6, 0.0)[0] < 0.6, "the wall where the square stood: {:?}", at(&b, -0.6, 0.0));
    // Its shadow: 1 m right of it on the wall 1 m behind; 1.5 m right once 0.5 m nearer and
    // 0.3 m right, so at x 1.3, outside the picture.
    let lit = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(at(&a, 0.5, 0.0)[0] < 0.05, "shadow: {:?}", at(&a, 0.5, 0.0));
    assert!((at(&a, 0.9, 0.0)[0] - lit).abs() < 0.02, "lit: {:?}", at(&a, 0.9, 0.0));
    assert!((at(&b, 0.5, 0.0)[0] - lit).abs() < 0.02, "the old shadow is gone: {:?}", at(&b, 0.5, 0.0));
    // The data output's distance follows: 10 m to the square, 9.5 m once moved.
    assert!((at(&a_data, -0.5, 0.0)[3] - 10.0).abs() < 0.01, "{:?}", at(&a_data, -0.5, 0.0));
    assert!((at(&b_data, -0.2, 0.0)[3] - 9.5).abs() < 0.01, "{:?}", at(&b_data, -0.2, 0.0));
    // Moved along x only, the shadow moves with it.
    let across = penumbra_core::Value::Vec3([0.3, 0.0, 0.0]);
    let (side, _) =
        shadow_scene(&gpu, with(Material::constant(), &program, &[("shift", across)], Default::default()));
    let (c, _) = draw(&gpu, &side, &lights, &look);
    assert!(at(&c, 0.8, 0.0)[0] < 0.05, "the shadow moved along: {:?}", at(&c, 0.8, 0.0));
    assert!((at(&c, 0.4, 0.0)[0] - lit).abs() < 0.02, "{:?}", at(&c, 0.4, 0.0));
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

const CUT: &str = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    if s.uv.x < 0.5 {
        o.color = vec4f(0.0);
    }
    return o;
}
";

#[test]
fn a_cut_out_shows_in_the_picture_the_shadow_and_the_data() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let program = compile(&gpu, CUT, &[]);
    let (geo, lights) = shadow_scene(&gpu, with(Material::constant(), &program, &[], Default::default()));
    for look in [shadowed(&flat()), shadowed(&Look { ao: None, ..look(true) })] {
        let (color, data) = draw(&gpu, &geo, &lights, &look);
        let lit = at(&color, 0.9, 0.0)[0];
        assert!(lit > 0.3, "{lit}");
        // Left half cut: the wall shows there, and in the data output the wall's distance.
        assert!(near(at(&color, -0.4, 0.0), [1.0; 4]), "kept: {:?}", at(&color, -0.4, 0.0));
        assert!((at(&color, -0.6, 0.0)[0] - lit).abs() < 0.03, "cut: {:?}", at(&color, -0.6, 0.0));
        assert!((at(&data, -0.6, 0.0)[3] - 11.0).abs() < 0.01, "{:?}", at(&data, -0.6, 0.0));
        assert!((at(&data, -0.4, 0.0)[3] - 10.0).abs() < 0.01, "{:?}", at(&data, -0.4, 0.0));
        // The shadow keeps only the right half: 1 m right of the square on the wall.
        assert!(at(&color, 0.6, 0.0)[0] < 0.05, "shadow of the kept half: {:?}", at(&color, 0.6, 0.0));
        assert!(
            (at(&color, 0.4, 0.0)[0] - lit).abs() < 0.03,
            "no shadow of the cut: {:?}",
            at(&color, 0.4, 0.0)
        );
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn copies_are_placed_after_the_vertex_hook() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let params = [penumbra_core::ParamSpec::vec3("shift", [0.0; 3])];
    let program = compile(&gpu, MOVED, &params);
    let square = model(&gpu, penumbra_mesh::prim::plane([0.2, 0.2]).unwrap());
    let places: Vec<u8> = [-0.6f32, -0.2, 0.2, 0.6]
        .iter()
        .flat_map(|x| [*x, 0.0, 0.0, 1.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    let position = gpu.upload_rgba32f(4, 1, &places, "position").unwrap();
    let mut it = item(&square, IDENTITY, 0, with(Material::constant(), &program, &[], Default::default()));
    it.instances = Some(Arc::new(crate::geo::Instances::of(position)));
    let geo = Geo { items: vec![it], ..Geo::default() };
    let (color, _) = draw(&gpu, &geo, &[], &flat());
    // Copy i stands at its place, raised by a quarter metre per copy by the hook.
    for (i, x) in [-0.6, -0.2, 0.2, 0.6].into_iter().enumerate() {
        let z = 0.25 * i as f64;
        assert!(near(at(&color, x, z), [1.0; 4]), "copy {i}: {:?}", at(&color, x, z));
        assert_eq!(at(&color, x, z - 0.15)[3], 0.0, "copy {i} is raised");
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn a_broken_program_is_an_error_with_its_own_line() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let source = "// line one\nfn pn_surface(s: PnSurfaceIn) -> PnSurface {\n    return nothing(s);\n}\n";
    let e = MaterialProgram::compile(&gpu, "broken.wgsl", source, &[]).unwrap_err();
    assert!(e.0.contains("broken.wgsl:3:"), "{}", e.0);
    let wrong = "fn pn_vertex(p: vec3f) -> vec3f { return p; }\n";
    let e = MaterialProgram::compile(&gpu, "wrong.wgsl", wrong, &[]).unwrap_err();
    assert!(e.0.contains("PnModelVertex"), "a hook of the wrong shape: {}", e.0);
    let clash = "const PI: f32 = 3.0;\n";
    let e = MaterialProgram::compile(&gpu, "clash.wgsl", clash, &[]).unwrap_err();
    assert!(e.0.contains("give yours another"), "a name of the render shader: {}", e.0);
    let palette = [penumbra_core::ParamSpec {
        kind: penumbra_core::ParamKind::Palette,
        ..penumbra_core::ParamSpec::float("look", 0.0)
    }];
    assert!(MaterialProgram::compile(&gpu, "p.wgsl", "", &palette).is_err());
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

const TIMED: &str = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    o.color = vec4f(pn_time.seconds * 0.1, pn_time.frame * 0.1, 0.0, 1.0);
    return o;
}
";

#[test]
fn a_program_that_only_calls_pn_cycle_reads_the_time() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let source = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
        var o = pn_material(s);
        o.color *= pn_cycle(0.5);
        return o;
    }";
    assert!(compile(&gpu, source, &[]).uses_time());
}

#[test]
fn a_program_draws_as_its_material_until_its_pipelines_are_built() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let program = compile(&gpu, TIMED, &[]);
    assert!(program.uses_time());
    let wall = model(&gpu, penumbra_mesh::prim::plane([1.0, 1.0]).unwrap());
    let m = with(
        Material { color: [0.0, 0.0, 1.0, 1.0], ..Material::constant() },
        &program,
        &[],
        Default::default(),
    );
    let geo = Geo { items: vec![item(&wall, IDENTITY, 0, m)], ..Geo::default() };
    // Culling back faces: pipelines nothing has built yet.
    let look = Look { cull: true, ..flat() };
    let (first, _) = draw(&gpu, &geo, &[], &look);
    assert!(near(at(&first, 0.0, 0.0), [0.0, 0.0, 1.0, 1.0]), "the material: {:?}", at(&first, 0.0, 0.0));
    let start = std::time::Instant::now();
    while program.building() && start.elapsed() < std::time::Duration::from_secs(120) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(program.error().is_none(), "{:?}", program.error());
    let (later, _) = draw(&gpu, &geo, &[], &look);
    // pn_time: 1.5 s, frame 3.
    assert!(near(at(&later, 0.0, 0.0), [0.15, 0.3, 0.0, 1.0]), "the program: {:?}", at(&later, 0.0, 0.0));
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}
