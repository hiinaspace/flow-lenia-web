// Flow per channel: F_c = sobel(U_c) (1 - alpha_c) - sobel(sum_c A_c) alpha_c,
// alpha_c = clamp((A_c / theta_A)^n, 0, 1), plus external forces (uniform
// gravity, pull to the centre, a painted static field, the mouse). Writes the
// clipped displacement and the source's normalized mass for transport.wgsl.
// With momentum on, the displacement is m * v + dt * F, where v is the
// cell's last displacement as carried here by transport (mass-weighted).
// Axis 0 = row (i), axis 1 = column (j), as in the reference's (X, Y) arrays.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, momentum: u32, sinks: u32, // momentum: velocity carried; sinks: sink field on (transport)
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> mass: array<f32>;  // C grids
@group(0) @binding(2) var<storage, read> u: array<f32>;     // C grids
// Per channel and cell: (clipped dt*F axis 0, axis 1, mass / footprint weight sum, 0).
@group(0) @binding(3) var<storage, read_write> disp: array<vec4f>;

// All vectors are (axis 0, axis 1) = (row, column), in F's units.
struct Forces {
    gravity: vec2f,
    center: vec2f,     // where `pull` points
    pull: f32,
    field_gain: f32,
    retain: f32,       // momentum: share of last step's displacement kept
    mouse_mode: u32,   // 0 off, 1 point force (attract > 0, repel < 0), 2 smudge
    mouse: vec2f,
    mouse_radius: f32,
    mouse_strength: f32,
    drag: vec2f,       // smudge direction, cells per frame
    _p: vec2f,
    channel_gain: vec4f, // per-channel multiplier on the painted field (splitters)
}
@group(0) @binding(4) var<uniform> fx: Forces;
@group(0) @binding(5) var<storage, read> field: array<vec2f>; // painted, per cell
@group(0) @binding(6) var<storage, read> vel: array<vec2f>;   // C grids, from transport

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

// b - a, the short way round on a torus.
fn offset(b: vec2f, a: vec2f) -> vec2f {
    var d = b - a;
    if (p.border == 1u) {
        let n = f32(p.n);
        d -= n * round(d / n);
    }
    return d;
}

fn ext_force(pos: vec2f, cell: u32) -> vec2f {
    var f = fx.gravity;
    if (fx.pull != 0.0) {
        // Ramps up over the inner 8 cells so the centre doesn't jitter.
        let d = fx.center - pos;
        let r = length(d);
        if (r > 0.0) { f += fx.pull * d / r * min(1.0, r / 8.0); }
    }
    if (fx.mouse_mode != 0u) {
        let d = offset(fx.mouse, pos);
        let q = dot(d, d) / (fx.mouse_radius * fx.mouse_radius);
        if (q < 1.0) {
            let fall = (1.0 - q) * (1.0 - q);
            if (fx.mouse_mode == 1u) {
                let r = length(d);
                if (r > 0.0) { f += fx.mouse_strength * fall * d / r * min(1.0, r / 2.0); }
            } else {
                f += fx.mouse_strength * fall * fx.drag;
            }
        }
    }
    return f;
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
    let ext = ext_force(pos, cell);
    let painted = fx.field_gain * field[cell];
    for (var c = 0u; c < p.channels; c++) {
        let a = mass[c * nn + cell];
        let q = max(a / p.theta_a, 0.0);
        var alpha = q * q;
        if (p.alpha_n != 2.0) { alpha = select(0.0, pow(q, p.alpha_n), q > 0.0); }
        alpha = clamp(alpha, 0.0, 1.0);
        let f = sobel_u(c, i, j) * (1.0 - alpha) - grad_a * alpha + ext
            + fx.channel_gain[c] * painted;
        var u = p.dt * f;
        if (p.momentum == 1u) { u += fx.retain * vel[c * nn + cell]; }
        var d = clamp(u, vec2f(-p.ma), vec2f(p.ma));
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
