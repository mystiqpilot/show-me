// Anti-haze (haze.rs has the statistics).
//
// t0 = the picture so far (full size), t1 = transmission coefficients (small:
// t = a * grey + b), t2 = blurred dehazed brightness (a quarter of the
// size), t3 = the tile curves (256 wide, one row per tile).
// u.v[0] = air light rgb, least transmission
// u.v[1] = one texel of t0 in uv, target size in pixels
// u.v[2] = strength 0-1, noise sigma, tiles across, -
// u.v[3] = blur step in uv (x, y), blur sigma in texels, -

fn clear(c: vec3f, uv: vec2f) -> vec3f {
    let ab = textureSampleLevel(t1, linear, uv, 0.0).xy;
    let t = clamp(ab.x * luma(c) + ab.y, u.v[0].w, 1.0);
    let air = u.v[0].rgb;
    return clamp((c - air) / t + air, vec3f(0.0), vec3f(1.0));
}

// A quarter-size dehazed brightness: each texel averages a 4x4 block in
// four bilinear taps.
@fragment
fn down(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / u.v[1].zw;
    let d = u.v[1].xy;
    var c = textureSampleLevel(t0, linear, uv + vec2f(-d.x, -d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(d.x, -d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(-d.x, d.y), 0.0).rgb;
    c += textureSampleLevel(t0, linear, uv + vec2f(d.x, d.y), 0.0).rgb;
    return vec4f(luma(clear(c * 0.25, uv)), 0.0, 0.0, 1.0);
}

// One direction of a Gaussian blur of the red channel.
@fragment
fn blur(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / u.v[1].zw;
    let step = u.v[3].xy;
    let sigma = u.v[3].z;
    var sum = 0.0;
    var weight = 0.0;
    for (var i = -6; i <= 6; i++) {
        let w = exp(-f32(i * i) / (2.0 * sigma * sigma));
        sum += w * textureSampleLevel(t0, linear, uv + f32(i) * step, 0.0).r;
        weight += w;
    }
    return vec4f(sum / weight, 0.0, 0.0, 1.0);
}

fn tile_curve(tile: vec2i, level: f32) -> f32 {
    let tiles = i32(u.v[2].z);
    let row = clamp(tile.y, 0, tiles - 1) * tiles + clamp(tile.x, 0, tiles - 1);
    let x = clamp(level, 0.0, 1.0) * 255.0;
    let i = min(i32(floor(x)), 254);
    let a = textureLoad(t3, vec2i(i, row), 0).r;
    let b = textureLoad(t3, vec2i(i + 1, row), 0).r;
    return mix(a, b, x - f32(i));
}

// The curve at this point: the four nearest tiles' curves, blended.
fn curve(uv: vec2f, level: f32) -> f32 {
    let g = uv * u.v[2].z - 0.5;
    let base = vec2i(floor(g));
    let f = g - floor(g);
    let top = mix(tile_curve(base, level), tile_curve(base + vec2i(1, 0), level), f.x);
    let bottom = mix(tile_curve(base + vec2i(0, 1), level), tile_curve(base + vec2i(1, 1), level), f.x);
    return mix(top, bottom, f.y);
}

// The haze off, then the curve on the smooth brightness and the detail on
// top: raised as much as the curve raises contrast there, but not where it
// is as small as the noise (left as it is) or a big edge (no halos).
@fragment
fn apply(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / u.v[1].zw;
    let c = textureLoad(t0, vec2i(p.xy), 0).rgb;
    let j = clear(c, uv);
    let y = luma(j);
    let l = textureSampleLevel(t2, linear, uv, 0.0).r;
    let amount = u.v[2].x;
    let noise = u.v[2].y;
    let base = curve(uv, l);
    let slope = (curve(uv, l + 0.02) - curve(uv, l - 0.02)) / 0.04;
    let d = y - l;
    let signal = smoothstep(1.5 * noise, 3.0 * noise + 0.002, abs(d));
    let edge = 1.0 - smoothstep(0.10, 0.30, abs(d));
    let gain = 1.0 + max(slope * (1.0 + 0.6 * amount) - 1.0, 0.0) * signal * edge;
    let lift = base + d * gain - y;
    // A little dither, so smooth skies do not band in 8 bits.
    let dither = (fract(sin(dot(p.xy, vec2f(12.9898, 78.233))) * 43758.5453) - 0.5) / 255.0;
    return vec4f(clamp(j + lift + dither, vec3f(0.0), vec3f(1.0)), 1.0);
}
