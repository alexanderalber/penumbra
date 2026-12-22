// tex.blob_track: the input shrunk to the size the tracker reads back (the mean over each output
// pixel's footprint), as it looks over black, opaque. The colours are premultiplied, so they
// already are that. Dividing by alpha would give a pixel that is all but transparent its full
// brightness, and a blob on a transparent picture would grow by its faintest edge.

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let footprint = vec2f(textureDimensions(in0)) * pn.texel;
    return vec4f(pn_area(in0, pn_clamp, v.uv, footprint).rgb, 1.0);
}
