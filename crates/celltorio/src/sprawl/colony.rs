//! What sits above the machines: research, labs that cast spores and killers, and
//! the mobile constructor cell. Nothing here knows how a player decides anything;
//! brains live outside the sim and only send `Orders`.

use std::collections::VecDeque;

use super::*;

pub const AUTOMATION: usize = 0;
pub const SPORES: usize = 1;
pub const KILLERS: usize = 2;
pub const LOGISTICS: usize = 3;
pub const MINING: usize = 4;

pub struct Tech {
    pub name: &'static str,
    pub cost: u32,
    pub after: &'static [usize],
    pub says: &'static str,
}

/// Red science only, so costs follow the Factorio early game where it has an
/// equivalent. The last one repeats, so labs always have a use for packs.
pub static TECHS: [Tech; 5] = [
    Tech {
        name: "automation",
        cost: 10,
        after: &[],
        says: "gear and science cells",
    },
    Tech {
        name: "spore casting",
        cost: 30,
        after: &[AUTOMATION],
        says: "labs cast spores where something is short",
    },
    Tech {
        name: "phagocytes",
        cost: 50,
        after: &[SPORES],
        says: "labs cast killers at wasteful cells",
    },
    Tech {
        name: "logistics",
        cost: 40,
        after: &[AUTOMATION],
        says: "items run faster in veins",
    },
    Tech {
        name: "mining speed",
        cost: 100,
        after: &[LOGISTICS],
        says: "drills 10% faster, repeatable",
    },
];

pub struct Research {
    /// Off in the old gardens, where a lab is only a sink.
    pub on: bool,
    pub done: [bool; TECHS.len()],
    pub at: usize,
    pub packs: u32,
    pub mining_level: u32,
    /// (tick, tech) in the order they finished.
    pub log: Vec<(u64, usize)>,
}

impl Research {
    pub fn off() -> Self {
        let mut done = [false; TECHS.len()];
        done[AUTOMATION] = true;
        Self {
            on: false,
            done,
            at: MINING,
            packs: 0,
            mining_level: 0,
            log: vec![],
        }
    }
    pub fn fresh() -> Self {
        Self {
            on: true,
            done: [false; TECHS.len()],
            at: AUTOMATION,
            packs: 0,
            mining_level: 0,
            log: vec![],
        }
    }
    pub fn has(&self, tech: usize) -> bool {
        self.done[tech]
    }
    pub fn cost(&self) -> u32 {
        if self.at == MINING {
            TECHS[MINING].cost * (1 + self.mining_level)
        } else {
            TECHS[self.at].cost
        }
    }
    pub(super) fn pick(&mut self) {
        self.at = (0..TECHS.len())
            .find(|t| !self.done[*t] && TECHS[*t].after.iter().all(|a| self.done[*a]))
            .unwrap_or(MINING);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Craft {
    Gear,
    Science,
    Spore(usize, [f32; 2]),
    Lab([f32; 2]),
    Pit([f32; 2]),
}

pub const LAB_COST: &[(Item, u32)] = &[(Item::Gear, 5), (Item::CopperPlate, 5)];

impl Craft {
    pub fn cost(&self) -> &'static [(Item, u32)] {
        match self {
            Craft::Gear => GEAR.inputs,
            Craft::Science => RED_SCIENCE.inputs,
            Craft::Spore(k, _) => KINDS[*k].cost,
            Craft::Lab(_) => LAB_COST,
            Craft::Pit(_) => slag::PIT_COST,
        }
    }
    fn seconds(&self) -> f32 {
        match self {
            Craft::Gear => 0.5,
            Craft::Science => 5.0,
            Craft::Spore(..) => 2.0,
            Craft::Lab(_) => 4.0,
            Craft::Pit(_) => 2.0,
        }
    }
}

/// All a brain can do to its cell.
#[derive(Default, Clone)]
pub struct Orders {
    pub go: Option<[f32; 2]>,
    pub mine: Option<Item>,
    pub wants: Stock,
    pub craft: Vec<Craft>,
    pub drop: Vec<(Item, u32)>,
    /// A route to pay for and lay.
    pub lay: Option<belts::Route>,
}

pub struct Player {
    pub p: [f32; 2],
    pub v: [f32; 2],
    pub inv: Stock,
    pub wants: Stock,
    pub go: Option<[f32; 2]>,
    pub mine: Option<Item>,
    pub mining: bool,
    mine_t: u32,
    pub craft: VecDeque<Craft>,
    craft_t: f32,
    drop: VecDeque<Item>,
    drop_t: u32,
    mouth: u32,
    pub phase: f32,
    pub label: &'static str,
    pub genes: labs::Genes,
}

const PLAYER_SPEED: f32 = 5.0;
/// A character mines at 0.5, so two seconds an ore.
const MINE_TICKS: u32 = 120;
const SPORE_PACKS: u32 = 2;

pub struct Killer {
    pub p: [f32; 2],
    pub target: u32,
    pub eaten: u32,
    pub cargo: u32,
    pub life: u32,
    pub phase: f32,
}

impl Sprawl {
    pub fn add_player(&mut self, p: [f32; 2], label: &'static str) -> usize {
        let phase = self.rand() * std::f32::consts::TAU;
        self.players.push(Player {
            p,
            v: [0.0; 2],
            inv: [0; N_ITEMS],
            wants: [0; N_ITEMS],
            go: None,
            mine: None,
            mining: false,
            mine_t: 0,
            craft: VecDeque::new(),
            craft_t: 0.0,
            drop: VecDeque::new(),
            drop_t: 0,
            mouth: 0,
            phase,
            label,
            genes: labs::Genes::default(),
        });
        self.players.len() - 1
    }

    /// Crafts join the queue, the rest replaces what the cell was doing.
    pub fn command(&mut self, i: usize, o: &Orders) {
        let p = &mut self.players[i];
        p.go = o.go;
        p.mine = o.mine;
        p.wants = o.wants;
        p.craft.extend(o.craft.iter().copied());
        for (it, n) in &o.drop {
            let have = p.inv[*it as usize];
            let queued = p.drop.iter().filter(|d| *d == it).count() as u32;
            for _ in 0..(*n).min(have.saturating_sub(queued)) {
                p.drop.push_back(*it);
            }
        }
        if let Some(r) = &o.lay {
            self.lay_route(i, r);
        }
    }

    pub(super) fn step_players(&mut self) {
        for i in 0..self.players.len() {
            let dt = 1.0 / TPS as f32;
            let p = &mut self.players[i];
            let mut target = [0.0f32; 2];
            if let Some(go) = p.go {
                let d = [go[0] - p.p[0], go[1] - p.p[1]];
                let l = d[0].hypot(d[1]);
                if l > 0.4 {
                    let s = (l / 0.8).min(1.0) * PLAYER_SPEED;
                    target = [d[0] / l * s, d[1] / l * s];
                }
            }
            p.v[0] += (target[0] - p.v[0]) * 0.12;
            p.v[1] += (target[1] - p.v[1]) * 0.12;
            p.p[0] = (p.p[0] + p.v[0] * dt).clamp(0.5, self.size[0] - 0.5);
            p.p[1] = (p.p[1] + p.v[1] * dt).clamp(0.5, self.size[1] - 0.5);
            let (pos, mine, still) = (p.p, p.mine, p.v[0].hypot(p.v[1]) < 0.4);

            // By hand from the ground, while standing on the right ore.
            let mut mining = false;
            if let Some(it) = mine
                && still
                && let Some(q) = self
                    .patches
                    .iter()
                    .position(|q| q.item == it && q.amount > 0 && dist(q.pos, pos) < q.radius)
            {
                mining = true;
                let p = &mut self.players[i];
                p.mine_t += 1;
                if p.mine_t >= MINE_TICKS {
                    p.mine_t = 0;
                    p.inv[it as usize] += 1;
                    self.patches[q].amount -= 1;
                    self.tally.created[it as usize] += 1;
                }
            }
            self.players[i].mining = mining;

            // A mouth that takes what the cell has asked for.
            if self.players[i].mouth > 0 {
                self.players[i].mouth -= 1;
            } else {
                for it in ITEMS {
                    if self.players[i].wants[it as usize] > 0
                        && let Some(j) = self.nearest(pos, 1.8, it)
                    {
                        self.motes[j].dead = true;
                        let p = &mut self.players[i];
                        p.inv[it as usize] += 1;
                        p.wants[it as usize] -= 1;
                        p.mouth = 6;
                        break;
                    }
                }
            }

            // Spit what it was told to hand over.
            if self.players[i].drop_t > 0 {
                self.players[i].drop_t -= 1;
            } else if let Some(it) = self.players[i].drop.pop_front()
                && self.players[i].inv[it as usize] > 0
            {
                self.players[i].inv[it as usize] -= 1;
                self.players[i].drop_t = 12;
                let a = self.rand() * std::f32::consts::TAU;
                self.spawn_mote([pos[0] + a.cos() * 1.4, pos[1] + a.sin() * 1.4], it);
            }
            self.step_craft(i, dt);
        }
    }

    fn step_craft(&mut self, i: usize, dt: f32) {
        let p = &mut self.players[i];
        let Some(job) = p.craft.front().copied() else {
            return;
        };
        if job.cost().iter().any(|(it, n)| p.inv[*it as usize] < *n) {
            p.craft.pop_front();
            p.craft_t = 0.0;
            return;
        }
        p.craft_t += dt;
        if p.craft_t < job.seconds() {
            return;
        }
        p.craft_t = 0.0;
        p.craft.pop_front();
        let pos = p.p;
        let mut cargo = [0; N_ITEMS];
        for (it, n) in job.cost() {
            p.inv[*it as usize] -= *n;
            cargo[*it as usize] = *n;
        }
        match job {
            Craft::Gear | Craft::Science => {
                let r = if job == Craft::Gear {
                    &GEAR
                } else {
                    &RED_SCIENCE
                };
                p.inv[r.output.0 as usize] += r.output.1;
                for (it, n) in r.inputs {
                    self.tally.consumed[*it as usize] += *n;
                }
                self.tally.created[r.output.0 as usize] += r.output.1;
            }
            Craft::Spore(kind, to) => {
                self.lay_seed(kind, pos, cargo);
                let seed = self.seeds.last_mut().unwrap();
                seed.stage = Stage::Fly(to);
                seed.genes = self.players[i].genes.inherit();
            }
            Craft::Lab(at) => {
                for (it, n) in LAB_COST {
                    self.tally.consumed[*it as usize] += *n;
                }
                let every = self.lab_every;
                let lab = self.lab(at, every);
                self.labs[lab].genes = self.players[i].genes.inherit();
            }
            Craft::Pit(at) => {
                for (it, n) in slag::PIT_COST {
                    self.tally.consumed[*it as usize] += *n;
                }
                self.pits.push(Pit {
                    pos: at,
                    held: 0,
                    cool: 0,
                });
            }
        }
    }

    /// One pack counted towards whatever is being researched.
    pub(super) fn add_pack(&mut self) {
        let r = &mut self.research;
        if !r.on {
            return;
        }
        r.packs += 1;
        if r.packs < r.cost() {
            return;
        }
        r.packs = 0;
        r.log.push((self.tick, r.at));
        if r.at == MINING {
            r.mining_level += 1;
        } else {
            r.done[r.at] = true;
        }
        if r.at == LOGISTICS {
            self.params.half *= 0.6;
        }
        self.research.pick();
    }

    /// Mining research as a factor on drill speed.
    pub(super) fn mining_boost(&self) -> f64 {
        1.0 + 0.1 * self.research.mining_level as f64
    }

    pub fn kind_open(&self, kind: usize) -> bool {
        KINDS[kind].class != Class::Assembler || self.research.has(AUTOMATION)
    }

    /// Who is going short of this item right now, among cells old enough to have
    /// had a chance, and labs with nothing to do.
    pub(super) fn hungry(&self, item: Item) -> usize {
        let tps = TPS as u32;
        let mut n = self
            .orgs
            .iter()
            .filter(|o| {
                o.age > 30 * tps
                    && (o
                        .k()
                        .recipe
                        .inputs
                        .iter()
                        .any(|(it, need)| *it == item && o.input[item as usize] < *need)
                        || (item == Item::Coal && o.burns_fuel() && o.fuel == 0 && o.energy <= 0.0))
            })
            .count();
        if item == Item::Red {
            let quiet = 30 * TPS as u64;
            n += self
                .labs
                .iter()
                .filter(|l| l.open && self.tick.saturating_sub(l.last_taken) > quiet)
                .count();
        }
        n
    }

    /// The kind whose product is most wanted per cell already making it.
    pub fn shortage(&self) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        for (kind, k) in KINDS.iter().enumerate() {
            if !self.kind_open(kind) {
                continue;
            }
            let item = k.recipe.output.0;
            let mut hungry = self.hungry(item) as f32;
            let rule = self.params.short_rule;
            if rule == 1 || rule == 2 {
                hungry -= self.motes.iter().filter(|m| m.item == item).count() as f32;
            }
            if hungry < 1.0 {
                continue;
            }
            // A maker standing idle wants inputs, not company.
            if rule >= 2 {
                let (mut sum, mut n) = (0.0, 0.0);
                for o in self.orgs.iter().filter(|o| o.kind == kind) {
                    if o.status != Status::Depleted {
                        sum += o.util;
                        n += 1.0;
                    }
                }
                let busy = if rule == 3 { 0.75 } else { 0.6 };
                if n > 0.0 && sum / n < busy {
                    continue;
                }
            }
            let making = self.orgs.iter().filter(|o| o.kind == kind).count()
                + self.seeds.iter().filter(|s| s.kind == kind).count();
            let score = hungry / (1.0 + making as f32);
            if score >= 0.5 && best.is_none_or(|b| score > b.0) {
                best = Some((score, kind));
            }
        }
        best.map(|b| b.1)
    }

    /// Where a spore of this kind should head first: a thinly worked patch, or
    /// somewhere between who makes its inputs. It finishes the search on foot.
    pub fn site_for(&self, kind: usize) -> [f32; 2] {
        let k = &KINDS[kind];
        if k.class == Class::Drill {
            let item = k.recipe.output.0;
            return self
                .patches
                .iter()
                .filter(|q| q.item == item && q.amount > 0)
                .min_by_key(|q| {
                    self.orgs
                        .iter()
                        .filter(|o| o.kind == kind && dist(o.pos, q.pos) < q.radius * 1.3)
                        .count()
                })
                .map_or(self.size.map(|v| v / 2.0), |q| q.pos);
        }
        let mut sum = [0.0f32; 2];
        let mut n = 0.0;
        for (it, _) in k.recipe.inputs {
            let near = self
                .orgs
                .iter()
                .filter(|o| o.k().recipe.output.0 == *it)
                .map(|o| o.pos)
                .reduce(|a, b| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]);
            if let Some(p) = near {
                sum[0] += p[0];
                sum[1] += p[1];
                n += 1.0;
            }
        }
        if n > 0.0 {
            [sum[0] / n, sum[1] / n]
        } else {
            self.size.map(|v| v / 2.0)
        }
    }

    pub(super) fn step_casting(&mut self) {
        let tick = self.tick;
        if self.research.has(SPORES) && tick.is_multiple_of(20 * TPS as u64) {
            for l in 0..self.labs.len() {
                if self.labs[l].bank < SPORE_PACKS || !self.labs[l].open || !self.lab_can(l, SPORES)
                {
                    continue;
                }
                let Some(kind) = self.shortage() else {
                    break;
                };
                let mut to = self.site_for(kind);
                to[0] += (self.rand() - 0.5) * 12.0;
                to[1] += (self.rand() - 0.5) * 12.0;
                to[0] = to[0].clamp(2.0, self.size[0] - 2.0);
                to[1] = to[1].clamp(2.0, self.size[1] - 2.0);
                self.labs[l].bank -= SPORE_PACKS;
                let mut cargo = [0; N_ITEMS];
                cargo[Item::Red as usize] = SPORE_PACKS;
                self.lay_seed(kind, self.labs[l].pos, cargo);
                let seed = self.seeds.last_mut().unwrap();
                seed.stage = Stage::Fly(to);
                seed.genes = self.labs[l].genes.inherit();
                self.casts[kind] += 1;
            }
        }
        if self.research.has(KILLERS) && tick.is_multiple_of(30 * TPS as u64) {
            self.cast_killers();
        }
        self.step_killers();
    }

    /// The item being wasted fastest picks the target: whichever maker of it does
    /// least, unless it's the last of its kind or many are still going without.
    fn cast_killers(&mut self) {
        let waste: Vec<u32> = (0..N_ITEMS)
            .map(|i| self.tally.rotted[i] - self.rot_seen[i])
            .collect();
        self.rot_seen = self.tally.rotted;
        let (item, most) = waste
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| **v)
            .map(|(i, v)| (ITEMS[i], *v))
            .unwrap();
        if most < self.params.waste_per_30s {
            return;
        }
        let makers: Vec<&Org> = self
            .orgs
            .iter()
            .filter(|o| o.k().recipe.output.0 == item)
            .collect();
        if makers.len() < 2 || self.hungry(item) * 4 > makers.len() {
            return;
        }
        let tps = TPS as u32;
        let target = makers
            .iter()
            .filter(|o| o.age > 240 * tps && self.killers.iter().all(|k| k.target != o.id))
            .min_by(|a, b| a.util.total_cmp(&b.util))
            .map(|o| o.id);
        let Some(target) = target else {
            return;
        };
        let Some(l) = (0..self.labs.len())
            .find(|l| self.labs[*l].bank >= 1 && self.labs[*l].open && self.lab_can(*l, KILLERS))
        else {
            return;
        };
        self.labs[l].bank -= 1;
        let phase = self.rand() * std::f32::consts::TAU;
        self.killers.push(Killer {
            p: self.labs[l].pos,
            target,
            eaten: 0,
            cargo: 1,
            life: 120 * tps,
            phase,
        });
    }

    fn step_killers(&mut self) {
        let dt = 1.0 / TPS as f32;
        let mut i = 0;
        while i < self.killers.len() {
            let (p, target) = (self.killers[i].p, self.killers[i].target);
            let org = self.orgs.iter().position(|o| o.id == target);
            let mut finished = org.is_none();
            if let Some(o) = org {
                let d = [self.orgs[o].pos[0] - p[0], self.orgs[o].pos[1] - p[1]];
                let l = d[0].hypot(d[1]);
                if l < self.orgs[o].k().size / 2.0 + 0.4 {
                    self.orgs[o].dead = true;
                    self.tally.deaths_killed[self.orgs[o].kind] += 1;
                    finished = true;
                } else {
                    let w = self.rand() - 0.5;
                    let (nx, ny) = (d[0] / l, d[1] / l);
                    let k = &mut self.killers[i];
                    k.p[0] += (nx - ny * w) * 3.5 * dt;
                    k.p[1] += (ny + nx * w) * 3.5 * dt;
                }
            }
            // It eats whatever has been lying around on its way.
            let at = self.killers[i].p;
            for it in ITEMS {
                if let Some(j) = self.nearest(at, 1.2, it)
                    && self.motes[j].idle > 180
                {
                    self.motes[j].dead = true;
                    self.tally.rotted[it as usize] += 1;
                    self.rot_seen[it as usize] += 1;
                    self.killers[i].eaten += 1;
                }
            }
            let k = &mut self.killers[i];
            k.life = k.life.saturating_sub(1);
            if finished || k.life == 0 {
                let (at, cargo) = (k.p, k.cargo);
                self.killers.swap_remove(i);
                for _ in 0..cargo {
                    self.spawn_mote(at, Item::Red);
                }
                continue;
            }
            i += 1;
        }
    }
}
