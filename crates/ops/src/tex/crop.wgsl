// tex.crop: the pixels of the cut, copied one to one. The output has the size of the cut; the
// centre is rounded to whole pixels and moved in from the edges, so the cut lies inside.

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let all = vec2f(textureDimensions(in0));
    let wish = round(params.center * all - 0.5 * pn.resolution);
    let start = clamp(wish, vec2f(0.0), max(all - pn.resolution, vec2f(0.0)));
    return textureLoad(in0, vec2i(start) + vec2i(v.pos.xy), 0);
}
