// Put in front of every built-in pass. Each pass has its own uniforms (u),
// eight vec4s whose meaning the pass's file gives, and up to four textures.

struct U { v: array<vec4f, 8> }

@group(0) @binding(0) var linear: sampler;
@group(0) @binding(1) var<uniform> u: U;
@group(0) @binding(2) var t0: texture_2d<f32>;
@group(0) @binding(3) var t1: texture_2d<f32>;
@group(0) @binding(4) var t2: texture_2d<f32>;
@group(0) @binding(5) var t3: texture_2d<f32>;

// A triangle that covers the whole target.
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

// BT.601 brightness, as the rest of the app measures it.
fn luma(c: vec3f) -> f32 {
    return dot(c, vec3f(0.299, 0.587, 0.114));
}
