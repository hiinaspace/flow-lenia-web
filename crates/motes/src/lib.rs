//! Motes: composite cells built from particles and springs, moving by pure
//! motion (jets and muscles against anisotropic drag) over a coarse food
//! field. Each cell has a membrane ring (an inside and an outside), a few
//! interior particles, an energy store and a genome for its body plan and
//! behaviour. Energy is accounted exactly: food taken from the field becomes
//! cell energy, spending it is heat, dead bodies return to the field, and
//! division pays for the daughter's body.
//!
//! CPU, deterministic for a given seed and thread count is not required:
//! per-cell work is independent and the order of field updates is fixed.

pub mod render;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Heritable body plan and behaviour. Mutation works in the normalised
/// space of `GENES`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Genome {
    /// GENES values; worlds saved before the `drive` gene have 15.
    pub g: Vec<f32>,
}

pub const GENES: usize = 16;
/// The lineage-marker gene, which drifts every division.
pub const HUE: usize = 14;

/// (name, lo, hi) of each gene; values decode linearly from [0, 1].
pub const GENE_RANGES: [(&str, f32, f32); GENES] = [
    ("n_mem", 6.0, 20.0),     // membrane particles
    ("radius", 3.0, 9.0),     // rest radius
    ("n_int", 0.0, 2.0),      // interior particles (organelles)
    ("stiffness", 4.0, 30.0), // membrane springs
    ("pressure", 0.5, 6.0),   // area restoration
    ("thrust", 0.0, 8.0),     // jet strength
    ("jet_dir", 0.0, 1.0),    // jet sector, fraction of a turn from particle 0
    ("chemotaxis", -4.0, 4.0),
    ("muscle_amp", 0.0, 0.35),
    ("muscle_freq", 0.2, 3.0),
    ("muscle_waves", 0.0, 3.0),
    ("uptake", 0.2, 3.0),
    ("divide_at", 1.5, 6.0), // energy, in multiples of the body's cost
    ("bite", 0.0, 2.0),      // energy drained from touching foreign cells
    ("hue", 0.0, 1.0),       // neutral marker for lineages
    ("drive", 0.0, 8.0),     // receptor-driven jets (only with Physics::drive_gene)
];

impl Genome {
    pub fn get(&self, i: usize) -> f32 {
        let (_, lo, hi) = GENE_RANGES[i];
        lo + (hi - lo) * self.g.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0)
    }
    pub fn n_mem(&self) -> usize {
        self.get(0).round() as usize
    }
    pub fn n_int(&self) -> usize {
        self.get(2).round() as usize
    }
    pub fn n_particles(&self) -> usize {
        self.n_mem() + self.n_int()
    }
    /// A genome from values in each gene's own units.
    pub fn from_values(values: &[f32; GENES]) -> Self {
        let g = values
            .iter()
            .zip(GENE_RANGES.iter())
            .map(|(&v, &(_, lo, hi))| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
            .collect();
        Self { g }
    }
    pub fn random(rng: &mut Rng) -> Self {
        let mut g = vec![0f32; GENES];
        for x in &mut g {
            *x = rng.f32();
        }
        Self { g }
    }
    pub fn mutate(&self, rng: &mut Rng, sigma: f32) -> Self {
        let mut g = self.g.clone();
        g.resize(GENES, 0.0);
        for (i, x) in g.iter_mut().enumerate() {
            // The hue drifts every division so lineages stay distinguishable.
            let s = if i == HUE { sigma.max(0.02) } else { sigma };
            if i == HUE || rng.f32() < 0.3 {
                *x = (*x + s * rng.normal()).clamp(0.0, 1.0);
            }
        }
        Self { g }
    }
}

/// World-level physics and economy: what the overnight search varies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Physics {
    pub size: f32,
    pub grid: usize,
    pub dt: f32,
    /// Drag along the local membrane normal and tangent (anisotropy lets
    /// travelling muscle waves swim).
    pub drag_n: f32,
    pub drag_t: f32,
    pub collide_k: f32,
    pub food_diffusion: f32,
    pub food_growth: f32,
    /// Mean carrying capacity of the field; patchiness sets how unevenly it
    /// is spread (0 = uniform, 1 = isolated patches).
    pub food_cap: f32,
    pub patchiness: f32,
    pub basal_cost: f32,
    pub thrust_cost: f32,
    pub muscle_cost: f32,
    pub uptake_eff: f32,
    pub body_cost: f32,
    pub bite_eff: f32,
    pub mutation: f32,
    pub max_cells: usize,
    /// Receptor-driven jets get their own gene (`drive`) instead of sharing
    /// the fixed jet's strength. Off for worlds saved before it existed.
    #[serde(default)]
    pub drive_gene: bool,
    /// Speed at which food patches drift across the dish (world units per
    /// time unit); 0 keeps them fixed.
    #[serde(default)]
    pub patch_drift: f32,
    /// Running cost per time, per membrane particle per unit of the uptake
    /// gene, and per particle per unit of the bite gene. 0 leaves them free.
    #[serde(default)]
    pub uptake_cost: f32,
    #[serde(default)]
    pub bite_cost: f32,
    /// Bites disabled outright (contact still collides).
    #[serde(default)]
    pub no_bite: bool,
    /// A cell can only bite one whose radius is at most 1/gape of its own;
    /// 0 lets anything bite anything.
    #[serde(default)]
    pub bite_gape: f32,
    /// Receptors interpolate the field instead of reading the nearest tile.
    /// Off for worlds saved before it existed.
    #[serde(default)]
    pub bilinear_sense: bool,
    /// A cell bitten past its whole store dies. Otherwise the drain is capped
    /// at the store, so a cell that can still graze survives any biting.
    #[serde(default)]
    pub bite_kills: bool,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            size: 400.0,
            grid: 64,
            dt: 0.05,
            drag_n: 1.0,
            drag_t: 0.3,
            collide_k: 20.0,
            food_diffusion: 0.5,
            food_growth: 0.02,
            food_cap: 1.0,
            patchiness: 0.5,
            basal_cost: 0.002,
            thrust_cost: 0.01,
            muscle_cost: 0.02,
            uptake_eff: 0.8,
            body_cost: 0.5,
            bite_eff: 0.5,
            mutation: 0.05,
            max_cells: 1500,
            drive_gene: false,
            patch_drift: 0.0,
            uptake_cost: 0.0,
            bite_cost: 0.0,
            no_bite: false,
            bite_gape: 0.0,
            bilinear_sense: true,
            bite_kills: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cell {
    pub id: u64,
    pub parent: u64,
    pub generation: u32,
    pub genome: Genome,
    pub energy: f64,
    /// Body size as a fraction of the genome's radius; newborns grow from 0.6.
    pub grow: f32,
    pub age: f32,
    /// Membrane particles first (counter-clockwise), then interior ones.
    pub pos: Vec<[f32; 2]>,
    pub vel: Vec<[f32; 2]>,
    /// Centroid at the last metrics sample, for motility.
    pub anchor: [f32; 2],
}

impl Cell {
    /// Membrane particles unwrapped relative to particle 0, so a cell on the
    /// torus seam stays whole.
    fn ring(&self, size: f32) -> Vec<[f32; 2]> {
        let p0 = self.pos[0];
        self.pos[..self.genome.n_mem()]
            .iter()
            .map(|q| [wrap(q[0] - p0[0], size), wrap(q[1] - p0[1], size)])
            .collect()
    }

    /// Membrane centroid in world coordinates (wrapped into the world).
    pub fn centroid(&self, size: f32) -> [f32; 2] {
        let r = self.ring(size);
        let m = r.len().max(1) as f32;
        let p0 = self.pos[0];
        let x = p0[0] + r.iter().map(|q| q[0]).sum::<f32>() / m;
        let y = p0[1] + r.iter().map(|q| q[1]).sum::<f32>() / m;
        [x.rem_euclid(size), y.rem_euclid(size)]
    }

    /// Signed area of the membrane polygon (positive when counter-clockwise).
    pub fn area(&self, size: f32) -> f32 {
        let r = self.ring(size);
        let m = r.len();
        let mut a = 0.0;
        for i in 0..m {
            let (p, q) = (r[i], r[(i + 1) % m]);
            a += p[0] * q[1] - q[0] * p[1];
        }
        0.5 * a
    }

    pub fn rest_area(&self) -> f32 {
        let r = self.genome.get(1) * self.grow;
        std::f32::consts::PI * r * r
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn normal(&mut self) -> f32 {
        let u = self.f32().max(1e-7);
        let v = self.f32();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

/// Energy ledger: everything that enters, leaves or moves between stores.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    /// Food grown into the field (the world's only input).
    pub grown: f64,
    /// Energy spent as heat (upkeep, jets, muscles, uptake and bite losses).
    pub heat: f64,
    pub births: u64,
    pub deaths: u64,
    /// Gross energy taken from the field and from other cells by biting.
    #[serde(default)]
    pub grazed: f64,
    #[serde(default)]
    pub bitten: f64,
    #[serde(default)]
    pub kills: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct World {
    pub phys: Physics,
    pub cells: Vec<Cell>,
    pub food: Vec<f32>,
    /// Carrying capacity per field cell.
    pub cap: Vec<f32>,
    /// Food patches: (x, y, radius) in world fractions, plus a unit drift
    /// direction. Empty for worlds saved before patches could drift.
    #[serde(default)]
    pub blobs: Vec<[f32; 5]>,
    pub time: f64,
    pub steps: u64,
    pub next_id: u64,
    pub rng: Rng,
    pub ledger: Ledger,
}

/// Carrying capacity from the patches, moved along their drift directions
/// by `shift` world fractions.
fn capacity(phys: &Physics, blobs: &[[f32; 5]], shift: f32) -> Vec<f32> {
    let g = phys.grid;
    let mut cap = vec![0f32; g * g];
    for y in 0..g {
        for x in 0..g {
            let (u, v) = ((x as f32 + 0.5) / g as f32, (y as f32 + 0.5) / g as f32);
            let mut b = 0f32;
            for bl in blobs {
                let dx = wrap(u - (bl[0] + shift * bl[3]), 1.0);
                let dy = wrap(v - (bl[1] + shift * bl[4]), 1.0);
                b += (-(dx * dx + dy * dy) / (bl[2] * bl[2])).exp();
            }
            cap[y * g + x] = b.min(1.5);
        }
    }
    let mean_b = cap.iter().sum::<f32>() / cap.len() as f32;
    for c in &mut cap {
        let patchy = *c / mean_b.max(1e-6);
        *c = phys.food_cap * ((1.0 - phys.patchiness) + phys.patchiness * patchy);
    }
    cap
}

fn wrap(d: f32, size: f32) -> f32 {
    d - size * (d / size).round()
}

/// Tile size at which `Physics::food_diffusion` is quoted (400 / 64).
const REF_TILE: f32 = 6.25;

/// The field as a receptor at `q` reads it: the nearest tile, or interpolated
/// between tile centres.
fn sense(food: &[f32], grid: usize, size: f32, q: [f32; 2], bilinear: bool) -> f32 {
    let u = q[0].rem_euclid(size) / size * grid as f32;
    let v = q[1].rem_euclid(size) / size * grid as f32;
    if !bilinear {
        return food[(v as usize % grid) * grid + u as usize % grid];
    }
    let (u, v) = (u - 0.5 + grid as f32, v - 0.5 + grid as f32);
    let (x0, y0) = (u.floor(), v.floor());
    let (tx, ty) = (u - x0, v - y0);
    let (x0, y0) = (x0 as usize % grid, y0 as usize % grid);
    let (x1, y1) = ((x0 + 1) % grid, (y0 + 1) % grid);
    let row0 = food[y0 * grid + x0] * (1.0 - tx) + food[y0 * grid + x1] * tx;
    let row1 = food[y1 * grid + x0] * (1.0 - tx) + food[y1 * grid + x1] * tx;
    row0 * (1.0 - ty) + row1 * ty
}

impl World {
    /// A world with `n` random cells (genomes drawn by `seed_genome`, or
    /// uniformly) and a food field near capacity.
    pub fn new(phys: Physics, seed: u64, n: usize, seed_genome: Option<&Genome>) -> Self {
        let mut rng = Rng(seed);
        // Capacity: smooth random blobs, mixed with a uniform floor by patchiness.
        let blobs: Vec<[f32; 5]> = (0..12)
            .map(|_| {
                let a = rng.f32() * std::f32::consts::TAU;
                [
                    rng.f32(),
                    rng.f32(),
                    0.05 + 0.15 * rng.f32(),
                    a.cos(),
                    a.sin(),
                ]
            })
            .collect();
        let cap = capacity(&phys, &blobs, 0.0);
        let food = cap.clone();
        let mut w = Self {
            phys,
            cells: vec![],
            food,
            cap,
            blobs,
            time: 0.0,
            steps: 0,
            next_id: 1,
            rng,
            ledger: Ledger::default(),
        };
        for _ in 0..n {
            let genome = match seed_genome {
                Some(g) => g.mutate(&mut w.rng, w.phys.mutation),
                None => Genome::random(&mut w.rng),
            };
            let at = [w.rng.f32() * w.phys.size, w.rng.f32() * w.phys.size];
            let energy = genome.n_particles() as f64 * w.phys.body_cost as f64;
            w.spawn(genome, at, 1.0, energy, 0, 0);
        }
        w
    }

    pub fn spawn(
        &mut self,
        genome: Genome,
        at: [f32; 2],
        grow: f32,
        energy: f64,
        parent: u64,
        generation: u32,
    ) {
        let m = genome.n_mem();
        let k = genome.n_int();
        let r = genome.get(1) * grow;
        let turn = self.rng.f32() * std::f32::consts::TAU;
        let mut pos = Vec::with_capacity(m + k);
        for i in 0..m {
            let a = turn + std::f32::consts::TAU * i as f32 / m as f32;
            pos.push([at[0] + r * a.cos(), at[1] + r * a.sin()]);
        }
        for j in 0..k {
            let a = std::f32::consts::TAU * j as f32 / k.max(1) as f32;
            pos.push([at[0] + 0.35 * r * a.cos(), at[1] + 0.35 * r * a.sin()]);
        }
        let n = pos.len();
        self.cells.push(Cell {
            id: self.next_id,
            parent,
            generation,
            genome,
            energy,
            grow,
            age: 0.0,
            pos,
            vel: vec![[0.0; 2]; n],
            anchor: at,
        });
        self.next_id += 1;
    }

    fn field_index(&self, p: [f32; 2]) -> usize {
        let g = self.phys.grid;
        let s = self.phys.size;
        let x = ((p[0].rem_euclid(s)) / s * g as f32) as usize % g;
        let y = ((p[1].rem_euclid(s)) / s * g as f32) as usize % g;
        y * g + x
    }

    /// Total energy in all stores (field, cells, bodies).
    pub fn total_energy(&self) -> f64 {
        let field: f64 = self.food.iter().map(|&f| f as f64).sum::<f64>() * self.cell_area() as f64;
        let cells: f64 = self.cells.iter().map(|c| c.energy).sum();
        let bodies: f64 = self
            .cells
            .iter()
            .map(|c| c.pos.len() as f64 * self.phys.body_cost as f64)
            .sum();
        field + cells + bodies
    }

    /// Area of one field cell: food is a density, amounts are density x area.
    pub fn cell_area(&self) -> f32 {
        let c = self.phys.size / self.phys.grid as f32;
        c * c
    }

    #[allow(clippy::needless_range_loop)]
    pub fn step(&mut self) {
        let p = self.phys.clone();
        let dt = p.dt;
        let size = p.size;
        let t = self.time as f32;

        // 1. Collisions and bites between particles of different cells, via a
        //    uniform hash with buckets of the contact distance.
        let reach = 2.0f32;
        let nb = ((size / reach) as usize).max(1);
        let bucket = size / nb as f32;
        let mut flat: Vec<(u32, u32, [f32; 2])> = Vec::new();
        for (ci, c) in self.cells.iter().enumerate() {
            for (pi, q) in c.pos.iter().enumerate() {
                flat.push((ci as u32, pi as u32, *q));
            }
        }
        let key = |q: [f32; 2]| {
            let x = ((q[0].rem_euclid(size)) / bucket) as usize % nb;
            let y = ((q[1].rem_euclid(size)) / bucket) as usize % nb;
            y * nb + x
        };
        let mut counts = vec![0u32; nb * nb + 1];
        for f in &flat {
            counts[key(f.2) + 1] += 1;
        }
        for i in 0..nb * nb {
            counts[i + 1] += counts[i];
        }
        let mut order = vec![0u32; flat.len()];
        let mut fill = counts.clone();
        for (i, f) in flat.iter().enumerate() {
            let k = key(f.2);
            order[fill[k] as usize] = i as u32;
            fill[k] += 1;
        }
        // Per flat particle: (collision force, foreign cell touched).
        let contacts: Vec<([f32; 2], Option<u32>)> = flat
            .par_iter()
            .map(|&(ci, _pi, q)| {
                let bx = ((q[0].rem_euclid(size)) / bucket) as isize;
                let by = ((q[1].rem_euclid(size)) / bucket) as isize;
                let mut f = [0f32; 2];
                let mut touched = None;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let x = (bx + dx).rem_euclid(nb as isize) as usize;
                        let y = (by + dy).rem_euclid(nb as isize) as usize;
                        let k = y * nb + x;
                        for &j in &order[counts[k] as usize..counts[k + 1] as usize] {
                            let (cj, _, r) = flat[j as usize];
                            if cj == ci {
                                continue;
                            }
                            let ddx = wrap(q[0] - r[0], size);
                            let ddy = wrap(q[1] - r[1], size);
                            let d2 = ddx * ddx + ddy * ddy;
                            if d2 < reach * reach && d2 > 1e-12 {
                                let d = d2.sqrt();
                                let push = p.collide_k * (reach - d) / d;
                                f[0] += push * ddx;
                                f[1] += push * ddy;
                                touched = Some(cj);
                            }
                        }
                    }
                }
                (f, touched)
            })
            .collect();

        // 2. Uptake requests, resolved against what each field cell holds.
        let area = self.cell_area();
        let mut requested = vec![0f32; self.food.len()];
        let mut req_cells: Vec<Vec<(usize, f32)>> = Vec::with_capacity(self.cells.len());
        for c in &self.cells {
            let m = c.genome.n_mem();
            let u = c.genome.get(11);
            let mut list = Vec::with_capacity(m);
            for q in &c.pos[..m] {
                let fi = self.field_index(*q);
                // Amount per step: rate x local density x a particle's share of area.
                let amt = u * self.food[fi] * dt * 0.5;
                requested[fi] += amt;
                list.push((fi, amt));
            }
            req_cells.push(list);
        }
        let avail: Vec<f32> = self.food.iter().map(|&f| f * area).collect();
        let scale: Vec<f32> = requested
            .iter()
            .zip(&avail)
            .map(|(&r, &a)| if r > a && r > 0.0 { a / r } else { 1.0 })
            .collect();
        for (fi, &r) in requested.iter().enumerate() {
            self.food[fi] -= r * scale[fi] / area;
            self.food[fi] = self.food[fi].max(0.0);
        }

        // 3. Bites: each foreign contact drains the touched cell.
        let mut drain = vec![0f64; self.cells.len()];
        let mut gain = vec![0f64; self.cells.len()];
        let radius: Vec<f32> = self
            .cells
            .iter()
            .map(|c| c.genome.get(1) * c.grow)
            .collect();
        let mut killed = vec![false; self.cells.len()];
        let can_bite = |ci: usize, cj: usize| -> bool {
            !p.no_bite && (p.bite_gape <= 0.0 || radius[ci] >= p.bite_gape * radius[cj])
        };
        {
            let mut idx = 0;
            for (ci, c) in self.cells.iter().enumerate() {
                let bite = c.genome.get(13);
                for _ in 0..c.pos.len() {
                    if let Some(cj) = contacts[idx].1
                        && bite > 0.05
                        && can_bite(ci, cj as usize)
                    {
                        let amt = (bite * dt * 0.1) as f64;
                        drain[cj as usize] += amt;
                        gain[ci] += amt;
                    }
                    idx += 1;
                }
            }
            // A cell can't lose more than it has; scale its biters' gains.
            let mut ratio = vec![1f64; self.cells.len()];
            for (i, c) in self.cells.iter().enumerate() {
                if drain[i] > c.energy.max(0.0) && drain[i] > 0.0 {
                    ratio[i] = c.energy.max(0.0) / drain[i];
                    killed[i] = p.bite_kills;
                }
            }
            // Recompute gains with each victim's ratio.
            gain.iter_mut().for_each(|g| *g = 0.0);
            let mut idx = 0;
            for (ci, c) in self.cells.iter().enumerate() {
                let bite = c.genome.get(13);
                for _ in 0..c.pos.len() {
                    if let Some(cj) = contacts[idx].1
                        && bite > 0.05
                        && can_bite(ci, cj as usize)
                    {
                        gain[ci] += (bite * dt * 0.1) as f64 * ratio[cj as usize];
                    }
                    idx += 1;
                }
            }
            for (i, d) in drain.iter_mut().enumerate() {
                *d *= ratio[i];
            }
        }

        // 4. Per-cell physics and metabolism, in parallel.
        let food = &self.food;
        let grid = p.grid;
        let starts: Vec<usize> = self
            .cells
            .iter()
            .scan(0usize, |acc, c| {
                let s = *acc;
                *acc += c.pos.len();
                Some(s)
            })
            .collect();
        let heat: f64 = self
            .cells
            .par_iter_mut()
            .enumerate()
            .map(|(ci, c)| {
                let g = &c.genome;
                let m = g.n_mem();
                let n = c.pos.len();
                let r = g.get(1) * c.grow;
                let k = g.get(3);
                let l0 = std::f32::consts::TAU * r / m as f32;
                let amp = g.get(8);
                let freq = g.get(9);
                let waves = g.get(10).round();
                let thrust = g.get(5);
                let jet = g.get(6) * std::f32::consts::TAU;
                let chemo = g.get(7);
                let mut force = vec![[0f32; 2]; n];
                let sample = |q: [f32; 2]| sense(food, grid, size, q, p.bilinear_sense);
                // Membrane springs, with muscle waves on the rest length.
                for i in 0..m {
                    let j = (i + 1) % m;
                    let phase = freq * t - std::f32::consts::TAU * waves * i as f32 / m as f32;
                    let rest = l0 * (1.0 + amp * phase.sin());
                    let dx = wrap(c.pos[j][0] - c.pos[i][0], size);
                    let dy = wrap(c.pos[j][1] - c.pos[i][1], size);
                    let d = (dx * dx + dy * dy).sqrt().max(1e-6);
                    let f = k * (d - rest) / d;
                    force[i][0] += f * dx;
                    force[i][1] += f * dy;
                    force[j][0] -= f * dx;
                    force[j][1] -= f * dy;
                }
                // Area pressure keeps the inside inflated.
                let p0 = c.pos[0];
                let rel: Vec<[f32; 2]> = c.pos[..m]
                    .iter()
                    .map(|q| [wrap(q[0] - p0[0], size), wrap(q[1] - p0[1], size)])
                    .collect();
                let mut a = 0.0;
                for i in 0..m {
                    let (u, v) = (rel[i], rel[(i + 1) % m]);
                    a += u[0] * v[1] - v[0] * u[1];
                }
                a *= 0.5;
                let a0 = std::f32::consts::PI * r * r;
                let press = g.get(4) * k * (a0 - a) / a0;
                // Outward normals, from neighbours (CCW ring).
                let mut normal = vec![[0f32; 2]; m];
                for i in 0..m {
                    let prev = rel[(i + m - 1) % m];
                    let next = rel[(i + 1) % m];
                    let (tx, ty) = (next[0] - prev[0], next[1] - prev[1]);
                    let len = (tx * tx + ty * ty).sqrt().max(1e-6);
                    normal[i] = [ty / len, -tx / len];
                    force[i][0] += press * normal[i][0] * 0.5 * len;
                    force[i][1] += press * normal[i][1] * 0.5 * len;
                }
                // Jets: a sector of the membrane pushes inward (the cell moves
                // away from the jet), steered by the food the opposite side senses.
                let mut jet_work = 0f32;
                if thrust > 0.01 || (p.drive_gene && g.get(15) > 0.01) {
                    let fs: Vec<f32> = (0..m).map(|i| sample(c.pos[i])).collect();
                    let mean = fs.iter().sum::<f32>() / m as f32;
                    let spread = fs.iter().cloned().fold(f32::MIN, f32::max)
                        - fs.iter().cloned().fold(f32::MAX, f32::min);
                    for i in 0..m {
                        let ang = std::f32::consts::TAU * i as f32 / m as f32;
                        // Fixed jet sector, plus receptor-driven jets: each
                        // membrane particle fires in proportion to how much
                        // richer (chemotaxis > 0) or poorer (< 0) the side
                        // opposite it is, so the cell is pushed up or down the
                        // gradient whatever its orientation.
                        let w = (ang - jet).cos().max(0.0).powi(4);
                        let front = fs[(i + m / 2) % m];
                        // Scale-free receptors: contrast relative to the spread
                        // around the membrane (adaptation), in [-1, 1].
                        let contrast = (front - mean) / (0.5 * spread + 1e-4);
                        let sensed = (chemo * contrast.clamp(-1.0, 1.0)).max(0.0);
                        let f = if p.drive_gene {
                            thrust * w + g.get(15) * sensed
                        } else {
                            thrust * (w + sensed)
                        };
                        if f < 1e-4 {
                            continue;
                        }
                        force[i][0] -= f * normal[i][0];
                        force[i][1] -= f * normal[i][1];
                        jet_work += f;
                    }
                }
                // Interior particles: springs to the centroid, repelling each other.
                let cx = rel.iter().map(|q| q[0]).sum::<f32>() / m as f32 + p0[0];
                let cy = rel.iter().map(|q| q[1]).sum::<f32>() / m as f32 + p0[1];
                // The membrane takes the reaction, spread evenly, so internal
                // forces can't propel the cell.
                let mut react = [0f32; 2];
                for i in m..n {
                    let dx = wrap(cx - c.pos[i][0], size);
                    let dy = wrap(cy - c.pos[i][1], size);
                    force[i][0] += 0.5 * k * dx;
                    force[i][1] += 0.5 * k * dy;
                    react[0] -= 0.5 * k * dx;
                    react[1] -= 0.5 * k * dy;
                    for j in m..n {
                        if j == i {
                            continue;
                        }
                        let ex = wrap(c.pos[i][0] - c.pos[j][0], size);
                        let ey = wrap(c.pos[i][1] - c.pos[j][1], size);
                        let d2 = ex * ex + ey * ey + 1e-3;
                        let s = 0.3 * k * (0.5 * r).powi(2) / d2 / d2.sqrt();
                        force[i][0] += s * ex;
                        force[i][1] += s * ey;
                    }
                }
                for f in force.iter_mut().take(m) {
                    f[0] += react[0] / m as f32;
                    f[1] += react[1] / m as f32;
                }
                // Collisions from the hash pass.
                for (i, f) in force.iter_mut().enumerate() {
                    let cf = contacts[starts[ci] + i].0;
                    f[0] += cf[0];
                    f[1] += cf[1];
                }
                // Anisotropic drag and integration (unit mass, semi-implicit,
                // drag solved implicitly per axis for stability).
                for i in 0..n {
                    let (dn, dtg) = if i < m {
                        (p.drag_n, p.drag_t)
                    } else {
                        (0.5 * (p.drag_n + p.drag_t), 0.5 * (p.drag_n + p.drag_t))
                    };
                    let nrm = if i < m { normal[i] } else { [1.0, 0.0] };
                    let tan = [-nrm[1], nrm[0]];
                    let v = c.vel[i];
                    let f = force[i];
                    let vn = (v[0] * nrm[0] + v[1] * nrm[1] + dt * (f[0] * nrm[0] + f[1] * nrm[1]))
                        / (1.0 + dt * dn);
                    let vt = (v[0] * tan[0] + v[1] * tan[1] + dt * (f[0] * tan[0] + f[1] * tan[1]))
                        / (1.0 + dt * dtg);
                    let mut nv = [vn * nrm[0] + vt * tan[0], vn * nrm[1] + vt * tan[1]];
                    // Speed limit against spring blow-ups.
                    let sp = (nv[0] * nv[0] + nv[1] * nv[1]).sqrt();
                    if sp > 20.0 {
                        nv = [nv[0] * 20.0 / sp, nv[1] * 20.0 / sp];
                    }
                    c.vel[i] = nv;
                    c.pos[i][0] = (c.pos[i][0] + nv[0] * dt).rem_euclid(size);
                    c.pos[i][1] = (c.pos[i][1] + nv[1] * dt).rem_euclid(size);
                }
                // Metabolism. Everything spent is heat.
                let upkeep = p.basal_cost * n as f32 * dt;
                let jets = p.thrust_cost * jet_work * dt;
                let muscles = p.muscle_cost * amp * freq * m as f32 * dt;
                let traits = (p.uptake_cost * g.get(11) * m as f32
                    + p.bite_cost * g.get(13) * n as f32)
                    * dt;
                let spent = (upkeep + jets + muscles + traits) as f64;
                c.energy -= spent;
                c.age += dt;
                if c.grow < 1.0 {
                    c.grow = (c.grow + 0.02 * dt).min(1.0);
                }
                spent
            })
            .sum();
        self.ledger.heat += heat;

        // Apply uptake and bites (fixed order).
        for (ci, list) in req_cells.iter().enumerate() {
            let mut got = 0f64;
            for &(fi, amt) in list {
                got += (amt * scale[fi]) as f64;
            }
            let eff = self.phys.uptake_eff as f64;
            self.cells[ci].energy += got * eff;
            self.ledger.heat += got * (1.0 - eff);
            self.ledger.grazed += got;
            self.ledger.bitten += gain[ci];
            let b = self.phys.bite_eff as f64;
            self.cells[ci].energy += gain[ci] * b - drain[ci];
            self.ledger.heat += gain[ci] * (1.0 - b);
        }

        // 5. Deaths return bodies to the field; divisions pay for daughters.
        let body = self.phys.body_cost as f64;
        let mut i = 0;
        while i < self.cells.len() {
            let c = &self.cells[i];
            let a = c.area(self.phys.size);
            let torn =
                a.is_nan() || a <= 0.15 * c.rest_area() || c.pos.iter().any(|q| !q[0].is_finite());
            if c.energy < 0.0 || torn || killed[i] {
                self.ledger.kills += killed[i] as u64;
                killed.swap_remove(i);
                let c = self.cells.swap_remove(i);
                // Body energy, plus anything left in the store, back to the field.
                let per = (body + c.energy.max(0.0) / c.pos.len() as f64) / area as f64;
                for q in &c.pos {
                    let fi = if q[0].is_finite() {
                        self.field_index(*q)
                    } else {
                        0
                    };
                    self.food[fi] += per as f32;
                }
                if c.energy < 0.0 {
                    // An overdraft was spent as heat that never existed: book it
                    // back so the ledger balances.
                    self.ledger.heat += c.energy;
                }
                self.ledger.deaths += 1;
                continue;
            }
            i += 1;
        }
        let n = self.cells.len();
        for i in 0..n {
            let c = &self.cells[i];
            let cost = c.pos.len() as f64 * body;
            if c.grow >= 1.0
                && c.energy > c.genome.get(12) as f64 * cost
                && self.cells.len() < self.phys.max_cells
            {
                let child = c.genome.mutate(&mut self.rng, self.phys.mutation);
                let child_cost = child.n_particles() as f64 * body;
                let at = c.centroid(self.phys.size);
                let r = c.genome.get(1);
                let ang = self.rng.f32() * std::f32::consts::TAU;
                let (id, generation) = (c.id, c.generation);
                let share = (self.cells[i].energy - child_cost) * 0.5;
                if share <= 0.0 {
                    continue;
                }
                self.cells[i].energy = share;
                let off = [at[0] + 1.6 * r * ang.cos(), at[1] + 1.6 * r * ang.sin()];
                self.spawn(child, off, 0.6, share, id, generation + 1);
                self.ledger.births += 1;
            }
        }

        // 6. Field: drifting patches, diffusion, and regrowth toward capacity
        //    (food above a moved-away capacity decays, as heat).
        if p.patch_drift > 0.0 && !self.blobs.is_empty() && self.steps.is_multiple_of(50) {
            self.cap = capacity(&p, &self.blobs, p.patch_drift * self.time as f32 / p.size);
        }
        let g = p.grid;
        let mut next = self.food.clone();
        // food_diffusion is the rate per step-time at the reference tile size,
        // so changing the grid or the dish keeps the physical spread.
        let tile = p.size / g as f32;
        let dcoef = (p.food_diffusion * (REF_TILE / tile).powi(2) * dt).min(0.2);
        for y in 0..g {
            for x in 0..g {
                let i = y * g + x;
                let l = self.food[y * g + (x + g - 1) % g];
                let r = self.food[y * g + (x + 1) % g];
                let u = self.food[((y + g - 1) % g) * g + x];
                let d = self.food[((y + 1) % g) * g + x];
                next[i] += dcoef * (l + r + u + d - 4.0 * self.food[i]);
                let f = next[i];
                let cap = self.cap[i];
                if cap > 0.0 && f < cap {
                    let grow = (p.food_growth * (f + 0.02 * cap) * (1.0 - f / cap) * dt).max(0.0);
                    next[i] += grow;
                    self.ledger.grown += (grow * area) as f64;
                } else if f > cap && p.patch_drift > 0.0 {
                    let decay = p.food_growth * (f - cap) * dt;
                    next[i] -= decay;
                    self.ledger.heat += (decay * area) as f64;
                }
            }
        }
        self.food = next;
        self.time += dt as f64;
        self.steps += 1;
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn energy_is_accounted() {
        let mut phys = Physics::default();
        phys.food_growth = 0.0;
        let mut w = World::new(phys, 7, 120, None);
        let e0 = w.total_energy();
        for _ in 0..2000 {
            w.step();
        }
        let e1 = w.total_energy();
        let out = w.ledger.heat - w.ledger.grown;
        let err = (e0 - (e1 + out)).abs() / e0;
        assert!(
            err < 1e-4,
            "e0 {e0} e1 {e1} heat {} rel err {err}",
            w.ledger.heat
        );
        assert!(w.ledger.births + w.ledger.deaths > 0);
    }

    #[test]
    fn energy_is_accounted_with_drifting_patches() {
        let mut phys = Physics::default();
        phys.patch_drift = 1.0;
        phys.drive_gene = true;
        let mut w = World::new(phys, 3, 120, None);
        let e0 = w.total_energy();
        for _ in 0..2000 {
            w.step();
        }
        let err = (e0 + w.ledger.grown - w.ledger.heat - w.total_energy()).abs() / e0;
        assert!(err < 1e-4, "rel err {err}");
    }

    /// A spike spreads the same physical distance whatever the grid.
    #[test]
    fn diffusion_is_independent_of_the_grid() {
        let spread = |grid: usize| {
            let mut phys = Physics::default();
            phys.grid = grid;
            phys.food_cap = 0.0;
            phys.food_growth = 0.0;
            phys.food_diffusion = 0.2;
            let mut w = World::new(phys, 1, 0, None);
            w.food[grid * grid / 2 + grid / 2] = 1.0;
            for _ in 0..400 {
                w.step();
            }
            let tile = 400.0 / grid as f32;
            let total: f32 = w.food.iter().sum();
            let c = (grid / 2) as f32;
            let var: f32 = (0..grid * grid)
                .map(|i| {
                    let dx = (i % grid) as f32 - c;
                    w.food[i] * dx * dx
                })
                .sum();
            var / total * tile * tile
        };
        let (a, b) = (spread(64), spread(128));
        assert!((a / b - 1.0).abs() < 0.02, "variance {a} vs {b}");
    }

    /// The interpolated reading agrees with tile centres and varies between them.
    #[test]
    fn bilinear_sensing_interpolates() {
        let mut food = vec![0f32; 16];
        food[5] = 1.0;
        let tile = 100.0;
        let at = |x: f32, y: f32| sense(&food, 4, 400.0, [x * tile, y * tile], true);
        assert!((at(1.5, 1.5) - 1.0).abs() < 1e-5);
        assert!((at(2.0, 1.5) - 0.5).abs() < 1e-5);
        assert!((at(3.5, 3.5)).abs() < 1e-5);
    }

    /// Off-switch and gape rule: bites only pass when allowed, and a costed
    /// world still balances its ledger.
    #[test]
    fn bite_rules_and_trait_costs_balance() {
        let biter = |r: f32| {
            let mut v = [
                10.0, r, 0.0, 15.0, 3.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 6.0, 2.0, 0.0, 0.0,
            ];
            v[1] = r;
            Genome::from_values(&v)
        };
        let touching = |no_bite: bool, gape: f32, a: f32, b: f32| {
            let mut phys = Physics::default();
            phys.food_cap = 0.0;
            phys.no_bite = no_bite;
            phys.bite_gape = gape;
            let mut w = World::new(phys, 1, 0, None);
            w.spawn(biter(a), [100.0, 100.0], 1.0, 3.0, 0, 0);
            w.spawn(biter(b), [100.0 + a + b, 100.0], 1.0, 3.0, 0, 0);
            for _ in 0..200 {
                w.step();
            }
            w.ledger.bitten
        };
        assert!(touching(false, 0.0, 6.0, 6.0) > 0.0);
        assert_eq!(touching(true, 0.0, 6.0, 6.0), 0.0);
        // Bitten past its store: a lethal bite removes the cell, a capped one can't.
        let duel = |kills: bool| {
            let mut phys = Physics::default();
            phys.food_cap = 0.0;
            phys.basal_cost = 0.0;
            phys.bite_kills = kills;
            let mut w = World::new(phys, 1, 0, None);
            w.spawn(biter(6.0), [100.0, 100.0], 1.0, 3.0, 0, 0);
            w.spawn(biter(6.0), [112.0, 100.0], 1.0, 0.001, 0, 0);
            for _ in 0..200 {
                w.step();
            }
            w.cells.len()
        };
        assert_eq!(duel(true), 1);
        assert_eq!(duel(false), 2);
        // Equal sizes under a gape rule: neither can swallow the other.
        assert_eq!(touching(false, 1.2, 6.0, 6.0), 0.0);
        let mut phys = Physics::default();
        phys.uptake_cost = 0.002;
        phys.bite_cost = 0.002;
        phys.bite_gape = 1.2;
        phys.drive_gene = true;
        let mut w = World::new(phys, 3, 120, None);
        let e0 = w.total_energy();
        for _ in 0..2000 {
            w.step();
        }
        let err = (e0 + w.ledger.grown - w.ledger.heat - w.total_energy()).abs() / e0;
        assert!(err < 1e-4, "rel err {err}");
    }

    #[test]
    fn a_cell_on_the_seam_survives() {
        let mut phys = Physics::default();
        phys.food_cap = 0.0;
        phys.basal_cost = 0.0;
        let genome = Genome {
            g: vec![0.5; GENES],
        };
        let mut w = World::new(phys, 1, 0, None);
        w.spawn(genome, [0.5, 399.8], 1.0, 5.0, 0, 0);
        let a0 = w.cells[0].area(400.0);
        for _ in 0..500 {
            w.step();
        }
        assert_eq!(w.cells.len(), 1, "seam cell died");
        assert!((w.cells[0].area(400.0) / a0 - 1.0).abs() < 0.2);
    }

    /// A cell with positive chemotaxis climbs a food gradient; one with
    /// negative chemotaxis descends it.
    #[test]
    fn chemotaxis_follows_the_gradient() {
        let climb = |chemo: f32| {
            let mut phys = Physics::default();
            phys.basal_cost = 0.0;
            phys.thrust_cost = 0.0;
            phys.food_growth = 0.0;
            phys.food_diffusion = 0.0;
            let mut genome = Genome {
                g: vec![0.5; GENES],
            };
            genome.g[5] = 0.6; // jets on
            genome.g[7] = chemo;
            genome.g[8] = 0.0;
            genome.g[11] = 0.0; // barely eats, so the gradient stays put
            genome.g[13] = 0.0;
            let mut w = World::new(phys, 1, 0, None);
            let g = w.phys.grid;
            for y in 0..g {
                for x in 0..g {
                    w.food[y * g + x] = 0.05 + x as f32 / g as f32;
                }
            }
            w.spawn(genome, [200.0, 200.0], 1.0, 5.0, 0, 0);
            let x0 = w.cells[0].centroid(400.0)[0];
            for _ in 0..1500 {
                w.step();
            }
            w.cells[0].centroid(400.0)[0] - x0
        };
        let up = climb(1.0);
        let down = climb(0.0);
        assert!(up > 5.0 && down < up - 10.0, "up {up} down {down}");
    }

    /// With the drive gene, a cell with no fixed jet still climbs a gradient
    /// on receptor-driven jets alone.
    #[test]
    fn drive_alone_climbs_a_gradient() {
        let mut phys = Physics::default();
        phys.basal_cost = 0.0;
        phys.thrust_cost = 0.0;
        phys.food_growth = 0.0;
        phys.food_diffusion = 0.0;
        phys.drive_gene = true;
        let mut genome = Genome {
            g: vec![0.5; GENES],
        };
        genome.g[5] = 0.0; // no fixed jet
        genome.g[15] = 0.5; // drive
        genome.g[7] = 1.0; // seek food
        genome.g[8] = 0.0;
        genome.g[11] = 0.0;
        genome.g[13] = 0.0;
        let mut w = World::new(phys, 1, 0, None);
        let g = w.phys.grid;
        for y in 0..g {
            for x in 0..g {
                w.food[y * g + x] = 0.05 + x as f32 / g as f32;
            }
        }
        w.spawn(genome, [200.0, 200.0], 1.0, 5.0, 0, 0);
        let x0 = w.cells[0].centroid(400.0)[0];
        for _ in 0..1500 {
            w.step();
        }
        let dx = w.cells[0].centroid(400.0)[0] - x0;
        assert!(dx > 5.0, "moved {dx}");
    }

    #[test]
    fn a_jet_moves_a_cell() {
        let mut phys = Physics::default();
        phys.basal_cost = 0.0;
        phys.food_cap = 0.0;
        phys.thrust_cost = 0.0;
        let mut genome = Genome {
            g: vec![0.5; GENES],
        };
        genome.g[5] = 1.0; // full thrust
        genome.g[7] = 0.5; // no chemotaxis
        genome.g[8] = 0.0; // no muscles
        genome.g[13] = 0.0;
        let mut w = World::new(phys, 1, 0, None);
        w.spawn(genome, [200.0, 200.0], 1.0, 5.0, 0, 0);
        let c0 = w.cells[0].centroid(400.0);
        for _ in 0..400 {
            w.step();
        }
        let c1 = w.cells[0].centroid(400.0);
        let d = (c1[0] - c0[0]).hypot(c1[1] - c0[1]);
        assert!(d > 10.0, "moved {d}");
        assert!(
            w.cells[0].area(400.0) > 0.5 * w.cells[0].rest_area(),
            "kept its shape"
        );
    }

    #[test]
    fn travelling_muscle_waves_swim_only_with_anisotropic_drag() {
        let swim = |drag_t: f32| {
            let mut phys = Physics::default();
            phys.basal_cost = 0.0;
            phys.food_cap = 0.0;
            phys.muscle_cost = 0.0;
            phys.drag_n = 4.0;
            phys.drag_t = drag_t;
            let mut genome = Genome {
                g: vec![0.5; GENES],
            };
            genome.g[5] = 0.0;
            genome.g[8] = 1.0;
            genome.g[9] = 0.6;
            genome.g[10] = 0.34; // one wave
            genome.g[13] = 0.0;
            let mut w = World::new(phys, 1, 0, None);
            w.spawn(genome, [200.0, 200.0], 1.0, 5.0, 0, 0);
            let c0 = w.cells[0].centroid(400.0);
            for _ in 0..2000 {
                w.step();
            }
            let c1 = w.cells[0].centroid(400.0);
            (c1[0] - c0[0]).hypot(c1[1] - c0[1])
        };
        let iso = swim(4.0);
        let aniso = swim(0.4);
        // Weak but real: reciprocal-free travelling waves need drag anisotropy.
        assert!(
            aniso > 2.0 * iso && aniso > 0.3,
            "aniso {aniso} vs iso {iso}"
        );
    }
}

impl World {
    /// Jet force each membrane particle of `c` is firing right now (fixed
    /// sector plus receptor-driven), as the step computes it; for drawing.
    pub fn jet_forces(&self, c: &Cell) -> Vec<f32> {
        let g = &c.genome;
        let m = g.n_mem();
        let size = self.phys.size;
        let grid = self.phys.grid;
        let sample = |q: [f32; 2]| sense(&self.food, grid, size, q, self.phys.bilinear_sense);
        let fs: Vec<f32> = (0..m).map(|i| sample(c.pos[i])).collect();
        let mean = fs.iter().sum::<f32>() / m as f32;
        let spread = fs.iter().cloned().fold(f32::MIN, f32::max)
            - fs.iter().cloned().fold(f32::MAX, f32::min);
        let (thrust, jet, chemo) = (g.get(5), g.get(6) * std::f32::consts::TAU, g.get(7));
        (0..m)
            .map(|i| {
                let ang = std::f32::consts::TAU * i as f32 / m as f32;
                let w = (ang - jet).cos().max(0.0).powi(4);
                let contrast = (fs[(i + m / 2) % m] - mean) / (0.5 * spread + 1e-4);
                let sensed = (chemo * contrast.clamp(-1.0, 1.0)).max(0.0);
                if self.phys.drive_gene {
                    thrust * w + g.get(15) * sensed
                } else {
                    thrust * (w + sensed)
                }
            })
            .collect()
    }
}

/// What a run looked like over a window, from a few centroid samples.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub cells: usize,
    pub capped: bool,
    pub extinct: bool,
    /// Births and deaths over the window, per cell alive at its end.
    pub births: f32,
    pub deaths: f32,
    /// Mean net centroid speed over the window, in body radii per time unit,
    /// over cells that paid for jets (thrust above a token level).
    pub speed: f32,
    /// Mean |net displacement| / path length over the window's samples
    /// (1 = straight runs, ~0 = jiggling in place).
    pub straightness: f32,
    /// Share of cells with jets.
    pub jet_share: f32,
    /// Effective number of phenotype bins (membrane size x radius x thrust x bite).
    pub phenotypes: f32,
    /// Mean generation gained per 1000 time units.
    pub generations: f32,
    /// Mean |area / rest area - 1| (shape integrity).
    pub deform: f32,
}

impl World {
    /// Runs `window` steps sampling centroids `samples` times, and summarises.
    pub fn measure(&mut self, window: u64, samples: usize) -> Metrics {
        let b0 = self.ledger.births;
        let d0 = self.ledger.deaths;
        let gen0 = self.cells.iter().map(|c| c.generation as f64).sum::<f64>()
            / self.cells.len().max(1) as f64;
        let t0 = self.time;
        // id -> list of centroids
        let mut track: std::collections::HashMap<u64, Vec<[f32; 2]>> = Default::default();
        let every = (window / samples as u64).max(1);
        for s in 0..window {
            self.step();
            if s % every == 0 || s + 1 == window {
                for c in &self.cells {
                    track
                        .entry(c.id)
                        .or_default()
                        .push(c.centroid(self.phys.size));
                }
            }
            if self.cells.is_empty() {
                break;
            }
        }
        let size = self.phys.size;
        let n = self.cells.len();
        let mut m = Metrics {
            cells: n,
            capped: n + 1 >= self.phys.max_cells,
            extinct: n == 0,
            ..Default::default()
        };
        if n == 0 {
            return m;
        }
        m.births = (self.ledger.births - b0) as f32 / n as f32;
        m.deaths = (self.ledger.deaths - d0) as f32 / n as f32;
        let dt_total = (self.time - t0) as f32;
        let (mut sp, mut st, mut cnt, mut jets) = (0f32, 0f32, 0usize, 0usize);
        for c in &self.cells {
            let jet = c.genome.get(5) > 0.5 || (self.phys.drive_gene && c.genome.get(15) > 0.5);
            jets += jet as usize;
            let Some(pts) = track.get(&c.id) else {
                continue;
            };
            if pts.len() < 3 || !jet {
                continue;
            }
            let mut path = 0f32;
            for w in pts.windows(2) {
                path += wrap(w[1][0] - w[0][0], size).hypot(wrap(w[1][1] - w[0][1], size));
            }
            let (a, b) = (pts[0], pts[pts.len() - 1]);
            let net = wrap(b[0] - a[0], size).hypot(wrap(b[1] - a[1], size));
            let span = dt_total * (pts.len() - 1) as f32 / samples as f32;
            sp += net / c.genome.get(1) / span.max(1e-3);
            st += if path > 1e-3 { net / path } else { 0.0 };
            cnt += 1;
        }
        if cnt > 0 {
            m.speed = sp / cnt as f32;
            m.straightness = st / cnt as f32;
        }
        m.jet_share = jets as f32 / n as f32;
        let mut bins: std::collections::HashMap<(u8, u8, u8, u8), f32> = Default::default();
        let mut deform = 0f32;
        for c in &self.cells {
            let g = &c.genome;
            let key = (
                (g.g[0] * 3.0).min(2.0) as u8,
                (g.g[1] * 3.0).min(2.0) as u8,
                (g.g[5] * 3.0).min(2.0) as u8,
                (g.g[13] * 2.0).min(1.0) as u8,
            );
            *bins.entry(key).or_default() += 1.0;
            deform += (c.area(size) / c.rest_area() - 1.0).abs();
        }
        let h: f32 = bins
            .values()
            .map(|&v| {
                let p = v / n as f32;
                -p * p.ln()
            })
            .sum();
        m.phenotypes = h.exp();
        m.deform = deform / n as f32;
        let gen1 = self.cells.iter().map(|c| c.generation as f64).sum::<f64>() / n as f64;
        m.generations = ((gen1 - gen0) / dt_total.max(1e-3) as f64 * 1000.0) as f32;
        m
    }
}

/// Soft score in [0, 1]: alive and not capped, real turnover, cells that
/// move by their own jets in fairly straight runs, several phenotypes, and
/// bodies that keep their shape.
pub fn score(m: &Metrics) -> f32 {
    if m.extinct || m.capped || m.cells < 10 {
        return 0.0;
    }
    let turnover = (m.births.min(m.deaths) / 0.5).min(1.0);
    let moving = (m.speed / 0.05).min(1.0) * (0.3 + 0.7 * m.straightness.min(1.0));
    let jets = (m.jet_share / 0.3).min(1.0);
    let variety = ((m.phenotypes - 1.0) / 6.0).clamp(0.0, 1.0);
    let shape = (1.0 - m.deform * 2.0).clamp(0.0, 1.0);
    turnover * (0.2 + 0.8 * moving * jets) * (0.3 + 0.7 * variety) * (0.3 + 0.7 * shape)
}
