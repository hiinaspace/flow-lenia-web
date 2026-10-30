//! Headless rendering to RGBA: the food field as chunky pixels, each cell as
//! a filled membrane polygon (its inside) with an outline, interior particles
//! as dots, and active jets as a bright rim.

use crate::World;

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

/// Renders `w` at `side` x `side` pixels.
pub fn render(w: &World, side: usize) -> Vec<u8> {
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
            cv.px[y * side + x] = [0.04 + 0.22 * f, 0.07 + 0.30 * f, 0.08 + 0.06 * f];
        }
    }
    let size = w.phys.size;
    let wrapd = |d: f32| d - size * (d / size).round();
    for c in &w.cells {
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
        let inside = hsv(hue, 0.55, 0.35 + 0.45 * full);
        let rim = hsv(hue, 0.35, 0.95);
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
