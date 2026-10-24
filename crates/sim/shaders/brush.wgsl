// Adds (amount > 0) or removes (amount < 0) mass in every channel with a
// smooth disc falloff. Distances wrap around the torus. Mass is clamped at 0.
struct Params { n: u32, channels: u32, cx: f32, cy: f32, radius: f32, amount: f32, _p0: f32, _p1: f32 }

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
