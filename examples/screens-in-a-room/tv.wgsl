// A television set around a picture, folded from one flat rectangle of 16 x 16 cells.
// The 8 x 8 cells in the middle are the glass and lie exactly on the rectangle that
// view.screen_mapper gives out. The cells around them become the frame, the sides and the back.
// pic0: the picture on the glass.
// @param frame float = 0.05 0..0.1 -- width of the frame around the glass in metres
// @param depth float = 0.34 0.05..0.6 -- how far the set reaches back in metres

// Cells from the middle, -8 to 8.
fn cells(uv: vec2f) -> vec2f {
    return (uv * 2.0 - 1.0) * 8.0;
}

fn pn_vertex(v: PnModelVertex) -> PnModelVertex {
    var o = v;
    let c = cells(v.uv);
    let ring = max(abs(c.x), abs(c.y));
    // The glass is the inner half of the cells at the full size of the rectangle.
    let glass = clamp(c, vec2f(-4.0), vec2f(4.0)) / 4.0;
    let half = vec2f(v.position.x, v.position.z) / select(c / 8.0, vec2f(1.0), c == vec2f(0.0));
    let edge = clamp(abs(c) - 4.0, vec2f(0.0), vec2f(1.0)) * sign(c) * params.frame;
    var place = glass * abs(half) * vec2f(1.0, -1.0) + edge * vec2f(1.0, -1.0);
    // Towards the back (+y in the model) the case gets narrower and closes.
    var back = 0.0;
    if (ring > 4.5) { back = -0.012; }
    if (ring > 5.5) { back = 0.3 * params.depth; }
    if (ring > 6.5) { back = params.depth; place *= 0.72; }
    if (ring > 7.5) { place = vec2f(0.0); }
    o.position = vec3f(place.x, back, place.y);
    return o;
}

fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    let c = cells(s.uv);
    let ring = max(abs(c.x), abs(c.y));
    // The case has flat faces, so its normal comes from the faces themselves.
    let n = normalize(cross(dpdx(s.position), dpdy(s.position)));
    o.normal = select(-n, n, dot(n, s.view) > 0.0);
    let picture = textureSampleLevel(pic0, pn_clamp, c / 8.0 + 0.5, 0.0);
    if (ring < 4.0) {
        o.color = vec4f(picture.rgb, 1.0);
        o.lighting = PN_UNLIT;
    }
    return o;
}
