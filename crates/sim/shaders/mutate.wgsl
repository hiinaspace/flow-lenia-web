// Beam mutation (reference flowlenia_params.beam_mutation): add one Gaussian
// delta per gene to P over a size x size square. The host decides per step
// whether a mutation happens and draws its location and deltas; this pass is
// only dispatched for steps that mutate, over the square.
struct Params {
    n: u32, k: u32, npairs: u32, dd: i32,
    dt: f32, sigma: f32, ma: f32, border: u32,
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
@group(0) @binding(2) var<storage, read_write> pw: array<f32>; // P, k grids

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) g: vec3u) {
    if (g.x >= st.mut_size || g.y >= st.mut_size) { return; }
    let x = st.mut_x + g.x;
    let y = st.mut_y + g.y;
    if (x >= p.n || y >= p.n) { return; }
    let nn = p.n * p.n;
    for (var gene = 0u; gene < p.k; gene++) {
        pw[gene * nn + y * p.n + x] += st.delta[gene / 4u][gene % 4u];
    }
}
