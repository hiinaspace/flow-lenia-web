//! Rollouts and cheap metrics. A rollout seeds a world from a hashed seed,
//! steps it, reads the mass (and P) back at checkpoints, and reduces what it
//! saw to a handful of numbers that separate the obvious failure modes (dead,
//! uniform, frozen, turbulent, blown up) from candidates worth a look.

use std::io::Write;

use serde::{Deserialize, Serialize};
use sim::{RenderMode, Sim};

use crate::genome::{Family, Genome};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Protocol {
    pub n: u32,
    pub steps: u32,
    /// Checkpoints are taken every `steps / checkpoints` steps.
    pub checkpoints: u32,
    /// Species blocks per side for multispecies seeds.
    pub blocks: u32,
    /// Substrate: `Some(k)` moves mass as genome-carrying particles that
    /// resample every k steps; `None` is grid transport.
    #[serde(default)]
    pub particles: Option<u32>,
    /// `lifelike` (default) or `evo`: the lifelike gate times a reward for
    /// several coexisting species with sustained genome turnover.
    #[serde(default)]
    pub objective: Option<String>,
}

impl Default for Protocol {
    fn default() -> Self {
        Self {
            n: 128,
            steps: 2000,
            checkpoints: 8,
            blocks: 4,
            particles: None,
            objective: None,
        }
    }
}

/// Per-rollout measurements. All are scale-free so they compare across rules.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    /// Non-finite mass seen.
    pub blew_up: bool,
    /// Coefficient of variation of total mass over cells at the end; ~0 is uniform.
    pub cv: f32,
    /// Share of cells holding 90% of the mass at the end (low = concentrated).
    pub occupancy90: f32,
    /// Mean relative change of the mass field between late checkpoints.
    pub activity: f32,
    /// Spread of activity across late checkpoints (relative std).
    pub activity_cv: f32,
    /// Deflate ratio of the u8-quantised mass field (compressed / raw).
    pub compress: f32,
    /// Connected components above 1.5x the mean mass, at the end.
    pub components: u32,
    /// Median component size (cells).
    pub component_median: f32,
    /// Effective number of species: exp(entropy) of mass over P bins.
    pub species: f32,
    /// Jaccard distance of the occupied P bins between the middle and the end.
    pub turnover: f32,
    /// Centroid speed of mass relative to its start, cells per 1000 steps (net drift).
    pub drift: f32,
    /// 1 - relative change over the last 20 steps: high for coherent bodies
    /// (even moving ones), low for churn.
    #[serde(default)]
    pub coherence: f32,
}

/// Side of the coarse field metrics run on: creature scale, not pixel scale.
pub const COARSE: usize = 64;

fn downsample(t: &[f32], n: usize, side: usize) -> Vec<f32> {
    let f = (n / side).max(1);
    let side = n / f;
    let mut out = vec![0f32; side * side];
    for y in 0..n {
        for x in 0..n {
            out[(y / f) * side + x / f] += t[y * n + x];
        }
    }
    let inv = 1.0 / (f * f) as f32;
    out.iter_mut().for_each(|v| *v *= inv);
    out
}

fn rel_change(a: &[f32], b: &[f32]) -> f32 {
    let d: f64 = a.iter().zip(b).map(|(x, y)| (x - y).abs() as f64).sum();
    let m: f64 = a.iter().map(|&x| x as f64).sum();
    (d / m.max(1e-12)) as f32
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rollout {
    pub seed: u64,
    pub metrics: Metrics,
    /// Descriptor for novelty: normalised metrics.
    pub descriptor: Vec<f32>,
    pub score: f32,
}

/// Reuses one Sim per family and grid size so pipelines compile once.
pub struct Lab {
    device: sim::wgpu::Device,
    queue: sim::wgpu::Queue,
    sims: Vec<(Family, u32, Sim)>,
}

impl Lab {
    pub fn new() -> Result<Self, String> {
        let g = Genome::random(Family::Vanilla, 1);
        let probe = Sim::headless(16, None, g.rule.clone(), g.config())?;
        let device = probe.device().clone();
        let queue = probe.queue().clone();
        Ok(Self {
            device,
            queue,
            sims: vec![],
        })
    }

    pub fn adapter(&self) -> String {
        format!("{:?}", self.device.adapter_info().name)
    }

    /// A Sim set up for `g` at side `n`.
    pub fn sim_for(&mut self, g: &Genome, n: u32) -> Result<&mut Sim, String> {
        let pos = self
            .sims
            .iter()
            .position(|(f, sn, _)| *f == g.family && *sn == n);
        let i = match pos {
            Some(i) => i,
            None => {
                let s = Sim::new(
                    self.device.clone(),
                    self.queue.clone(),
                    n,
                    None,
                    g.rule.clone(),
                    g.config(),
                )?;
                self.sims.push((g.family, n, s));
                self.sims.len() - 1
            }
        };
        let s = &mut self.sims[i].2;
        s.set_model(g.rule.clone(), g.config())?;
        s.forces = g.forces();
        s.mutation = g.mutation();
        s.push = None;
        s.clear_field();
        s.clear_sinks();
        s.clear_mutation_field();
        Ok(s)
    }

    /// Seeds `g`'s world from `seed`.
    pub fn seed(
        &mut self,
        g: &Genome,
        n: u32,
        seed: u64,
        proto: &Protocol,
    ) -> Result<&mut Sim, String> {
        let s = self.sim_for(g, n)?;
        s.reseed(seed);
        s.particles = proto.particles;
        s.steps_per_submission = Some(64);
        if g.fill >= 0.999 {
            s.seed_full(seed);
        } else {
            // Random squares of side n/8: `fill` of the area, as a count.
            let size = (n / 8).max(4);
            let count = ((g.fill * (n * n) as f32) / (size * size) as f32)
                .round()
                .max(1.0) as u32;
            s.seed_scatter(seed, count, size);
        }
        if g.family == Family::Multi {
            s.seed_p_blocks(seed, proto.blocks);
        } else {
            s.reset_p();
        }
        Ok(s)
    }

    pub fn rollout(&mut self, g: &Genome, seed: u64, proto: &Protocol) -> Result<Rollout, String> {
        let n = proto.n;
        let s = self.seed(g, n, seed, proto)?;
        let every = (proto.steps / proto.checkpoints.max(1)).max(1);
        let channels = s.config().channels;
        let k = s.rule().k();
        let nn = (n * n) as usize;
        let mut totals: Vec<Vec<f32>> = Vec::new();
        let mut p_mid = None;
        let mut p_end = None;
        let mut blew_up = false;
        let mut coherence = 0.0;
        let total_of = |m: &[f32]| {
            let mut t = vec![0f32; nn];
            for ch in 0..channels {
                for i in 0..nn {
                    t[i] += m[ch * nn + i];
                }
            }
            t
        };
        for c in 0..proto.checkpoints {
            let last = c == proto.checkpoints - 1;
            if last && every > 20 {
                s.step(every - 20);
                let before = downsample(&total_of(&s.read_mass()), n as usize, COARSE);
                s.step(20);
                let after = downsample(&total_of(&s.read_mass()), n as usize, COARSE);
                coherence = 1.0 - rel_change(&before, &after);
            } else {
                s.step(every);
            }
            let m = s.read_mass();
            if m.iter().any(|v| !v.is_finite()) {
                blew_up = true;
                break;
            }
            let t = total_of(&m);
            if g.family == Family::Multi
                && (c == proto.checkpoints / 2 || c == proto.checkpoints - 1)
            {
                let bins = p_bins(&s.read_p(), &t, k, nn);
                if c == proto.checkpoints - 1 {
                    p_end = Some(bins);
                } else {
                    p_mid = Some(bins);
                }
            }
            totals.push(downsample(&t, n as usize, COARSE));
        }
        let metrics = if blew_up || totals.is_empty() {
            Metrics {
                blew_up: true,
                ..Default::default()
            }
        } else {
            let side = (n as usize / (n as usize / COARSE).max(1)).max(1);
            let mut m = measure(&totals, side, p_mid.as_ref(), p_end.as_ref(), every);
            m.coherence = coherence;
            m
        };
        let descriptor = descriptor(&metrics);
        let mut score = lifelike(&metrics, g.family);
        if proto.objective.as_deref() == Some("evo") && g.family == Family::Multi {
            score *= evolving(&metrics);
        }
        Ok(Rollout {
            seed,
            metrics,
            descriptor,
            score,
        })
    }

    /// Renders the current state of `g`'s sim (after `rollout` or `seed` +
    /// steps) in a fixed scoring mode and returns tightly packed RGBA.
    pub fn render(&mut self, g: &Genome, n: u32) -> Vec<u8> {
        let s = &mut self
            .sims
            .iter_mut()
            .find(|(f, sn, _)| *f == g.family && *sn == n)
            .unwrap()
            .2;
        s.render_mode = if g.family == Family::Multi {
            RenderMode::SpeciesPca
        } else {
            RenderMode::Mass
        };
        s.color_scale = 1.0;
        // PCA axes are warm-started: a few renders settle them on this state.
        for _ in 0..4 {
            s.render();
        }
        s.read_rgba()
    }

    pub fn sim(&mut self, g: &Genome, n: u32) -> Option<&mut Sim> {
        self.sims
            .iter_mut()
            .find(|(f, sn, _)| *f == g.family && *sn == n)
            .map(|x| &mut x.2)
    }
}

/// Mass-weighted histogram of P over 3 fixed projections x 5 bins (125 bins).
pub fn p_bins(p: &[f32], total: &[f32], k: usize, nn: usize) -> Vec<f32> {
    // Fixed pseudo-random projection directions, normalised.
    let dirs: Vec<Vec<f32>> = (0..3)
        .map(|d| {
            let v: Vec<f32> = (0..k)
                .map(|i| ((i * 7 + d * 13 + 3) as f32 * 12.9898).sin().fract() - 0.5)
                .collect();
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.into_iter().map(|x| x / norm).collect()
        })
        .collect();
    let mut bins = vec![0f32; 125];
    for i in 0..nn {
        let w = total[i];
        if w <= 0.0 {
            continue;
        }
        let mut idx = 0usize;
        for d in &dirs {
            let mut z = 0.0;
            for g in 0..k {
                z += (p[g * nn + i] - 0.5) * d[g];
            }
            // P genes are ~U(0,1) at seed: projections spread ~+-0.3*sqrt(k)/sqrt(k).
            let b = ((z / 0.6 + 0.5) * 5.0).floor().clamp(0.0, 4.0) as usize;
            idx = idx * 5 + b;
        }
        bins[idx] += w;
    }
    bins
}

fn measure(
    totals: &[Vec<f32>],
    n: usize,
    p_mid: Option<&Vec<f32>>,
    p_end: Option<&Vec<f32>>,
    every: u32,
) -> Metrics {
    let nn = n * n;
    let last = totals.last().unwrap();
    let mean = last.iter().map(|&v| v as f64).sum::<f64>() / nn as f64;
    let var = last.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / nn as f64;
    let cv = (var.sqrt() / mean.max(1e-12)) as f32;

    let mut sorted: Vec<f32> = last.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let total: f64 = sorted.iter().map(|&v| v as f64).sum();
    let mut acc = 0.0;
    let mut cells = 0;
    for &v in &sorted {
        acc += v as f64;
        cells += 1;
        if acc >= 0.9 * total {
            break;
        }
    }
    let occupancy90 = cells as f32 / nn as f32;

    // Activity over the second half of the run.
    let start = totals.len() / 2;
    let mut acts = Vec::new();
    for w in totals[start.max(1) - 1..].windows(2) {
        let d: f64 = w[0]
            .iter()
            .zip(&w[1])
            .map(|(a, b)| (a - b).abs() as f64)
            .sum();
        acts.push((d / total.max(1e-12)) as f32);
    }
    let act_mean = acts.iter().sum::<f32>() / acts.len().max(1) as f32;
    let act_sd = (acts.iter().map(|a| (a - act_mean).powi(2)).sum::<f32>()
        / acts.len().max(1) as f32)
        .sqrt();

    // Compressibility of the quantised field (scale by 4x mean so structure shows).
    let q: Vec<u8> = last
        .iter()
        .map(|&v| ((v as f64 / (4.0 * mean)).min(1.0) * 255.0) as u8)
        .collect();
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&q).unwrap();
    let compress = enc.finish().unwrap().len() as f32 / nn as f32;

    let (components, component_median) = components(last, n, 1.5 * mean as f32);

    let (species, turnover) = match (p_mid, p_end) {
        (Some(a), Some(b)) => (effective(b), jaccard(a, b)),
        _ => (1.0, 0.0),
    };

    // Net centroid drift on the torus via circular means.
    let centroid = |t: &Vec<f32>| {
        let (mut sx, mut cx, mut sy, mut cy) = (0f64, 0f64, 0f64, 0f64);
        for (i, &v) in t.iter().enumerate() {
            let ax = (i % n) as f64 / n as f64 * std::f64::consts::TAU;
            let ay = (i / n) as f64 / n as f64 * std::f64::consts::TAU;
            sx += v as f64 * ax.sin();
            cx += v as f64 * ax.cos();
            sy += v as f64 * ay.sin();
            cy += v as f64 * ay.cos();
        }
        (sx.atan2(cx), sy.atan2(cy))
    };
    let (a0, b0) = centroid(&totals[start.max(1) - 1]);
    let (a1, b1) = centroid(last);
    let wrap = |d: f64| {
        (d + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI
    };
    // In coarse cells; the caller's grid is n_fine = n * factor, but drift is
    // compared across rules at one grid size, so coarse units are fine.
    let dist = (wrap(a1 - a0).hypot(wrap(b1 - b0))) / std::f64::consts::TAU * n as f64;
    let span = ((totals.len() - start.max(1) + 1) as u32 * every) as f64;
    let drift = (dist / span.max(1.0) * 1000.0) as f32;

    Metrics {
        blew_up: false,
        cv,
        occupancy90,
        activity: act_mean,
        activity_cv: act_sd / act_mean.max(1e-9),
        compress,
        components,
        component_median,
        species,
        turnover,
        drift,
        coherence: 0.0,
    }
}

pub fn effective(bins: &[f32]) -> f32 {
    let total: f32 = bins.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let h: f32 = bins
        .iter()
        .filter(|&&b| b > 0.0)
        .map(|&b| {
            let p = b / total;
            -p * p.ln()
        })
        .sum();
    h.exp()
}

/// Jaccard distance between bin sets holding >= 1% of mass.
pub fn jaccard(a: &[f32], b: &[f32]) -> f32 {
    let ta: f32 = a.iter().sum();
    let tb: f32 = b.iter().sum();
    let (mut inter, mut union) = (0, 0);
    for (x, y) in a.iter().zip(b) {
        let (ia, ib) = (*x > 0.01 * ta, *y > 0.01 * tb);
        inter += (ia && ib) as u32;
        union += (ia || ib) as u32;
    }
    if union == 0 {
        0.0
    } else {
        1.0 - inter as f32 / union as f32
    }
}

/// 4-connected components of cells above `thr` on the torus.
fn components(t: &[f32], n: usize, thr: f32) -> (u32, f32) {
    let mut label = vec![0u32; n * n];
    let mut sizes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..n * n {
        if t[start] <= thr || label[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32 + 1;
        let mut size = 0usize;
        stack.push(start);
        label[start] = id;
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = (i % n, i / n);
            for (dx, dy) in [(1, 0), (n - 1, 0), (0, 1), (0, n - 1)] {
                let j = (y + dy) % n * n + (x + dx) % n;
                if t[j] > thr && label[j] == 0 {
                    label[j] = id;
                    stack.push(j);
                }
            }
        }
        sizes.push(size);
    }
    // Ignore specks smaller than 4 cells.
    let mut real: Vec<usize> = sizes.into_iter().filter(|&s| s >= 4).collect();
    real.sort();
    let median = real.get(real.len() / 2).copied().unwrap_or(0) as f32;
    (real.len() as u32, median)
}

/// In [0, 1]: rewards 3+ effective species and turnover of the occupied
/// genome bins between the middle and the end of the run (0.5 is a full
/// reward; near-total turnover reads as churn, not evolution).
pub fn evolving(m: &Metrics) -> f32 {
    let species = ((m.species - 1.5) / 6.0).clamp(0.0, 1.0);
    let t = m.turnover;
    let turnover = if t < 0.5 {
        t / 0.5
    } else {
        (1.0 - (t - 0.5) / 0.5).max(0.3)
    };
    0.2 + 0.8 * species * turnover
}

pub fn descriptor(m: &Metrics) -> Vec<f32> {
    vec![
        m.coherence.clamp(0.0, 1.0),
        m.cv.min(5.0) / 5.0,
        m.occupancy90,
        (m.activity.max(1e-5).log10() + 5.0) / 5.0,
        m.compress.min(1.0),
        ((m.components as f32) + 1.0).ln() / 6.0,
        m.species.ln() / 4.8,
        m.turnover,
        (m.drift.max(0.01).log10() + 2.0) / 4.0,
    ]
}

/// A soft "lifelike" score in [0, 1]: structured (not uniform, not one
/// blob), alive but not turbulent, several discrete bodies, and (for
/// multispecies) more than one species with some turnover.
pub fn lifelike(m: &Metrics, family: Family) -> f32 {
    if m.blew_up {
        return 0.0;
    }
    let band = |x: f32, lo: f32, hi: f32| -> f32 {
        // 1 inside [lo, hi], falling off by decades outside.
        if x <= 0.0 {
            return 0.0;
        }
        let l = x.log10();
        let (a, b) = (lo.log10(), hi.log10());
        if l < a {
            (1.0 - (a - l)).max(0.0)
        } else if l > b {
            (1.0 - (l - b)).max(0.0)
        } else {
            1.0
        }
    };
    // On the 64^2 coarse field: patchy at creature scale, mass concentrated
    // into part of the world, changing over hundreds of steps but coherent
    // over 20, and in several discrete bodies of non-trivial size.
    let structured = band(m.cv, 0.7, 8.0);
    let concentrated = band(m.occupancy90, 0.02, 0.5);
    let alive = band(m.activity, 0.05, 3.0);
    let coherent = ((m.coherence - 0.5) / 0.4).clamp(0.0, 1.0);
    let bodies = if m.components == 0 {
        0.0
    } else {
        band(m.components as f32, 3.0, 60.0) * band(m.component_median, 4.0, 400.0)
    };
    let mut s = structured * concentrated * alive * coherent * (0.2 + 0.8 * bodies);
    if family == Family::Multi {
        let sp = ((m.species - 1.0) / 3.0).clamp(0.0, 1.0);
        s *= 0.4 + 0.4 * sp + 0.2 * m.turnover.clamp(0.0, 1.0);
    }
    s
}
