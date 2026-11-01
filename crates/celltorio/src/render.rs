//! Two views of one trace. `Machine` is a plain greybox: squares, status colours.
//! `Organism` shows the same events as soft bodies that flash when reactions fire.

use crate::soft::Soft;
use crate::{Class, Item, Status, World};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Machine,
    Organism,
}

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
    scale: f32,
}

type C3 = [f32; 3];

/// Oklab to sRGB in 0..1, clipped.
pub fn oklab(l: f32, a: f32, b: f32) -> C3 {
    let (lm, mm, sm) = (
        l + 0.396_337_8 * a + 0.215_803_76 * b,
        l - 0.105_561_346 * a - 0.063_854_17 * b,
        l - 0.089_484_18 * a - 1.291_485_5 * b,
    );
    let (lc, mc, sc) = (lm * lm * lm, mm * mm * mm, sm * sm * sm);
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

pub fn hue(l: f32, chroma: f32, degrees: f32) -> C3 {
    let r = degrees.to_radians();
    oklab(l, chroma * r.cos(), chroma * r.sin())
}

pub fn item_colour(item: Item) -> C3 {
    match item {
        Item::IronOre => hue(0.6, 0.09, 250.0),
        Item::CopperOre => hue(0.64, 0.14, 55.0),
        Item::Coal => hue(0.66, 0.006, 280.0),
        Item::IronPlate => hue(0.92, 0.04, 220.0),
        Item::CopperPlate => hue(0.76, 0.16, 25.0),
        Item::Gear => hue(0.86, 0.17, 105.0),
        Item::Red => hue(0.58, 0.24, 15.0),
        Item::Slag => hue(0.46, 0.07, 70.0),
    }
}

pub fn mix(a: C3, b: C3, t: f32) -> C3 {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub fn noise(x: f32, y: f32) -> f32 {
    let f = |x: f32, y: f32| ((x * 127.1 + y * 311.7).sin() * 43_758.547).fract().abs();
    let (ix, iy) = (x.floor(), y.floor());
    let (u, v) = (x - ix, y - iy);
    let (u, v) = (u * u * (3.0 - 2.0 * u), v * v * (3.0 - 2.0 * v));
    let top = f(ix, iy) * (1.0 - u) + f(ix + 1.0, iy) * u;
    let bot = f(ix, iy + 1.0) * (1.0 - u) + f(ix + 1.0, iy + 1.0) * u;
    top * (1.0 - v) + bot * v
}

impl Canvas {
    pub fn new(world: [f32; 2], scale: f32) -> Self {
        let (w, h) = ((world[0] * scale) as usize, (world[1] * scale) as usize);
        Self {
            w,
            h,
            px: vec![[0.0; 3]; w * h],
            scale,
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn rgb8(&self) -> Vec<u8> {
        self.px
            .iter()
            .flat_map(|p| p.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
            .collect()
    }

    pub fn blend(&mut self, x: usize, y: usize, c: C3, a: f32) {
        if a > 0.0 {
            let p = &mut self.px[y * self.w + x];
            *p = mix(*p, c, a.min(1.0));
        }
    }

    /// A round-ended line in world units; a point when a == b.
    pub fn capsule(&mut self, a: [f32; 2], b: [f32; 2], radius: f32, c: C3, alpha: f32) {
        let s = self.scale;
        let (ax, ay, bx, by, r) = (a[0] * s, a[1] * s, b[0] * s, b[1] * s, radius * s);
        let x0 = (ax.min(bx) - r - 1.0).max(0.0) as usize;
        let y0 = (ay.min(by) - r - 1.0).max(0.0) as usize;
        let x1 = ((ax.max(bx) + r + 2.0).max(0.0) as usize).min(self.w);
        let y1 = ((ay.max(by) + r + 2.0).max(0.0) as usize).min(self.h);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5 - ax, y as f32 + 0.5 - ay);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                let d = (px - dx * t).hypot(py - dy * t);
                self.blend(x, y, c, (r - d + 0.5).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    pub fn disc(&mut self, p: [f32; 2], radius: f32, c: C3, alpha: f32) {
        self.capsule(p, p, radius, c, alpha);
    }

    fn rect(&mut self, centre: [f32; 2], half: [f32; 2], c: C3, alpha: f32) {
        let s = self.scale;
        let x0 = ((centre[0] - half[0]) * s).max(0.0) as usize;
        let y0 = ((centre[1] - half[1]) * s).max(0.0) as usize;
        let x1 = (((centre[0] + half[0]) * s) as usize).min(self.w);
        let y1 = (((centre[1] + half[1]) * s) as usize).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend(x, y, c, alpha);
            }
        }
    }

    /// Even-odd fill with three scan samples per row.
    pub fn polygon(&mut self, pts: &[[f32; 2]], c: C3, alpha: f32) {
        let s = self.scale;
        let ys = pts.iter().map(|p| p[1] * s);
        let y0 = ys.clone().fold(f32::MAX, f32::min).max(0.0) as usize;
        let y1 = ((ys.fold(f32::MIN, f32::max) + 1.0).max(0.0) as usize).min(self.h);
        let mut cover = vec![0.0f32; self.w];
        for y in y0..y1 {
            cover.iter_mut().for_each(|v| *v = 0.0);
            let (mut lo, mut hi) = (self.w, 0);
            for sub in 0..3 {
                let yy = y as f32 + (sub as f32 + 0.5) / 3.0;
                let mut xs = vec![];
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    let (ay, by) = (a[1] * s, b[1] * s);
                    if (ay <= yy) != (by <= yy) {
                        xs.push((a[0] + (yy - ay) / (by - ay) * (b[0] - a[0])) * s);
                    }
                }
                xs.sort_by(f32::total_cmp);
                for pair in xs.as_chunks::<2>().0 {
                    let a = pair[0].max(0.0);
                    let b = pair[1].min(self.w as f32);
                    if b <= a {
                        continue;
                    }
                    let (ia, ib) = (a as usize, (b as usize).min(self.w - 1));
                    lo = lo.min(ia);
                    hi = hi.max(ib + 1);
                    for (x, v) in cover.iter_mut().enumerate().take(ib + 1).skip(ia) {
                        let o = (b.min(x as f32 + 1.0) - a.max(x as f32)).clamp(0.0, 1.0);
                        *v += o / 3.0;
                    }
                }
            }
            for (x, &v) in cover.iter().enumerate().take(hi.min(self.w)).skip(lo) {
                self.blend(x, y, c, v * alpha);
            }
        }
    }

    /// Plain 3x5 pixel text at a pixel position, for labels.
    pub fn text(&mut self, x: usize, y: usize, zoom: usize, s: &str, c: C3) {
        for (k, ch) in s.chars().enumerate() {
            let g = glyph(ch);
            for row in 0..5 {
                for col in 0..3 {
                    if g & (1 << (14 - (row * 3 + col))) != 0 {
                        for yy in 0..zoom {
                            for xx in 0..zoom {
                                let (px, py) = (x + (k * 4 + col) * zoom + xx, y + row * zoom + yy);
                                if px < self.w && py < self.h {
                                    self.blend(px, py, c, 1.0);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn glyph(c: char) -> u16 {
    match c.to_ascii_uppercase() {
        '0' => 0o75557,
        '1' => 0o26227,
        '2' => 0o71747,
        '3' => 0o71717,
        '4' => 0o55711,
        '5' => 0o74717,
        '6' => 0o74757,
        '7' => 0o71111,
        '8' => 0o75757,
        '9' => 0o75717,
        'A' => 0o25755,
        'B' => 0o65656,
        'C' => 0o34443,
        'D' => 0o65556,
        'E' => 0o74647,
        'F' => 0o74644,
        'G' => 0o34553,
        'H' => 0o55755,
        'I' => 0o72227,
        'J' => 0o11152,
        'K' => 0o55655,
        'L' => 0o44447,
        'M' => 0o57755,
        'N' => 0o65555,
        'O' => 0o25552,
        'P' => 0o65644,
        'Q' => 0o25573,
        'R' => 0o65655,
        'S' => 0o34316,
        'T' => 0o72222,
        'U' => 0o55557,
        'V' => 0o55552,
        'W' => 0o55775,
        'X' => 0o55255,
        'Y' => 0o55222,
        'Z' => 0o71247,
        '.' => 0o00002,
        ':' => 0o02020,
        '/' => 0o11244,
        '-' => 0o00700,
        '=' => 0o07070,
        _ => 0,
    }
}

fn status_colour(s: Status) -> C3 {
    match s {
        Status::Working => hue(0.72, 0.17, 145.0),
        Status::NoInput => hue(0.8, 0.15, 85.0),
        Status::OutputFull => hue(0.68, 0.14, 255.0),
        Status::NoFuel => hue(0.6, 0.2, 25.0),
        Status::Disabled => hue(0.5, 0.0, 0.0),
        Status::Depleted => hue(0.6, 0.2, 330.0),
    }
}

fn terrain(c: &mut Canvas, style: Style) {
    let s = c.scale;
    for y in 0..c.h {
        for x in 0..c.w {
            let (wx, wy) = (x as f32 / s, y as f32 / s);
            c.px[y * c.w + x] = match style {
                Style::Machine => {
                    let grid = (wx.fract() < 1.0 / s) || (wy.fract() < 1.0 / s);
                    if grid { [0.17; 3] } else { [0.14; 3] }
                }
                Style::Organism => {
                    let n = 0.6 * noise(wx * 0.11, wy * 0.11)
                        + 0.3 * noise(wx * 0.31, wy * 0.31)
                        + 0.1 * noise(wx * 0.9, wy * 0.9);
                    hue(0.17 + 0.09 * n, 0.03, 165.0 + 50.0 * n)
                }
            };
        }
    }
}

fn patches(c: &mut Canvas, w: &World, style: Style) {
    let s = c.scale;
    for p in &w.patches {
        let colour = item_colour(p.item);
        let left = p.amount as f32 / p.start.max(1) as f32;
        let x0 = ((p.pos[0] - p.radius) * s).max(0.0) as usize;
        let y0 = ((p.pos[1] - p.radius) * s).max(0.0) as usize;
        let x1 = (((p.pos[0] + p.radius) * s) as usize).min(c.w);
        let y1 = (((p.pos[1] + p.radius) * s) as usize).min(c.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let (wx, wy) = (x as f32 / s, y as f32 / s);
                let d = (wx - p.pos[0]).hypot(wy - p.pos[1]) / p.radius;
                let wob = noise(wx * 0.5 + 40.0, wy * 0.5);
                let edge = 1.0 - d - 0.3 * wob;
                if edge <= 0.0 {
                    continue;
                }
                let a = match style {
                    Style::Machine => {
                        if (x / 5 + y / 5).is_multiple_of(2) {
                            0.28
                        } else {
                            0.0
                        }
                    }
                    Style::Organism => {
                        (edge * 3.0).min(1.0) * (0.25 + 0.45 * noise(wx * 2.0, wy * 2.0))
                    }
                };
                c.blend(x, y, colour, a * (0.15 + 0.85 * left));
            }
        }
    }
}

/// Pollution as a warm haze; log-scaled so a thin cloud still shows.
fn haze(c: &mut Canvas, w: &World) {
    let s = c.scale;
    let tint = hue(0.55, 0.12, 75.0);
    for y in (0..c.h).step_by(2) {
        for x in (0..c.w).step_by(2) {
            let v = w.field.sample([x as f32 / s, y as f32 / s]);
            let a = (0.045 * (1.0 + v * 8.0).ln() as f32).min(0.4);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                if x + dx < c.w && y + dy < c.h {
                    c.blend(x + dx, y + dy, tint, a);
                }
            }
        }
    }
}

fn draw_machine(c: &mut Canvas, w: &World) {
    terrain(c, Style::Machine);
    patches(c, w, Style::Machine);
    haze(c, w);
    for b in &w.belts {
        for seg in b.path.windows(2) {
            c.capsule(seg[0], seg[1], 0.42, [0.09; 3], 1.0);
        }
        let phase = (w.tick as f32 * crate::BELT_SPEED).rem_euclid(1.0);
        let mut s = phase;
        while s < b.len {
            c.disc(b.at(s, 0.0), 0.06, [0.26; 3], 1.0);
            s += 1.0;
        }
        for it in &b.items {
            let p = b.at(it.s, it.n);
            c.rect(p, [0.13, 0.13], item_colour(it.item), 1.0);
        }
    }
    for m in &w.machines {
        let h = m.size / 2.0 - 0.06;
        c.rect(m.pos, [h, h], [0.32; 3], 1.0);
        c.rect(
            [m.pos[0], m.pos[1] - h + 0.12],
            [h, 0.12],
            status_colour(m.status),
            1.0,
        );
        if m.running {
            let f = m.fraction().min(1.0);
            c.rect(
                [m.pos[0] - h + h * f, m.pos[1] + h - 0.1],
                [h * f, 0.1],
                item_colour(m.recipe.output.0),
                1.0,
            );
        }
        let flash = 1.0 - (w.tick.saturating_sub(m.last_fired) as f32 / 12.0).min(1.0);
        if m.fired > 0 && flash > 0.0 {
            c.rect(m.pos, [h, h], [1.0; 3], 0.5 * flash);
        }
        c.rect(
            m.pos,
            [h * 0.35, h * 0.35],
            item_colour(m.recipe.output.0),
            1.0,
        );
    }
    for s in &w.sinks {
        c.rect(s.pos, [s.size / 2.0, s.size / 2.0], [0.4, 0.34, 0.4], 1.0);
    }
    for ch in &w.chests {
        c.rect(ch.pos, [0.45, 0.45], [0.42, 0.33, 0.2], 1.0);
    }
    for i in &w.inserters {
        let r = i.reach();
        let hand = [
            i.a[0] + (i.b[0] - i.a[0]) * r,
            i.a[1] + (i.b[1] - i.a[1]) * r,
        ];
        c.capsule(i.a, i.b, 0.04, [0.55; 3], 0.7);
        c.rect(hand, [0.11, 0.11], [0.9, 0.85, 0.4], 1.0);
        if let Some(it) = i.held {
            c.rect(hand, [0.09, 0.09], item_colour(it), 1.0);
        }
    }
    for k in &w.carriers {
        let p = k.pos();
        c.rect(p, [0.6, 0.45], [0.75; 3], 1.0);
        for (n, it) in k.held.iter().enumerate() {
            c.rect(
                [p[0] - 0.25 + 0.5 * n as f32, p[1]],
                [0.14, 0.14],
                item_colour(*it),
                1.0,
            );
        }
    }
}

fn smooth(p: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let n = p.len();
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        out.push([0.75 * a[0] + 0.25 * b[0], 0.75 * a[1] + 0.25 * b[1]]);
        out.push([0.25 * a[0] + 0.75 * b[0], 0.25 * a[1] + 0.75 * b[1]]);
    }
    out
}

fn draw_organism(c: &mut Canvas, w: &World, soft: &Soft) {
    terrain(c, Style::Organism);
    patches(c, w, Style::Organism);
    haze(c, w);
    let t = w.tick as f32 / 60.0;

    // Veins: a soft tube tinted by what's in it, with a slow peristaltic bulge.
    for b in &w.belts {
        let tint = b.items.first().map_or([0.3; 3], |it| item_colour(it.item));
        let tube = mix(hue(0.28, 0.03, 200.0), tint, 0.3);
        let mut s = 0.0;
        while s < b.len {
            let q = b.at(s, 0.0);
            let bulge = 0.38 + 0.05 * (s * 1.3 - t * 4.0).sin();
            c.disc(q, bulge, tube, 0.55);
            s += 0.33;
        }
        for it in &b.items {
            let p = b.at(it.s, it.n);
            c.disc(p, 0.19, item_colour(it.item), 1.0);
        }
    }

    // Drills root into their patch; the roots twitch when a batch comes up.
    for (i, m) in w.machines.iter().enumerate() {
        if m.class != Class::Drill {
            continue;
        }
        let r = &soft.machines[i];
        let col = mix(hue(0.3, 0.03, 120.0), item_colour(m.recipe.output.0), 0.45);
        for k in 0..5 {
            let a = k as f32 * 1.257 + i as f32;
            let wig = 0.2
                * (t * 1.5 + k as f32 + i as f32).sin()
                * (m.status == Status::Working) as u8 as f32;
            let tip = [
                m.pos[0] + (a + wig).cos() * 2.2,
                m.pos[1] + (a + wig).sin() * 2.2,
            ];
            c.capsule(r.centre, tip, 0.07, col, 0.7);
        }
    }

    for (i, m) in w.machines.iter().enumerate() {
        let ring = &soft.machines[i];
        let base = item_colour(m.recipe.output.0);
        let dim = match m.status {
            Status::Working => 0.0,
            Status::OutputFull => 0.35,
            Status::NoInput => 0.55,
            _ => 0.82,
        };
        let shell = mix(
            mix(base, hue(0.34, 0.03, 200.0), 0.55),
            [0.11, 0.12, 0.14],
            dim,
        );
        let flash = if m.fired > 0 {
            1.0 - (w.tick.saturating_sub(m.last_fired) as f32 / 20.0).min(1.0)
        } else {
            0.0
        };
        let shell = mix(shell, [1.0, 0.97, 0.88], flash * 0.8);
        let poly = smooth(&ring.p);
        c.polygon(&poly, [0.05, 0.06, 0.07], 0.35);
        let inner: Vec<[f32; 2]> = poly
            .iter()
            .map(|q| {
                [
                    m.pos[0] + (q[0] - m.pos[0]) * 0.9,
                    m.pos[1] + (q[1] - m.pos[1]) * 0.9,
                ]
            })
            .collect();
        c.polygon(&inner, shell, 1.0);
        let nucleus = m.size * (0.1 + 0.16 * m.fraction().min(1.0));
        c.disc(m.pos, nucleus, mix(base, [0.1; 3], dim * 0.8), 1.0);

        // The inventory orbits the nucleus: fuel, inputs and finished goods.
        let mut held: Vec<Item> = vec![];
        for it in crate::ITEMS {
            for _ in 0..m.input[it as usize] {
                held.push(it);
            }
        }
        if let Some(b) = &m.burner {
            for _ in 0..b.fuel {
                held.push(Item::Coal);
            }
        }
        for _ in 0..m.output {
            held.push(m.recipe.output.0);
        }
        let orbit = m.size * 0.31;
        for (n, it) in held.iter().enumerate() {
            let a = n as f32 / held.len() as f32 * std::f32::consts::TAU + t * 0.6;
            c.disc(
                [m.pos[0] + a.cos() * orbit, m.pos[1] + a.sin() * orbit],
                0.09,
                item_colour(*it),
                1.0,
            );
        }
    }
    for (i, s) in w.sinks.iter().enumerate() {
        let flash = 1.0 - (w.tick.saturating_sub(s.last_taken) as f32 / 15.0).min(1.0);
        let base = if s.open {
            hue(0.42, 0.09, 310.0)
        } else {
            hue(0.25, 0.02, 310.0)
        };
        let col = mix(
            base,
            item_colour(Item::Red),
            if s.taken > 0 { flash * 0.8 } else { 0.0 },
        );
        c.polygon(&smooth(&soft.sinks[i].p), col, 1.0);
        c.disc(s.pos, 0.5, hue(0.72, 0.1, 320.0), 0.9);
    }
    for ch in &w.chests {
        let held: u32 = ch.stock.iter().sum();
        c.disc(
            ch.pos,
            0.42 + 0.03 * (held as f32).min(12.0),
            hue(0.45, 0.07, 60.0),
            1.0,
        );
    }

    // Inserters are sprung arms; the elbow lags behind the hand.
    for (k, i) in w.inserters.iter().enumerate() {
        let r = i.reach();
        let hand = [
            i.a[0] + (i.b[0] - i.a[0]) * r,
            i.a[1] + (i.b[1] - i.a[1]) * r,
        ];
        let mid = [0.5 * (i.a[0] + i.b[0]), 0.5 * (i.a[1] + i.b[1])];
        let arm = hue(0.72, 0.03, 120.0);
        c.capsule(mid, soft.elbows[k], 0.075, arm, 0.9);
        c.capsule(soft.elbows[k], hand, 0.055, arm, 0.9);
        c.disc(mid, 0.14, hue(0.5, 0.03, 120.0), 1.0);
        match i.held {
            Some(it) => c.disc(hand, 0.17, item_colour(it), 1.0),
            None => c.disc(hand, 0.08, arm, 1.0),
        }
    }

    for (k, cr) in w.carriers.iter().enumerate() {
        let body = &soft.critters[k];
        let skin = hue(0.84, 0.05, 150.0);
        c.capsule(body.tail, body.head, 0.26, mix(skin, [0.2; 3], 0.25), 1.0);
        c.disc(body.tail, 0.42, mix(skin, [0.2; 3], 0.15), 1.0);
        c.disc(body.head, 0.55, skin, 1.0);
        for (n, it) in cr.held.iter().enumerate() {
            let q = if n == 0 { body.head } else { body.tail };
            c.disc(q, 0.22, item_colour(*it), 1.0);
        }
    }
}

pub fn draw(c: &mut Canvas, w: &World, soft: &Soft, style: Style) {
    match style {
        Style::Machine => draw_machine(c, w),
        Style::Organism => draw_organism(c, w, soft),
    }
}
