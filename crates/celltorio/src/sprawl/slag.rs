//! Smelting leaves slag, and slag has to go somewhere. A furnace holding too much
//! stops, however much ore and fuel it has, until someone builds a pit. Pits fill
//! and turn into firm new ground, so a colony's waste leaves a mark on the map.
//! Rates are after Nullius and SeaBlock: 5 ore gives 4 plates and 1 slag, and 5 slag
//! makes one tile of landfill. See `runs/modnets/report.md`.

use super::*;

/// What a furnace can hold before it stops.
pub const SLAG_HOLD: u32 = 4;
pub const SLAG_PER_TILE: u32 = 5;
pub const PIT_COST: &[(Item, u32)] = &[(Item::IronPlate, 3)];
/// Firm ground, the top of what the terrain's noise gives.
const FILLED_ROUGH: f32 = 1.65;
const PIT_START: f32 = 1.2;

pub struct Pit {
    pub pos: [f32; 2],
    pub held: u32,
    pub cool: u32,
}

impl Pit {
    /// Each tile of fill is one tile of ground.
    pub fn radius(&self) -> f32 {
        let tiles = (self.held / SLAG_PER_TILE) as f32;
        (PIT_START * PIT_START + tiles / std::f32::consts::PI).sqrt()
    }
}

impl Sprawl {
    pub(super) fn step_pits(&mut self) {
        for i in 0..self.pits.len() {
            if self.pits[i].cool > 0 {
                self.pits[i].cool -= 1;
                continue;
            }
            let pos = self.pits[i].pos;
            let r = self.pits[i].radius();
            let Some(j) = self.nearest(pos, r + 0.9, Item::Slag) else {
                continue;
            };
            self.motes[j].dead = true;
            let pit = &mut self.pits[i];
            pit.held += 1;
            pit.cool = MOUTH / 4;
            if pit.held.is_multiple_of(SLAG_PER_TILE) {
                self.firm_ground(pos, r);
            }
        }
    }

    fn firm_ground(&mut self, pos: [f32; 2], r: f32) {
        let cells = (r / CELL).ceil() as i32;
        let (cx, cy) = ((pos[0] / CELL) as i32, (pos[1] / CELL) as i32);
        for dy in -cells..=cells {
            for dx in -cells..=cells {
                let (x, y) = (cx + dx, cy + dy);
                if x >= 0
                    && y >= 0
                    && (x as usize) < self.w
                    && (y as usize) < self.h
                    && ((dx * dx + dy * dy) as f32) <= (cells * cells) as f32
                {
                    self.rough[y as usize * self.w + x as usize] = FILLED_ROUGH;
                }
            }
        }
    }

    /// Furnaces stopped by their slag, and slag lying about.
    pub fn slag_backed_up(&self) -> (usize, usize) {
        let stopped = self.orgs.iter().filter(|o| o.slag >= SLAG_HOLD).count();
        let lying = self
            .motes
            .iter()
            .filter(|m| m.item == Item::Slag && m.idle > 120)
            .count();
        (stopped, lying)
    }

    /// On open ground beside the furnaces that are stuck, or all of them.
    pub fn pit_site(&self) -> [f32; 2] {
        let furnaces: Vec<&Org> = self
            .orgs
            .iter()
            .filter(|o| o.k().class == Class::Furnace)
            .collect();
        let stuck: Vec<&&Org> = furnaces.iter().filter(|o| o.slag >= SLAG_HOLD).collect();
        let mut sum = [0.0f32; 2];
        let mut n = 0.0;
        if stuck.is_empty() {
            for o in &furnaces {
                sum = [sum[0] + o.pos[0], sum[1] + o.pos[1]];
                n += 1.0;
            }
        } else {
            for o in &stuck {
                sum = [sum[0] + o.pos[0], sum[1] + o.pos[1]];
                n += 1.0;
            }
        }
        let mid = if n > 0.0 {
            [sum[0] / n, sum[1] / n]
        } else {
            self.size.map(|v| v / 2.0)
        };
        let mut best = (f32::MIN, mid);
        for a in 0..16 {
            for r in [6.0f32, 10.0, 15.0, 20.0] {
                let ang = a as f32 / 16.0 * std::f32::consts::TAU;
                let q = [mid[0] + ang.cos() * r, mid[1] + ang.sin() * r];
                if q[0] < 4.0
                    || q[1] < 4.0
                    || q[0] > self.size[0] - 4.0
                    || q[1] > self.size[1] - 4.0
                {
                    continue;
                }
                let room = self
                    .orgs
                    .iter()
                    .map(|o| dist(o.pos, q))
                    .chain(self.labs.iter().map(|l| dist(l.pos, q)))
                    .chain(self.pits.iter().map(|p| dist(p.pos, q)))
                    .chain(self.patches.iter().map(|p| dist(p.pos, q) - p.radius))
                    .fold(12.0, f32::min);
                let v = room - 0.25 * r;
                if v > best.0 {
                    best = (v, q);
                }
            }
        }
        best.1
    }
}
