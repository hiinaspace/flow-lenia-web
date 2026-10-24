//! Creature census, modelled on Game of Life's apgsearch / Catagolue: segment
//! a world into bodies, describe each with rotation-invariant numbers, track
//! it over a short window to get its motion, and give it a coarse class code
//! so the same kind of body found in different worlds counts once.
//!
//! Class prefixes: `S` static, `P` pulsing (stays put but its shape breathes),
//! `G` glider (moves with a stable shape), `Z` unsettled. The code is
//! `<class><symmetry>-m<mass bin>-r<size bin>[-c<dominant channel>]`.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Body {
    pub code: String,
    pub mass: f32,
    pub area: u32,
    pub gyradius: f32,
    /// Dominant rotational symmetry order (1 = none found).
    pub symmetry: u32,
    /// Cells per step over the window.
    pub speed: f32,
    /// Relative change in area over the window.
    pub breathing: f32,
    /// Share of the body's mass in each channel.
    pub channels: Vec<f32>,
    /// Centroid (x, y) in grid cells at the last frame.
    pub at: [f32; 2],
}

struct Blob {
    mass: f32,
    area: u32,
    gyr: f32,
    cx: f32,
    cy: f32,
    sym: u32,
    chan: Vec<f32>,
}

/// Bodies in `frames` (each C x n x n mass, oldest first, `dt` steps apart).
pub fn census(frames: &[Vec<f32>], channels: usize, n: usize, dt: u32) -> Vec<Body> {
    let blobs: Vec<Vec<Blob>> = frames.iter().map(|f| segment(f, channels, n)).collect();
    let last = blobs.last().unwrap();
    let first = &blobs[0];
    let span = (dt * (frames.len() as u32 - 1)).max(1) as f32;
    let wrap = |d: f32| d - n as f32 * (d / n as f32).round();
    last.iter()
        .map(|b| {
            // Same body in the first frame: nearest centroid of similar mass.
            let prev = first
                .iter()
                .filter(|p| (p.mass / b.mass - 1.0).abs() < 0.5)
                .min_by(|p, q| {
                    let dp = wrap(p.cx - b.cx).hypot(wrap(p.cy - b.cy));
                    let dq = wrap(q.cx - b.cx).hypot(wrap(q.cy - b.cy));
                    dp.partial_cmp(&dq).unwrap()
                });
            let (speed, breathing) = match prev {
                Some(p) => {
                    let d = wrap(p.cx - b.cx).hypot(wrap(p.cy - b.cy));
                    // Faster than 1 cell/step is a mismatch, not motion.
                    let s = d / span;
                    (
                        if s > 1.0 { f32::NAN } else { s },
                        (b.area as f32 / p.area as f32 - 1.0).abs(),
                    )
                }
                None => (f32::NAN, f32::NAN),
            };
            let class = if !speed.is_finite() {
                'Z'
            } else if speed >= 0.01 {
                if breathing < 0.15 { 'G' } else { 'Z' }
            } else if breathing < 0.05 {
                'S'
            } else {
                'P'
            };
            let mass_bin = (b.mass.max(1e-3).log2().round() as i32).clamp(-4, 16);
            let size_bin = b.gyr.max(0.5).log2().round() as i32;
            let mut code = format!("{class}{}-m{mass_bin}-r{size_bin}", b.sym);
            if channels > 1 {
                let (dom, share) = b
                    .chan
                    .iter()
                    .enumerate()
                    .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
                    .unwrap();
                code += &if *share > 0.6 {
                    format!("-c{dom}")
                } else {
                    "-cmix".into()
                };
            }
            Body {
                code,
                mass: b.mass,
                area: b.area,
                gyradius: b.gyr,
                symmetry: b.sym,
                speed,
                breathing,
                channels: b.chan.clone(),
                at: [b.cx, b.cy],
            }
        })
        .collect()
}

/// Components of total mass above 10% of the 99th-percentile cell, at least
/// 16 cells, flood-filled on the torus with unwrapped coordinates.
fn segment(m: &[f32], channels: usize, n: usize) -> Vec<Blob> {
    let nn = n * n;
    let total: Vec<f32> = (0..nn)
        .map(|i| (0..channels).map(|c| m[c * nn + i]).sum())
        .collect();
    let mut sorted = total.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let thr = 0.1 * sorted[(nn as f32 * 0.99) as usize];
    if thr <= 0.0 {
        return vec![];
    }
    let mut seen = vec![false; nn];
    let mut out = Vec::new();
    for start in 0..nn {
        if seen[start] || total[start] <= thr {
            continue;
        }
        // (cell, unwrapped x, unwrapped y)
        let mut stack = vec![(start, (start % n) as i32, (start / n) as i32)];
        seen[start] = true;
        let mut cells = Vec::new();
        while let Some((i, x, y)) = stack.pop() {
            cells.push((i, x, y));
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (ux, uy) = (x + dx, y + dy);
                let j = (uy.rem_euclid(n as i32) as usize) * n + ux.rem_euclid(n as i32) as usize;
                if !seen[j] && total[j] > thr {
                    seen[j] = true;
                    stack.push((j, ux, uy));
                }
            }
        }
        if cells.len() < 16 || cells.len() > nn / 4 {
            continue;
        }
        let mass: f32 = cells.iter().map(|c| total[c.0]).sum();
        let cx = cells.iter().map(|c| c.1 as f32 * total[c.0]).sum::<f32>() / mass;
        let cy = cells.iter().map(|c| c.2 as f32 * total[c.0]).sum::<f32>() / mass;
        let gyr = (cells
            .iter()
            .map(|c| total[c.0] * ((c.1 as f32 - cx).powi(2) + (c.2 as f32 - cy).powi(2)))
            .sum::<f32>()
            / mass)
            .sqrt();
        // Angular mass histogram -> strongest Fourier order 2..8.
        let bins = 32;
        let mut hist = vec![0f32; bins];
        for c in &cells {
            let a = (c.2 as f32 + 0.5 - cy).atan2(c.1 as f32 + 0.5 - cx);
            let b = (((a / std::f32::consts::TAU) + 0.5) * bins as f32) as usize % bins;
            hist[b] += total[c.0];
        }
        let mean = hist.iter().sum::<f32>() / bins as f32;
        let mut sym = 1;
        let mut best = 0.25; // relative amplitude needed to count
        for order in 2..=8 {
            let (mut re, mut im) = (0f32, 0f32);
            for (k, h) in hist.iter().enumerate() {
                let ph = std::f32::consts::TAU * order as f32 * k as f32 / bins as f32;
                re += (h - mean) * ph.cos();
                im += (h - mean) * ph.sin();
            }
            let amp = re.hypot(im) / (mean * bins as f32).max(1e-9);
            if amp > best {
                best = amp;
                sym = order;
            }
        }
        let chan = (0..channels)
            .map(|c| cells.iter().map(|x| m[c * nn + x.0]).sum::<f32>() / mass)
            .collect();
        out.push(Blob {
            mass,
            area: cells.len() as u32,
            gyr,
            cx: cx.rem_euclid(n as f32),
            cy: cy.rem_euclid(n as f32),
            sym,
            chan,
        });
    }
    out
}
