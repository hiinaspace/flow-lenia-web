// Radix-2 FFT of one line (row or column) per workgroup, in shared memory.
// Dispatch (n lines, batch, 1). Lines are n complex values; element e of line l
// in batch b lives at b * n * n + l * line_stride + e * elem_stride.
// Twiddles come from a CPU-computed table: WGSL only guarantees sin/cos to 2^-11.
struct Fft { n: u32, log2n: u32, line_stride: u32, elem_stride: u32, inverse: u32, scale: f32, _p0: u32, _p1: u32 }

@group(0) @binding(0) var<uniform> p: Fft;
@group(0) @binding(1) var<storage, read> tw: array<vec2f>; // tw[j] = exp(-2 pi i j / n), j < n/2
@group(0) @binding(2) var<storage, read_write> data: array<vec2f>;

const WG: u32 = 256u;
var<workgroup> sh: array<vec2f, 2048>;

fn cmul(a: vec2f, b: vec2f) -> vec2f {
    return vec2f(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) li: u32) {
    let base = wg.y * p.n * p.n + wg.x * p.line_stride;
    for (var i = li; i < p.n; i += WG) {
        sh[reverseBits(i) >> (32u - p.log2n)] = data[base + i * p.elem_stride];
    }
    workgroupBarrier();
    for (var s = 1u; s <= p.log2n; s++) {
        let half = 1u << (s - 1u);
        for (var b = li; b < p.n / 2u; b += WG) {
            let j = b % half;
            let i0 = (b / half) * 2u * half + j;
            let i1 = i0 + half;
            var w = tw[j * (p.n >> s)];
            if (p.inverse != 0u) { w.y = -w.y; }
            let t = cmul(w, sh[i1]);
            let u = sh[i0];
            sh[i0] = u + t;
            sh[i1] = u - t;
        }
        workgroupBarrier();
    }
    for (var i = li; i < p.n; i += WG) {
        data[base + i * p.elem_stride] = sh[i] * p.scale;
    }
}
