// State -> RGBA texture. Modes: 0 total mass through viridis; 1 channels as
// RGB (reference get_activation_colormap); 2 species: hue from (sum of P)
// mod 1, scaled by total mass (reference img_from_flp mode "both").
struct Params { n: u32, channels: u32, k: u32, mode: u32, scale: f32, _p0: f32, _p1: f32, _p2: f32 }

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> m: array<f32>;  // C grids
@group(0) @binding(2) var<storage, read> pw: array<f32>; // P, k grids
@group(0) @binding(3) var out: texture_storage_2d<rgba8unorm, write>;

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

// Reference vizutils._rgb_from_h, including its overshoot above 1 (clamped
// on store).
fn hue(h: f32) -> vec3f {
    let i = u32(h * 6.0) % 6u;
    let f = h * 6.0 - floor(h * 6.0);
    let q = 1.0 - f;
    let t = 1.0 + f;
    switch i {
        case 0u: { return vec3f(1.0, t, 0.0); }
        case 1u: { return vec3f(q, 1.0, 0.0); }
        case 2u: { return vec3f(0.0, 1.0, t); }
        case 3u: { return vec3f(0.0, q, 1.0); }
        case 4u: { return vec3f(t, 0.0, 1.0); }
        default: { return vec3f(1.0, 0.0, q); }
    }
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    var total = 0.0;
    var rgb = vec3f(0.0);
    for (var c = 0u; c < p.channels; c++) {
        let v = m[c * nn + cell];
        total += v;
        if (c < 3u) { rgb[c] = v; }
    }
    var col: vec3f;
    switch p.mode {
        case 1u: {
            if (p.channels == 1u) { rgb = vec3f(total); }
            col = rgb * p.scale;
        }
        case 2u: {
            var ps = 0.0;
            for (var gene = 0u; gene < p.k; gene++) { ps += pw[gene * nn + cell]; }
            col = hue(ps - floor(ps)) * clamp(total * p.scale, 0.0, 1.0);
        }
        default: { col = viridis(clamp(total * p.scale, 0.0, 1.0)); }
    }
    if (total != total) { col = vec3f(1.0, 0.0, 1.0); } // NaN shows magenta
    textureStore(out, vec2i(g.xy), vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), 1.0));
}
