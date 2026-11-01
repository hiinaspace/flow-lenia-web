//! Nests that eat pollution and send biters. Off unless a colony asks for it.
//!
//! Numbers from the game's data (`data/base/prototypes/`):
//! - `entity/enemies.lua`, small-biter: health 15, bite 7 every 35 ticks, speed 0.2
//!   tiles a tick, vision 30, 4 pollution to join an attack.
//! - `entity/enemies.lua`, biter-spawner: absorbs 20 + 1% of its chunk per second,
//!   spawn cooldown 360 ticks at evolution 0.
//! - `map-settings.lua`, unit_group: gathers for 1 to 10 min, at most 200 in a group.
//! - `entity/mining-drill.lua`, `entity/entities.lua`: burner drill 150 health, stone
//!   furnace 200, assembler 300.
//!
//! Numbers that are not from the game, and why:
//! - Speed 3 and vision 10, not 12 and 30. This map is 200 tiles wide, so a real biter
//!   crosses it in 17 s and sees a fifth of it. Both are scaled down by the map.
//! - `bites`, how many a biter lands before it's spent. Real biters bite until shot, and
//!   there are no turrets here. This is the setting that says how much of a threat
//!   nests are, and it's a matter of taste.
//! - Machines heal at a small biter's own rate. The game has repair packs instead.
//! - The trail's strength, fade and pull are hand-set and watched.
//! - Biters walk up `smell`, not the pollution field. Below 15 a chunk the game's
//!   pollution stops spreading and a nest eats its own chunk bare, so around a nest the
//!   field is flat and biters only circled. The game gets round this by handing an
//!   attack group its destination. Smell is the same emissions, spread with no floor
//!   over a coarse grid, about 60 tiles to fall by e.

use std::collections::{HashMap, HashSet};

use super::*;

/// Chunk area, as a square around the nest.
const CHUNK: f32 = 32.0;
const ABSORB_ABS: f64 = 20.0;
const ABSORB_SHARE: f64 = 0.01;
const COST: f64 = 4.0;
/// Pollution a nest can hold, its seven owned units' worth.
pub const BANK: f64 = COST * 7.0;
const SPAWN_EVERY: u32 = 360;
const GATHER: (u32, u32) = (3600, 36000);
const GROUP_MAX: usize = 200;
const BITE: f32 = 7.0;
const BITE_EVERY: u32 = 35;
const HEAL_PER_S: f32 = 0.6;
const SPEED: f32 = 3.0;
const VISION: f32 = 10.0;
/// Seconds a biter will walk before it gives up.
const WALK: u32 = 300;
/// Trail laid per biter per tick and its half life in seconds.
const LAY: f32 = 0.004;
const FADE_S: f32 = 300.0;
const SENSE: f32 = 5.0;
const SENSE_ANGLE: f32 = 0.7;
const SMELL: f32 = 6.0;
/// Tiles per smell cell. Each half second a cell gives this share to each neighbour
/// and keeps this much of the rest: D = 6.4 tiles^2/s and k = 1.8e-3 /s.
const SMELL_CELL: f32 = 4.0;
const SMELL_GIVE: f32 = 0.2;
const SMELL_KEEP: f32 = 0.9991;

/// Fixed sites on `frontier`: between the far patches, clear of the start.
pub const SITES: [[f32; 2]; 4] = [[100.0, 7.0], [140.0, 112.0], [8.0, 60.0], [192.0, 60.0]];

#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// Bites a biter lands before it's spent.
    pub bites: u32,
    /// Biters follow pollution and trail, or pollution alone.
    pub trail: bool,
    /// Labs send killers at biters.
    pub guards: bool,
}

impl Setting {
    pub fn named(name: &str) -> Option<Self> {
        let s = |bites, trail, guards| {
            Some(Self {
                bites,
                trail,
                guards,
            })
        };
        match name {
            "weather" => s(1, true, false),
            "fringe" => s(4, true, false),
            "kill" => s(40, true, false),
            "fringe-notrail" => s(4, false, false),
            "fringe-guards" => s(4, true, true),
            "kill-guards" => s(40, true, true),
            _ => None,
        }
    }
}

pub struct Nest {
    pub pos: [f32; 2],
    pub bank: f64,
    pub fed: f64,
    pub cool: u32,
    /// Ticks until the waiting group leaves, once anyone is waiting.
    pub gather: Option<u32>,
    pub phase: f32,
    pub sent: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Doing {
    Wait,
    March,
    Bite(u32),
}

#[derive(Clone, Copy)]
pub struct Biter {
    pub p: [f32; 2],
    pub h: [f32; 2],
    pub nest: usize,
    pub doing: Doing,
    pub bites: u32,
    pub walked: u32,
    pub phase: f32,
    target: Option<u32>,
}

pub struct Guard {
    pub p: [f32; 2],
    pub life: u32,
    pub phase: f32,
}

#[derive(Clone, Copy)]
pub struct Death {
    pub tick: u64,
    pub kind: usize,
    pub p: [f32; 2],
    pub nest: usize,
    /// Share of machines closer to the colony's centre than this one was.
    pub rank: f32,
}

pub struct Biters {
    pub setting: Setting,
    pub nests: Vec<Nest>,
    pub units: Vec<Biter>,
    pub guards: Vec<Guard>,
    pub tw: usize,
    pub th: usize,
    pub trail: Vec<f32>,
    scratch: Vec<f32>,
    smell: Vec<f32>,
    smell_scratch: Vec<f32>,
    /// Damage so far, for machines that have any.
    pub hurt: HashMap<u32, f32>,
    pub deaths: Vec<Death>,
    /// Where machines fell lately, for the picture: (tick, place).
    pub scars: Vec<(u64, [f32; 2])>,
    pub spawned: u32,
    pub spent: u32,
    pub gave_up: u32,
    pub shot: u32,
    pub bitten: u32,
    pub raids: u32,
    pub absorbed: f64,
    pub guards_cast: u32,
    rng: u64,
}

pub fn max_health(class: Class) -> f32 {
    match class {
        Class::Drill => 150.0,
        Class::Furnace => 200.0,
        Class::Assembler => 300.0,
    }
}

fn smell_w(size: [f32; 2]) -> usize {
    (size[0] / SMELL_CELL).ceil() as usize
}

fn smell_h(size: [f32; 2]) -> usize {
    (size[1] / SMELL_CELL).ceil() as usize
}

fn turn(h: [f32; 2], a: f32) -> [f32; 2] {
    let (s, c) = a.sin_cos();
    [h[0] * c - h[1] * s, h[0] * s + h[1] * c]
}

impl Biters {
    pub fn new(setting: Setting, size: [f32; 2], seed: u64) -> Self {
        let (tw, th) = (size[0] as usize, size[1] as usize);
        let mut b = Self {
            setting,
            nests: vec![],
            units: vec![],
            guards: vec![],
            tw,
            th,
            trail: vec![0.0; tw * th],
            scratch: vec![0.0; tw * th],
            smell: vec![0.0; smell_w(size) * smell_h(size)],
            smell_scratch: vec![0.0; smell_w(size) * smell_h(size)],
            hurt: HashMap::new(),
            deaths: vec![],
            scars: vec![],
            spawned: 0,
            spent: 0,
            gave_up: 0,
            shot: 0,
            bitten: 0,
            raids: 0,
            absorbed: 0.0,
            guards_cast: 0,
            rng: seed.wrapping_mul(0xD1342543DE82EF95) | 1,
        };
        for pos in SITES {
            let phase = b.rand() * std::f32::consts::TAU;
            b.nests.push(Nest {
                pos,
                bank: 0.0,
                fed: 0.0,
                cool: 0,
                gather: None,
                phase,
                sent: 0,
            });
        }
        b
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        ((x >> 40) as u32 as f32) / (1u64 << 24) as f32
    }

    pub fn trail_at(&self, p: [f32; 2]) -> f32 {
        let x = (p[0] - 0.5).clamp(0.0, self.tw as f32 - 1.001);
        let y = (p[1] - 0.5).clamp(0.0, self.th as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let g = |a: usize, b: usize| self.trail[b * self.tw + a];
        (g(ix, iy) * (1.0 - fx) + g(ix + 1, iy) * fx) * (1.0 - fy)
            + (g(ix, iy + 1) * (1.0 - fx) + g(ix + 1, iy + 1) * fx) * fy
    }

    /// Share of all trail that lies on the richest 5% of the ground.
    pub fn trail_top(&self) -> f32 {
        let mut v = self.trail.clone();
        v.sort_by(|a, b| b.total_cmp(a));
        let all: f32 = v.iter().sum();
        let top: f32 = v[..v.len() / 20].iter().sum();
        if all > 0.0 { top / all } else { 0.0 }
    }

    fn absorb(&mut self, f: &mut Field) {
        for n in &mut self.nests {
            let room = BANK - n.bank;
            if room <= 0.0 {
                continue;
            }
            // Everything in the nest's own chunk is what it can reach.
            let r = (CHUNK / 2.0 / f.cell).ceil() as i32;
            let cx = ((n.pos[0] + f.margin) / f.cell) as i32;
            let cy = ((n.pos[1] + f.margin) / f.cell) as i32;
            let cells: Vec<usize> = (cy - r..cy + r)
                .flat_map(|y| (cx - r..cx + r).map(move |x| (x, y)))
                .filter(|(x, y)| *x >= 0 && *y >= 0 && (*x as usize) < f.w && (*y as usize) < f.h)
                .map(|(x, y)| y as usize * f.w + x as usize)
                .collect();
            let there: f64 = cells.iter().map(|i| f.v[*i]).sum();
            if there <= 0.0 {
                continue;
            }
            let take = (ABSORB_ABS + ABSORB_SHARE * there).min(there).min(room);
            let keep = 1.0 - take / there;
            for i in cells {
                f.v[i] *= keep;
            }
            f.absorbed += take;
            n.bank += take;
            n.fed += take;
            self.absorbed += take;
        }
    }

    fn step_trail(&mut self) {
        let (w, h) = (self.tw, self.th);
        let keep = 0.5f32.powf(0.5 / FADE_S);
        let blur = 0.004;
        for y in 0..h {
            for x in 0..w {
                let c = self.trail[y * w + x];
                let l = self.trail[y * w + x.saturating_sub(1)];
                let r = self.trail[y * w + (x + 1).min(w - 1)];
                let u = self.trail[y.saturating_sub(1) * w + x];
                let d = self.trail[(y + 1).min(h - 1) * w + x];
                self.scratch[y * w + x] = keep * (c + blur * (l + r + u + d - 4.0 * c));
            }
        }
        std::mem::swap(&mut self.trail, &mut self.scratch);
    }

    fn step_smell(&mut self, s: &Sprawl) {
        let (w, h) = (smell_w(s.size), smell_h(s.size));
        for o in &s.orgs {
            if o.running {
                let x = ((o.pos[0] / SMELL_CELL) as usize).min(w - 1);
                let y = ((o.pos[1] / SMELL_CELL) as usize).min(h - 1);
                self.smell[y * w + x] += o.k().emit_per_min as f32 / 120.0;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let c = self.smell[y * w + x];
                let l = self.smell[y * w + x.saturating_sub(1)];
                let r = self.smell[y * w + (x + 1).min(w - 1)];
                let u = self.smell[y.saturating_sub(1) * w + x];
                let d = self.smell[(y + 1).min(h - 1) * w + x];
                self.smell_scratch[y * w + x] =
                    SMELL_KEEP * (c + SMELL_GIVE * (l + r + u + d - 4.0 * c));
            }
        }
        std::mem::swap(&mut self.smell, &mut self.smell_scratch);
    }

    fn smell_at(&self, p: [f32; 2]) -> f32 {
        let (w, h) = (
            (self.tw as f32 / SMELL_CELL).ceil() as usize,
            (self.th as f32 / SMELL_CELL).ceil() as usize,
        );
        let x = (p[0] / SMELL_CELL - 0.5).clamp(0.0, w as f32 - 1.001);
        let y = (p[1] / SMELL_CELL - 0.5).clamp(0.0, h as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let g = |a: usize, b: usize| self.smell[b * w + a];
        (g(ix, iy) * (1.0 - fx) + g(ix + 1, iy) * fx) * (1.0 - fy)
            + (g(ix, iy + 1) * (1.0 - fx) + g(ix + 1, iy + 1) * fx) * fy
    }

    fn step_nests(&mut self) {
        for i in 0..self.nests.len() {
            if self.nests[i].cool > 0 {
                self.nests[i].cool -= 1;
            }
            let count = self
                .units
                .iter()
                .filter(|u| u.nest == i && u.doing == Doing::Wait)
                .count();
            if self.nests[i].cool == 0 && self.nests[i].bank >= COST && count < GROUP_MAX {
                self.nests[i].bank -= COST;
                let a = self.rand() * std::f32::consts::TAU;
                let phase = self.rand() * std::f32::consts::TAU;
                let pos = self.nests[i].pos;
                let r = 3.5 + self.rand() * 2.0;
                self.units.push(Biter {
                    p: [pos[0] + a.cos() * r, pos[1] + a.sin() * r],
                    h: [a.cos(), a.sin()],
                    nest: i,
                    doing: Doing::Wait,
                    bites: self.setting.bites,
                    walked: 0,
                    phase,
                    target: None,
                });
                self.spawned += 1;
                let wobble = 0.85 + 0.3 * self.rand();
                self.nests[i].cool = (SPAWN_EVERY as f32 * wobble) as u32;
                if self.nests[i].gather.is_none() {
                    let span = (GATHER.1 - GATHER.0) as f32;
                    self.nests[i].gather = Some(GATHER.0 + (self.rand() * span) as u32);
                }
            }
            match self.nests[i].gather {
                Some(0) => {
                    self.nests[i].gather = None;
                    self.nests[i].sent += count as u32;
                    self.raids += 1;
                    for u in &mut self.units {
                        if u.nest == i && u.doing == Doing::Wait {
                            u.doing = Doing::March;
                        }
                    }
                }
                Some(t) => self.nests[i].gather = Some(t - 1),
                None => {}
            }
        }
    }

    fn score(&self, p: [f32; 2]) -> f32 {
        let smell = SMELL * (1e-6 + self.smell_at(p)).ln();
        if self.setting.trail {
            let t = self.trail_at(p);
            smell + 0.6 * t / (t + 1.0)
        } else {
            smell
        }
    }

    fn sense(&self, p: [f32; 2], h: [f32; 2], a: f32) -> f32 {
        let d = turn(h, a);
        let q = [p[0] + d[0] * SENSE, p[1] + d[1] * SENSE];
        // The map's edge smells of nothing, so nobody walks into it and stays.
        if q[0] < 0.0 || q[1] < 0.0 || q[0] >= self.tw as f32 || q[1] >= self.th as f32 {
            return f32::NEG_INFINITY;
        }
        self.score(q)
    }

    fn step_units(&mut self, s: &mut Sprawl) {
        let dt = 1.0 / TPS as f32;
        let think = s.tick.is_multiple_of(6);
        let places: HashMap<u32, usize> =
            s.orgs.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let mut i = 0;
        while i < self.units.len() {
            let mut u = self.units[i];
            let mut gone = false;
            match u.doing {
                Doing::Wait => {
                    // Mill around the nest.
                    let home = self.nests[u.nest].pos;
                    let a = self.rand() * std::f32::consts::TAU;
                    let l = dist(home, u.p).max(0.1);
                    let pull = (l - 5.0) * 0.5;
                    let v = [
                        a.cos() + (home[0] - u.p[0]) / l * pull,
                        a.sin() + (home[1] - u.p[1]) / l * pull,
                    ];
                    u.h = norm(v).unwrap_or(u.h);
                    u.p[0] += u.h[0] * 0.8 * dt;
                    u.p[1] += u.h[1] * 0.8 * dt;
                }
                Doing::March => {
                    u.walked += 1;
                    let live = |t: Option<u32>| {
                        t.and_then(|t| places.get(&t).copied())
                            .filter(|o| !s.orgs[*o].dead)
                    };
                    if live(u.target).is_none() {
                        u.target = None;
                        if think {
                            u.target = s
                                .orgs
                                .iter()
                                .filter(|o| !o.dead && dist(o.pos, u.p) < VISION)
                                .min_by(|a, b| dist(a.pos, u.p).total_cmp(&dist(b.pos, u.p)))
                                .map(|o| o.id);
                        }
                    }
                    if let Some(o) = live(u.target) {
                        let o = &s.orgs[o];
                        let l = dist(o.pos, u.p).max(0.01);
                        if l < o.k().size / 2.0 + 0.5 {
                            u.doing = Doing::Bite((self.rand() * BITE_EVERY as f32) as u32);
                        } else if think {
                            let j = (self.rand() - 0.5) * 0.5;
                            u.h = turn([(o.pos[0] - u.p[0]) / l, (o.pos[1] - u.p[1]) / l], j);
                        }
                    } else if think {
                        let (l, c, r) = (
                            self.sense(u.p, u.h, SENSE_ANGLE),
                            self.sense(u.p, u.h, 0.0),
                            self.sense(u.p, u.h, -SENSE_ANGLE),
                        );
                        let j = (self.rand() - 0.5) * 0.3;
                        let d = if c >= l && c >= r {
                            0.0
                        } else if l > r {
                            0.22
                        } else {
                            -0.22
                        };
                        u.h = turn(u.h, d + j);
                    }
                    let t = self.trail_at(u.p);
                    let v = SPEED * (1.0 + 0.5 * t / (t + 1.0)) * dt;
                    u.p[0] = (u.p[0] + u.h[0] * v).clamp(0.5, s.size[0] - 0.5);
                    u.p[1] = (u.p[1] + u.h[1] * v).clamp(0.5, s.size[1] - 0.5);
                    let c = (u.p[1] as usize).min(self.th - 1) * self.tw
                        + (u.p[0] as usize).min(self.tw - 1);
                    self.trail[c] += LAY;
                    if u.walked > WALK * TPS as u32 {
                        gone = true;
                        self.gave_up += 1;
                    }
                }
                Doing::Bite(cool) => match u.target.and_then(|t| places.get(&t).copied()) {
                    Some(o) if !s.orgs[o].dead => {
                        if cool > 0 {
                            u.doing = Doing::Bite(cool - 1);
                        } else {
                            u.doing = Doing::Bite(BITE_EVERY);
                            u.bites = u.bites.saturating_sub(1);
                            self.bitten += 1;
                            let id = s.orgs[o].id;
                            let d = self.hurt.entry(id).or_insert(0.0);
                            *d += BITE;
                            if *d >= max_health(s.orgs[o].k().class) {
                                self.hurt.remove(&id);
                                self.kill(s, o, u.nest);
                            }
                            if u.bites == 0 {
                                gone = true;
                                self.spent += 1;
                            }
                        }
                    }
                    _ => {
                        u.target = None;
                        u.doing = Doing::March;
                    }
                },
            }
            if gone {
                self.units.swap_remove(i);
                continue;
            }
            self.units[i] = u;
            i += 1;
        }
    }

    fn kill(&mut self, s: &mut Sprawl, o: usize, nest: usize) {
        let n = s.orgs.len().max(1) as f32;
        let mid = s.orgs.iter().fold([0.0f32; 2], |m, q| {
            [m[0] + q.pos[0] / n, m[1] + q.pos[1] / n]
        });
        let me = dist(s.orgs[o].pos, mid);
        let closer = s.orgs.iter().filter(|q| dist(q.pos, mid) < me).count();
        s.orgs[o].dead = true;
        self.deaths.push(Death {
            tick: s.tick,
            kind: s.orgs[o].kind,
            p: s.orgs[o].pos,
            nest,
            rank: closer as f32 / n,
        });
        self.scars.push((s.tick, s.orgs[o].pos));
    }

    /// A lab with packs put by sends a killer at marching biters. The pack is spent,
    /// not carried, so it leaves the ledger here.
    fn step_guards(&mut self, s: &mut Sprawl) {
        let dt = 1.0 / TPS as f32;
        if s.research.has(colony::KILLERS)
            && s.tick.is_multiple_of(5 * TPS as u64)
            && self.marching() > 2 * self.guards.len()
            && let Some(l) = s.labs.iter().position(|l| l.bank >= 1 && l.open)
        {
            s.labs[l].bank -= 1;
            s.tally.consumed[Item::Red as usize] += 1;
            let phase = self.rand() * std::f32::consts::TAU;
            self.guards.push(Guard {
                p: s.labs[l].pos,
                life: 120 * TPS as u32,
                phase,
            });
            self.guards_cast += 1;
        }
        let mut i = 0;
        while i < self.guards.len() {
            let p = self.guards[i].p;
            let prey = self
                .units
                .iter()
                .enumerate()
                .filter(|(_, u)| u.doing != Doing::Wait)
                .min_by(|a, b| dist(a.1.p, p).total_cmp(&dist(b.1.p, p)))
                .map(|(j, u)| (j, u.p));
            if let Some((j, q)) = prey {
                let l = dist(q, p).max(0.01);
                if l < 1.0 {
                    self.units.swap_remove(j);
                    self.shot += 1;
                } else {
                    let w = self.rand() - 0.5;
                    let (nx, ny) = ((q[0] - p[0]) / l, (q[1] - p[1]) / l);
                    self.guards[i].p[0] += (nx - ny * w) * 5.0 * dt;
                    self.guards[i].p[1] += (ny + nx * w) * 5.0 * dt;
                }
            }
            self.guards[i].life -= 1;
            if self.guards[i].life == 0 {
                self.guards.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    pub fn marching(&self) -> usize {
        self.units.iter().filter(|u| u.doing != Doing::Wait).count()
    }

    fn step(&mut self, s: &mut Sprawl) {
        if s.tick.is_multiple_of(60) {
            self.absorb(&mut s.pollution);
            let alive: HashSet<u32> = s.orgs.iter().map(|o| o.id).collect();
            self.hurt.retain(|id, d| {
                *d -= HEAL_PER_S;
                *d > 0.0 && alive.contains(id)
            });
            let tick = s.tick;
            self.scars.retain(|(t, _)| tick - t < 60 * TPS as u64);
        }
        if s.tick.is_multiple_of(30) {
            self.step_trail();
            self.step_smell(s);
        }
        self.step_nests();
        self.step_units(s);
        if self.setting.guards {
            self.step_guards(s);
        }
    }
}

impl Sprawl {
    pub fn add_nests(&mut self, setting: Setting, seed: u64) {
        self.biters = Some(Box::new(Biters::new(setting, self.size, seed)));
    }

    pub(super) fn step_biters(&mut self) {
        if let Some(mut b) = self.biters.take() {
            b.step(self);
            self.biters = Some(b);
        }
    }
}

/// Pearson correlation of two equal-length fields, to see if routes last.
pub fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len() as f32;
    let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma) * (x - ma);
        bb += (y - mb) * (y - mb);
    }
    if aa > 0.0 && bb > 0.0 {
        ab / (aa * bb).sqrt()
    } else {
        0.0
    }
}
