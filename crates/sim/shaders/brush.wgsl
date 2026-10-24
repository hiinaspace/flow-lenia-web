// Adds (amount > 0) or removes (amount < 0) mass in every channel with a
// smooth disc falloff. Distances wrap around the torus. Mass is clamped at 0.
// `paint_field` instead binds the static force field (vec2 per cell, (row,
// column) order) and adds amount * (dy, dx) there; a negative amount fades it.
// `paint_sink` binds the sink field (C grids) and adds amount to the channels
// in the bit mask held in dx's bits, clamped to [0, 1].
struct Params { n: u32, channels: u32, cx: f32, cy: f32, radius: f32, amount: f32, dx: f32, dy: f32 }

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read_write> m: array<f32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let size = vec2f(f32(p.n));
    var d = abs(vec2f(f32(g.x), f32(g.y)) + 0.5 - vec2f(p.cx, p.cy));
    d = min(d, size - d);
    let q = dot(d, d) / (p.radius * p.radius);
    if (q >= 1.0) { return; }
    let f = (1.0 - q) * (1.0 - q);
    for (var c = 0u; c < p.channels; c++) {
        let i = c * p.n * p.n + g.y * p.n + g.x;
        m[i] = max(0.0, m[i] + p.amount * f);
    }
}

@compute @workgroup_size(8, 8)
fn paint_field(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let size = vec2f(f32(p.n));
    var d = abs(vec2f(f32(g.x), f32(g.y)) + 0.5 - vec2f(p.cx, p.cy));
    d = min(d, size - d);
    let q = dot(d, d) / (p.radius * p.radius);
    if (q >= 1.0) { return; }
    let f = (1.0 - q) * (1.0 - q);
    let i = 2u * (g.y * p.n + g.x);
    var v = vec2f(m[i], m[i + 1u]);
    if (p.amount >= 0.0) {
        v += p.amount * f * vec2f(p.dy, p.dx);
    } else {
        v *= max(0.0, 1.0 + p.amount * f);
    }
    m[i] = v.x;
    m[i + 1u] = v.y;
}

@compute @workgroup_size(8, 8)
fn paint_sink(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let size = vec2f(f32(p.n));
    var d = abs(vec2f(f32(g.x), f32(g.y)) + 0.5 - vec2f(p.cx, p.cy));
    d = min(d, size - d);
    let q = dot(d, d) / (p.radius * p.radius);
    if (q >= 1.0) { return; }
    let f = (1.0 - q) * (1.0 - q);
    let mask = bitcast<u32>(p.dx);
    for (var c = 0u; c < p.channels; c++) {
        if ((mask & (1u << c)) == 0u) { continue; }
        let i = c * p.n * p.n + g.y * p.n + g.x;
        m[i] = clamp(m[i] + p.amount * f, 0.0, 1.0);
    }
}
