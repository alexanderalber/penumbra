//! The warning `tex.shader` shows for a shader whose loop reads `var<private>` arrays by
//! a changing index, which Direct3D's DXC compiler makes very slow. The rule itself is tested in
//! the gpu crate (`loop_reads`).

use penumbra_core::Value;

use super::{Rig, create, gpu, scratch};

/// Sixteen matrices read by the loop counter: four reads per index (one per column).
const SLOW: &str = "var<private> turns: array<mat4x4f, 16>;
@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    for (var i = 0; i < 16; i++) {
        turns[i] = mat4x4f(vec4f(f32(i)), vec4f(1.0), vec4f(0.0), vec4f(0.5));
    }
    var c = vec4f(0.0);
    for (var i = 0; i < 16; i++) {
        c += turns[i] * vec4f(v.uv, 0.0, 1.0);
    }
    return c / 16.0;
}
";

/// The same shader with the matrix worked out from the counter: no array, no warning.
const FAST: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    var c = vec4f(0.0);
    for (var i = 0; i < 16; i++) {
        let turn = mat4x4f(vec4f(f32(i)), vec4f(1.0), vec4f(0.0), vec4f(0.5));
        c += turn * vec4f(v.uv, 0.0, 1.0);
    }
    return c / 16.0;
}
";

fn shader(path: &str, file: &str) -> penumbra_graph::Op {
    create(
        path,
        "tex.shader",
        &[
            ("file", file.into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(4)),
            ("height", Value::Int(4)),
        ],
    )
}

#[test]
fn a_loop_reading_private_matrices_by_its_counter_warns_and_names_the_array() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("shader_slow_reads");
    std::fs::write(dir.join("slow.wgsl"), SLOW).unwrap();
    std::fs::write(dir.join("fast.wgsl"), FAST).unwrap();
    let mut rig = Rig::new(gpu, Some(&dir), &[shader("/slow", "slow.wgsl"), shader("/fast", "fast.wgsl")]);

    rig.pixels("/slow");
    let s = rig.cooker.status(rig.id("/slow")).unwrap();
    assert_eq!(s.error, None);
    let warning = s.warning.unwrap_or_default();
    assert!(warning.contains("Slow on Windows") && warning.contains("`turns` (line 8)"), "{warning}");

    rig.pixels("/fast");
    let s = rig.cooker.status(rig.id("/fast")).unwrap();
    assert_eq!((s.error, s.warning), (None, None));
}
