//! Flow-Lenia rule parameters and kernel construction, mirroring
//! `flowlenia_vanilla.FlowLenia.__init__` and `utils.get_kernels_fft`.

use serde::{Deserialize, Serialize};

use crate::SplitMix64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Border {
    Wall,
    Torus,
}

/// Per-kernel parameters plus the shared kernel radius. Field names follow the
/// reference (`R` is the global radius, `r` per-kernel relative radii).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(rename = "R")]
    pub big_r: f32,
    pub r: Vec<f32>,
    pub m: Vec<f32>,
    pub s: Vec<f32>,
    pub h: Vec<f32>,
    pub a: Vec<[f32; 3]>,
    pub b: Vec<[f32; 3]>,
    pub w: Vec<[f32; 3]>,
}

/// Transport constants; reference defaults are dt 0.2, sigma 0.65, dd 5, wall.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transport {
    pub dt: f32,
    pub sigma: f32,
    pub dd: i32,
    pub border: Border,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            dt: 0.2,
            sigma: 0.65,
            dd: 5,
            border: Border::Wall,
        }
    }
}

impl Rule {
    pub fn k(&self) -> usize {
        self.r.len()
    }

    /// The rule JAX draws for `jr.key(1111)` with k = 10 (the reference's
    /// example seed), as dumped into the golden manifest.
    pub fn reference_s1111() -> Self {
        serde_json::from_str(include_str!("../tests/golden/wall_s1111/manifest.json"))
            .expect("golden manifest parses")
    }

    /// Samples from the reference's uniform ranges. Not bit-compatible with its
    /// JAX PRNG; reference rules are loaded from golden manifests instead.
    pub fn random(seed: u64, k: usize) -> Self {
        let mut rng = SplitMix64(seed);
        let mut u = |lo: f32, hi: f32| lo + (hi - lo) * rng.next_f32();
        let big_r = u(2.0, 25.0);
        let r = (0..k).map(|_| u(0.2, 1.0)).collect();
        let m = (0..k).map(|_| u(0.05, 0.5)).collect();
        let s = (0..k).map(|_| u(0.001, 0.18)).collect();
        let h = (0..k).map(|_| u(0.01, 1.0)).collect();
        let a = (0..k)
            .map(|_| [u(0.0, 1.0), u(0.0, 1.0), u(0.0, 1.0)])
            .collect();
        let b = (0..k)
            .map(|_| [u(0.001, 1.0), u(0.001, 1.0), u(0.001, 1.0)])
            .collect();
        let w = (0..k)
            .map(|_| [u(0.01, 0.5), u(0.01, 0.5), u(0.01, 0.5)])
            .collect();
        Self {
            big_r,
            r,
            m,
            s,
            h,
            a,
            b,
            w,
        }
    }

    /// Normalized real-space kernels for an `n x n` grid, already fftshifted so
    /// offset (0, 0) sits at index 0. Layout: kernel-major, then row-major.
    /// Computed in f64 and rounded once.
    pub fn kernels(&self, n: usize) -> Vec<f32> {
        let mid = (n / 2) as f64;
        let mut out = vec![0f32; self.k() * n * n];
        let mut grid = vec![0f64; n * n];
        for ki in 0..self.k() {
            let scale = (self.big_r as f64 + 15.0) * self.r[ki] as f64;
            let mut total = 0.0;
            for i in 0..n {
                for j in 0..n {
                    // Reference: mgrid[-mid:mid] offsets on the centred grid.
                    let (di, dj) = (i as f64 - mid, j as f64 - mid);
                    let d = (di * di + dj * dj).sqrt() / scale;
                    let shell = 1.0 / (1.0 + (10.0 * (d - 1.0)).exp()); // sigmoid(-(D-1)*10)
                    let mut bumps = 0.0;
                    for q in 0..3 {
                        let (a, b, w) = (
                            self.a[ki][q] as f64,
                            self.b[ki][q] as f64,
                            self.w[ki][q] as f64,
                        );
                        bumps += b * (-(d - a) * (d - a) / w).exp();
                    }
                    let v = shell * bumps;
                    grid[i * n + j] = v;
                    total += v;
                }
            }
            let dst = &mut out[ki * n * n..(ki + 1) * n * n];
            for i in 0..n {
                for j in 0..n {
                    // fftshift: centred (i, j) moves to ((i + mid) % n, (j + mid) % n).
                    let (si, sj) = ((i + n / 2) % n, (j + n / 2) % n);
                    dst[si * n + sj] = (grid[i * n + j] / total) as f32;
                }
            }
        }
        out
    }
}
