// Fine lines that sway and drift. On a flat wall they look even. On a body they bend, because
// the audience sees the body from another place than the projector.
// @param lines float = 80 4..200 -- lines across the picture
// @param lit float = 0.45 0.02..1 -- lit share of the distance between two lines; 1 leaves no black
// @param lean float = 0.35 -2..2 -- how far the lines lean: 0 upright, 1 at 45 degrees
// @param sway float = 0.05 0..0.3 -- how far the lines swing out to the side, in picture widths
// @param speed float = 0.6 -10..10 -- lines passing a point each second; below 0 they run the other way
// @param look palette = ff4a36 ff9a30 ffdc7a 3cd6b4 2f6bff -- colours from left to right

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    // Heights count in picture widths, so a lean of 1 is 45 degrees.
    let aspect = 9.0 / 16.0;
    let y = v.uv.y * aspect;
    // Cycles instead of the plain show time, so the motion stays smooth in a show of days.
    let slow = 6.2831853 * vec2f(pn_cycle(0.049), pn_cycle(0.037));
    let swing = sin(y * 9.0 + v.uv.x * 4.0 + slow.x) + 0.5 * sin(y * 17.0 - v.uv.x * 7.0 - slow.y);
    let x = v.uv.x + params.lean * y + params.sway * swing;

    // One line per whole number, drawn with an edge one pixel wide.
    let count = x * params.lines - pn_cycle(params.speed);
    let off = abs(fract(count) - 0.5);
    let pixel = fwidth(x * params.lines);
    let line = clamp((0.5 * params.lit - off) / max(pixel, 1e-4) + 0.5, 0.0, 1.0);

    let colour = pn_colormap(params.look, clamp(v.uv.x + 0.5 * params.sway * swing, 0.0, 1.0)).rgb;
    return vec4f(colour * line, 1.0);
}
