//! Headless rendering to RGBA: the food field as chunky pixels, each cell as
//! a filled membrane polygon (its inside) with an outline, interior particles
//! as dots, and active jets as a bright rim.

use crate::{GENES, HUE, World};

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

struct Canvas {
    w: usize,
    px: Vec<[f32; 3]>,
}

impl Canvas {
    fn blend(&mut self, x: i32, y: i32, c: [f32; 3], a: f32) {
        let w = self.w as i32;
        let (x, y) = (x.rem_euclid(w), y.rem_euclid(w));
        let p = &mut self.px[(y * w + x) as usize];
        for k in 0..3 {
            p[k] = p[k] * (1.0 - a) + c[k] * a;
        }
    }

    /// Filled triangle (pixel centres inside), wrapping on the torus.
    fn tri(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], col: [f32; 3], alpha: f32) {
        let minx = a[0].min(b[0]).min(c[0]).floor() as i32;
        let maxx = a[0].max(b[0]).max(c[0]).ceil() as i32;
        let miny = a[1].min(b[1]).min(c[1]).floor() as i32;
        let maxy = a[1].max(b[1]).max(c[1]).ceil() as i32;
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            return;
        }
        for y in miny..=maxy {
            for x in minx..=maxx {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let w0 = (b[0] - p[0]) * (c[1] - p[1]) - (b[1] - p[1]) * (c[0] - p[0]);
                let w1 = (c[0] - p[0]) * (a[1] - p[1]) - (c[1] - p[1]) * (a[0] - p[0]);
                let w2 = (a[0] - p[0]) * (b[1] - p[1]) - (a[1] - p[1]) * (b[0] - p[0]);
                if (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0) || (w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0) {
                    self.blend(x, y, col, alpha);
                }
            }
        }
    }

    fn line(&mut self, a: [f32; 2], b: [f32; 2], col: [f32; 3], alpha: f32) {
        let d = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().max(1.0) as i32;
        for s in 0..=d {
            let t = s as f32 / d as f32;
            let x = a[0] + (b[0] - a[0]) * t;
            let y = a[1] + (b[1] - a[1]) * t;
            self.blend(x as i32, y as i32, col, alpha);
        }
    }

    fn dot(&mut self, p: [f32; 2], r: f32, col: [f32; 3]) {
        let ri = r.ceil() as i32;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                if ((dx * dx + dy * dy) as f32) <= r * r {
                    self.blend(p[0] as i32 + dx, p[1] as i32 + dy, col, 0.9);
                }
            }
        }
    }
}

/// How to colour a world. Only `Classic` reads the field linearly; the others
/// use a log scale so depleted ground still shows its structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Lineage hue, linear field.
    Classic,
    /// Lineage hue, log field.
    LogField,
    /// Position on the population's two main genome axes, as Oklab chroma.
    /// Scaled in absolute gene units, so a uniform population stays one colour.
    Genome,
    /// Function: red for bite, green for uptake, blue for jets.
    Role,
}

/// Oklab to display RGB.
fn oklab(l: f32, a: f32, b: f32) -> [f32; 3] {
    let (lm, mm, sm) = (
        l + 0.396_337_8 * a + 0.215_803_76 * b,
        l - 0.105_561_346 * a - 0.063_854_17 * b,
        l - 0.089_484_18 * a - 1.291_485_5 * b,
    );
    let (lc, mc, sc) = (lm.powi(3), mm.powi(3), sm.powi(3));
    let lin = [
        4.076_741_7 * lc - 3.307_711_6 * mc + 0.230_969_94 * sc,
        -1.268_438 * lc + 2.609_757_4 * mc - 0.341_319_38 * sc,
        -0.004_196_086_3 * lc - 0.703_418_6 * mc + 1.707_614_7 * sc,
    ];
    lin.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// Each cell's coordinates on the two main axes of genome variation (hue
/// excluded), by power iteration on the covariance, in gene units.
fn genome_axes(w: &World) -> Vec<[f32; 2]> {
    let dims: Vec<usize> = (0..GENES).filter(|&i| i != HUE).collect();
    let n = w.cells.len().max(1) as f32;
    let x: Vec<Vec<f32>> = w
        .cells
        .iter()
        .map(|c| {
            dims.iter()
                .map(|&i| c.genome.g.get(i).copied().unwrap_or(0.0))
                .collect()
        })
        .collect();
    let d = dims.len();
    let mut mean = vec![0f32; d];
    for row in &x {
        for k in 0..d {
            mean[k] += row[k] / n;
        }
    }
    let project =
        |row: &[f32], v: &[f32]| -> f32 { (0..d).map(|k| (row[k] - mean[k]) * v[k]).sum() };
    let mut axes: Vec<Vec<f32>> = Vec::new();
    for a in 0..2 {
        let mut v: Vec<f32> = (0..d).map(|k| ((k + a + 1) as f32).sin()).collect();
        for _ in 0..30 {
            let mut next = vec![0f32; d];
            for row in &x {
                let t = project(row, &v);
                for k in 0..d {
                    next[k] += t * (row[k] - mean[k]);
                }
            }
            for u in &axes {
                let dot: f32 = next.iter().zip(u).map(|(p, q)| p * q).sum();
                for k in 0..d {
                    next[k] -= dot * u[k];
                }
            }
            let len = next.iter().map(|q| q * q).sum::<f32>().sqrt().max(1e-9);
            v = next.iter().map(|q| q / len).collect();
        }
        axes.push(v);
    }
    x.iter()
        .map(|row| [project(row, &axes[0]), project(row, &axes[1])])
        .collect()
}

/// Renders `w` at `side` x `side` pixels in the classic style.
pub fn render(w: &World, side: usize) -> Vec<u8> {
    render_styled(w, side, Style::Classic)
}

pub fn render_styled(w: &World, side: usize, style: Style) -> Vec<u8> {
    let s = side as f32 / w.phys.size;
    let g = w.phys.grid;
    let mut cv = Canvas {
        w: side,
        px: vec![[0.0; 3]; side * side],
    };
    // Field: dark teal ground, food as green-gold, in chunky field cells.
    let maxcap = w.cap.iter().cloned().fold(1e-6, f32::max);
    for y in 0..side {
        for x in 0..side {
            let fx = x * g / side;
            let fy = y * g / side;
            let f = (w.food[fy * g + fx] / maxcap).clamp(0.0, 1.0);
            cv.px[y * side + x] = if style == Style::Classic {
                [0.04 + 0.22 * f, 0.07 + 0.30 * f, 0.08 + 0.06 * f]
            } else {
                // Log scale over three decades of the local maximum.
                let t = ((f * 1000.0 + 1.0).ln() / 1001f32.ln()).clamp(0.0, 1.0);
                oklab(0.14 + 0.42 * t, -0.03 + 0.02 * t, -0.03 + 0.11 * t)
            };
        }
    }
    let size = w.phys.size;
    let wrapd = |d: f32| d - size * (d / size).round();
    let axes = if style == Style::Genome {
        genome_axes(w)
    } else {
        vec![]
    };
    for (ci, c) in w.cells.iter().enumerate() {
        let m = c.genome.n_mem();
        let base = c.pos[0];
        // Unwrap around particle 0 so cells on the seam draw whole.
        let pts: Vec<[f32; 2]> = c
            .pos
            .iter()
            .map(|q| {
                [
                    (base[0] + wrapd(q[0] - base[0])) * s,
                    (base[1] + wrapd(q[1] - base[1])) * s,
                ]
            })
            .collect();
        let cen = {
            let (mut x, mut y) = (0.0, 0.0);
            for q in &pts[..m] {
                x += q[0];
                y += q[1];
            }
            [x / m as f32, y / m as f32]
        };
        let hue = c.genome.get(14);
        // Fullness of the store relative to the division threshold.
        let cost = c.pos.len() as f64 * w.phys.body_cost as f64;
        let full = (c.energy / (c.genome.get(12) as f64 * cost)).clamp(0.0, 1.0) as f32;
        let (inside, rim) = match style {
            Style::Classic | Style::LogField => {
                (hsv(hue, 0.55, 0.35 + 0.45 * full), hsv(hue, 0.35, 0.95))
            }
            Style::Genome => {
                // A spread of 0.25 in gene units reaches full chroma.
                let (a, b) = (axes[ci][0] * 0.6, axes[ci][1] * 0.6);
                let (a, b) = (a.clamp(-0.15, 0.15), b.clamp(-0.15, 0.15));
                (oklab(0.45 + 0.3 * full, a, b), oklab(0.88, a, b))
            }
            Style::Role => {
                let (bite, uptake) = (c.genome.get(13) / 2.0, c.genome.get(11) / 3.0);
                let jet = ((c.genome.get(5) + c.genome.get(15)) / 8.0).clamp(0.0, 1.0);
                let v = 0.45 + 0.55 * full;
                let col = [v * bite, v * uptake, v * jet];
                (col, col.map(|q| 0.5 + 0.5 * q))
            }
        };
        for i in 0..m {
            cv.tri(cen, pts[i], pts[(i + 1) % m], inside, 0.85);
        }
        let jets = w.jet_forces(c);
        for i in 0..m {
            // Rim colour fades to orange as the jet there pushes harder.
            let t = (jets[i] / 1.5).clamp(0.0, 1.0);
            let col = [
                rim[0] + (1.0 - rim[0]) * t,
                rim[1] + (0.6 - rim[1]) * t,
                rim[2] + (0.15 - rim[2]) * t,
            ];
            cv.line(pts[i], pts[(i + 1) % m], col, 0.95);
        }
        let bite = c.genome.get(13);
        for q in &pts[m..] {
            let col = if bite > 1.0 {
                [0.95, 0.3, 0.3]
            } else {
                hsv(hue + 0.5, 0.4, 1.0)
            };
            cv.dot(*q, (0.6 * s).max(1.0), col);
        }
    }
    cv.px
        .iter()
        .flat_map(|p| {
            [
                (p[0] * 255.0) as u8,
                (p[1] * 255.0) as u8,
                (p[2] * 255.0) as u8,
                255,
            ]
        })
        .collect()
}
