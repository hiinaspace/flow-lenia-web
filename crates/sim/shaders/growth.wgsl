// Growth: U_c = sum over kernels i feeding channel c of G_i(u_i) * P_i, where
// u_i is kernel i's convolution and P_i the cell's weight for that kernel
// (the global h_i in vanilla Flow-Lenia, per-cell with parameter embedding).
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32,
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, momentum: u32, sinks: u32, // momentum: velocity carried; sinks: sink field on (transport)
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> z: array<vec2f>;  // inverse FFTs, packed pairs
@group(0) @binding(2) var<storage, read> kp: array<vec4f>; // (m, s, h, src * 8 + dst)
@group(0) @binding(3) var<storage, read> pw: array<f32>;   // P, k grids
@group(0) @binding(4) var<storage, read_write> u: array<f32>; // U, C grids

fn growth_k(x: f32, i: u32) -> f32 {
    let q = kp[i];
    let d = (x - q.x) / q.y;
    return 2.0 * exp(-d * d / 2.0) - 1.0;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    var acc = array<f32, 4>(0.0, 0.0, 0.0, 0.0);
    for (var i = 0u; i < p.k; i++) {
        let v = z[(i / 2u) * nn + cell];
        let x = select(v.x, v.y, i % 2u == 1u);
        acc[u32(kp[i].w) % 8u] += growth_k(x, i) * pw[i * nn + cell];
    }
    for (var c = 0u; c < p.channels; c++) {
        u[c * nn + cell] = acc[c];
    }
}
