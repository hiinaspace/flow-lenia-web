// Round 0 placeholder step: explicit diffusion on a torus.
// Conserves total mass exactly in exact arithmetic (the Laplacian sums to 0).
// Replaced by the Flow-Lenia passes in M1.
struct Params { w: u32, h: u32, k: f32, _pad: f32 }

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;

fn idx(x: i32, y: i32) -> u32 {
    let w = i32(p.w);
    let h = i32(p.h);
    return u32(((y % h + h) % h) * w + ((x % w + w) % w));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.w || g.y >= p.h) { return; }
    let x = i32(g.x);
    let y = i32(g.y);
    let c = src[idx(x, y)];
    let lap = src[idx(x + 1, y)] + src[idx(x - 1, y)] + src[idx(x, y + 1)] + src[idx(x, y - 1)] - 4.0 * c;
    dst[idx(x, y)] = c + p.k * lap;
}
