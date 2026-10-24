// Flow per channel: F_c = sobel(U_c) (1 - alpha_c) - sobel(sum_c A_c) alpha_c,
// alpha_c = clamp((A_c / theta_A)^n, 0, 1). Writes the clipped displacement
// and the source's normalized mass for transport.wgsl.
// Axis 0 = row (i), axis 1 = column (j), as in the reference's (X, Y) arrays.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, _p0: u32, _p1: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> mass: array<f32>;  // C grids
@group(0) @binding(2) var<storage, read> u: array<f32>;     // C grids
// Per channel and cell: (clipped dt*F axis 0, axis 1, mass / footprint weight sum, 0).
@group(0) @binding(3) var<storage, read_write> disp: array<vec4f>;

// Zero outside the grid, matching scipy convolve2d(mode="same").
fn at_u(c: u32, i: i32, j: i32) -> f32 {
    let n = i32(p.n);
    if (i < 0 || j < 0 || i >= n || j >= n) { return 0.0; }
    return u[c * p.n * p.n + u32(i) * p.n + u32(j)];
}

fn at_sum_a(i: i32, j: i32) -> f32 {
    let n = i32(p.n);
    if (i < 0 || j < 0 || i >= n || j >= n) { return 0.0; }
    var s = 0.0;
    for (var c = 0u; c < p.channels; c++) {
        s += mass[c * p.n * p.n + u32(i) * p.n + u32(j)];
    }
    return s;
}

// Sobel gradient as (d/d axis0, d/d axis1), the reference's (sobel_y, sobel_x).
fn sobel_u(c: u32, i: i32, j: i32) -> vec2f {
    let d0 = (at_u(c, i + 1, j - 1) + 2.0 * at_u(c, i + 1, j) + at_u(c, i + 1, j + 1))
           - (at_u(c, i - 1, j - 1) + 2.0 * at_u(c, i - 1, j) + at_u(c, i - 1, j + 1));
    let d1 = (at_u(c, i - 1, j + 1) + 2.0 * at_u(c, i, j + 1) + at_u(c, i + 1, j + 1))
           - (at_u(c, i - 1, j - 1) + 2.0 * at_u(c, i, j - 1) + at_u(c, i + 1, j - 1));
    return vec2f(d0, d1);
}

fn sobel_sum_a(i: i32, j: i32) -> vec2f {
    let d0 = (at_sum_a(i + 1, j - 1) + 2.0 * at_sum_a(i + 1, j) + at_sum_a(i + 1, j + 1))
           - (at_sum_a(i - 1, j - 1) + 2.0 * at_sum_a(i - 1, j) + at_sum_a(i - 1, j + 1));
    let d1 = (at_sum_a(i - 1, j + 1) + 2.0 * at_sum_a(i, j + 1) + at_sum_a(i + 1, j + 1))
           - (at_sum_a(i - 1, j - 1) + 2.0 * at_sum_a(i, j - 1) + at_sum_a(i + 1, j - 1));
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
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let i = i32(g.y);
    let j = i32(g.x);
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    let grad_a = sobel_sum_a(i, j);
    let pos = vec2f(f32(i), f32(j)) + 0.5;
    let w = min(1.0, 2.0 * p.sigma);
    for (var c = 0u; c < p.channels; c++) {
        let a = mass[c * nn + cell];
        let q = max(a / p.theta_a, 0.0);
        var alpha = q * q;
        if (p.alpha_n != 2.0) { alpha = select(0.0, pow(q, p.alpha_n), q > 0.0); }
        alpha = clamp(alpha, 0.0, 1.0);
        let f = sobel_u(c, i, j) * (1.0 - alpha) - grad_a * alpha;
        var d = clamp(p.dt * f, vec2f(-p.ma), vec2f(p.ma));
        if (p.border == 0u) {
            // Wall: target centre mu = pos + d stays in [sigma, n - sigma].
            d = clamp(pos + d, vec2f(p.sigma), vec2f(f32(p.n) - p.sigma)) - pos;
        }
        // Normalize by the sum of this source's own f32 overlap weights (2 sigma
        // per axis in real arithmetic). Divide per axis: the product s.x * s.y
        // is the same rounded constant for nearly every cell, and dividing by
        // it scaled total mass by a fixed ~5e-8 every step.
        var s = vec2f(0.0);
        for (var o = -p.dd; o <= p.dd; o++) {
            s += clamp(0.5 + p.sigma - abs(f32(o) - d), vec2f(0.0), vec2f(w));
        }
        disp[c * nn + cell] = vec4f(d, div_rn(div_rn(a, s.x), s.y), 0.0);
    }
}
