//! Diegetic research, off unless `Sprawl::lab` is set. Instead of packs filling a
//! global bar, each pack a lab takes is a roll: it may develop the lab's next tech
//! as genes the lab holds. Those genes leave as cofactors, small bodies that ride
//! the item maps and install themselves in whoever they touch, and carriers shed
//! copies, so a tech spreads through the colony like a plasmid. Cells without it
//! keep the old behaviour. Each roll may also turn the lab rogue: it stops
//! researching, eats whatever comes near, and flips its neighbours too.
//!
//! Every rate here is hand-set except the chance of a success, 1 / the tech's cost,
//! which keeps the expected packs per tech the same as deterministic research.

use serde_json::{Value, json};

use super::colony::{AUTOMATION, KILLERS, LOGISTICS, MINING};
use super::*;

/// What a body carries. Lives on every cell, lab, seed and constructor.
#[derive(Clone, Copy, Default)]
pub struct Genes {
    pub mask: u8,
    pub mining: u8,
    /// Ticks left before a rogue burns out; 0 means healthy.
    pub rogue: u32,
}

impl Genes {
    pub fn has(&self, tech: usize) -> bool {
        self.mask & (1 << tech) != 0
    }
    fn lacks(&self, tech: usize, level: u8) -> bool {
        if tech == MINING {
            self.mining < level
        } else {
            !self.has(tech)
        }
    }
    fn take(&mut self, tech: usize, level: u8) {
        if tech == MINING {
            self.mining = self.mining.max(level);
        } else {
            self.mask |= 1 << tech;
        }
    }
    /// A child gets the genes, not the disease.
    pub fn inherit(&self) -> Self {
        Self { rogue: 0, ..*self }
    }
}

pub struct Cofactor {
    pub p: [f32; 2],
    pub tech: usize,
    pub level: u8,
    ride: (Item, bool),
    life: u32,
    pub phase: f32,
}

pub struct Hunter {
    pub p: [f32; 2],
    /// An org id, or a lab index with `is_lab`.
    target: u32,
    is_lab: bool,
    life: u32,
    pub phase: f32,
}

#[derive(Clone)]
pub struct LabConfig {
    /// Chance per pack that the lab goes rogue.
    pub mutate: f32,
    /// Successes needed per tech, each at stages/cost. 1 is plain geometric.
    pub stages: u32,
    /// Seconds between copies shed by a carrier, on average.
    pub shed: f32,
    pub cofactor_life: f32,
    /// How far a rogue reaches, in tiles, and its chance per second per neighbour.
    pub reach: f32,
    pub infect: f32,
    /// Seconds before a rogue cell or a rogue lab burns out.
    pub cell_life: f32,
    pub lab_life: f32,
    /// Cells can't root within this many tiles of a lab's edge clearance.
    pub moat: f32,
    /// Labs that know phagocytes spend a pack on a hunter for each rogue.
    pub hunt: bool,
}

impl Default for LabConfig {
    fn default() -> Self {
        Self {
            mutate: 0.0,
            stages: 1,
            shed: 60.0,
            cofactor_life: 90.0,
            reach: 5.0,
            infect: 1.0 / 90.0,
            cell_life: 240.0,
            lab_life: 900.0,
            moat: 0.0,
            hunt: false,
        }
    }
}

impl LabConfig {
    /// "mutate=0.001,hunt=1,moat=6"
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for pair in text.split(',').filter(|p| !p.is_empty()) {
            let (key, v) = pair.split_once('=').expect("key=value");
            let f: f32 = v.parse().expect("number");
            match key {
                "mutate" => c.mutate = f,
                "stages" => c.stages = f as u32,
                "shed" => c.shed = f,
                "life" => c.cofactor_life = f,
                "reach" => c.reach = f,
                "infect" => c.infect = f,
                "cell_life" => c.cell_life = f,
                "lab_life" => c.lab_life = f,
                "moat" => c.moat = f,
                "hunt" => c.hunt = f != 0.0,
                _ => panic!("unknown lab setting {key}"),
            }
        }
        c
    }
}

struct Spread {
    tech: usize,
    level: u8,
    found: u64,
    t50: Option<u64>,
    t90: Option<u64>,
}

pub struct LabMode {
    pub cfg: LabConfig,
    pub cofactors: Vec<Cofactor>,
    pub hunters: Vec<Hunter>,
    base_half: f32,
    stage: [u32; TECHS.len()],
    spread: Vec<Spread>,
    /// Packs that went to a healthy lab; `Lab::taken` counts rogue ones too.
    pub useful: u64,
    pub mutations: u32,
    pub mutation_ticks: Vec<u64>,
    pub flipped_cells: u32,
    pub flipped_labs: u32,
    pub burned_cells: u32,
    pub burned_labs: u32,
    pub hunted_cells: u32,
    pub hunted_labs: u32,
    pub eaten: u32,
    /// [t, healthy cells, rogue cells, working labs, rogue labs, useful packs]
    series: Vec<[u64; 6]>,
    rng: [u64; 3],
}

const TECH_ROLL: usize = 0;
const MUT_ROLL: usize = 1;
const MISC_ROLL: usize = 2;
const COFACTORS_PER_TECH: usize = 60;

impl LabMode {
    pub fn new(cfg: LabConfig, seed: u64, half: f32) -> Self {
        // Separate streams, so the same seed rolls the same research luck
        // whatever the mutation rate does to the rest.
        let s = |k: u64| {
            (seed + 1)
                .wrapping_mul(0x9E3779B97F4A7C15)
                .wrapping_add(k * 0xD1B54A32D192ED03)
                | 1
        };
        Self {
            cfg,
            cofactors: vec![],
            hunters: vec![],
            base_half: half,
            stage: [0; TECHS.len()],
            spread: vec![],
            useful: 0,
            mutations: 0,
            mutation_ticks: vec![],
            flipped_cells: 0,
            flipped_labs: 0,
            burned_cells: 0,
            burned_labs: 0,
            hunted_cells: 0,
            hunted_labs: 0,
            eaten: 0,
            series: vec![],
            rng: [s(1), s(2), s(3)],
        }
    }

    fn roll(&mut self, stream: usize) -> f32 {
        let x = &mut self.rng[stream];
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        ((*x >> 40) as u32 as f32) / (1u64 << 24) as f32
    }
}

impl Sprawl {
    /// Turn diegetic research on, for a colony that hasn't started.
    pub fn enable_labs(&mut self, cfg: LabConfig, seed: u64) {
        let half = self.params.half;
        self.lab_mode = Some(Box::new(LabMode::new(cfg, seed, half)));
    }

    /// Can this lab act on a tech? Deterministic research only asks the colony.
    pub fn lab_can(&self, l: usize, tech: usize) -> bool {
        if self.lab_mode.is_none() {
            return self.research.has(tech);
        }
        let g = self.labs[l].genes;
        g.rogue == 0 && self.labs[l].open && g.has(tech)
    }

    /// A lab that does research: the planner needs to know, or it feeds a husk.
    pub fn lab_working(&self, l: usize) -> bool {
        self.lab_mode.is_none() || (self.labs[l].genes.rogue == 0 && self.labs[l].open)
    }

    pub fn lab_moat(&self) -> f32 {
        self.lab_mode.as_ref().map_or(0.0, |m| m.cfg.moat)
    }

    /// Mining research as a factor on one drill.
    pub(super) fn drill_boost(&self, org: usize, colony: f64) -> f64 {
        if self.lab_mode.is_some() {
            1.0 + 0.1 * self.orgs[org].genes.mining as f64
        } else {
            colony
        }
    }

    /// The next thing this lab can work on, and what it costs.
    fn lab_goal(&self, l: usize) -> (usize, u8, u32) {
        let g = self.labs[l].genes;
        let t = (0..TECHS.len())
            .find(|t| *t != MINING && !g.has(*t) && TECHS[*t].after.iter().all(|a| g.has(*a)))
            .unwrap_or(MINING);
        if t == MINING {
            (t, g.mining + 1, TECHS[MINING].cost * (1 + g.mining as u32))
        } else {
            (t, 0, TECHS[t].cost)
        }
    }

    /// A lab took a pack: maybe it develops something, maybe it goes wrong.
    pub(super) fn lab_pack(&mut self, l: usize) {
        let tick = self.tick;
        let (goal, level, cost) = self.lab_goal(l);
        let Some(m) = self.lab_mode.as_mut() else {
            return;
        };
        if self.labs[l].genes.rogue > 0 {
            return;
        }
        m.useful += 1;
        if m.roll(MUT_ROLL) < m.cfg.mutate {
            m.mutations += 1;
            m.mutation_ticks.push(tick);
            self.labs[l].genes.rogue = (m.cfg.lab_life * TPS as f32) as u32;
            return;
        }
        let stages = m.cfg.stages.max(1);
        if m.roll(TECH_ROLL) >= stages as f32 / cost as f32 {
            return;
        }
        m.stage[goal] += 1;
        if m.stage[goal] < stages {
            return;
        }
        m.stage[goal] = 0;
        self.labs[l].genes.take(goal, level);
        let first = if goal == MINING {
            level as u32 > self.research.mining_level
        } else {
            !m.spread.iter().any(|s| s.tech == goal)
        };
        if first {
            m.spread.push(Spread {
                tech: goal,
                level,
                found: tick,
                t50: None,
                t90: None,
            });
            self.research.log.push((tick, goal));
            if goal == MINING {
                self.research.mining_level = level as u32;
            } else if goal != AUTOMATION {
                // Automation counts once it reaches the constructor.
                self.research.done[goal] = true;
            }
            self.research.pick();
        }
        // A pulse of new bodies, so a discovery can be seen leaving the lab.
        let pos = self.labs[l].pos;
        for _ in 0..3 {
            self.shed_cofactor(pos, 2.5, goal, level);
        }
    }

    fn shed_cofactor(&mut self, pos: [f32; 2], r: f32, tech: usize, level: u8) {
        let Some(m) = self.lab_mode.as_mut() else {
            return;
        };
        // Per tech, so an old tech's last stragglers can't crowd out a new one.
        let same = m.cofactors.iter().filter(|c| c.tech == tech).count();
        if same >= COFACTORS_PER_TECH {
            return;
        }
        let a = m.roll(MISC_ROLL) * std::f32::consts::TAU;
        let ride = random_ride(m);
        let life = (m.cfg.cofactor_life * TPS as f32) as u32;
        m.cofactors.push(Cofactor {
            p: [pos[0] + a.cos() * r, pos[1] + a.sin() * r],
            tech,
            level,
            ride,
            life,
            phase: a,
        });
    }

    pub(super) fn step_lab_mode(&mut self) {
        if self.lab_mode.is_none() {
            return;
        }
        self.step_cofactors();
        self.step_hunters();
        if self.tick.is_multiple_of(TPS as u64) {
            self.step_shedding();
            self.step_rogues();
            self.step_logistics();
            self.note_spread();
        }
    }

    /// Cofactors ride the item maps, so they go where the traffic goes.
    fn step_cofactors(&mut self) {
        let dt = 1.0 / TPS as f32;
        let mut m = self.lab_mode.take().unwrap();
        let mut i = 0;
        while i < m.cofactors.len() {
            let c = &m.cofactors[i];
            let (p, tech, level) = (c.p, c.tech, c.level);
            let mut landed = false;
            let mut near: Option<([f32; 2], f32)> = None;
            let mut consider = |q: [f32; 2], reach: f32, sense: f32| -> bool {
                let d = dist(p, q);
                if d < reach {
                    return true;
                }
                if d < sense && near.is_none_or(|n| d < n.1) {
                    near = Some((q, d));
                }
                false
            };
            // Automation is what the constructor needs, wherever it's standing.
            for pl in &mut self.players {
                if pl.genes.lacks(tech, level) {
                    let sense = if tech == AUTOMATION { f32::MAX } else { 6.0 };
                    if consider(pl.p, 1.8, sense) {
                        pl.genes.take(tech, level);
                        landed = true;
                        if tech == AUTOMATION {
                            self.research.done[AUTOMATION] = true;
                            self.research.pick();
                        }
                        break;
                    }
                }
            }
            if !landed {
                for o in &mut self.orgs {
                    if o.genes.rogue == 0 && o.genes.lacks(tech, level) {
                        let reach = KINDS[o.kind].size / 2.0 + 0.5;
                        if consider(o.pos, reach, 6.0) {
                            o.genes.take(tech, level);
                            landed = true;
                            break;
                        }
                    }
                }
            }
            if !landed {
                for l in &mut self.labs {
                    if l.open
                        && l.genes.rogue == 0
                        && l.genes.lacks(tech, level)
                        && consider(l.pos, l.size / 2.0 + 0.5, 6.0)
                    {
                        l.genes.take(tech, level);
                        landed = true;
                        break;
                    }
                }
            }
            let c = &mut m.cofactors[i];
            c.life = c.life.saturating_sub(1);
            if landed || c.life == 0 {
                m.cofactors.swap_remove(i);
                continue;
            }
            let (ride_item, ride_need) = c.ride;
            let flow = match near {
                Some((q, d)) => Some([(q[0] - p[0]) / d, (q[1] - p[1]) / d]),
                None if ride_need => {
                    Self::flow(&self.demand[ride_item as usize], self.w, self.h, p)
                }
                None => Self::flow(&self.supply[ride_item as usize], self.w, self.h, p),
            };
            // Arrived at the end of this map, or none yet: try another.
            if flow.is_none() {
                let ride = random_ride(&mut m);
                m.cofactors[i].ride = ride;
            }
            let roll = m.roll(MISC_ROLL);
            let noise = (roll - 0.5) * std::f32::consts::TAU;
            let tube = self.tube_at(p);
            let cell = self.cell(p);
            let f = flow.unwrap_or([noise.cos(), noise.sin()]);
            let (s, co) = (noise * 0.35).sin_cos();
            let d = [f[0] * co - f[1] * s, f[0] * s + f[1] * co];
            let v = if tech == AUTOMATION {
                PLAYER_REACHES
            } else {
                BELT * speed(&self.params, tube, self.rough[cell])
            };
            let c = &mut m.cofactors[i];
            c.p[0] = (c.p[0] + d[0] * v * dt).clamp(0.5, self.size[0] - 0.5);
            c.p[1] = (c.p[1] + d[1] * v * dt).clamp(0.5, self.size[1] - 0.5);
            i += 1;
        }
        self.lab_mode = Some(m);
    }

    /// Carriers shed copies while somebody still lacks them. Asking whether anyone
    /// does is a shortcut, so that a finished tech doesn't leave pointless bodies
    /// walking around; the copy itself still has to get there.
    fn step_shedding(&mut self) {
        let m = self.lab_mode.as_ref().unwrap();
        let p = 1.0 / m.cfg.shed;
        let everyone = || {
            self.orgs
                .iter()
                .filter(|o| o.genes.rogue == 0)
                .map(|o| o.genes)
                .chain(
                    self.labs
                        .iter()
                        .filter(|l| l.open && l.genes.rogue == 0)
                        .map(|l| l.genes),
                )
                .chain(self.players.iter().map(|q| q.genes))
        };
        let mut lacking = [false; TECHS.len()];
        let mut lowest = u8::MAX;
        for g in everyone() {
            for (t, slot) in lacking.iter_mut().enumerate().take(MINING) {
                *slot |= !g.has(t);
            }
            lowest = lowest.min(g.mining);
        }
        let mut sources: Vec<([f32; 2], f32, Genes)> = self
            .orgs
            .iter()
            .filter(|o| o.genes.rogue == 0)
            .map(|o| (o.pos, KINDS[o.kind].size / 2.0 + 0.5, o.genes))
            .collect();
        sources.extend(
            self.labs
                .iter()
                .filter(|l| l.open && l.genes.rogue == 0)
                .map(|l| (l.pos, l.size / 2.0 + 0.5, l.genes)),
        );
        for (pos, r, g) in sources {
            let m = self.lab_mode.as_mut().unwrap();
            if m.roll(MISC_ROLL) >= p {
                continue;
            }
            let mut choices: Vec<(usize, u8)> = (0..MINING)
                .filter(|t| g.has(*t) && lacking[*t])
                .map(|t| (t, 0))
                .collect();
            if g.mining > lowest {
                choices.push((MINING, g.mining));
            }
            if choices.is_empty() {
                continue;
            }
            let pick = (m.roll(MISC_ROLL) * choices.len() as f32) as usize;
            let (t, level) = choices[pick.min(choices.len() - 1)];
            self.shed_cofactor(pos, r, t, level);
        }
    }

    /// Once a second: rogues eat, reach and burn down.
    fn step_rogues(&mut self) {
        let mut m = self.lab_mode.take().unwrap();
        let tick_s = TPS as u32;
        let reach = m.cfg.reach;
        let cell_life = (m.cfg.cell_life * TPS as f32) as u32;
        let lab_life = (m.cfg.lab_life * TPS as f32) as u32;
        let mut rogues: Vec<([f32; 2], f32)> = vec![];
        for i in 0..self.orgs.len() {
            let o = &mut self.orgs[i];
            if o.genes.rogue == 0 || o.dead {
                continue;
            }
            o.genes.rogue = o.genes.rogue.saturating_sub(tick_s);
            let (pos, size) = (o.pos, KINDS[o.kind].size);
            if o.genes.rogue == 0 {
                // Keep the mark so it reads as rogue until it's gone next tick.
                o.genes.rogue = 1;
                o.dead = true;
                m.burned_cells += 1;
                continue;
            }
            rogues.push((pos, size / 2.0));
        }
        for i in 0..self.labs.len() {
            let l = &mut self.labs[i];
            if l.genes.rogue == 0 || !l.open {
                continue;
            }
            l.genes.rogue = l.genes.rogue.saturating_sub(tick_s);
            let (pos, size) = (l.pos, l.size);
            if l.genes.rogue == 0 {
                // A husk: closed, grey, and it stays there.
                l.genes.rogue = 1;
                l.open = false;
                m.burned_labs += 1;
                continue;
            }
            rogues.push((pos, size / 2.0));
        }
        for (pos, r) in &rogues {
            let (pos, r) = (*pos, *r);
            for it in ITEMS {
                if let Some(j) = self.nearest(pos, r + 0.9, it) {
                    self.motes[j].dead = true;
                    self.tally.consumed[it as usize] += 1;
                    m.eaten += 1;
                    break;
                }
            }
            for o in self.orgs.iter_mut() {
                if o.genes.rogue == 0
                    && !o.dead
                    && dist(o.pos, pos) < reach + r
                    && m.roll(MISC_ROLL) < m.cfg.infect
                {
                    o.genes.rogue = cell_life;
                    o.running = false;
                    m.flipped_cells += 1;
                }
            }
            for l in self.labs.iter_mut() {
                if l.genes.rogue == 0
                    && l.open
                    && dist(l.pos, pos) < reach + r
                    && m.roll(MISC_ROLL) < m.cfg.infect
                {
                    l.genes.rogue = lab_life;
                    m.flipped_labs += 1;
                }
            }
        }
        self.lab_mode = Some(m);
        if self.tick.is_multiple_of(10 * TPS as u64) {
            self.cast_hunters();
        }
    }

    /// One hunter per rogue, from whichever lab knows how and has a pack put by.
    fn cast_hunters(&mut self) {
        if !self.lab_mode.as_ref().unwrap().cfg.hunt {
            return;
        }
        let mut targets: Vec<(u32, bool, [f32; 2])> = self
            .orgs
            .iter()
            .filter(|o| o.genes.rogue > 0 && !o.dead)
            .map(|o| (o.id, false, o.pos))
            .collect();
        targets.extend(
            self.labs
                .iter()
                .enumerate()
                .filter(|(_, l)| l.genes.rogue > 0 && l.open)
                .map(|(i, l)| (i as u32, true, l.pos)),
        );
        for (target, is_lab, pos) in targets {
            let m = self.lab_mode.as_ref().unwrap();
            if m.hunters
                .iter()
                .any(|h| h.target == target && h.is_lab == is_lab)
            {
                continue;
            }
            let lab = (0..self.labs.len())
                .filter(|l| self.lab_can(*l, KILLERS) && self.labs[*l].bank >= 1)
                .min_by(|a, b| {
                    dist(self.labs[*a].pos, pos).total_cmp(&dist(self.labs[*b].pos, pos))
                });
            let Some(lab) = lab else {
                return;
            };
            self.labs[lab].bank -= 1;
            self.tally.consumed[Item::Red as usize] += 1;
            let from = self.labs[lab].pos;
            let m = self.lab_mode.as_mut().unwrap();
            let phase = m.roll(MISC_ROLL) * std::f32::consts::TAU;
            m.hunters.push(Hunter {
                p: from,
                target,
                is_lab,
                life: 120 * TPS as u32,
                phase,
            });
        }
    }

    fn step_hunters(&mut self) {
        let dt = 1.0 / TPS as f32;
        let mut m = self.lab_mode.take().unwrap();
        let mut i = 0;
        while i < m.hunters.len() {
            let (p, target, is_lab) = (m.hunters[i].p, m.hunters[i].target, m.hunters[i].is_lab);
            let goal = if is_lab {
                let l = &self.labs[target as usize];
                (l.genes.rogue > 0 && l.open).then_some((l.pos, l.size / 2.0))
            } else {
                self.orgs
                    .iter()
                    .find(|o| o.id == target && !o.dead)
                    .map(|o| (o.pos, KINDS[o.kind].size / 2.0))
            };
            let h = &mut m.hunters[i];
            h.life = h.life.saturating_sub(1);
            let Some((to, r)) = goal else {
                m.hunters.swap_remove(i);
                continue;
            };
            if h.life == 0 {
                m.hunters.swap_remove(i);
                continue;
            }
            let d = dist(p, to);
            if d < r + 0.4 {
                if is_lab {
                    self.labs[target as usize].open = false;
                    m.hunted_labs += 1;
                } else if let Some(o) = self.orgs.iter_mut().find(|o| o.id == target) {
                    o.dead = true;
                    m.hunted_cells += 1;
                }
                m.hunters.swap_remove(i);
                continue;
            }
            h.p[0] += (to[0] - p[0]) / d * 3.5 * dt;
            h.p[1] += (to[1] - p[1]) / d * 3.5 * dt;
            i += 1;
        }
        self.lab_mode = Some(m);
    }

    /// Items run faster in veins as more of the colony carries logistics. It isn't
    /// per-cell, since veins aren't anyone's, but reaches the deterministic figure
    /// (half x 0.6) when everyone has it.
    fn step_logistics(&mut self) {
        let base = self.lab_mode.as_ref().unwrap().base_half;
        if self.orgs.is_empty() {
            return;
        }
        let n = self.orgs.iter().filter(|o| o.genes.has(LOGISTICS)).count();
        self.params.half = base * (1.0 - 0.4 * n as f32 / self.orgs.len() as f32);
    }

    fn note_spread(&mut self) {
        let tick = self.tick;
        let mut m = self.lab_mode.take().unwrap();
        for s in &mut m.spread {
            if s.t90.is_some() {
                continue;
            }
            // Mining only counts among drills, where it does something.
            let (mut have, mut all) = (0u32, 0u32);
            for o in &self.orgs {
                if o.genes.rogue > 0 || (s.tech == MINING && KINDS[o.kind].class != Class::Drill) {
                    continue;
                }
                all += 1;
                have += !o.genes.lacks(s.tech, s.level) as u32;
            }
            if all < 3 {
                continue;
            }
            let share = have as f32 / all as f32;
            if share >= 0.5 && s.t50.is_none() {
                s.t50 = Some(tick);
            }
            if share >= 0.9 {
                s.t90 = Some(tick);
            }
        }
        if tick.is_multiple_of(60 * TPS as u64) {
            let healthy = self.orgs.iter().filter(|o| o.genes.rogue == 0).count() as u64;
            let rogue_labs = self
                .labs
                .iter()
                .filter(|l| l.open && l.genes.rogue > 0)
                .count();
            let working = self
                .labs
                .iter()
                .filter(|l| l.open && l.genes.rogue == 0)
                .count();
            m.series.push([
                tick / TPS as u64,
                healthy,
                self.orgs.len() as u64 - healthy,
                working as u64,
                rogue_labs as u64,
                m.useful,
            ]);
        }
        self.lab_mode = Some(m);
    }

    /// Everything the run log wants, with times in seconds.
    pub fn lab_json(&self) -> Option<Value> {
        let m = self.lab_mode.as_ref()?;
        let tps = TPS as u64;
        let spread: Vec<Value> = m
            .spread
            .iter()
            .map(|s| {
                json!({"tech": TECHS[s.tech].name, "level": s.level, "found": s.found / tps,
                    "t50": s.t50.map(|t| (t - s.found) / tps), "t90": s.t90.map(|t| (t - s.found) / tps)})
            })
            .collect();
        // Who has what right now, among healthy cells; mining among drills.
        let share = |tech: usize, level: u8| -> f32 {
            let (mut have, mut all) = (0u32, 0u32);
            for o in self.orgs.iter().filter(|o| o.genes.rogue == 0) {
                if tech != MINING || KINDS[o.kind].class == Class::Drill {
                    all += 1;
                    have += !o.genes.lacks(tech, level) as u32;
                }
            }
            have as f32 / all.max(1) as f32
        };
        let now: Vec<Value> = m
            .spread
            .iter()
            .map(|s| json!([TECHS[s.tech].name, s.level, share(s.tech, s.level)]))
            .collect();
        Some(json!({
            "share_now": now,
            "useful": m.useful, "mutations": m.mutations,
            "mutation_t": m.mutation_ticks.iter().map(|t| t / tps).collect::<Vec<_>>(),
            "flipped_cells": m.flipped_cells, "flipped_labs": m.flipped_labs,
            "burned_cells": m.burned_cells, "burned_labs": m.burned_labs,
            "hunted_cells": m.hunted_cells, "hunted_labs": m.hunted_labs,
            "eaten": m.eaten, "cofactors": m.cofactors.len(), "automation_reached": self.research.has(AUTOMATION),
            "spread": spread, "series": m.series,
        }))
    }

    /// One line for a video's corner.
    pub fn lab_hud(&self) -> Option<String> {
        let m = self.lab_mode.as_ref()?;
        let rogue = self.orgs.iter().filter(|o| o.genes.rogue > 0).count();
        let rl = self
            .labs
            .iter()
            .filter(|l| l.open && l.genes.rogue > 0)
            .count();
        let husks = self.labs.iter().filter(|l| !l.open).count();
        let top = self.orgs.iter().map(|o| o.genes.mining).max().unwrap_or(0);
        let n = self
            .orgs
            .iter()
            .filter(|o| KINDS[o.kind].class == Class::Drill)
            .count();
        let got = self
            .orgs
            .iter()
            .filter(|o| KINDS[o.kind].class == Class::Drill && o.genes.mining == top && top > 0)
            .count();
        Some(format!(
            "ROGUE CELLS={rogue} LABS={rl} HUSKS={husks} MUTATIONS={} LOST={} COFACTORS={} MINING L{top} ON {got}/{n} DRILLS",
            m.mutations,
            m.burned_cells + m.hunted_cells,
            m.cofactors.len()
        ))
    }
}

/// How fast a cofactor heads for the constructor, a little under its walking speed.
const PLAYER_REACHES: f32 = 4.0;

fn random_ride(m: &mut LabMode) -> (Item, bool) {
    let i = (m.roll(MISC_ROLL) * N_ITEMS as f32) as usize;
    (ITEMS[i.min(N_ITEMS - 1)], m.roll(MISC_ROLL) < 0.5)
}
