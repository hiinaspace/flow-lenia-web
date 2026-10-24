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

/// How each gene of an arriving cell's P is chosen among the sources in its
/// window (parameter embedding).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mixing {
    /// Probability proportional to exp(beta * mass sent). beta = 1 is the
    /// reference code's `stoch_gene_wise` (mass used directly as logits:
    /// near-uniform over the window once mass is ~1); beta = 1000 is its
    /// `beta_param` for the softmax variants (the largest contributor wins).
    Softmax(f32),
    /// Probability proportional to the mass sent; sources sending nothing
    /// are never picked, and a cell receiving nothing keeps its own P. In
    /// dense runs this still scrambles P gene by gene (seen 2026-10-23), like
    /// beta = 1; beta = 1000 keeps species coherent.
    Proportional,
}

/// Model configuration: channel wiring, transport constants, and whether
/// rule weights are embedded per cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub channels: usize,
    /// Per kernel: (source channel, target channel), in the reference's
    /// `conn_from_matrix` order.
    pub kernels: Vec<(u32, u32)>,
    pub dt: f32,
    pub sigma: f32,
    pub dd: i32,
    pub border: Border,
    /// Crowding: alpha = clamp((A / theta_a)^alpha_n, 0, 1).
    pub theta_a: f32,
    pub alpha_n: f32,
    /// Parameter embedding: per-cell kernel weights P travel with mass and
    /// are mixed gene-wise (flowlenia_params.py). Off: P is the rule's h.
    pub embed: bool,
    pub mixing: Mixing,
}

impl Config {
    /// Kernel wiring from a connection matrix: `m[s][t]` kernels from channel
    /// s to channel t (reference `utils.conn_from_matrix`).
    pub fn wiring(m: &[Vec<u32>]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for (s, row) in m.iter().enumerate() {
            for (t, &count) in row.iter().enumerate() {
                out.extend(std::iter::repeat_n((s as u32, t as u32), count as usize));
            }
        }
        out
    }

    /// `flowlenia_vanilla` defaults: theta_A = C, sigma 0.65, wall.
    pub fn vanilla(m: &[Vec<u32>]) -> Self {
        Self {
            channels: m.len(),
            kernels: Self::wiring(m),
            dt: 0.2,
            sigma: 0.65,
            dd: 5,
            border: Border::Wall,
            theta_a: m.len() as f32,
            alpha_n: 2.0,
            embed: false,
            mixing: Mixing::Proportional,
        }
    }

    /// `flowlenia_params` defaults: theta_A 2, sigma 0.6, torus, embedded P,
    /// softmax mixing with its beta_param 1000.
    pub fn multispecies(m: &[Vec<u32>]) -> Self {
        Self {
            sigma: 0.6,
            border: Border::Torus,
            theta_a: 2.0,
            embed: true,
            mixing: Mixing::Softmax(1000.0),
            ..Self::vanilla(m)
        }
    }

    /// The large-map experiments' 3-channel wiring (k = 15).
    pub fn large_map_matrix() -> Vec<Vec<u32>> {
        vec![vec![3, 1, 1], vec![1, 3, 1], vec![1, 1, 3]]
    }

    pub fn k(&self) -> usize {
        self.kernels.len()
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
