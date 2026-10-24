// Reintegration tracking, gather form, per channel. Each source cell's mass
// moves to a box of half-width sigma centred at its target; each destination
// sums the overlap. Distances use the integer cell offset minus the source's
// small displacement rather than absolute positions, to keep f32 cancellation
// out of the overlap weights.
//
// `transport_mix` also carries the per-cell parameters P (parameter
// embedding): for each gene independently, the destination takes the value
// of one source cell in its (2 dd + 1)^2 window. Sampling weights, by mode:
// - softmax: exp(beta * mass that source sends here). beta = 1 is the
//   reference's stoch_gene_wise (whose code at 2cd3acd crashes; this is its
//   evident intent): sources sending no mass keep weight exp(0), and in wall
//   mode the window wraps for P like its np.roll does.
// - proportional: the mass sent itself; a cell receiving nothing keeps its P.
//
// With momentum on, both entry points also write each destination's velocity
// per channel: the mass-weighted mean displacement of what arrived.
// With sinks on, each channel's arriving mass is scaled by 1 - sink there.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32, // border: 0 wall, 1 torus
    channels: u32, theta_a: f32, alpha_n: f32, embed: u32,
    mix_proportional: u32, mix_beta: f32, momentum: u32, sinks: u32, // momentum: velocity carried; sinks: sink field on (transport)
}

struct Step {
    index: u32, seed: u32, mut_x: u32, mut_y: u32,
    mut_size: u32, _p0: u32, _p1: u32, _p2: u32,
    delta: array<vec4f, 8>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<uniform> st: Step;
@group(0) @binding(2) var<storage, read> disp: array<vec4f>;      // C grids, from flow.wgsl
@group(0) @binding(3) var<storage, read_write> next: array<f32>;  // A after transport, C grids
@group(0) @binding(4) var<storage, read> p_src: array<f32>;      // P, k grids
@group(0) @binding(5) var<storage, read_write> p_dst: array<f32>;
@group(0) @binding(6) var<storage, read_write> vel: array<vec2f>; // C grids, read by flow.wgsl
@group(0) @binding(7) var<storage, read> sink: array<f32>;        // C grids, removal per step

const MAX_WINDOW: u32 = 121u; // (2 dd + 1)^2 for dd <= 5

// Mass that source `s` (channel c) sends to the destination at offset (di, dj).
fn contribution(c: u32, s: u32, di: i32, dj: i32) -> f32 {
    let src = disp[c * p.n * p.n + s];
    if (src.z == 0.0) { return 0.0; }
    let w = min(1.0, 2.0 * p.sigma);
    let dist = abs(vec2f(f32(di), f32(dj)) - src.xy);
    let ov = clamp(0.5 + p.sigma - dist, vec2f(0.0), vec2f(w));
    return src.z * ov.x * ov.y;
}

fn source_disp(c: u32, s: u32) -> vec2f {
    return disp[c * p.n * p.n + s].xy;
}

fn sunk(c: u32, cell: u32, mass: f32) -> f32 {
    if (p.sinks == 0u) { return mass; }
    return mass * (1.0 - clamp(sink[c * p.n * p.n + cell], 0.0, 1.0));
}

fn store_vel(c: u32, cell: u32, mom: vec2f, mass: f32) {
    vel[c * p.n * p.n + cell] = select(vec2f(0.0), mom / mass, mass > 0.0);
}

// Source of offset (di, dj) for destination (i, j); -1 if outside a wall.
fn source(i: i32, j: i32, di: i32, dj: i32, wrap: bool) -> i32 {
    let n = i32(p.n);
    var si = i - di;
    var sj = j - dj;
    if (si < 0 || sj < 0 || si >= n || sj >= n) {
        if (!wrap) { return -1; }
        si = (si + n) % n;
        sj = (sj + n) % n;
    }
    return si * n + sj;
}

@compute @workgroup_size(8, 8)
fn transport(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let i = i32(g.y);
    let j = i32(g.x);
    let nn = p.n * p.n;
    for (var c = 0u; c < p.channels; c++) {
        var acc = 0.0;
        var mom = vec2f(0.0);
        for (var di = -p.dd; di <= p.dd; di++) {
            for (var dj = -p.dd; dj <= p.dd; dj++) {
                let s = source(i, j, di, dj, p.border == 1u);
                if (s < 0) { continue; }
                let m = contribution(c, u32(s), di, dj);
                acc += m;
                if (p.momentum == 1u) { mom += m * source_disp(c, u32(s)); }
            }
        }
        next[c * nn + g.y * p.n + g.x] = sunk(c, g.y * p.n + g.x, acc);
        if (p.momentum == 1u) { store_vel(c, g.y * p.n + g.x, mom, acc); }
    }
}

fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn uniform01(cell: u32, gene: u32) -> f32 {
    let h = pcg(cell ^ pcg(st.index ^ pcg(st.seed ^ pcg(gene + 0x9e3779b9u))));
    return f32(h >> 8u) / 16777216.0;
}

@compute @workgroup_size(8, 8)
fn transport_mix(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= p.n || g.y >= p.n) { return; }
    let i = i32(g.y);
    let j = i32(g.x);
    let nn = p.n * p.n;
    let cell = g.y * p.n + g.x;
    var acc = array<f32, 4>(0.0, 0.0, 0.0, 0.0);
    var mom = array<vec2f, 4>(vec2f(0.0), vec2f(0.0), vec2f(0.0), vec2f(0.0));
    var weight: array<f32, MAX_WINDOW>;
    var top = 0.0;
    var slot = 0u;
    for (var di = -p.dd; di <= p.dd; di++) {
        for (var dj = -p.dd; dj <= p.dd; dj++) {
            // Mass only arrives from in-range sources; P and the logit use the
            // wrapped window in both border modes.
            let s_mass = source(i, j, di, dj, p.border == 1u);
            var sent = 0.0;
            if (s_mass >= 0) {
                for (var c = 0u; c < p.channels; c++) {
                    let m = contribution(c, u32(s_mass), di, dj);
                    acc[c] += m;
                    sent += m;
                    if (p.momentum == 1u) { mom[c] += m * source_disp(c, u32(s_mass)); }
                }
            }
            weight[slot] = sent;
            top = max(top, sent);
            slot++;
        }
    }
    for (var c = 0u; c < p.channels; c++) {
        next[c * nn + cell] = sunk(c, cell, acc[c]);
        if (p.momentum == 1u) { store_vel(c, cell, mom[c], acc[c]); }
    }
    // weight[] becomes the running sum (the CDF), accumulated in the same
    // order as a linear scan would, so the binary search below picks exactly
    // the source the scan would.
    var total = 0.0;
    for (var q = 0u; q < slot; q++) {
        var w = weight[q];
        if (p.mix_proportional == 0u) {
            // Shifted by the max so large beta can't overflow.
            w = exp(p.mix_beta * (w - top));
        }
        total += w;
        weight[q] = total;
    }
    if (total == 0.0) {
        // Proportional with nothing arriving: keep this cell's own P.
        for (var gene = 0u; gene < p.k; gene++) {
            p_dst[gene * nn + cell] = p_src[gene * nn + cell];
        }
        return;
    }
    let side = u32(2 * p.dd + 1);
    for (var gene = 0u; gene < p.k; gene++) {
        let r = uniform01(cell, gene) * total;
        // First q with r < cdf[q]; slot - 1 if none (r rounding up to total).
        var lo = 0u;
        var hi = slot - 1u;
        while (lo < hi) {
            let mid = (lo + hi) / 2u;
            if (r < weight[mid]) { hi = mid; } else { lo = mid + 1u; }
        }
        let pick = lo;
        let di = i32(pick / side) - p.dd;
        let dj = i32(pick % side) - p.dd;
        let s = u32(source(i, j, di, dj, true));
        p_dst[gene * nn + cell] = p_src[gene * nn + s];
    }
}
