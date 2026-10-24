// Particle transport ("Lagrangian Flow-Lenia"). The grid still computes the
// growth and the flow; mass then moves as particles instead of by gather
// reintegration. There is one particle per (channel, cell) slot, index
// c * n^2 + cell, so the buffer never needs compaction. Each particle
// carries its own genome (P), copied exactly as it moves.
//
// Per step:
//   resample (every `resample_every` steps) puts each slot back at its cell
//     centre with that cell's mass and P;
//   advect   moves each particle by the bilinearly sampled clipped
//     displacement of its channel;
//   mutate   adds beam deltas to particles inside the beam square;
//   deposit  spreads each particle's mass over the cells its box (half-width
//     sigma) overlaps, with transport's normalised weights, in fixed point;
//   finalize turns the sums into the next mass grid and a mass-weighted P grid.
//
// Resampling every step, a particle starts at its cell centre, so advect reads
// exactly that cell's displacement and deposit spreads exactly what gather
// transport collects. The mass dynamics are then grid Flow-Lenia's, up to
// fixed-point rounding. P differs: the grid selects one source per gene, while
// particles average genomes on the grid. Sums overflow past ~500 mass in one
// cell (P offsets clamp to +-4).
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, momentum: u32, sinks: u32,
}

struct Step {
    index: u32, seed: u32, mut_x: u32, mut_y: u32,
    mut_size: u32, resample: u32, _p1: u32, _p2: u32,
    delta: array<vec4f, 8>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<uniform> st: Step;
@group(0) @binding(2) var<storage, read> disp: array<vec4f>;        // C grids, from flow.wgsl
@group(0) @binding(3) var<storage, read> mass_in: array<f32>;       // C grids
@group(0) @binding(4) var<storage, read_write> mass_out: array<f32>;// C grids
@group(0) @binding(5) var<storage, read_write> pw: array<f32>;      // P grid, k grids (in place)
@group(0) @binding(6) var<storage, read_write> parts: array<vec4f>; // (pos axis 0, pos axis 1, mass, 0)
@group(0) @binding(7) var<storage, read_write> genes: array<f32>;   // particle-major, k per particle
// Fixed-point sums: C mass grids, then k P-weighted grids, then one weight grid.
@group(0) @binding(8) var<storage, read_write> acc: array<atomic<i32>>;

const MASS_SCALE: f32 = 1048576.0; // 2^20: up to 2048 mass per cell
const P_SCALE: f32 = 1048576.0;
const P_CLAMP: f32 = 4.0;

fn slots() -> u32 {
    return p.channels * p.n * p.n;
}

@compute @workgroup_size(64)
fn resample(@builtin(global_invocation_id) g: vec3u) {
    let i = g.x;
    if (i >= slots() || st.resample == 0u) { return; }
    let nn = p.n * p.n;
    let cell = i % nn;
    let pos = vec2f(f32(cell / p.n), f32(cell % p.n)) + 0.5;
    parts[i] = vec4f(pos, mass_in[i], 0.0);
    for (var gene = 0u; gene < p.k; gene++) {
        genes[i * p.k + gene] = pw[gene * nn + cell];
    }
}

// Clipped displacement of channel c at cell (i, j), wrapping or clamping.
fn disp_at(c: u32, i: i32, j: i32) -> vec2f {
    let n = i32(p.n);
    var a = i;
    var b = j;
    if (p.border == 1u) {
        a = (a % n + n) % n;
        b = (b % n + n) % n;
    } else {
        a = clamp(a, 0, n - 1);
        b = clamp(b, 0, n - 1);
    }
    return disp[c * p.n * p.n + u32(a) * p.n + u32(b)].xy;
}

@compute @workgroup_size(64)
fn advect(@builtin(global_invocation_id) g: vec3u) {
    let i = g.x;
    if (i >= slots()) { return; }
    var q = parts[i];
    if (q.z == 0.0) { return; }
    let nn = p.n * p.n;
    let c = i / nn;
    // Bilinear over cell centres; exact at a centre.
    let x = q.xy - 0.5;
    let f = floor(x);
    let t = x - f;
    let i0 = i32(f.x);
    let j0 = i32(f.y);
    var d = (1.0 - t.x) * (1.0 - t.y) * disp_at(c, i0, j0);
    if (t.y > 0.0) { d += (1.0 - t.x) * t.y * disp_at(c, i0, j0 + 1); }
    if (t.x > 0.0) { d += t.x * (1.0 - t.y) * disp_at(c, i0 + 1, j0); }
    if (t.x > 0.0 && t.y > 0.0) { d += t.x * t.y * disp_at(c, i0 + 1, j0 + 1); }
    var pos = q.xy + d;
    let n = f32(p.n);
    if (p.border == 1u) {
        pos = pos - n * floor(pos / n);
    } else {
        pos = clamp(pos, vec2f(p.sigma), vec2f(n - p.sigma));
    }
    parts[i] = vec4f(pos, q.z, 0.0);
}

@compute @workgroup_size(64)
fn mutate(@builtin(global_invocation_id) g: vec3u) {
    let i = g.x;
    if (i >= slots() || st.mut_size == 0u) { return; }
    let q = parts[i];
    let x = q.y;
    let y = q.x;
    let x0 = f32(st.mut_x);
    let y0 = f32(st.mut_y);
    let s = f32(st.mut_size);
    if (x < x0 || x >= x0 + s || y < y0 || y >= y0 + s) { return; }
    for (var gene = 0u; gene < p.k; gene++) {
        genes[i * p.k + gene] += st.delta[gene / 4u][gene % 4u];
    }
}

// Overlap of a cell centred `off` cells from the particle along one axis.
fn overlap(off: f32) -> f32 {
    let w = min(1.0, 2.0 * p.sigma);
    return clamp(0.5 + p.sigma - abs(off), 0.0, w);
}

@compute @workgroup_size(64)
fn deposit(@builtin(global_invocation_id) g: vec3u) {
    let i = g.x;
    if (i >= slots()) { return; }
    let q = parts[i];
    if (q.z == 0.0) { return; }
    let nn = p.n * p.n;
    let c = i / nn;
    let n = i32(p.n);
    // Cells j whose centre j + 0.5 lies within 0.5 + sigma of the particle.
    let base = vec2i(floor(q.xy));
    var wi: array<f32, 5>;
    var wj: array<f32, 5>;
    var si = 0.0;
    var sj = 0.0;
    for (var o = 0; o < 5; o++) {
        wi[o] = overlap(f32(base.x + o - 2) + 0.5 - q.x);
        wj[o] = overlap(f32(base.y + o - 2) + 0.5 - q.y);
        si += wi[o];
        sj += wj[o];
    }
    // Integer shares that sum exactly to the particle's quantised mass: the
    // largest-weight cell takes the rounding remainder.
    let total = i32(round(q.z * MASS_SCALE));
    var given = 0;
    var best = 0u;
    var best_w = -1.0;
    let pmass = q.z;
    for (var a = 0; a < 5; a++) {
        if (wi[a] == 0.0) { continue; }
        for (var b = 0; b < 5; b++) {
            if (wj[b] == 0.0) { continue; }
            var ci = base.x + a - 2;
            var cj = base.y + b - 2;
            if (p.border == 1u) {
                ci = (ci % n + n) % n;
                cj = (cj % n + n) % n;
            } else if (ci < 0 || cj < 0 || ci >= n || cj >= n) {
                continue;
            }
            let cell = u32(ci) * p.n + u32(cj);
            let share = (wi[a] / si) * (wj[b] / sj);
            let units = i32(floor(share * f32(total)));
            given += units;
            atomicAdd(&acc[c * nn + cell], units);
            if (share > best_w) {
                best_w = share;
                best = cell;
            }
            // Genome, weighted by the mass this cell receives, as an offset from
            // the cell's current P: exact for uniform P, and fine-grained
            // within a species.
            let wmass = share * pmass;
            let base_p = p.channels * nn;
            for (var gene = 0u; gene < p.k; gene++) {
                let v = clamp(genes[i * p.k + gene] - pw[gene * nn + cell], -P_CLAMP, P_CLAMP);
                atomicAdd(&acc[base_p + gene * nn + cell], i32(round(wmass * v * P_SCALE)));
            }
            atomicAdd(&acc[base_p + p.k * nn + cell], i32(round(wmass * P_SCALE)));
        }
    }
    if (best_w >= 0.0) { atomicAdd(&acc[c * nn + best], total - given); }
}

@compute @workgroup_size(8, 8)
fn finalize(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    for (var c = 0u; c < p.channels; c++) {
        mass_out[c * nn + cell] = f32(atomicExchange(&acc[c * nn + cell], 0)) / MASS_SCALE;
    }
    let base_p = p.channels * nn;
    let w = atomicExchange(&acc[base_p + p.k * nn + cell], 0);
    for (var gene = 0u; gene < p.k; gene++) {
        let v = atomicExchange(&acc[base_p + gene * nn + cell], 0);
        // Cells nothing reached keep their P (as proportional mixing does).
        if (w > 0) { pw[gene * nn + cell] += f32(v) / f32(w); }
    }
}
