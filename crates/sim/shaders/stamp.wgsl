// Clone stamp: writes a side x side clip over the disc inscribed in its
// square, with its top-left cell at (x0, y0), wrapping. `mass` replaces every
// channel's mass there, `rules` every gene of P. Clip layout: C mass grids
// then k P grids, each row-major side x side.
struct Params {
    n: u32, side: u32, x0: i32, y0: i32,
    channels: u32, k: u32, mass: u32, rules: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> clip: array<f32>;
@group(0) @binding(2) var<storage, read_write> m: array<f32>;  // C grids
@group(0) @binding(3) var<storage, read_write> pw: array<f32>; // P, k grids

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.side || g.y >= p.side) { return; }
    let half = f32(p.side) / 2.0;
    let f = vec2f(f32(g.x), f32(g.y)) + 0.5 - half;
    if (dot(f, f) > half * half) { return; }
    let n = i32(p.n);
    let x = u32(((p.x0 + i32(g.x)) % n + n) % n);
    let y = u32(((p.y0 + i32(g.y)) % n + n) % n);
    let nn = p.n * p.n;
    let ss = p.side * p.side;
    let src = g.y * p.side + g.x;
    let dst = y * p.n + x;
    if (p.mass == 1u) {
        for (var c = 0u; c < p.channels; c++) { m[c * nn + dst] = clip[c * ss + src]; }
    }
    if (p.rules == 1u) {
        let base = p.channels * ss;
        for (var gene = 0u; gene < p.k; gene++) { pw[gene * nn + dst] = clip[base + gene * ss + src]; }
    }
}
