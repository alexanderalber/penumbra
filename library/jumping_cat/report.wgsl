// The timetable for a table, a column per stop: its number (0: no such stop), the time wanted
// (-1: none given), the time of arrival, seconds late.
//
// in0: plan.wgsl's picture

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let i = i32(v.pos.x) + 1;
    if (i > i32(textureLoad(in0, vec2i(0, 0), 0).z)) { return vec4f(0.0); }
    let t = textureLoad(in0, vec2i(5, i), 0);
    // To the 64th of a second, which prints as a short number.
    return vec4f(f32(i), round(t.xyz * 64.0) / 64.0);
}
