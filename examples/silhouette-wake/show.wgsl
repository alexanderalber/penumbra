// The count tells how many stripes have passed since the person left a pixel.
// Each pixel counts at the same rate.
// Pixels the person uncovered together therefore have the same count.
// A line of equal count traces the edge of the person at that moment.
// Fast steps spread these outlines apart.
// Slow steps crowd them together.
//
// Where nobody has been there is no such moment.
// There the count falls towards the right, which sends upright stripes across the wall.
// @param speed float = 2.3 -10..10 -- stripes a second passing each point
// @param across float = 6.5 -60..60 -- upright stripes across the wall nobody has touched. Above 0 they run to the right, below 0 to the left
// @param round float = 15 1..60 -- stripes until the colours come round again
// @param gap float = 0.34 0..0.95 -- black share of each stripe. 0 gives plain colour bands
// @param saturation float = 1 0..1 -- 0 gives white stripes on black
// @param look palette -- colours of one round. Empty is a rainbow
// @param threshold float = 0.5 0..1 -- mask value from which a pixel counts as the person

fn stripe_colour(hue: f32) -> vec3f {
    var colour: vec3f;
    if params.look.count > 0 {
        colour = pn_colormap(params.look, fract(hue)).rgb;
    } else {
        let k = fract(hue + vec3f(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0;
        colour = clamp(abs(k - 3.0) - 1.0, vec3f(0.0), vec3f(1.0));
    }
    return mix(vec3f(1.0), colour, params.saturation);
}

// Integrate the lit part of each period across a pixel.
// This keeps narrow bands bright and closes the seam at zero gap.
fn area(x: f32, duty: f32) -> f32 {
    return floor(x) * duty + min(fract(x), duty);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let last = textureLoad(in0, vec2i(v.pos.xy), 0);
    let offset = select(0.0, last.a - 0.5, last.a > 0.0);

    // Reduce whole blocks before adding fine detail to a long-running count.
    let cycle = max(params.round, 1.0);
    // The show time as whole seconds and a fraction stays exact for months.
    let now = pn_drift(1.0);
    let blocks = f32(now.cell / 256);
    let elapsed = blocks - last.r;
    let per_block = 256.0 * params.speed;
    let fine = f32(now.cell % 256) - last.g + (now.part - last.b) - offset;
    let upright = select(v.uv.x * params.across, 0.0, last.a > 0.0);
    let count = fine * params.speed - upright;
    // A colour cycle can contain a fractional number of stripes.
    let x = fract(count + fract(elapsed * fract(per_block)));
    let hue = -(count + (elapsed * (per_block % cycle)) % cycle) / cycle;

    // Measure local slope without letting an old tear wash out both edges.
    let dx = dpdx(count) + dpdx(elapsed) * per_block;
    let dy = dpdy(count) + dpdy(elapsed) * per_block;
    // A jump between visits says nothing about stripe width on either side.
    let slope = abs(vec2f(dx, dy));
    let local = select(slope, vec2f(0.0), slope > vec2f(0.6));
    let width = max(local.x + local.y, 0.001);
    let duty = 1.0 - params.gap;
    let coverage = (area(x + width * 0.5, duty) - area(x - width * 0.5, duty)) / width;

    // Always honour the live mask, even where memory rejected a speck.
    let person = textureSampleLevel(in1, pn_clamp, v.uv, 0.0).r;
    let colour = stripe_colour(hue);
    let lit = select(clamp(coverage, 0.0, 1.0), 1.0, params.gap == 0.0);
    return vec4f(colour * lit * (1.0 - step(params.threshold, person)), 1.0);
}
