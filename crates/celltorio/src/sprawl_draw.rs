//! Draws a `Sprawl`. Reads it and never writes to it.

use crate::render::{Canvas, hue, item_colour, mix, noise};
use crate::sprawl::colony::MINING;
use crate::sprawl::labs::{Genes, LabMode};
use crate::sprawl::{CELL, KINDS, Org, Player, Sprawl, Stage};
use crate::{Item, Status};

/// Automation, spore casting, phagocytes, logistics, mining.
const TECH_COLOUR: [[f32; 3]; 5] = [
    [0.25, 0.9, 1.0],
    [0.4, 1.0, 0.35],
    [1.0, 0.55, 0.15],
    [0.55, 0.55, 1.0],
    [1.0, 0.85, 0.2],
];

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

/// Trails worn in the ground and the nests on them, under the veins.
fn biter_ground(c: &mut Canvas, s: &Sprawl) {
    let Some(b) = &s.biters else {
        return;
    };
    let sc = c.scale();
    let col = hue(0.33, 0.13, 15.0);
    for y in (0..c.h).step_by(3) {
        for x in (0..c.w).step_by(3) {
            let v = b.trail_at([x as f32 / sc, y as f32 / sc]);
            if v < 0.03 {
                continue;
            }
            let a = 0.85 * v / (v + 0.25);
            for dy in 0..3 {
                for dx in 0..3 {
                    if x + dx < c.w && y + dy < c.h {
                        c.blend(x + dx, y + dy, col, a);
                    }
                }
            }
        }
    }
    let t = s.tick as f32 / 60.0;
    for n in &b.nests {
        // Grows with what it has eaten, and throbs as it fills.
        let r = 2.2 + 0.09 * (n.fed as f32).sqrt().min(30.0);
        let full = (n.bank / crate::sprawl::biters::BANK) as f32;
        let beat = (t * (1.0 + 2.0 * full) + n.phase).sin();
        for k in 0..9 {
            let a = k as f32 / 9.0 * std::f32::consts::TAU + n.phase;
            let reach = r * (1.45 + 0.2 * (a * 3.0 + t * 0.4).sin());
            let tip = [n.pos[0] + a.cos() * reach, n.pos[1] + a.sin() * reach];
            c.capsule(n.pos, tip, 0.28, hue(0.24, 0.1, 340.0), 1.0);
        }
        c.polygon(
            &blob(n.pos, r, n.phase, t, 0.03 * beat, 3.0),
            hue(0.27, 0.13, 345.0),
            1.0,
        );
        c.disc(
            n.pos,
            r * 0.45,
            mix(hue(0.2, 0.08, 345.0), hue(0.68, 0.2, 40.0), full),
            1.0,
        );
    }
}

/// Biters, what they've hurt and where machines fell, over the machines.
fn biter_bodies(c: &mut Canvas, s: &Sprawl, t: f32) {
    let Some(b) = &s.biters else {
        return;
    };
    for o in &s.orgs {
        if let Some(d) = b.hurt.get(&o.id) {
            // Wounds show as a red rim eating round the machine.
            let share = d / crate::sprawl::biters::max_health(o.k().class);
            let r = o.k().size / 2.0 + 0.45;
            let steps = (share * 18.0).ceil() as usize;
            for k in 0..steps {
                let a0 = k as f32 / 18.0 * std::f32::consts::TAU;
                let a1 = (k + 1) as f32 / 18.0 * std::f32::consts::TAU;
                c.capsule(
                    [o.pos[0] + a0.cos() * r, o.pos[1] + a0.sin() * r],
                    [o.pos[0] + a1.cos() * r, o.pos[1] + a1.sin() * r],
                    0.16,
                    [0.95, 0.12, 0.08],
                    0.9,
                );
            }
        }
    }
    for (when, p) in &b.scars {
        let age = (s.tick - when) as f32 / (60.0 * 60.0);
        for k in 0..6 {
            let a = k as f32 * 1.047 + p[0];
            let r = 1.0 + 3.0 * age.sqrt();
            c.capsule(
                [p[0] + a.cos() * r * 0.5, p[1] + a.sin() * r * 0.5],
                [p[0] + a.cos() * r, p[1] + a.sin() * r],
                0.14,
                [0.8, 0.1, 0.06],
                0.8 * (1.0 - age),
            );
        }
    }
    for u in &b.units {
        let waiting = u.doing == crate::sprawl::biters::Doing::Wait;
        let len = if waiting { 0.25 } else { 0.8 };
        let wig = (t * 14.0 + u.phase).sin() * 0.08;
        let tail = [
            u.p[0] - u.h[0] * len - u.h[1] * wig,
            u.p[1] - u.h[1] * len + u.h[0] * wig,
        ];
        c.capsule(tail, u.p, 0.3, [0.1, 0.02, 0.02], 1.0);
        c.capsule(tail, u.p, 0.2, [0.98, 0.38, 0.08], 1.0);
    }
    for g in &b.guards {
        let spin = t * 6.0 + g.phase;
        for n in 0..6 {
            let a = n as f32 / 6.0 * std::f32::consts::TAU + spin;
            c.capsule(
                g.p,
                [g.p[0] + a.cos() * 1.1, g.p[1] + a.sin() * 1.1],
                0.07,
                [0.95, 0.9, 0.75],
                0.9,
            );
        }
        c.disc(g.p, 0.42, [0.12, 0.03, 0.05], 1.0);
        c.disc(g.p, 0.26, [0.95, 0.25, 0.3], 1.0);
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

/// What an item looks like: ore is a lump, a plate a dimpled cell, a gear a toothed
/// ring, a pack a capsule with a bright core. Machines wear their product's glyph.
fn glyph(c: &mut Canvas, p: [f32; 2], d: [f32; 2], item: Item, r: f32, seed: f32) {
    let col = item_colour(item);
    let dark = mix(col, [0.02, 0.02, 0.03], 0.65);
    match item {
        Item::IronOre | Item::CopperOre | Item::Coal | Item::Slag => {
            let (s, co) = seed.sin_cos();
            let (a, b) = ([co, s], [-s, co]);
            c.disc(p, r * 1.15, [0.03, 0.03, 0.04], 0.7);
            c.disc(
                [p[0] + a[0] * r * 0.35, p[1] + a[1] * r * 0.35],
                r * 0.72,
                col,
                1.0,
            );
            c.disc(
                [p[0] - a[0] * r * 0.35, p[1] - a[1] * r * 0.35],
                r * 0.62,
                col,
                1.0,
            );
            c.disc(
                [p[0] + b[0] * r * 0.35, p[1] + b[1] * r * 0.35],
                r * 0.5,
                col,
                1.0,
            );
            c.disc(
                [p[0] + b[0] * r * 0.2, p[1] + b[1] * r * 0.2],
                r * 0.22,
                dark,
                0.8,
            );
        }
        Item::IronPlate | Item::CopperPlate => {
            c.disc(p, r * 1.15, [0.03, 0.03, 0.04], 0.7);
            c.disc(p, r, col, 1.0);
            c.disc(p, r * 0.42, dark, 0.75);
        }
        Item::Gear => {
            c.disc(p, r * 1.2, [0.03, 0.03, 0.04], 0.7);
            for n in 0..5 {
                let a = seed + n as f32 / 5.0 * std::f32::consts::TAU;
                c.disc(
                    [p[0] + a.cos() * r * 0.85, p[1] + a.sin() * r * 0.85],
                    r * 0.28,
                    col,
                    1.0,
                );
            }
            c.disc(p, r * 0.72, col, 1.0);
            c.disc(p, r * 0.3, dark, 1.0);
        }
        Item::Red => {
            let tail = [p[0] - d[0] * r * 0.8, p[1] - d[1] * r * 0.8];
            let nose = [p[0] + d[0] * r * 0.8, p[1] + d[1] * r * 0.8];
            c.capsule(tail, nose, r * 0.95, [0.03, 0.03, 0.04], 0.7);
            c.capsule(tail, nose, r * 0.75, col, 1.0);
            c.disc(p, r * 0.36, [1.0, 0.85, 0.75], 1.0);
        }
    }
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
        mix(base, hue(0.36, 0.03, 200.0), 0.3),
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
        k.size * 0.3,
        mix(shell, [0.03, 0.03, 0.05], 0.7),
        0.9,
    );
    glyph(
        c,
        o.pos,
        [o.phase.cos(), o.phase.sin()],
        k.recipe.output.0,
        k.size * (0.14 + 0.08 * o.fraction().min(1.0)),
        o.phase,
    );
    if s.lab_mode.is_some() {
        genes_on(c, o.pos, k.size / 2.0, o.genes, o.phase, t);
    }
    let mut held = vec![];
    for it in crate::ITEMS {
        for _ in 0..(o.input[it as usize] + o.larder[it as usize]) {
            held.push(it);
        }
    }
    for _ in 0..o.fuel {
        held.push(Item::Coal);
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

fn draw_player(c: &mut Canvas, p: &Player, t: f32) {
    // A big amoeba, stretched along its travel, with its inventory visible inside.
    let speed = p.v[0].hypot(p.v[1]);
    let stretch = [p.p[0] - p.v[0] * 0.25, p.p[1] - p.v[1] * 0.25];
    let body = hue(0.84, 0.09, 200.0);
    c.capsule(stretch, p.p, 1.1, [0.02, 0.04, 0.05], 0.5);
    c.polygon(
        &blob(p.p, 1.6 + 0.04 * speed, p.phase, t * 2.0, 0.0, 3.0),
        [0.03, 0.05, 0.06],
        0.8,
    );
    c.polygon(
        &blob(p.p, 1.4 + 0.04 * speed, p.phase, t * 2.0, 0.0, 3.0),
        body,
        0.92,
    );
    c.disc(p.p, 0.5, hue(0.35, 0.09, 230.0), 1.0);
    let mut held = vec![];
    for it in crate::ITEMS {
        for _ in 0..p.inv[it as usize].min(12) {
            held.push(it);
        }
    }
    for (n, it) in held.iter().enumerate() {
        let a = n as f32 * 2.399 + t * 0.7 + p.phase;
        let r = 0.55 + 0.55 * (n as f32 / held.len().max(1) as f32).sqrt();
        c.disc(
            [p.p[0] + a.cos() * r, p.p[1] + a.sin() * r],
            0.11,
            item_colour(*it),
            1.0,
        );
    }
    if p.mining {
        let a = t * 9.0;
        c.capsule(
            p.p,
            [p.p[0] + a.cos() * 2.0, p.p[1] + a.sin() * 2.0],
            0.07,
            [1.0, 0.95, 0.8],
            0.8,
        );
    }
}

/// Laid trunks read as ribbons in their item's colour, a little unruly so they still
/// look grown. Tunnel mouths are dark pits with a coloured lip, and there is nothing
/// to see between a pair.
fn belts(c: &mut Canvas, s: &Sprawl) {
    if !s.belts.on {
        return;
    }
    let (tw, th) = (s.w / 2, s.h / 2);
    let at = |x: usize, y: usize| 2 * y * s.w + 2 * x;
    let wob = |x: f32, y: f32| {
        [
            x + 0.5 + 0.22 * (noise(x * 0.31, y * 0.31) - 0.5),
            y + 0.5 + 0.22 * (noise(x * 0.31 + 50.0, y * 0.31) - 0.5),
        ]
    };
    for y in 0..th {
        for x in 0..tw {
            let i = at(x, y);
            let mask = s.belts.mask[i];
            if mask == 0 {
                continue;
            }
            let level = s.belts.trunk[i].min(1.0);
            let a = wob(x as f32, y as f32);
            for it in crate::ITEMS {
                let b = 1u8 << it as usize;
                if mask & b == 0 {
                    continue;
                }
                let col = item_colour(it);
                let mut ends = 0;
                for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                    if x + dx < tw && y + dy < th && s.belts.mask[at(x + dx, y + dy)] & b != 0 {
                        let q = wob((x + dx) as f32, (y + dy) as f32);
                        c.capsule(a, q, 0.3, mix(col, [0.02; 3], 0.6), 0.75 * level);
                        c.capsule(a, q, 0.11, col, 0.95 * level);
                        ends += 1;
                    }
                }
                if ends == 0 {
                    c.disc(a, 0.2, col, 0.8 * level);
                }
            }
        }
    }
    for (a, b, it) in &s.belts.pairs {
        for p in [a, b] {
            c.disc(*p, 0.62, item_colour(*it), 1.0);
            c.disc(*p, 0.42, [0.015, 0.015, 0.02], 1.0);
        }
    }
    for sp in &s.belts.spores {
        let streak = [sp.p[0] - sp.v[0] * 1.5, sp.p[1] - sp.v[1] * 1.5];
        c.capsule(streak, sp.p, 0.12, [1.0, 0.98, 0.8], 0.7);
        c.disc(sp.p, 0.38, [1.0, 0.96, 0.75], 1.0);
    }
}

/// Which techs a body carries, as beads on its rim, a gold ring for mining, and
/// for a rogue a dark thorned crown.
fn genes_on(c: &mut Canvas, p: [f32; 2], r: f32, g: Genes, phase: f32, t: f32) {
    if g.rogue > 0 {
        let pulse = 0.6 + 0.4 * (t * 3.0 + phase).sin();
        // Black and white, because science cells are already crimson.
        c.disc(p, r * 1.1, [0.01, 0.0, 0.02], 1.0);
        for n in 0..9 {
            let a = n as f32 / 9.0 * std::f32::consts::TAU + phase + t * 0.4;
            let tip = r + 0.9 + 0.3 * pulse;
            c.capsule(
                p,
                [p[0] + a.cos() * tip, p[1] + a.sin() * tip],
                0.13,
                [0.95, 0.9, 1.0],
                1.0,
            );
        }
        c.disc(p, r * 0.5, [1.0, 0.1, 0.5], pulse);
        return;
    }
    if g.mining > 0 {
        for n in 0..32 {
            let a = n as f32 / 32.0 * std::f32::consts::TAU;
            let q = [p[0] + a.cos() * (r + 0.28), p[1] + a.sin() * (r + 0.28)];
            c.disc(q, 0.05 + 0.03 * g.mining as f32, TECH_COLOUR[MINING], 1.0);
        }
    }
    for (tech, col) in TECH_COLOUR.iter().enumerate().take(MINING) {
        if g.has(tech) {
            let a = tech as f32 / 4.0 * std::f32::consts::TAU + std::f32::consts::FRAC_PI_4;
            let q = [p[0] + a.cos() * r * 0.72, p[1] + a.sin() * r * 0.72];
            c.disc(q, 0.24, [0.02, 0.02, 0.03], 1.0);
            c.disc(q, 0.17, *col, 1.0);
        }
    }
}

fn lab_bodies(c: &mut Canvas, m: &LabMode, t: f32) {
    for k in &m.cofactors {
        // A short twisted rod in its tech's colour.
        let a = k.phase + t * 2.5;
        let d = [a.cos() * 0.38, a.sin() * 0.38];
        let (from, to) = (
            [k.p[0] - d[0], k.p[1] - d[1]],
            [k.p[0] + d[0], k.p[1] + d[1]],
        );
        let col = TECH_COLOUR[k.tech];
        c.disc(k.p, 0.42, col, 0.22);
        c.capsule(from, to, 0.19, [0.02, 0.02, 0.03], 1.0);
        c.capsule(from, to, 0.12, col, 1.0);
    }
    for h in &m.hunters {
        let spin = t * 6.0 + h.phase;
        for n in 0..6 {
            let a = n as f32 / 6.0 * std::f32::consts::TAU + spin;
            let q = [h.p[0] + a.cos() * 1.1, h.p[1] + a.sin() * 1.1];
            c.capsule(h.p, q, 0.07, [0.95, 0.9, 0.75], 0.9);
        }
        c.disc(h.p, 0.42, [0.05, 0.03, 0.12], 1.0);
        c.disc(h.p, 0.26, [0.75, 0.85, 1.0], 1.0);
    }
}

pub fn draw(c: &mut Canvas, bg: &Backdrop, s: &Sprawl) {
    debug_assert_eq!(bg.w, c.w);
    c.px.copy_from_slice(&bg.px);
    patches(c, s);
    haze(c, s);
    biter_ground(c, s);
    veins(c, s);
    belts(c, s);
    let t = s.tick as f32 / 60.0;
    for m in &s.motes {
        if s.belts.beneath(s.cell_of(m.p), m.item as usize) {
            continue;
        }
        let d = s.scent_of_need(m.item, m.p).unwrap_or([1.0, 0.0]);
        glyph(
            c,
            m.p,
            d,
            m.item,
            0.15,
            (s.tick.saturating_sub(m.age as u64) % 64) as f32 * 1.7,
        );
    }
    for tip in &s.tips {
        c.disc(tip.p, 0.1, mix(item_colour(tip.item), [1.0; 3], 0.5), 0.9);
    }
    for o in &s.orgs {
        draw_org(c, s, o, t);
    }
    for p in &s.pits {
        let r = p.radius();
        c.polygon(
            &blob(p.pos, r, 1.0, 0.0, 0.03, 9.0),
            hue(0.62, 0.025, 80.0),
            1.0,
        );
        c.polygon(
            &blob(p.pos, r * 0.62, 0.8, 0.0, 0.05, 6.0),
            hue(0.2, 0.02, 60.0),
            1.0,
        );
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
            item_colour(Item::Red),
            if l.taken > 0 { flash * 0.8 } else { 0.0 },
        );
        c.polygon(
            &blob(l.pos, l.size / 2.0, 1.0, t, flash * 0.04, 4.0),
            col,
            1.0,
        );
        c.disc(l.pos, 0.6, hue(0.72, 0.1, 320.0), 0.9);
        if s.lab_mode.is_some() && l.open {
            genes_on(c, l.pos, l.size / 2.0, l.genes, 1.0, t);
        }
    }
    if let Some(m) = &s.lab_mode {
        lab_bodies(c, m, t);
    }
    biter_bodies(c, s, t);
    for k in &s.killers {
        // Spiked and pale, so it can't be mistaken for anything that builds.
        let spin = t * 6.0 + k.phase;
        for n in 0..6 {
            let a = n as f32 / 6.0 * std::f32::consts::TAU + spin;
            c.capsule(
                k.p,
                [k.p[0] + a.cos() * 1.1, k.p[1] + a.sin() * 1.1],
                0.07,
                [0.95, 0.9, 0.75],
                0.9,
            );
        }
        c.disc(k.p, 0.42, [0.12, 0.03, 0.05], 1.0);
        c.disc(k.p, 0.26, [0.95, 0.25, 0.3], 1.0);
    }
    for p in &s.players {
        draw_player(c, p, t);
    }
    for k in &s.seeds {
        let kind = &KINDS[k.kind];
        let col = mix(item_colour(kind.recipe.output.0), [0.95; 3], 0.25);
        let (r, wig) = match k.stage {
            Stage::Crawl => (0.4, 1.0),
            Stage::Cure(_) => (kind.size * 0.3, 0.2),
            Stage::Fly(_) => (0.3, 0.0),
        };
        // A little crawler, drawn out along its heading, with its cargo visible.
        let tail = [k.p[0] - k.v[0] * 0.6, k.p[1] - k.v[1] * 0.6];
        if matches!(k.stage, Stage::Fly(_)) {
            // A thrown spore leaves a streak behind it.
            let streak = [k.p[0] - k.v[0] * 3.0, k.p[1] - k.v[1] * 3.0];
            c.capsule(streak, k.p, 0.08, mix(col, [1.0; 3], 0.5), 0.5);
        }
        c.capsule(tail, k.p, r * 0.5, mix(col, [0.1; 3], 0.3), 1.0);
        c.polygon(&blob(k.p, r, k.phase, t * 3.0 * wig, 0.0, 3.0), col, 1.0);
    }
}
