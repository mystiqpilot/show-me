// Motion for a still camera (motion.rs has the settings), in two modes:
//
// - highlight: a background that follows the picture slowly, and for each
//   point how much it usually wavers (water, leaves, noise); what differs
//   from the background by more than that is marked and glows in a colour,
//   fading out over a quarter of a second;
// - magnify (Eulerian): brightness changes between about 0.5 and 4 per
//   second are amplified, so small movements and swaying show larger.
//
// Both work on a smaller copy (highlight half, magnify a quarter of the
// size), which also keeps the noise down.
//
// update: t0 = the picture so far (full size), t1 = the state before
// show:   t0 = the picture so far, t1 = the new state
// u.v[0] = mode (1 highlight, 2 magnify), fresh (1 starts over), strength 0-1, block (2 or 4)
// u.v[1] = one texel of the picture in uv, target size in pixels
// u.v[2] = highlight: background rate, waver rate, mark kept, settle rate
//          magnify: fast rate, slow rate
// u.v[3] = colour rgb, gain (show only)

fn small_picture(uv: vec2f) -> vec3f {
    // Half size: one bilinear tap averages a 2x2 block; a quarter: four taps.
    if (u.v[0].w < 3.0) {
        return textureSampleLevel(t0, linear, uv, 0.0).rgb;
    }
    let d = u.v[1].xy;
    var c = textureSampleLevel(t0, linear, uv + vec2f(-d.x, -d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(d.x, -d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(-d.x, d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(d.x, d.y), 0.0).rgb;
    return c * 0.25;
}

@fragment
fn update(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / u.v[1].zw;
    let y = luma(small_picture(uv));
    let magnify = u.v[0].x > 1.5;
    if (u.v[0].y > 0.5) {
        if (magnify) {
            return vec4f(y, y, 0.0, 1.0);
        }
        return vec4f(y, 0.01, y, 0.0);
    }
    let before = textureLoad(t1, vec2i(p.xy), 0);
    if (magnify) {
        return vec4f(mix(before.r, y, u.v[2].x), mix(before.g, y, u.v[2].y), 0.0, 1.0);
    }
    let strength = u.v[0].z;
    let background = before.r;
    var waver = before.g;
    let diff = abs(y - background);
    let limit = max(mix(5.0, 2.5, strength) * waver, mix(0.10, 0.025, strength));
    let moving = smoothstep(limit, 2.0 * limit, diff);
    // What moves joins the background four times slower, so a slow walker
    // is not swallowed by it; what differs but holds still (something that
    // stopped, or the place a thing left) joins it within a second or so.
    let changing = smoothstep(limit, 2.0 * limit, abs(y - before.b));
    let rate = mix(u.v[2].x, mix(u.v[2].w, 0.25 * u.v[2].x, changing), moving);
    if (moving < 0.5) {
        waver = mix(waver, max(diff, 0.004), u.v[2].y);
    }
    return vec4f(mix(background, y, rate), waver, y, max(moving, before.a * u.v[2].z));
}

@fragment
fn show(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / u.v[1].zw;
    let c = textureLoad(t0, vec2i(p.xy), 0).rgb;
    let s = textureSampleLevel(t1, linear, uv, 0.0);
    if (u.v[0].x < 1.5) {
        return vec4f(mix(c, u.v[3].rgb, 0.75 * s.a), 1.0);
    }
    // Changes the size of the noise are cored out; big ones (something
    // crossing the picture) are not small movements and pass as they are.
    let band = s.r - s.g;
    let core = mix(0.012, 0.005, u.v[0].z);
    let small = sign(band) * max(abs(band) - core, 0.0) * (1.0 - smoothstep(0.12, 0.25, abs(band)));
    let lift = clamp(u.v[3].w * small, -0.25, 0.25);
    return vec4f(clamp(c + vec3f(lift), vec3f(0.0), vec3f(1.0)), 1.0);
}
