// Mass -> colormapped RGBA texture.
struct Params { w: u32, h: u32, scale: f32, _pad: f32 }

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> m: array<f32>;
@group(0) @binding(2) var out: texture_storage_2d<rgba8unorm, write>;

// Polynomial fit to matplotlib's viridis.
fn viridis(t: f32) -> vec3f {
    let c0 = vec3f(0.2777273272234177, 0.005407344544966578, 0.3340998053353061);
    let c1 = vec3f(0.1050930431085774, 1.404613529898575, 1.384590162594685);
    let c2 = vec3f(-0.3308618287255563, 0.214847559468213, 0.09509516302823659);
    let c3 = vec3f(-4.634230498983486, -5.799100973351585, -19.33244095627987);
    let c4 = vec3f(6.228269936347081, 14.17993336680509, 56.69055260068105);
    let c5 = vec3f(4.776384997670288, -13.74514537774601, -65.35303263337234);
    let c6 = vec3f(-5.435455855934631, 4.645852612178535, 26.3124352495832);
    return c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6)))));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.w || g.y >= p.h) { return; }
    let v = m[g.y * p.w + g.x];
    let t = clamp(v * p.scale, 0.0, 1.0);
    var c = viridis(t);
    if (v != v) { c = vec3f(1.0, 0.0, 1.0); } // NaN shows magenta
    textureStore(out, vec2i(g.xy), vec4f(c, 1.0));
}
