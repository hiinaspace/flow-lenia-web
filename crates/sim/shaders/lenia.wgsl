// Vanilla single-channel Flow-Lenia, after Thomick/FlowLenia flowlenia_vanilla.py.
// Grid is n x n, row-major; axis 0 = row (i), axis 1 = column (j), as in the
// reference's (X, Y) arrays. Entry points run in this order each step:
// load -> [fft fwd] -> spectral -> [fft inv] -> growth -> flow -> transport.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    color_scale: f32, _p0: u32, _p1: u32, _p2: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> mass: array<f32>;
@group(0) @binding(2) var<storage, read_write> fa: array<vec2f>;   // FFT(A)
@group(0) @binding(3) var<storage, read> fk: array<vec2f>;         // FFT(kernel i), k grids
@group(0) @binding(4) var<storage, read_write> z: array<vec2f>;    // packed kernel pairs
@group(0) @binding(5) var<storage, read> kp: array<vec4f>;         // (m, s, h, 0) per kernel
@group(0) @binding(6) var<storage, read_write> u: array<f32>;      // growth field U
// Per source cell: (clipped dt*F axis 0, axis 1, mass / footprint weight sum, 0).
@group(0) @binding(7) var<storage, read_write> disp: array<vec4f>;
@group(0) @binding(8) var<storage, read_write> next: array<f32>;   // A after transport

fn cell(g: vec3u) -> u32 { return g.y * p.n + g.x; }

@compute @workgroup_size(8, 8)
fn load(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    fa[cell(g)] = vec2f(mass[cell(g)], 0.0);
}

// z[j] = fk[2j] * fa + i * fk[2j+1] * fa. Both products are spectra of real
// fields, so the inverse FFT of z[j] is u_2j + i u_2j+1.
@compute @workgroup_size(8, 8)
fn spectral(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let c = cell(g);
    let nn = p.n * p.n;
    let a = fa[c];
    for (var j = 0u; j < p.npairs; j++) {
        let k0 = fk[2u * j * nn + c];
        let p0 = vec2f(a.x * k0.x - a.y * k0.y, a.x * k0.y + a.y * k0.x);
        var p1 = vec2f(0.0);
        if (2u * j + 1u < p.k) {
            let k1 = fk[(2u * j + 1u) * nn + c];
            p1 = vec2f(a.x * k1.x - a.y * k1.y, a.x * k1.y + a.y * k1.x);
        }
        z[j * nn + c] = p0 + vec2f(-p1.y, p1.x);
    }
}

fn growth_k(x: f32, i: u32) -> f32 {
    let q = kp[i];
    let d = (x - q.x) / q.y;
    return (2.0 * exp(-d * d / 2.0) - 1.0) * q.z;
}

@compute @workgroup_size(8, 8)
fn growth(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let c = cell(g);
    let nn = p.n * p.n;
    var acc = 0.0;
    for (var j = 0u; j < p.npairs; j++) {
        let v = z[j * nn + c];
        acc += growth_k(v.x, 2u * j);
        if (2u * j + 1u < p.k) { acc += growth_k(v.y, 2u * j + 1u); }
    }
    u[c] = acc;
}

// Zero outside the grid, matching scipy convolve2d(mode="same").
fn at_u(i: i32, j: i32) -> f32 {
    let n = i32(p.n);
    if (i < 0 || j < 0 || i >= n || j >= n) { return 0.0; }
    return u[u32(i) * p.n + u32(j)];
}

fn at_a(i: i32, j: i32) -> f32 {
    let n = i32(p.n);
    if (i < 0 || j < 0 || i >= n || j >= n) { return 0.0; }
    return mass[u32(i) * p.n + u32(j)];
}

// Sobel gradient as (d/d axis0, d/d axis1), the reference's (sobel_y, sobel_x).
fn sobel_u(i: i32, j: i32) -> vec2f {
    let d0 = (at_u(i + 1, j - 1) + 2.0 * at_u(i + 1, j) + at_u(i + 1, j + 1))
           - (at_u(i - 1, j - 1) + 2.0 * at_u(i - 1, j) + at_u(i - 1, j + 1));
    let d1 = (at_u(i - 1, j + 1) + 2.0 * at_u(i, j + 1) + at_u(i + 1, j + 1))
           - (at_u(i - 1, j - 1) + 2.0 * at_u(i, j - 1) + at_u(i + 1, j - 1));
    return vec2f(d0, d1);
}

fn sobel_a(i: i32, j: i32) -> vec2f {
    let d0 = (at_a(i + 1, j - 1) + 2.0 * at_a(i + 1, j) + at_a(i + 1, j + 1))
           - (at_a(i - 1, j - 1) + 2.0 * at_a(i - 1, j) + at_a(i - 1, j + 1));
    let d1 = (at_a(i - 1, j + 1) + 2.0 * at_a(i, j + 1) + at_a(i + 1, j + 1))
           - (at_a(i - 1, j - 1) + 2.0 * at_a(i, j - 1) + at_a(i + 1, j - 1));
    return vec2f(d0, d1);
}

// a / b with one FMA residual correction. Hardware f32 division is often a
// reciprocal approximation with a consistent bias (RADV drifted total mass by
// -4e-8 per step without this); the correction makes it effectively
// correctly rounded, so rounding errors no longer share a sign.
fn div_rn(a: f32, b: f32) -> f32 {
    let q = a / b;
    return fma(fma(-q, b, a), 1.0 / b, q);
}

@compute @workgroup_size(8, 8)
fn flow(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let i = i32(g.y);
    let j = i32(g.x);
    let a = mass[cell(g)];
    let alpha = clamp(a * a, 0.0, 1.0); // (A / C)^2 with C = 1
    let f = sobel_u(i, j) * (1.0 - alpha) - sobel_a(i, j) * alpha;
    var d = clamp(p.dt * f, vec2f(-p.ma), vec2f(p.ma));
    if (p.border == 0u) {
        // Wall: target centre mu = pos + d stays in [sigma, n - sigma].
        let pos = vec2f(f32(i), f32(j)) + 0.5;
        d = clamp(pos + d, vec2f(p.sigma), vec2f(f32(p.n) - p.sigma)) - pos;
    }
    // Normalize by the sum of this source's own f32 overlap weights (2 sigma
    // per axis in real arithmetic). Divide per axis: the product s.x * s.y is
    // the same rounded constant for nearly every cell, and dividing by it
    // scaled total mass by a fixed ~5e-8 every step.
    let w = min(1.0, 2.0 * p.sigma);
    var s = vec2f(0.0);
    for (var o = -p.dd; o <= p.dd; o++) {
        s += clamp(0.5 + p.sigma - abs(f32(o) - d), vec2f(0.0), vec2f(w));
    }
    disp[cell(g)] = vec4f(d, div_rn(div_rn(a, s.x), s.y), 0.0);
}

// Reintegration tracking, gather form. Each source cell's mass moves to a box
// of half-width sigma centred at its target; each destination sums the overlap.
// Distances use the integer cell offset minus the source's small displacement
// rather than differences of absolute positions, to keep f32 cancellation
// out of the overlap weights.
@compute @workgroup_size(8, 8)
fn transport(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let i = i32(g.y);
    let j = i32(g.x);
    let n = i32(p.n);
    let w = min(1.0, 2.0 * p.sigma);
    var acc = 0.0;
    for (var di = -p.dd; di <= p.dd; di++) {
        for (var dj = -p.dd; dj <= p.dd; dj++) {
            var si = i - di;
            var sj = j - dj;
            if (p.border == 0u) {
                if (si < 0 || sj < 0 || si >= n || sj >= n) { continue; }
            } else {
                si = (si + n) % n;
                sj = (sj + n) % n;
            }
            let src = disp[u32(si) * p.n + u32(sj)];
            if (src.z == 0.0) { continue; }
            let dist = abs(vec2f(f32(di), f32(dj)) - src.xy);
            let ov = clamp(0.5 + p.sigma - dist, vec2f(0.0), vec2f(w));
            acc += src.z * ov.x * ov.y;
        }
    }
    next[cell(g)] = acc;
}
