// State -> RGBA texture. Modes: 0 total mass through viridis; 1 channels as
// RGB (reference get_activation_colormap); 2 species: hue from (sum of P)
// mod 1, scaled by total mass (reference img_from_flp mode "both"); 3
// channels mixed in Oklab, mass-weighted, lightness from total mass; 4
// species from the top three principal axes of P (the `pca` entry point
// keeps them in `pca`, warm-started each frame), lightness from total mass.
struct Params { n: u32, channels: u32, k: u32, mode: u32, scale: f32, _p0: f32, _p1: f32, _p2: f32 }

// Genes past MAXK are ignored by mode 4.
const MAXK: u32 = 32u;
const AXES: u32 = 3u;

struct Pca {
    mean: array<f32, MAXK>,
    axis: array<f32, 96>, // AXES * MAXK, axis-major
    sd: vec4f,            // xyz: std dev along each axis; w: 1 once initialized
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> m: array<f32>;  // C grids
@group(0) @binding(2) var<storage, read> pw: array<f32>; // P, k grids
@group(0) @binding(3) var out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(4) var<storage, read_write> pca: Pca;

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

// Oklab (Ottosson 2020) to linear sRGB.
fn oklab_linear(lab: vec3f) -> vec3f {
    let l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l = l_ * l_ * l_;
    let mm = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    return vec3f(
        4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * mm + 1.7076147010 * s,
    );
}

fn srgb_encode(c: vec3f) -> vec3f {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3f(0.0031308));
}

// Display colour for Oklab lightness `l` and chroma vector `ab`, shrinking
// the chroma (hue and lightness kept) until it fits the sRGB gamut.
fn oklab_display(l: f32, ab: vec2f) -> vec3f {
    var c = oklab_linear(vec3f(l, ab));
    if (all(c >= vec3f(0.0)) && all(c <= vec3f(1.0))) { return srgb_encode(c); }
    var lo = 0.0;
    var hi = 1.0;
    for (var i = 0; i < 8; i++) {
        let mid = 0.5 * (lo + hi);
        c = oklab_linear(vec3f(l, ab * mid));
        if (all(c >= vec3f(0.0)) && all(c <= vec3f(1.0))) { lo = mid; } else { hi = mid; }
    }
    return srgb_encode(clamp(oklab_linear(vec3f(l, ab * lo)), vec3f(0.0), vec3f(1.0)));
}

// Full-mass lightness, kept well under white so there is gamut left for chroma.
const L_MAX: f32 = 0.72;

fn genes() -> u32 {
    return min(p.k, MAXK);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    var total = 0.0;
    var rgb = vec3f(0.0);
    var ab = vec2f(0.0);
    for (var c = 0u; c < p.channels; c++) {
        let v = m[c * nn + cell];
        total += v;
        if (c < 3u) { rgb[c] = v; }
        // Channel hues evenly spaced from Oklab red (~30 degrees).
        let h = 0.5236 + 6.2832 * f32(c) / f32(p.channels);
        ab += v * vec2f(cos(h), sin(h));
    }
    let t = clamp(total * p.scale, 0.0, 1.0);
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
        case 3u: {
            // Mass-weighted mean of the channel chroma vectors: one channel
            // gives its full hue, equal parts give grey.
            var mix_ab = vec2f(0.0);
            if (p.channels > 1u && total > 0.0) { mix_ab = 0.22 * ab / total; }
            col = oklab_display(L_MAX * t, mix_ab * t);
        }
        case 4u: {
            var z = vec3f(0.0);
            for (var gene = 0u; gene < genes(); gene++) {
                let d = pw[gene * nn + cell] - pca.mean[gene];
                z += d * vec3f(pca.axis[gene], pca.axis[MAXK + gene], pca.axis[2u * MAXK + gene]);
            }
            // Two std devs along an axis is full scale.
            z = clamp(z / (2.0 * max(pca.sd.xyz, vec3f(1e-6))), vec3f(-1.0), vec3f(1.0));
            let l = t * (L_MAX + 0.1 * z.z);
            col = oklab_display(l, 0.22 * z.xy * t);
        }
        default: { col = viridis(t); }
    }
    if (total != total) { col = vec3f(1.0, 0.0, 1.0); } // NaN shows magenta
    textureStore(out, vec2i(g.xy), vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), 1.0));
}

// Mode 4's statistics, one workgroup: mass-weighted moments of P over a
// SIDE x SIDE grid of sample cells, then a few rounds of subspace iteration
// on the covariance, starting from last frame's axes so they (and their
// signs) stay put from frame to frame.
const SIDE: u32 = 64u;
const TILE: u32 = 64u;
const WG: u32 = 256u;
const DIM: u32 = MAXK + 1u;

var<workgroup> tile_w: array<f32, TILE>;
var<workgroup> tile_d: array<f32, 2048>; // TILE * MAXK
// Augmented moments sum(w a_i a_j), a = (1, P - shift), DIM x DIM.
var<workgroup> mom: array<f32, 1089>;
var<workgroup> shift: array<f32, MAXK>;

@compute @workgroup_size(256)
fn pca_stats(@builtin(local_invocation_index) li: u32) {
    let k = genes();
    let dim = k + 1u;
    let nn = p.n * p.n;
    let side = min(p.n, SIDE);
    let stride = p.n / side;
    let samples = side * side;
    // Moments are taken about last frame's mean to keep f32 cancellation small.
    if (li < k) { shift[li] = pca.mean[li]; }
    var acc: array<f32, 5>; // ceil(DIM^2 / WG)
    for (var e = 0u; e < 5u; e++) { acc[e] = 0.0; }
    workgroupBarrier();

    for (var base = 0u; base < samples; base += TILE) {
        if (li < TILE) {
            let s = base + li;
            let cell = (stride * (s / side) + stride / 2u) * p.n + stride * (s % side) + stride / 2u;
            var w = 0.0;
            for (var c = 0u; c < p.channels; c++) { w += m[c * nn + cell]; }
            tile_w[li] = w;
            for (var gene = 0u; gene < k; gene++) {
                tile_d[li * MAXK + gene] = pw[gene * nn + cell] - shift[gene];
            }
        }
        workgroupBarrier();
        for (var e = 0u; e < 5u; e++) {
            let idx = li + e * WG;
            if (idx < dim * dim) {
                let i = idx / dim;
                let j = idx % dim;
                if (i <= j) {
                    for (var s = 0u; s < TILE; s++) {
                        var a = tile_w[s];
                        if (i > 0u) { a *= tile_d[s * MAXK + i - 1u]; }
                        if (j > 0u) { a *= tile_d[s * MAXK + j - 1u]; }
                        acc[e] += a;
                    }
                }
            }
        }
        workgroupBarrier();
    }
    for (var e = 0u; e < 5u; e++) {
        let idx = li + e * WG;
        if (idx < dim * dim) { mom[idx] = acc[e]; }
    }
    workgroupBarrier();
    if (li != 0u) { return; }

    let wsum = mom[0];
    if (!(wsum > 1e-6)) { return; } // empty (or NaN) world: keep last frame's axes
    var mean_d: array<f32, MAXK>;
    for (var i = 0u; i < k; i++) { mean_d[i] = mom[i + 1u] / wsum; }
    // Covariance, upper triangle mirrored, in place over mom's (i+1, j+1) block.
    for (var i = 0u; i < k; i++) {
        for (var j = i; j < k; j++) {
            let c = mom[(i + 1u) * dim + j + 1u] / wsum - mean_d[i] * mean_d[j];
            mom[(i + 1u) * dim + j + 1u] = c;
            mom[(j + 1u) * dim + i + 1u] = c;
        }
    }
    let fresh = pca.sd.w == 0.0;
    var v: array<f32, 96>;
    for (var a = 0u; a < AXES; a++) {
        for (var i = 0u; i < k; i++) {
            var x = pca.axis[a * MAXK + i];
            // First frame: fixed, generic start vectors.
            if (fresh) { x = fract(sin(f32(a * 97u + i * 13u + 1u)) * 43758.5453) - 0.5; }
            v[a * MAXK + i] = x;
        }
        if (fresh) {
            var norm = 0.0;
            for (var i = 0u; i < k; i++) { norm += v[a * MAXK + i] * v[a * MAXK + i]; }
            let inv = inverseSqrt(max(norm, 1e-20));
            for (var i = 0u; i < k; i++) { v[a * MAXK + i] *= inv; }
        }
    }
    var lam = vec3f(0.0);
    for (var it = 0; it < select(4, 40, fresh); it++) {
        for (var a = 0u; a < AXES; a++) {
            // y = C v_a, then Gram-Schmidt against the axes before it.
            var y: array<f32, MAXK>;
            for (var i = 0u; i < k; i++) {
                var s = 0.0;
                for (var j = 0u; j < k; j++) { s += mom[(i + 1u) * dim + j + 1u] * v[a * MAXK + j]; }
                y[i] = s;
            }
            var ray = 0.0;
            for (var i = 0u; i < k; i++) { ray += y[i] * v[a * MAXK + i]; }
            lam[a] = max(ray, 0.0);
            for (var b = 0u; b < a; b++) {
                var d = 0.0;
                for (var i = 0u; i < k; i++) { d += y[i] * v[b * MAXK + i]; }
                for (var i = 0u; i < k; i++) { y[i] -= d * v[b * MAXK + i]; }
            }
            var norm = 0.0;
            for (var i = 0u; i < k; i++) { norm += y[i] * y[i]; }
            // A rank-deficient C (one species) has nothing to say here; keep v.
            if (norm > 1e-20) {
                let inv = inverseSqrt(norm);
                for (var i = 0u; i < k; i++) { v[a * MAXK + i] = y[i] * inv; }
            }
        }
    }
    for (var i = 0u; i < k; i++) {
        pca.mean[i] = shift[i] + mean_d[i];
        for (var a = 0u; a < AXES; a++) { pca.axis[a * MAXK + i] = v[a * MAXK + i]; }
    }
    // Floor keeps a near-monoculture from blowing mutation noise up to full
    // saturation; P genes are O(1), so 0.03 is a small fraction of a species gap.
    let sd = max(sqrt(lam), vec3f(0.03));
    pca.sd = vec4f(select(mix(pca.sd.xyz, sd, 0.2), sd, fresh), 1.0);
}
