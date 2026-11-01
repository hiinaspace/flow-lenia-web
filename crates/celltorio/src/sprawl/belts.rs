//! Laid logistics, as an experiment: instead of veins growing where items push, the
//! constructor pays for a route and a belt spore lays narrow trunk tube along it.
//! The route is planned outside the sim (`brain_belts`). Everything here is inert
//! unless `Belts::on` is set, and a colony without it plays exactly as before.
//!
//! A trunk is a tile wide, belongs to the items it was laid for, and sits on top of
//! the slime-mould's own tube: `tube` holds capillaries plus trunk, but the trunk
//! part neither spreads nor thickens with flow. Other items see a trunk only as
//! something slow to get across, so streams keep to their own.

use super::*;

/// Tube level a fresh trunk is laid at. With the tuned `half` of 0.14 that is 88% of
/// belt speed, so 1.65 tiles/s against a yellow belt's 1.875.
pub const TRUNK: f32 = 1.0;
/// A yellow belt: 1 plate and 1 gear (2 plates) make 2 belts, so 1.5 iron plates a
/// tile. From `recipe.lua`, in plates because gears don't exist early on.
pub const PLATES_PER_TILE: f32 = 1.5;
/// An underground pair: 10 plates and 5 belts make 2 pieces, so 17.5 plates a pair.
pub const PLATES_PER_PAIR: f32 = 17.5;
/// `max_distance = 5` on `underground-belt`: ends up to 5 tiles apart.
pub const TUNNEL_REACH: i32 = 5;
/// Seconds for an unused trunk to fade by e. Hand-set: a belt nobody uses should
/// still be there ten minutes later, but not forever. Not a game number.
const FADE: f32 = 1200.0;
/// How slow a foreign trunk is to walk over. Hand-set.
const FOREIGN: f32 = 0.25;
/// A belt spore lays at about the character's walking pace, tiles per second.
const LAY_SPEED: f32 = 5.0;
/// How far a cell can reach into a machine, tiles: a Factorio character's reach.
const REACH: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub x: i32,
    pub y: i32,
    /// Reached from the step before underground.
    pub jump: bool,
}

/// A planned line of tiles for one item, and what it costs.
#[derive(Clone, Debug)]
pub struct Route {
    pub item: Item,
    pub steps: Vec<Step>,
    pub plates: u32,
}

pub struct BeltSpore {
    pub p: [f32; 2],
    pub v: [f32; 2],
    route: Route,
    at: usize,
}

#[derive(Default)]
pub struct Belts {
    pub on: bool,
    /// Tunnels instead of crossing at grade.
    pub tunnels: bool,
    /// Trunk level per cell, already included in `tube`.
    pub trunk: Vec<f32>,
    /// Which items each cell's trunk was laid for.
    pub mask: Vec<u8>,
    /// Which items pass underneath each cell.
    pub under: Vec<u8>,
    pub spores: Vec<BeltSpore>,
    /// Both ends of each tunnel, and its item.
    pub pairs: Vec<([f32; 2], [f32; 2], Item)>,
    pub tiles_laid: u64,
    pub plates_spent: u64,
    pub routes: u32,
    /// Tiles where a route was laid across another item's trunk.
    pub crossings: u32,
    /// Items eaten, and the sum of their ages in ticks. Counted with belts off too.
    pub ate: u64,
    pub ate_age: u64,
}

fn bit(item: Item) -> u8 {
    1 << item as usize
}

impl Belts {
    /// How much of a cell's tube this item gets to use, and how fast it may cross.
    #[inline]
    pub fn seen(&self, i: usize, own: usize, tube: f32) -> (f32, f32) {
        if !self.on || self.mask[i] == 0 || self.mask[i] & (1 << own) != 0 {
            (tube, 1.0)
        } else {
            ((tube - self.trunk[i]).max(0.0), FOREIGN)
        }
    }
    #[inline]
    pub fn beneath(&self, i: usize, own: usize) -> bool {
        self.on && self.under[i] & (1 << own) != 0
    }
    /// Is this tile laid for this item, and not nearly faded?
    pub fn tile_has(&self, w: usize, x: i32, y: i32, item: Item, level: f32) -> bool {
        let i = 2 * y as usize * w + 2 * x as usize;
        self.mask[i] & bit(item) != 0 && self.trunk[i] >= level
    }
    pub fn tile_foreign(&self, w: usize, x: i32, y: i32, item: Item) -> bool {
        let i = 2 * y as usize * w + 2 * x as usize;
        self.mask[i] != 0 && self.mask[i] & bit(item) == 0
    }
}

/// What one colony looks like now, on measures that mean the same with belts off.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    /// Vein width across its narrower side, tiles: every ridge cell, and by traffic.
    pub width: f32,
    pub width_busy: f32,
    /// Blobs of cells carrying two streams at once, and their area in tiles.
    pub mixed_blobs: u32,
    pub mixed_tiles: f32,
    /// Share of moving items travelling within 15 degrees of an axis. A third is chance.
    pub axis: f32,
    /// Share of moving items on a trunk of their own item.
    pub on_trunk: f32,
}

impl Sprawl {
    pub fn belts_on(&mut self, tunnels: bool) {
        let n = self.w * self.h;
        self.belts.on = true;
        self.belts.tunnels = tunnels;
        self.belts.trunk = vec![0.0; n];
        self.belts.mask = vec![0; n];
        self.belts.under = vec![0; n];
    }

    pub fn cell_of(&self, p: [f32; 2]) -> usize {
        self.cell(p)
    }

    /// Pay for a route out of the cell's own inventory and throw a spore to lay it.
    pub(super) fn lay_route(&mut self, i: usize, r: &Route) {
        let have = self.players[i].inv[Item::IronPlate as usize];
        if !self.belts.on || r.steps.is_empty() || have < r.plates {
            return;
        }
        self.players[i].inv[Item::IronPlate as usize] -= r.plates;
        self.tally.consumed[Item::IronPlate as usize] += r.plates;
        self.belts.plates_spent += r.plates as u64;
        self.belts.routes += 1;
        self.belts.spores.push(BeltSpore {
            p: self.players[i].p,
            v: [0.0; 2],
            route: r.clone(),
            at: 0,
        });
    }

    fn stamp_tile(&mut self, x: i32, y: i32, item: Item) {
        let w = self.w;
        let col = crate::render::item_colour(item);
        let (mut new, mut crossed) = (false, false);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (cx, cy) = (2 * x as usize + dx, 2 * y as usize + dy);
            if cx >= w || cy >= self.h {
                continue;
            }
            let c = cy * w + cx;
            new |= self.belts.mask[c] & bit(item) == 0;
            crossed |= self.belts.mask[c] & !bit(item) != 0;
            self.tube[c] += TRUNK - self.belts.trunk[c];
            self.belts.trunk[c] = TRUNK;
            self.belts.mask[c] |= bit(item);
            self.tint[c] = col.map(|v| v * 0.05);
        }
        if new {
            self.belts.tiles_laid += 1;
            self.belts.crossings += crossed as u32;
        }
    }

    fn stamp_under(&mut self, a: Step, b: Step, item: Item) {
        let (dx, dy) = ((b.x - a.x).signum(), (b.y - a.y).signum());
        let (mut x, mut y) = (a.x + dx, a.y + dy);
        while (x, y) != (b.x, b.y) {
            for (ox, oy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (cx, cy) = (2 * x as usize + ox, 2 * y as usize + oy);
                if cx < self.w && cy < self.h {
                    self.belts.under[cy * self.w + cx] |= bit(item);
                }
            }
            x += dx;
            y += dy;
        }
        self.belts.pairs.push((tile_mid(a), tile_mid(b), item));
    }

    /// A cell that wants plates can lift them straight out of a furnace in reach, as
    /// a character does, or off the ground nearby. Waiting for them to be spat its
    /// way gave under one a second, far too little to pay for belts.
    fn step_grab(&mut self) {
        let plate = Item::IronPlate;
        for i in 0..self.players.len() {
            if self.players[i].wants[plate as usize] == 0 {
                continue;
            }
            let p = self.players[i].p;
            let from = self
                .orgs
                .iter_mut()
                .filter(|o| {
                    o.k().recipe.output.0 == plate && o.output > 0 && dist(o.pos, p) < REACH
                })
                .max_by_key(|o| o.output);
            if let Some(o) = from {
                o.output -= 1;
            } else if let Some(j) = self.nearest(p, REACH, plate) {
                self.motes[j].dead = true;
            } else {
                continue;
            }
            let pl = &mut self.players[i];
            pl.inv[plate as usize] += 1;
            pl.wants[plate as usize] -= 1;
        }
    }

    pub(super) fn step_belts(&mut self) {
        if self.belts.on && self.tick.is_multiple_of(6) {
            self.step_grab();
        }
        if self.belts.spores.is_empty() {
            return;
        }
        let dt = 1.0 / TPS as f32;
        let mut i = 0;
        while i < self.belts.spores.len() {
            let (p, at) = (self.belts.spores[i].p, self.belts.spores[i].at);
            let route = &self.belts.spores[i].route;
            let item = route.item;
            let (step, prev) = (route.steps[at], at.checked_sub(1).map(|a| route.steps[a]));
            let to = tile_mid(step);
            let l = dist(to, p);
            // Thrown to the start of the line, then along it tile by tile.
            let pace = if at == 0 { FLY } else { LAY_SPEED };
            if l > pace * dt {
                let sp = &mut self.belts.spores[i];
                sp.v = [(to[0] - p[0]) / l, (to[1] - p[1]) / l];
                sp.p = [p[0] + sp.v[0] * pace * dt, p[1] + sp.v[1] * pace * dt];
                i += 1;
                continue;
            }
            self.stamp_tile(step.x, step.y, item);
            if let Some(a) = prev
                && step.jump
            {
                self.stamp_under(a, step, item);
            }
            let sp = &mut self.belts.spores[i];
            sp.p = to;
            sp.at += 1;
            if sp.at == sp.route.steps.len() {
                self.belts.spores.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Take trunk out of the tube so that only capillaries spread and fade.
    pub(super) fn belts_lift(&mut self) {
        if !self.belts.on {
            return;
        }
        for (t, b) in self.tube.iter_mut().zip(&self.belts.trunk) {
            *t = (*t - *b).max(0.0);
        }
    }

    /// Put trunk back. Traffic keeps a trunk up; without it, it slowly goes.
    pub(super) fn belts_settle(&mut self) {
        if !self.belts.on {
            return;
        }
        let keep = 1.0 - 0.5 / FADE;
        for c in 0..self.tube.len() {
            let mask = self.belts.mask[c];
            if mask != 0 {
                let used = (0..N_ITEMS).any(|k| mask & (1 << k) != 0 && self.traffic[c][k] > 2e-3);
                let t = &mut self.belts.trunk[c];
                *t = if used {
                    (*t + 0.02).min(TRUNK)
                } else {
                    *t * keep
                };
                if *t < 0.05 {
                    *t = 0.0;
                    self.belts.mask[c] = 0;
                }
                if let Some(k) = (0..N_ITEMS).find(|k| mask & (1 << k) != 0) {
                    self.tint[c] = crate::render::item_colour(ITEMS[k]).map(|v| v * 0.05);
                }
            }
            self.tube[c] += self.belts.trunk[c];
        }
    }

    /// Would a footprint here sit on a trunk?
    pub(super) fn over_trunk(&self, p: [f32; 2], r: f32) -> bool {
        let rr = (r / CELL) as i32;
        let (cx, cy) = ((p[0] / CELL) as i32, (p[1] / CELL) as i32);
        for y in (cy - rr).max(0)..=(cy + rr).min(self.h as i32 - 1) {
            for x in (cx - rr).max(0)..=(cx + rr).min(self.w as i32 - 1) {
                if self.belts.mask[y as usize * self.w + x as usize] != 0 {
                    return true;
                }
            }
        }
        false
    }

    pub fn look(&self, threshold: f32) -> Look {
        let (w, h) = (self.w, self.h);
        let mut out = Look::default();
        // Width: how far a vein runs each way from a ridge cell, the narrower axis.
        let run = |i: usize, step: isize| -> u32 {
            let mut n = 0;
            let mut j = i as isize + step;
            while n < 40
                && j >= 0
                && (j as usize) < self.tube.len()
                && self.tube[j as usize] >= threshold
            {
                n += 1;
                j += step;
            }
            n
        };
        let (mut sum, mut n, mut busy, mut busy_n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let t = self.tube[i];
                if t < threshold {
                    continue;
                }
                let ridge_x = t >= self.tube[i - 1] && t >= self.tube[i + 1];
                let ridge_y = t >= self.tube[i - w] && t >= self.tube[i + w];
                if !ridge_x && !ridge_y {
                    continue;
                }
                let across_x = 1 + run(i, -1) + run(i, 1);
                let across_y = 1 + run(i, -(w as isize)) + run(i, w as isize);
                let cells = across_x.min(across_y) as f32 * CELL;
                let traffic: f32 = self.traffic[i].iter().sum();
                sum += cells;
                n += 1.0;
                busy += cells * traffic;
                busy_n += traffic;
            }
        }
        out.width = sum / f32::max(n, 1.0);
        out.width_busy = busy / busy_n.max(1e-6);
        // Blobs of cells where a second stream is at least a quarter of the first.
        let mixed: Vec<bool> = self
            .traffic
            .iter()
            .map(|t| {
                let (mut a, mut b) = (0.0f32, 0.0f32);
                for v in t {
                    if *v > a {
                        b = a;
                        a = *v;
                    } else if *v > b {
                        b = *v;
                    }
                }
                a + b > 0.03 && b > 0.25 * a
            })
            .collect();
        let mut seen = vec![false; mixed.len()];
        let mut stack = vec![];
        for start in 0..mixed.len() {
            if !mixed[start] || seen[start] {
                continue;
            }
            out.mixed_blobs += 1;
            seen[start] = true;
            stack.push(start);
            while let Some(i) = stack.pop() {
                out.mixed_tiles += CELL * CELL;
                let (x, y) = (i % w, i / w);
                let mut go = |j: usize| {
                    if mixed[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    go(i - 1);
                }
                if x + 1 < w {
                    go(i + 1);
                }
                if y > 0 {
                    go(i - w);
                }
                if y + 1 < h {
                    go(i + w);
                }
            }
        }
        let (mut moving, mut axis, mut trunk) = (0.0f32, 0.0f32, 0.0f32);
        for m in &self.motes {
            if m.dead || m.idle > 30 {
                continue;
            }
            let Some(f) = Self::flow(&self.demand[m.item as usize], w, h, m.p) else {
                continue;
            };
            moving += 1.0;
            // sin 15 degrees.
            if f[0].abs().min(f[1].abs()) < 0.259 {
                axis += 1.0;
            }
            if self.belts.on && self.belts.mask[self.cell(m.p)] & bit(m.item) != 0 {
                trunk += 1.0;
            }
        }
        out.axis = axis / moving.max(1.0);
        out.on_trunk = trunk / moving.max(1.0);
        out
    }
}

pub fn tile_mid(s: Step) -> [f32; 2] {
    [s.x as f32 + 0.5, s.y as f32 + 0.5]
}
