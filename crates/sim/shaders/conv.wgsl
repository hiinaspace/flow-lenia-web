// Convolution front end: A -> FFT input, then per-kernel spectral products.
// Order per step: load -> [fft fwd, batch C] -> spectral -> [fft inv, batch
// ceil(k/2)] -> growth.wgsl. Grids are n x n row-major, channel/kernel-major.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, momentum: u32, sinks: u32, // momentum: velocity carried; sinks: sink field on (transport)
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> mass: array<f32>;       // C grids
@group(0) @binding(2) var<storage, read_write> fa: array<vec2f>; // FFT(A_c), C grids
@group(0) @binding(3) var<storage, read> fk: array<vec2f>;       // FFT(kernel i), k grids
@group(0) @binding(4) var<storage, read_write> z: array<vec2f>;  // packed kernel pairs
@group(0) @binding(5) var<storage, read> kp: array<vec4f>;       // (m, s, h, src * 8 + dst)

fn src_channel(i: u32) -> u32 { return u32(kp[i].w) / 8u; }

fn cmul(a: vec2f, b: vec2f) -> vec2f {
    return vec2f(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

@compute @workgroup_size(8, 8)
fn load(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    for (var c = 0u; c < p.channels; c++) {
        fa[c * nn + cell] = vec2f(mass[c * nn + cell], 0.0);
    }
}

// z[j] = fk[2j] * fa[src(2j)] + i * fk[2j+1] * fa[src(2j+1)]. Both products
// are spectra of real fields, so the inverse FFT of z[j] is u_2j + i u_2j+1.
@compute @workgroup_size(8, 8)
fn spectral(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    for (var j = 0u; j < p.npairs; j++) {
        let k0 = 2u * j;
        let p0 = cmul(fa[src_channel(k0) * nn + cell], fk[k0 * nn + cell]);
        var p1 = vec2f(0.0);
        if (k0 + 1u < p.k) {
            p1 = cmul(fa[src_channel(k0 + 1u) * nn + cell], fk[(k0 + 1u) * nn + cell]);
        }
        z[j * nn + cell] = p0 + vec2f(-p1.y, p1.x);
    }
}
