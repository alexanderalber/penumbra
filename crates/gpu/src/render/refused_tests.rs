//! Near the video memory limit the GPU refuses a creation for a moment. A renderer keeps none of
//! what was refused, so the same render works once there is room again.

use super::*;
use crate::geo::IDENTITY;
use crate::testing::REFUSES;

#[test]
fn a_render_comes_back_after_a_refusal() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let view = View {
        clip_from_world: IDENTITY,
        view_z: [0.0; 4],
        eye: [0.0; 3],
        parallel: true,
        sprites_to_eye: false,
    };
    let look = Look {
        surface: Surface::Material,
        shade_all: false,
        background: [0.25, 0.5, 0.75, 1.0],
        cull: false,
        antialias: true,
        overlay: None,
        shadow_size: 0,
        ao: None,
    };
    let geo = Geo { items: Vec::new(), ..Geo::default() };
    let mut renderer = Renderer::new();
    let mut other = Renderer::new();
    let render = |r: &mut Renderer, width: u32, refuse: bool| {
        let target = Tex::new(&gpu, width, 8, "picture").unwrap();
        REFUSES.with(|f| f.set(refuse));
        let done = r.render(&gpu, &geo, &[], &view, &look, None, &target, None);
        REFUSES.with(|f| f.set(false));
        done.map(|()| gpu.read(&target).unwrap().get(1, 1).unwrap()[1]).map_err(|e| e.0)
    };
    // Once without, so that only the targets of the new size are left to make.
    assert_eq!(render(&mut renderer, 16, false), Ok(0.5));
    let e = render(&mut renderer, 24, true).unwrap_err();
    assert!(e.contains("render targets"), "{e}");
    assert!(renderer.depth.is_none() && renderer.msaa_color.is_none(), "nothing refused is kept");
    // Another renderer of that size shares the targets.
    assert_eq!(render(&mut other, 24, false), Ok(0.5));
    assert_eq!(render(&mut renderer, 24, false), Ok(0.5));
}
