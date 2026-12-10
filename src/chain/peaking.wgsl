// Focus peaking (focus.rs has the meter): the sharpest edges painted in a
// colour. Edges are found in the picture before the other tools, so anti-haze
// does not make a soft picture look sharp, and drawn two pixels wide, so they
// stay visible when the window shows a big picture smaller.
//
// t0 = the picture so far, t1 = the picture before the tools.
// u.v[0] = colour rgb, edge strength from which it paints
// u.v[1] = -, -, size in pixels

fn grey_at(q: vec2i) -> f32 {
    let size = vec2i(u.v[1].zw);
    return luma(textureLoad(t1, clamp(q, vec2i(0), size - 1), 0).rgb);
}

@fragment
fn peaking(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let q = vec2i(p.xy);
    var v: array<f32, 16>;
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            v[j * 4 + i] = grey_at(q + vec2i(i - 1, j - 1));
        }
    }
    // Sobel at this pixel and its right, lower and lower right neighbours.
    var g = 0.0;
    for (var j = 1; j < 3; j++) {
        for (var i = 1; i < 3; i++) {
            let k = j * 4 + i;
            let gx = (v[k - 3] + 2.0 * v[k + 1] + v[k + 5] - v[k - 5] - 2.0 * v[k - 1] - v[k + 3]) / 4.0;
            let gy = (v[k + 3] + 2.0 * v[k + 4] + v[k + 5] - v[k - 5] - 2.0 * v[k - 4] - v[k - 3]) / 4.0;
            g = max(g, sqrt(gx * gx + gy * gy));
        }
    }
    let c = textureLoad(t0, q, 0).rgb;
    let threshold = u.v[0].w;
    let w = smoothstep(threshold, 1.4 * threshold, g);
    return vec4f(mix(c, u.v[0].rgb, w), 1.0);
}
