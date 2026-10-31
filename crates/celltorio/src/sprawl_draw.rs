//! Draws a `Sprawl`. Reads it and never writes to it.

use crate::Status;
use crate::render::{Canvas, hue, item_colour, mix, noise};
use crate::sprawl::{CELL, KINDS, Org, Sprawl, Stage};

type C3 = [f32; 3];

pub struct Backdrop {
    px: Vec<C3>,
    w: usize,
}

impl Backdrop {
    /// The ground never changes, so it's only worked out once.
    pub fn new(c: &Canvas) -> Self {
        let s = c.scale();
        let mut px = vec![[0.0; 3]; c.w * c.h];
        for y in 0..c.h {
            for x in 0..c.w {
                let (wx, wy) = (x as f32 / s, y as f32 / s);
                let n = 0.55 * noise(wx * 0.09, wy * 0.09)
                    + 0.3 * noise(wx * 0.27, wy * 0.27)
                    + 0.15 * noise(wx * 1.1, wy * 1.1);
                px[y * c.w + x] = hue(0.16 + 0.1 * n, 0.028, 165.0 + 55.0 * n);
            }
        }
        Self { px, w: c.w }
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn patches(c: &mut Canvas, s: &Sprawl) {
    let sc = c.scale();
    for p in &s.patches {
        let colour = item_colour(p.item);
        let left = p.amount as f32 / p.start.max(1) as f32;
        let x0 = ((p.pos[0] - p.radius * 1.3) * sc).max(0.0) as usize;
        let y0 = ((p.pos[1] - p.radius * 1.3) * sc).max(0.0) as usize;
        let x1 = (((p.pos[0] + p.radius * 1.3) * sc) as usize).min(c.w);
        let y1 = (((p.pos[1] + p.radius * 1.3) * sc) as usize).min(c.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let (wx, wy) = (x as f32 / sc, y as f32 / sc);
                let d = (wx - p.pos[0]).hypot(wy - p.pos[1]) / p.radius;
                let edge = 1.0 - d + 0.45 * (noise(wx * 0.4 + 40.0, wy * 0.4) - 0.5);
                if edge <= 0.0 {
                    continue;
                }
                let grain = 0.6 * noise(wx * 0.9, wy * 0.9) + 0.4 * noise(wx * 2.1 + 9.0, wy * 2.1);
                let a = (edge * 3.0).min(1.0) * smoothstep(0.3, 0.7, grain) * 0.7;
                c.blend(x, y, colour, a * (0.12 + 0.88 * left));
            }
        }
    }
}

/// Veins are the tube field's contours, lit as if wet so they read as raised tissue.
fn veins(c: &mut Canvas, s: &Sprawl) {
    let sc = c.scale();
    let tissue = hue(0.34, 0.035, 150.0);
    let sample = |wx: f32, wy: f32| -> (f32, [f32; 2]) {
        let x = (wx / CELL).clamp(1.0, s.w as f32 - 2.001);
        let y = (wy / CELL).clamp(1.0, s.h as f32 - 2.001);
        let (ix, iy) = ((x - 0.5).round() as usize, (y - 0.5).round() as usize);
        let (fx, fy) = (x - ix as f32 - 0.5, y - iy as f32 - 0.5);
        let bx = [
            0.5 * (0.5 - fx) * (0.5 - fx),
            0.75 - fx * fx,
            0.5 * (0.5 + fx) * (0.5 + fx),
        ];
        let by = [
            0.5 * (0.5 - fy) * (0.5 - fy),
            0.75 - fy * fy,
            0.5 * (0.5 + fy) * (0.5 + fy),
        ];
        let dx = [fx - 0.5, -2.0 * fx, fx + 0.5];
        let dy = [fy - 0.5, -2.0 * fy, fy + 0.5];
        let (mut v, mut gx, mut gy) = (0.0, 0.0, 0.0);
        for j in 0..3 {
            for i in 0..3 {
                let t = s.tube[(iy + j - 1) * s.w + ix + i - 1];
                v += t * bx[i] * by[j];
                gx += t * dx[i] * by[j];
                gy += t * bx[i] * dy[j];
            }
        }
        (v, [gx, gy])
    };
    let tint_at = |wx: f32, wy: f32| -> C3 {
        let x = (wx / CELL - 0.5).clamp(0.0, s.w as f32 - 1.001);
        let y = (wy / CELL - 0.5).clamp(0.0, s.h as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let g = |a: usize, b: usize| s.tint[b * s.w + a];
        let (a, b, d, e) = (g(ix, iy), g(ix + 1, iy), g(ix, iy + 1), g(ix + 1, iy + 1));
        let mut o = [0.0; 3];
        for k in 0..3 {
            o[k] =
                (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (d[k] * (1.0 - fx) + e[k] * fx) * fy;
        }
        o
    };
    for y in 0..c.h {
        for x in 0..c.w {
            let (wx, wy) = (x as f32 / sc, y as f32 / sc);
            let (t, g) = sample(wx, wy);
            if t < 0.015 {
                continue;
            }
            // A little irregular at the edges, so a contour never looks ruled.
            let wob = 0.02 * (noise(wx * 1.7, wy * 1.7) - 0.5);
            let a = smoothstep(0.03, 0.085, t + wob);
            if a <= 0.0 {
                continue;
            }
            let tint = tint_at(wx, wy);
            let sum = (tint[0] + tint[1] + tint[2]).max(1e-5);
            let hue_of = [
                tint[0] / sum * 2.2,
                tint[1] / sum * 2.2,
                tint[2] / sum * 2.2,
            ];
            let known = smoothstep(0.0, 0.004, sum);
            let body = mix(tissue, hue_of, (0.25 + 0.3 * (t * 2.0).min(1.0)) * known);
            let light = ((-g[0] - g[1]) * 1.6).clamp(-0.35, 0.5);
            let core = smoothstep(0.1, 0.7, t);
            let col = mix(body, [0.05, 0.06, 0.06], 0.35 * core);
            let col = mix(col, [1.0, 0.98, 0.9], light.max(0.0));
            let col = mix(col, [0.0; 3], (-light).max(0.0));
            c.blend(x, y, col, a * (0.65 + 0.3 * core));
        }
    }
}

fn haze(c: &mut Canvas, s: &Sprawl) {
    let sc = c.scale();
    let tint = hue(0.55, 0.12, 75.0);
    for y in (0..c.h).step_by(3) {
        for x in (0..c.w).step_by(3) {
            let v = s.pollution.sample([x as f32 / sc, y as f32 / sc]);
            let a = (0.035 * (1.0 + v * 8.0).ln() as f32).min(0.3);
            for dy in 0..3 {
                for dx in 0..3 {
                    if x + dx < c.w && y + dy < c.h {
                        c.blend(x + dx, y + dy, tint, a);
                    }
                }
            }
        }
    }
}

fn blob(pos: [f32; 2], radius: f32, phase: f32, t: f32, kick: f32, lobes: f32) -> Vec<[f32; 2]> {
    (0..28)
        .map(|i| {
            let a = i as f32 / 28.0 * std::f32::consts::TAU;
            let r = radius
                * (1.0
                    + 0.09 * (a * lobes + phase).sin()
                    + 0.05 * (a * 5.0 - phase * 2.0 + t * 0.7).sin()
                    + 0.03 * (t * 1.3 + phase).sin()
                    + kick * (a * 2.0 + phase).cos().abs());
            [pos[0] + r * a.cos(), pos[1] + r * a.sin()]
        })
        .collect()
}

fn draw_org(c: &mut Canvas, s: &Sprawl, o: &Org, t: f32) {
    let k = o.k();
    let base = item_colour(k.recipe.output.0);
    let dim = match o.status {
        Status::Working => 0.0,
        Status::OutputFull => 0.3,
        Status::NoInput => 0.55,
        _ => 0.8,
    };
    // Roots reach out over the first minute, and pull in when things go badly.
    let grown = (o.age as f32 / 3600.0).min(1.0) * (1.0 - o.starve as f32 / 9000.0).max(0.25);
    let root_col = mix(mix(base, hue(0.34, 0.03, 120.0), 0.6), [0.1; 3], dim * 0.6);
    for r in &o.roots {
        let n = ((r.path.len() - 1) as f32 * grown) as usize;
        for (j, seg) in r.path.windows(2).take(n).enumerate() {
            let w = r.width * (1.0 - j as f32 / r.path.len() as f32) + 0.02;
            let sway = 0.03 * (t * 0.9 + o.phase + j as f32 * 0.4).sin() * j as f32 * 0.2;
            let a = [seg[0][0] + sway, seg[0][1] - sway];
            let b = [seg[1][0] + sway, seg[1][1] - sway];
            c.capsule(a, b, w, root_col, 0.8);
        }
    }
    let flash = if o.fired > 0 {
        1.0 - ((s.tick - o.last_fired.min(s.tick)) as f32 / 18.0).min(1.0)
    } else {
        0.0
    };
    let shell = mix(
        mix(base, hue(0.36, 0.03, 200.0), 0.5),
        [0.1, 0.11, 0.13],
        dim,
    );
    let shell = mix(shell, [1.0, 0.97, 0.88], flash * 0.75);
    let r = k.size / 2.0 + 0.05 * o.larder.iter().sum::<u32>() as f32;
    let young = (o.age as f32 / 300.0).min(1.0);
    let lobes = 2.0 + (o.kind % 3) as f32;
    let poly = blob(
        o.pos,
        r * (0.6 + 0.4 * young),
        o.phase,
        t,
        flash * 0.05,
        lobes,
    );
    c.polygon(&poly, [0.04, 0.05, 0.06], 0.45);
    let inner: Vec<[f32; 2]> = poly
        .iter()
        .map(|q| {
            [
                o.pos[0] + (q[0] - o.pos[0]) * 0.88,
                o.pos[1] + (q[1] - o.pos[1]) * 0.88,
            ]
        })
        .collect();
    c.polygon(&inner, shell, 1.0);
    c.disc(
        o.pos,
        k.size * (0.1 + 0.15 * o.fraction().min(1.0)),
        mix(base, [0.1; 3], dim * 0.8),
        1.0,
    );
    let mut held = vec![];
    for it in crate::ITEMS {
        for _ in 0..(o.input[it as usize] + o.larder[it as usize]) {
            held.push(it);
        }
    }
    for _ in 0..o.fuel {
        held.push(crate::Item::Coal);
    }
    for _ in 0..o.output {
        held.push(k.recipe.output.0);
    }
    let orbit = k.size * 0.3;
    for (n, it) in held.iter().enumerate() {
        let a = n as f32 / held.len() as f32 * std::f32::consts::TAU + t * 0.5 + o.phase;
        c.disc(
            [o.pos[0] + a.cos() * orbit, o.pos[1] + a.sin() * orbit],
            0.08,
            item_colour(*it),
            1.0,
        );
    }
}

pub fn draw(c: &mut Canvas, bg: &Backdrop, s: &Sprawl) {
    debug_assert_eq!(bg.w, c.w);
    c.px.copy_from_slice(&bg.px);
    patches(c, s);
    haze(c, s);
    veins(c, s);
    let t = s.tick as f32 / 60.0;
    for m in &s.motes {
        c.disc(m.p, 0.18, [0.03, 0.03, 0.04], 0.75);
        c.disc(m.p, 0.13, item_colour(m.item), 1.0);
    }
    for tip in &s.tips {
        c.disc(tip.p, 0.1, mix(item_colour(tip.item), [1.0; 3], 0.5), 0.9);
    }
    for o in &s.orgs {
        draw_org(c, s, o, t);
    }
    for l in &s.labs {
        let flash = 1.0 - ((s.tick - l.last_taken.min(s.tick)) as f32 / 15.0).min(1.0);
        let base = if l.open {
            hue(0.42, 0.09, 310.0)
        } else {
            hue(0.25, 0.02, 310.0)
        };
        let col = mix(
            base,
            item_colour(crate::Item::Red),
            if l.taken > 0 { flash * 0.8 } else { 0.0 },
        );
        c.polygon(
            &blob(l.pos, l.size / 2.0, 1.0, t, flash * 0.04, 4.0),
            col,
            1.0,
        );
        c.disc(l.pos, 0.6, hue(0.72, 0.1, 320.0), 0.9);
    }
    for k in &s.seeds {
        let kind = &KINDS[k.kind];
        let col = mix(item_colour(kind.recipe.output.0), [0.95; 3], 0.25);
        let (r, wig) = match k.stage {
            Stage::Crawl => (0.4, 1.0),
            Stage::Cure(_) => (kind.size * 0.3, 0.2),
        };
        // A little crawler, drawn out along its heading, with its cargo visible.
        let tail = [k.p[0] - k.v[0] * 0.6, k.p[1] - k.v[1] * 0.6];
        c.capsule(tail, k.p, r * 0.5, mix(col, [0.1; 3], 0.3), 1.0);
        c.polygon(&blob(k.p, r, k.phase, t * 3.0 * wig, 0.0, 3.0), col, 1.0);
    }
}
