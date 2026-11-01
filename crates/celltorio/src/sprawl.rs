//! The same production chain with nothing placed. Machines arrive as seeds that
//! wander, settle where their inputs are and put down roots. They bud when they
//! hold a surplus and die when starved or clogged.
//!
//! Items walk by themselves down a live map of who is hungry, so a stale trail
//! can't misroute them. The map is an eikonal solve over the ground, where tube is
//! fast and bare earth is slow, so items prefer existing veins and flows merge.
//! Flow thickens tube, stuck items push it towards their destination, tips explore
//! ahead of any flow, and idle tube fades.

use crate::{
    COPPER_PLATE, Class, Field, GEAR, IRON_PLATE, ITEMS, Item, MINE_COAL, MINE_COPPER, MINE_IRON,
    N_ITEMS, RED_SCIENCE, Recipe, Status, Stock, TPS,
};

pub mod belts;
pub mod biters;
pub mod colony;
pub mod fixture;
pub mod labs;
pub mod slag;
pub use colony::{Craft, Killer, Orders, Player, Research, TECHS};
pub use slag::Pit;

pub const CELL: f32 = 0.5;
const COAL_J: f64 = 4e6;
/// Yellow belt speed, tiles per second.
const BELT: f32 = 1.875;
/// An inserter's swing: one item in or out of a mouth.
const MOUTH: u32 = 72;
/// A thrown spore, tiles per second.
const FLY: f32 = 14.0;
/// Traffic kept per half second, about a ten second memory, and what a steady
/// occupant has to add per tick for the field to read as items per cell.
const TRAFFIC_KEEP: f32 = 0.95;
const TRAFFIC_KEEP_INV: f32 = 1.0 - TRAFFIC_KEEP;

pub struct Kind {
    pub recipe: &'static Recipe,
    pub class: Class,
    pub speed: f64,
    pub size: f32,
    pub watts: f64,
    pub emit_per_min: f64,
    /// What a bud has to carry away; returned to the ground when it dies.
    pub cost: &'static [(Item, u32)],
}

pub static KINDS: [Kind; 7] = [
    Kind {
        recipe: &MINE_COAL,
        class: Class::Drill,
        speed: 0.25,
        size: 2.0,
        watts: 150e3,
        emit_per_min: 10.0,
        cost: &[(Item::Coal, 5)],
    },
    Kind {
        recipe: &MINE_IRON,
        class: Class::Drill,
        speed: 0.25,
        size: 2.0,
        watts: 150e3,
        emit_per_min: 10.0,
        cost: &[(Item::IronOre, 5)],
    },
    Kind {
        recipe: &MINE_COPPER,
        class: Class::Drill,
        speed: 0.25,
        size: 2.0,
        watts: 150e3,
        emit_per_min: 10.0,
        cost: &[(Item::CopperOre, 5)],
    },
    Kind {
        recipe: &IRON_PLATE,
        class: Class::Furnace,
        speed: 1.0,
        size: 2.0,
        watts: 90e3,
        emit_per_min: 2.0,
        cost: &[(Item::IronOre, 4)],
    },
    Kind {
        recipe: &COPPER_PLATE,
        class: Class::Furnace,
        speed: 1.0,
        size: 2.0,
        watts: 90e3,
        emit_per_min: 2.0,
        cost: &[(Item::CopperOre, 4)],
    },
    Kind {
        recipe: &GEAR,
        class: Class::Assembler,
        speed: 0.5,
        size: 3.0,
        watts: 0.0,
        emit_per_min: 4.0,
        cost: &[(Item::IronPlate, 4)],
    },
    Kind {
        recipe: &RED_SCIENCE,
        class: Class::Assembler,
        speed: 0.5,
        size: 3.0,
        watts: 0.0,
        emit_per_min: 4.0,
        cost: &[(Item::CopperPlate, 2), (Item::Gear, 2)],
    },
];

pub type Stock32 = [f32; N_ITEMS];

#[derive(Clone)]
pub struct Params {
    /// Fraction of ground speed relative to a full tube.
    pub ground: f32,
    /// Tube level where an item gets half the speed gain.
    pub half: f32,
    /// Tube gained per item per tick.
    pub deposit: f32,
    /// Fraction of tube lost per second of no use.
    pub decay: f32,
    /// Tube lost per second whatever its size.
    pub decay_flat: f32,
    pub tube_max: f32,
    pub blur: f32,
    pub tips_max: usize,
    pub tip_speed: f32,
    pub tip_lay: f32,
    /// Seconds in a row before a machine dies.
    pub clog_die: u32,
    pub starve_die: u32,
    /// Seconds a new machine may stand idle before starving counts.
    pub grace: u32,
    pub bud_every: u32,
    pub kin_radius: f32,
    /// Unused items per taker above which nobody making them buds.
    pub glut: usize,
    pub kin_max: usize,
    pub machines_max: usize,
    /// Seconds of crawling a seed can afford.
    pub seed_fuel: f32,
    pub seed_speed: f32,
    pub cure: u32,
    pub rot: u32,
    pub rot_age: u32,
    /// How much another item's stream slows a route through it.
    pub crowd: f32,
    /// How much an item's own stream speeds a route along it.
    pub stick: f32,
    /// How hard an item is pulled to the middle of a vein.
    pub ridge: f32,
    /// Closest two items get, of the same kind and of different kinds.
    pub gap_own: f32,
    pub gap_other: f32,
    /// Items rotting per 30 s that make a lab act.
    pub waste_per_30s: u32,
    /// Items per cell that count as a full lane.
    pub lane: f32,
    /// Of what a queue feeds a machine, one in this many is saved towards a bud.
    pub save_every: u32,
    /// A drill keeps one output in this many towards a bud.
    pub drill_keep: u32,
    /// Chance per tick that a tip forks.
    pub tip_fork: f32,
    /// Travel time in seconds at which a site scores a half.
    pub site_t: f32,
    /// Items of one kind a machine's mouth tolerates close by before it holds its
    /// output, so a full vein stops the machine behind it.
    pub mouth: usize,
    /// Items of one kind a full vein holds per cell, or 0 for no limit. Bare ground
    /// holds one.
    pub cap: f32,
    /// What counts as a shortage. 0: any hungry taker. 1: takers beyond the items
    /// already on their way. 2: and the existing makers must be busy. 3: any hungry
    /// taker, while the makers are flat out.
    pub short_rule: u32,
    /// How busy a machine has to have been lately before it may bud.
    pub bud_util: f32,
    /// Plates per slag, or 0 for smelting that leaves nothing behind.
    pub slag_every: u32,
}

impl Params {
    /// What the search in `tune` settled on for frontier colonies, rounded. Faster
    /// budding, earlier drills and fewer waiting items, with the traffic memory that
    /// was meant to make lanes nearly off. The README has how far to trust each one.
    pub fn tuned() -> Self {
        Self {
            ground: 0.19,
            half: 0.14,
            deposit: 0.0016,
            decay: 0.0087,
            decay_flat: 0.0009,
            tube_max: 1.8,
            blur: 0.0115,
            tips_max: 102,
            tip_lay: 0.015,
            tip_fork: 0.0052,
            clog_die: 76,
            starve_die: 169,
            grace: 262,
            bud_every: 42,
            kin_radius: 11.3,
            glut: 2,
            kin_max: 9,
            seed_fuel: 144.0,
            rot: 256,
            crowd: 2.6,
            stick: 0.12,
            ridge: 0.08,
            gap_own: 0.36,
            gap_other: 0.38,
            lane: 0.22,
            save_every: 3,
            drill_keep: 5,
            site_t: 40.0,
            waste_per_30s: 14,
            ..Self::default()
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Self {
            ground: 0.14,
            half: 0.12,
            deposit: 0.001,
            decay: 0.0065,
            decay_flat: 0.0015,
            tube_max: 1.5,
            blur: 0.012,
            tips_max: 90,
            tip_speed: 1.1,
            tip_lay: 0.009,
            clog_die: 90,
            starve_die: 150,
            grace: 240,
            bud_every: 90,
            kin_radius: 11.0,
            glut: 6,
            kin_max: 8,
            machines_max: 400,
            seed_fuel: 120.0,
            seed_speed: 0.9,
            cure: 4,
            rot: 150,
            rot_age: 900,
            crowd: 3.0,
            stick: 0.5,
            ridge: 0.25,
            gap_own: 0.3,
            gap_other: 0.42,
            waste_per_30s: 15,
            lane: 0.25,
            save_every: 3,
            drill_keep: 4,
            tip_fork: 0.0035,
            site_t: 25.0,
            mouth: usize::MAX,
            cap: 0.0,
            short_rule: 0,
            bud_util: 0.0,
            slag_every: 0,
        }
    }
}

pub struct Patch {
    pub pos: [f32; 2],
    pub radius: f32,
    pub item: Item,
    pub amount: u32,
    pub start: u32,
}

#[derive(Clone, Copy)]
pub struct Mote {
    pub p: [f32; 2],
    pub item: Item,
    pub idle: u32,
    pub age: u32,
    pub dead: bool,
}

pub struct Root {
    pub path: Vec<[f32; 2]>,
    pub width: f32,
}

pub struct Org {
    pub id: u32,
    /// Smoothed share of its time spent working.
    pub util: f32,
    pub kind: usize,
    pub pos: [f32; 2],
    pub input: Stock,
    pub output: u32,
    /// Slag waiting to leave. A furnace holding too much stops.
    pub slag: u32,
    pub fuel: u32,
    pub energy: f64,
    pub progress: f64,
    pub running: bool,
    pub status: Status,
    /// What it's made of, and the surplus it's saving towards a bud.
    pub body: Stock,
    pub larder: Stock,
    pub mouths: [u32; 3],
    pub spit: u32,
    pub age: u32,
    pub clog: u32,
    pub starve: u32,
    pub since_bud: u32,
    pub batches: u32,
    pub taken: u32,
    pub fired: u64,
    pub last_fired: u64,
    pub patch: Option<usize>,
    pub phase: f32,
    pub roots: Vec<Root>,
    pub dead: bool,
    pub genes: labs::Genes,
}

impl Org {
    pub fn k(&self) -> &'static Kind {
        &KINDS[self.kind]
    }
    pub fn fraction(&self) -> f32 {
        (self.progress / (self.k().recipe.seconds * TPS)) as f32
    }
    fn input_limit(&self, item: Item) -> u32 {
        self.k()
            .recipe
            .inputs
            .iter()
            .find(|(i, _)| *i == item)
            .map_or(0, |(_, n)| 2 * n)
    }
    fn output_limit(&self) -> u32 {
        match self.k().class {
            Class::Furnace => 12,
            Class::Assembler => 4,
            Class::Drill => 4,
        }
    }
    fn larder_wants(&self, item: Item) -> bool {
        self.k()
            .cost
            .iter()
            .any(|(i, n)| *i == item && self.larder[item as usize] < *n)
    }
    fn larder_full(&self) -> bool {
        self.k()
            .cost
            .iter()
            .all(|(i, n)| self.larder[*i as usize] >= *n)
    }
    fn burns(&self) -> bool {
        self.k().watts > 0.0
    }
    pub fn burns_fuel(&self) -> bool {
        self.burns()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Crawl,
    Cure(u32),
    Fly([f32; 2]),
}

pub struct Seed {
    pub kind: usize,
    pub p: [f32; 2],
    pub v: [f32; 2],
    pub fuel: f32,
    pub cargo: Stock,
    pub stage: Stage,
    pub phase: f32,
    pub genes: labs::Genes,
}

pub struct Tip {
    pub p: [f32; 2],
    pub h: [f32; 2],
    pub item: Item,
    /// Towards who wants the item, or back towards who makes it.
    pub to_demand: bool,
    pub life: u32,
}

pub struct Lab {
    pub pos: [f32; 2],
    pub size: f32,
    pub open: bool,
    /// Ticks between packs taken.
    pub every: u32,
    pub cool: u32,
    pub taken: u64,
    pub last_taken: u64,
    /// Packs put by for casting.
    pub bank: u32,
    pub genes: labs::Genes,
}

/// A travel-time map to everyone wanting or making one item. `T` is infinite
/// where nothing can be reached yet; `dir` points downhill.
pub struct Map {
    pub t: Vec<f32>,
    pub dir: Vec<[f32; 2]>,
    pub live: bool,
}

impl Map {
    fn new(n: usize) -> Self {
        Self {
            t: vec![f32::INFINITY; n],
            dir: vec![[0.0; 2]; n],
            live: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Lanes {
    pub purity: f32,
    pub alongside: f32,
    pub overlap: f32,
}

#[derive(Default, Clone)]
pub struct Tally {
    pub created: Stock,
    pub consumed: Stock,
    pub rotted: Stock,
    pub births: [u32; 7],
    pub deaths_clog: [u32; 7],
    pub deaths_starve: [u32; 7],
    pub deaths_empty: [u32; 7],
    pub seeds_lost: [u32; 7],
    pub deaths_killed: [u32; 7],
}

pub struct Sprawl {
    pub size: [f32; 2],
    pub w: usize,
    pub h: usize,
    pub tick: u64,
    pub params: Params,
    pub tube: Vec<f32>,
    pub tint: Vec<[f32; 3]>,
    /// Recent items per cell, one column per item: the streams, as routing sees them.
    pub traffic: Vec<Stock32>,
    pub rough: Vec<f32>,
    pub occ: Vec<u32>,
    pub demand: Vec<Map>,
    pub supply: Vec<Map>,
    pub patches: Vec<Patch>,
    pub motes: Vec<Mote>,
    pub orgs: Vec<Org>,
    pub seeds: Vec<Seed>,
    pub tips: Vec<Tip>,
    pub labs: Vec<Lab>,
    pub pits: Vec<Pit>,
    pub pollution: Field,
    pub tally: Tally,
    /// (tick, kind) for seeds the first lab lays, and how often a lost kind returns.
    pub eggs: Vec<(u64, usize)>,
    pub relay: u32,
    pub research: Research,
    pub players: Vec<Player>,
    pub killers: Vec<Killer>,
    /// Nests and biters, when a colony has them.
    pub biters: Option<Box<biters::Biters>>,
    /// Ticks between packs for a lab the player builds.
    pub lab_every: u32,
    /// Spores cast by labs, per kind.
    pub casts: [u32; 7],
    pub belts: belts::Belts,
    /// Diegetic research; `None` is the plain research bar.
    pub lab_mode: Option<Box<labs::LabMode>>,
    rot_seen: Stock,
    next_id: u32,
    head: Vec<u32>,
    /// Items of each kind per cell, kept right as items move within a tick.
    load: Vec<[u16; N_ITEMS]>,
    scratch: Vec<f32>,
    scratch_tint: Vec<[f32; 3]>,
    scratch_traffic: Vec<Stock32>,
    next: Vec<u32>,
    idle_cells: Vec<Vec<u32>>,
    solve_at: usize,
    rng: u64,
}

fn norm(v: [f32; 2]) -> Option<[f32; 2]> {
    let l = v[0].hypot(v[1]);
    (l > 1e-6).then(|| [v[0] / l, v[1] / l])
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Sprawl {
    pub fn new(size: [f32; 2], params: Params, seed: u64) -> Self {
        let w = (size[0] / CELL) as usize;
        let h = (size[1] / CELL) as usize;
        let n = w * h;
        let mut rough = vec![1.0; n];
        for y in 0..h {
            for x in 0..w {
                let (wx, wy) = (x as f32 * CELL, y as f32 * CELL);
                let v = 0.6 * crate::render::noise(wx * 0.13 + seed as f32, wy * 0.13)
                    + 0.4 * crate::render::noise(wx * 0.41, wy * 0.41 + seed as f32);
                // Speed of bare earth: roots go round hard ground.
                rough[y * w + x] = 0.35 + 1.3 * v * v;
            }
        }
        Self {
            size,
            w,
            h,
            tick: 0,
            params,
            tube: vec![0.0; n],
            tint: vec![[0.0; 3]; n],
            traffic: vec![[0.0; N_ITEMS]; n],
            rough,
            occ: vec![0; n],
            demand: (0..N_ITEMS).map(|_| Map::new(n)).collect(),
            supply: (0..N_ITEMS).map(|_| Map::new(n)).collect(),
            patches: vec![],
            motes: vec![],
            orgs: vec![],
            seeds: vec![],
            tips: vec![],
            labs: vec![],
            pits: vec![],
            pollution: Field::new(size, 20.0),
            tally: Tally::default(),
            eggs: vec![],
            relay: 30,
            research: Research::off(),
            players: vec![],
            killers: vec![],
            biters: None,
            lab_every: 300,
            casts: [0; 7],
            belts: belts::Belts::default(),
            lab_mode: None,
            rot_seen: [0; N_ITEMS],
            next_id: 0,
            head: vec![u32::MAX; n],
            load: vec![[0; N_ITEMS]; n],
            scratch: vec![0.0; n],
            scratch_tint: vec![[0.0; 3]; n],
            scratch_traffic: vec![[0.0; N_ITEMS]; n],
            next: vec![],
            idle_cells: vec![vec![]; N_ITEMS],
            solve_at: 0,
            rng: seed.wrapping_mul(0x9E3779B97F4A7C15) | 1,
        }
    }

    pub fn patch(&mut self, pos: [f32; 2], radius: f32, item: Item, amount: u32) {
        self.patches.push(Patch {
            pos,
            radius,
            item,
            amount,
            start: amount,
        });
    }

    pub fn lab(&mut self, pos: [f32; 2], every: u32) -> usize {
        self.labs.push(Lab {
            pos,
            size: 4.0,
            open: true,
            every,
            cool: 0,
            taken: 0,
            last_taken: 0,
            bank: 0,
            genes: labs::Genes::default(),
        });
        self.labs.len() - 1
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        ((x >> 40) as u32 as f32) / (1u64 << 24) as f32
    }

    fn cell(&self, p: [f32; 2]) -> usize {
        let x = ((p[0] / CELL) as usize).min(self.w - 1);
        let y = ((p[1] / CELL) as usize).min(self.h - 1);
        y * self.w + x
    }

    /// Bilinear tube at a point.
    pub fn tube_at(&self, p: [f32; 2]) -> f32 {
        let x = (p[0] / CELL - 0.5).clamp(0.0, self.w as f32 - 1.001);
        let y = (p[1] / CELL - 0.5).clamp(0.0, self.h as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let g = |a: usize, b: usize| self.tube[b * self.w + a];
        (g(ix, iy) * (1.0 - fx) + g(ix + 1, iy) * fx) * (1.0 - fy)
            + (g(ix, iy + 1) * (1.0 - fx) + g(ix + 1, iy + 1) * fx) * fy
    }

    fn flow(map: &Map, w: usize, h: usize, p: [f32; 2]) -> Option<[f32; 2]> {
        if !map.live {
            return None;
        }
        let x = (p[0] / CELL - 0.5).clamp(0.0, w as f32 - 1.001);
        let y = (p[1] / CELL - 0.5).clamp(0.0, h as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let g = |a: usize, b: usize| map.dir[b * w + a];
        let (a, b, c, d) = (g(ix, iy), g(ix + 1, iy), g(ix, iy + 1), g(ix + 1, iy + 1));
        let mut out = [0.0; 2];
        for k in 0..2 {
            out[k] =
                (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
        }
        norm(out)
    }

    fn lay(&mut self, p: [f32; 2], amount: f32, item: Item) {
        if p[0] < 0.0 || p[1] < 0.0 || p[0] >= self.size[0] || p[1] >= self.size[1] {
            return;
        }
        let c = self.cell(p);
        // A laid trunk doesn't thicken with use, and nothing grows over a tunnel.
        if self.belts.on && (self.belts.mask[c] != 0 || self.belts.under[c] != 0) {
            return;
        }
        let max = self.params.tube_max;
        let t = &mut self.tube[c];
        *t = (*t + amount * (1.0 - *t / max)).max(0.0);
        let col = crate::render::item_colour(item);
        for (t, v) in self.tint[c].iter_mut().zip(col) {
            *t += v * amount;
        }
    }

    pub fn stock(&self) -> Stock {
        let mut s = [0; N_ITEMS];
        for m in &self.motes {
            if !m.dead {
                s[m.item as usize] += 1;
            }
        }
        let add = |s: &mut Stock, t: &Stock| {
            for i in 0..N_ITEMS {
                s[i] += t[i];
            }
        };
        for o in &self.orgs {
            add(&mut s, &o.input);
            add(&mut s, &o.body);
            add(&mut s, &o.larder);
            s[o.k().recipe.output.0 as usize] += o.output;
            s[Item::Slag as usize] += o.slag;
            s[Item::Coal as usize] += o.fuel;
        }
        for k in &self.seeds {
            add(&mut s, &k.cargo);
        }
        for p in &self.players {
            add(&mut s, &p.inv);
        }
        for l in &self.labs {
            s[Item::Red as usize] += l.bank;
        }
        for p in &self.pits {
            s[Item::Slag as usize] += p.held;
        }
        for k in &self.killers {
            s[Item::Red as usize] += k.cargo;
        }
        s
    }

    pub fn balance(&self) -> Result<(), String> {
        let s = self.stock();
        for it in ITEMS {
            let i = it as usize;
            let want = self.tally.created[i] as i64
                - self.tally.consumed[i] as i64
                - self.tally.rotted[i] as i64;
            if want != s[i] as i64 {
                return Err(format!("{it:?}: ledger {want}, held {}", s[i]));
            }
        }
        Ok(())
    }

    pub fn step(&mut self) {
        self.tick += 1;
        self.hash();
        self.solve_next();
        self.step_motes();
        self.step_players();
        self.step_orgs();
        self.step_labs();
        self.step_pits();
        self.step_casting();
        self.step_biters();
        self.step_lab_mode();
        self.step_seeds();
        self.step_tips();
        self.step_eggs();
        self.step_belts();
        if self.tick.is_multiple_of(30) {
            self.belts_lift();
            self.step_tube();
            self.belts_settle();
        }
        self.pollution.step();
        self.reap();
    }

    fn hash(&mut self) {
        self.head.iter_mut().for_each(|h| *h = u32::MAX);
        self.next.resize(self.motes.len(), u32::MAX);
        self.idle_cells.iter_mut().for_each(Vec::clear);
        self.load.iter_mut().for_each(|l| *l = [0; N_ITEMS]);
        for i in 0..self.motes.len() {
            let c = self.cell(self.motes[i].p);
            self.load[c][self.motes[i].item as usize] += 1;
            self.next[i] = self.head[c];
            self.head[c] = i as u32;
            if self.motes[i].idle > 180 {
                self.idle_cells[self.motes[i].item as usize].push(c as u32);
            }
        }
    }

    /// One map per six ticks, so the whole set refreshes about once a second.
    fn solve_next(&mut self) {
        if !self.tick.is_multiple_of(6) {
            return;
        }
        // With no slag about, its maps cost nothing and don't take a turn.
        if self.params.slag_every == 0 && self.solve_at % N_ITEMS == Item::Slag as usize {
            self.solve_at = (self.solve_at + 1) % (2 * N_ITEMS);
        }
        let k = self.solve_at;
        self.solve_at = (k + 1) % (2 * N_ITEMS);
        let (item, is_demand) = (ITEMS[k % N_ITEMS], k < N_ITEMS);
        let mut sources: Vec<u32> = vec![];
        let (w, h) = (self.w, self.h);
        let foot = |sources: &mut Vec<u32>, pos: [f32; 2], r: f32| {
            let r2 = r / CELL;
            let (cx, cy) = ((pos[0] / CELL) as i32, (pos[1] / CELL) as i32);
            for dy in -(r2 as i32)..=(r2 as i32) {
                for dx in -(r2 as i32)..=(r2 as i32) {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0
                        && y >= 0
                        && (x as usize) < w
                        && (y as usize) < h
                        && ((dx * dx + dy * dy) as f32) <= r2 * r2
                    {
                        sources.push(y as u32 * w as u32 + x as u32);
                    }
                }
            }
        };
        if is_demand {
            for o in &self.orgs {
                if wants(o, item) {
                    foot(&mut sources, o.pos, o.k().size / 2.0);
                }
            }
            if item == Item::Red {
                for l in &self.labs {
                    if l.open {
                        foot(&mut sources, l.pos, l.size / 2.0);
                    }
                }
            }
            if item == Item::Slag {
                for p in &self.pits {
                    foot(&mut sources, p.pos, p.radius());
                }
            }
            for p in &self.players {
                if p.wants[item as usize] > 0 {
                    foot(&mut sources, p.p, 1.0);
                }
            }
        } else {
            for o in &self.orgs {
                if o.k().recipe.output.0 == item && (o.output > 0 || o.running) {
                    foot(&mut sources, o.pos, o.k().size / 2.0);
                }
            }
            sources.extend(self.idle_cells[item as usize].iter().copied());
        }
        let params = &self.params;
        let (tube, rough, occ, traffic) = (&self.tube, &self.rough, &self.occ, &self.traffic);
        let belts = &self.belts;
        let own_item = k % N_ITEMS;
        let map = if is_demand {
            &mut self.demand[k % N_ITEMS]
        } else {
            &mut self.supply[k % N_ITEMS]
        };
        map.live = !sources.is_empty();
        if !map.live {
            return;
        }
        // Fast sweeping with a Godunov update: four sweeps give the geodesic
        // up to obstacles that wind back on themselves.
        map.t.iter_mut().for_each(|v| *v = f32::INFINITY);
        for s in &sources {
            map.t[*s as usize] = 0.0;
        }
        let t = &mut map.t;
        let slow = |i: usize| -> f32 {
            if belts.beneath(i, own_item) {
                return CELL;
            }
            let (seen, across) = belts.seen(i, own_item, tube[i]);
            let s = speed(params, seen, rough[i]) * across * if occ[i] != 0 { 0.08 } else { 1.0 };
            // Streams repel each other and attract their own, so a shared corridor
            // sorts into lanes instead of one mixed river.
            let own = traffic[i][own_item];
            let other = traffic[i].iter().sum::<f32>() - own;
            let s = s * (1.0 + params.stick * (own / params.lane).min(1.0))
                / (1.0 + params.crowd * (other / params.lane).min(2.0));
            CELL / s
        };
        for sweep in 0..4 {
            let (xr, yr) = (sweep & 1 == 0, sweep & 2 == 0);
            for yy in 0..h {
                let y = if yr { yy } else { h - 1 - yy };
                for xx in 0..w {
                    let x = if xr { xx } else { w - 1 - xx };
                    let i = y * w + x;
                    if t[i] == 0.0 {
                        continue;
                    }
                    let l = if x > 0 { t[i - 1] } else { f32::INFINITY };
                    let r = if x + 1 < w { t[i + 1] } else { f32::INFINITY };
                    let u = if y > 0 { t[i - w] } else { f32::INFINITY };
                    let d = if y + 1 < h { t[i + w] } else { f32::INFINITY };
                    let (a, b) = (l.min(r), u.min(d));
                    if a == f32::INFINITY && b == f32::INFINITY {
                        continue;
                    }
                    let f = slow(i);
                    let new = if (a - b).abs() >= f {
                        a.min(b) + f
                    } else {
                        0.5 * (a + b + (2.0 * f * f - (a - b) * (a - b)).sqrt())
                    };
                    if new < t[i] {
                        t[i] = new;
                    }
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let c = t[i];
                let l = if x > 0 { t[i - 1] } else { f32::INFINITY };
                let r = if x + 1 < w { t[i + 1] } else { f32::INFINITY };
                let u = if y > 0 { t[i - w] } else { f32::INFINITY };
                let d = if y + 1 < h { t[i + w] } else { f32::INFINITY };
                let gx = if l < r {
                    (l - c).min(0.0)
                } else {
                    (c - r).max(0.0)
                };
                let gy = if u < d {
                    (u - c).min(0.0)
                } else {
                    (c - d).max(0.0)
                };
                let gx = if gx.is_finite() { gx } else { 0.0 };
                let gy = if gy.is_finite() { gy } else { 0.0 };
                map.dir[i] = norm([gx, gy]).unwrap_or([0.0; 2]);
            }
        }
    }

    fn step_motes(&mut self) {
        let dt = 1.0 / TPS as f32;
        let n = self.motes.len();
        for i in 0..n {
            let m = self.motes[i];
            if m.dead {
                continue;
            }
            let (ang, r2) = (self.rand(), self.rand());
            let c = self.cell(m.p);
            let under = self.belts.beneath(c, m.item as usize);
            let tube = if under {
                self.params.tube_max
            } else {
                self.tube_at(m.p)
            };
            let flow = Self::flow(&self.demand[m.item as usize], self.w, self.h, m.p);
            let v = BELT * speed(&self.params, tube, self.rough[c]);
            // Bare ground is a stumble; a vein is a clean run.
            let wander = 0.55 * (1.0 - (tube / 0.4).min(1.0)) + 0.1;
            let holds = self.params.cap > 0.0;
            let noise = (ang - 0.5) * std::f32::consts::TAU;
            let dir = match flow {
                Some(f) => {
                    let (s, co) = (noise * wander).sin_cos();
                    [f[0] * co - f[1] * s, f[0] * s + f[1] * co]
                }
                // With nobody to go to, a held item waits where it is.
                None if holds => [0.0, 0.0],
                None => [noise.cos() * 0.3, noise.sin() * 0.3],
            };
            // Stay on the ridge of a vein.
            let e = 0.5;
            let gx = self.tube_at([m.p[0] + e, m.p[1]]) - self.tube_at([m.p[0] - e, m.p[1]]);
            let gy = self.tube_at([m.p[0], m.p[1] + e]) - self.tube_at([m.p[0], m.p[1] - e]);
            let dir = [
                dir[0] + gx * self.params.ridge,
                dir[1] + gy * self.params.ridge,
            ];
            let mut mv = [dir[0] * v * dt, dir[1] * v * dt];

            // Items are solid. Someone close ahead holds you up, so streams queue
            // rather than pass through each other, and other items also push you
            // sideways, to the right of your own direction.
            let (mut push, mut foreign, mut held) = ([0.0f32; 2], 0, 1.0f32);
            let (gap_own, gap_other) = (self.params.gap_own, self.params.gap_other);
            let (cx, cy) = (c % self.w, c / self.w);
            for yy in cy.saturating_sub(1)..=(cy + 1).min(self.h - 1) {
                for xx in cx.saturating_sub(1)..=(cx + 1).min(self.w - 1) {
                    let mut j = self.head[yy * self.w + xx];
                    while j != u32::MAX {
                        let o = self.motes[j as usize];
                        if j as usize != i
                            && !o.dead
                            && !under
                            && !self.belts.beneath(self.cell(o.p), o.item as usize)
                        {
                            let dx = m.p[0] - o.p[0];
                            let dy = m.p[1] - o.p[1];
                            let d = dx.hypot(dy);
                            let gap = if o.item == m.item { gap_own } else { gap_other };
                            if d < gap {
                                let (nx, ny) = if d > 1e-4 {
                                    (dx / d, dy / d)
                                } else {
                                    let a = r2 * std::f32::consts::TAU;
                                    (a.cos(), a.sin())
                                };
                                let over = (gap - d) * 0.35;
                                push[0] += nx * over;
                                push[1] += ny * over;
                                if o.item != m.item {
                                    foreign += 1;
                                }
                                // Ahead of me along my way: queue behind my own kind,
                                // and only slow for anything else, so one item's queue
                                // can't gridlock the others.
                                if nx * dir[0] + ny * dir[1] < -0.6 {
                                    let room = d / gap;
                                    held = held.min(if o.item == m.item {
                                        room * room
                                    } else {
                                        0.5 + 0.5 * room
                                    });
                                }
                            }
                        }
                        j = self.next[j as usize];
                    }
                }
            }
            mv[0] *= held;
            mv[1] *= held;
            if foreign > 0 {
                mv[0] += -dir[1] * 0.35 * v * dt;
                mv[1] += dir[0] * 0.35 * v * dt;
            }
            let want = (mv[0] * mv[0] + mv[1] * mv[1]).sqrt();
            mv[0] += push[0].clamp(-0.1, 0.1);
            mv[1] += push[1].clamp(-0.1, 0.1);
            // Machines are solid to what they don't want.
            let mut p = [m.p[0] + mv[0], m.p[1] + mv[1]];
            let oc = self.occ[self.cell(p)];
            if oc != 0
                && !wants_at(self, oc, m.item)
                && !self.belts.beneath(self.cell(p), m.item as usize)
            {
                p = m.p;
            }
            p[0] = p[0].clamp(0.05, self.size[0] - 0.05);
            p[1] = p[1].clamp(0.05, self.size[1] - 0.05);
            if holds {
                let to = self.cell(p);
                if to != c {
                    let there = self.tube[to];
                    let room = 1.0 + self.params.cap * there / (there + self.params.half);
                    if self.load[to][m.item as usize] as f32 >= room {
                        p = m.p;
                    } else {
                        self.load[c][m.item as usize] -= 1;
                        self.load[to][m.item as usize] += 1;
                    }
                }
            }
            // Getting somewhere is what counts: jostling sideways in a queue isn't.
            let moved = flow.map_or(0.0, |f| (p[0] - m.p[0]) * f[0] + (p[1] - m.p[1]) * f[1]);
            let stuck = flow.is_none() || moved < 0.25 * want;

            let mote = &mut self.motes[i];
            mote.p = p;
            mote.age += 1;
            mote.idle = if stuck {
                mote.idle + 1
            } else {
                mote.idle.saturating_sub(4)
            };
            let (idle, age, item) = (mote.idle, mote.age, mote.item);
            let at = self.cell(p);
            self.traffic[at][item as usize] += TRAFFIC_KEEP_INV / 30.0;

            let d = self.params.deposit;
            if !stuck {
                self.lay(p, d, item);
            } else if let Some(f) = flow
                && idle > 60
            {
                // A pile pushes tube towards wherever it wants to go.
                let reach = 0.5 + r2 * 0.7;
                self.lay([p[0] + f[0] * reach, p[1] + f[1] * reach], d * 4.0, item);
                if idle > 240 && r2 < 0.0006 && self.tips.len() < self.params.tips_max {
                    self.tips.push(Tip {
                        p,
                        h: f,
                        item,
                        to_demand: true,
                        life: 40 * TPS as u32,
                    });
                }
            }
            if idle > self.params.rot * TPS as u32 || age > self.params.rot_age * TPS as u32 {
                self.motes[i].dead = true;
                self.tally.rotted[item as usize] += 1;
            }
        }
    }

    /// Nearest live mote of `item` within reach of a point, out of the hash.
    fn nearest(&self, p: [f32; 2], reach: f32, item: Item) -> Option<usize> {
        let c = self.cell(p);
        let (cx, cy) = ((c % self.w) as i32, (c / self.w) as i32);
        let r = (reach / CELL).ceil() as i32;
        let mut best: Option<(f32, usize)> = None;
        for y in (cy - r).max(0)..=(cy + r).min(self.h as i32 - 1) {
            for x in (cx - r).max(0)..=(cx + r).min(self.w as i32 - 1) {
                let mut j = self.head[y as usize * self.w + x as usize];
                while j != u32::MAX {
                    let m = &self.motes[j as usize];
                    if !m.dead && m.item == item {
                        let d = dist(m.p, p);
                        if d <= reach && best.is_none_or(|b| d < b.0) {
                            best = Some((d, j as usize));
                        }
                    }
                    j = self.next[j as usize];
                }
            }
        }
        best.map(|b| b.1)
    }

    fn crowd_near(&self, p: [f32; 2]) -> usize {
        let c = self.cell(p);
        let (cx, cy) = (c % self.w, c / self.w);
        let mut n = 0;
        for y in cy.saturating_sub(1)..=(cy + 1).min(self.h - 1) {
            for x in cx.saturating_sub(1)..=(cx + 1).min(self.w - 1) {
                let mut j = self.head[y * self.w + x];
                while j != u32::MAX {
                    n += 1;
                    j = self.next[j as usize];
                }
            }
        }
        n
    }

    fn own_near(&self, p: [f32; 2], item: Item) -> usize {
        let c = self.cell(p);
        let (cx, cy) = (c % self.w, c / self.w);
        let mut n = 0;
        for y in cy.saturating_sub(1)..=(cy + 1).min(self.h - 1) {
            for x in cx.saturating_sub(1)..=(cx + 1).min(self.w - 1) {
                n += self.load[y * self.w + x][item as usize] as usize;
            }
        }
        n
    }

    fn spawn_mote(&mut self, p: [f32; 2], item: Item) {
        let c = self.cell(p);
        self.load[c][item as usize] += 1;
        self.motes.push(Mote {
            p,
            item,
            idle: 0,
            age: 0,
            dead: false,
        });
    }

    fn step_orgs(&mut self) {
        let tps = TPS as u32;
        let cut = self.tick;
        let boost = self.mining_boost();
        for i in 0..self.orgs.len() {
            self.orgs[i].age += 1;
            self.orgs[i].since_bud += 1;
            if self.orgs[i].genes.rogue > 0 {
                continue;
            }
            let kind = self.orgs[i].kind;
            let k = &KINDS[kind];
            let pos = self.orgs[i].pos;
            let reach = k.size / 2.0 + 0.9;
            let boost = self.drill_boost(i, boost);

            // Mouths: each input takes one item per swing while there's room.
            let mut wanted: Vec<Item> = k.recipe.inputs.iter().map(|(it, _)| *it).collect();
            if self.orgs[i].burns() && !wanted.contains(&Item::Coal) {
                wanted.push(Item::Coal);
            }
            for (slot, item) in wanted.iter().enumerate() {
                if self.orgs[i].mouths[slot] > 0 {
                    self.orgs[i].mouths[slot] -= 1;
                    continue;
                }
                if !wants(&self.orgs[i], *item) {
                    continue;
                }
                if let Some(j) = self.nearest(pos, reach, *item) {
                    self.motes[j].dead = true;
                    self.belts.ate += 1;
                    self.belts.ate_age += self.motes[j].age as u64;
                    // A queue at the mouth is what surplus looks like, so some of it is saved.
                    let queue = self.nearest(pos, reach, *item).is_some();
                    let o = &mut self.orgs[i];
                    // A recipe taking two of something gets a mouth twice as quick.
                    let need = k
                        .recipe
                        .inputs
                        .iter()
                        .find(|(it, _)| it == item)
                        .map_or(1, |(_, n)| *n);
                    o.mouths[slot] = MOUTH / need;
                    o.taken += 1;
                    let it = *item as usize;
                    if queue
                        && o.larder_wants(*item)
                        && o.taken.is_multiple_of(self.params.save_every.max(1))
                    {
                        o.larder[it] += 1;
                    } else if o.input[it] < o.input_limit(*item) {
                        o.input[it] += 1;
                    } else if *item == Item::Coal && o.burns() && o.fuel < 5 {
                        o.fuel += 1;
                    } else {
                        o.larder[it] += 1;
                    }
                }
            }

            // Burn and craft.
            let o = &mut self.orgs[i];
            if o.burns() && o.energy <= 0.0 && o.fuel > 0 {
                o.fuel -= 1;
                o.energy += COAL_J;
                self.tally.consumed[Item::Coal as usize] += 1;
            }
            let powered = !o.burns() || o.energy > 0.0;
            let working = (o.running && powered) as u32 as f32;
            o.util += (working - o.util) / (120.0 * TPS as f32);
            if o.running && powered {
                o.progress += k.speed * if k.class == Class::Drill { boost } else { 1.0 };
                if o.burns() {
                    o.energy -= k.watts / TPS;
                }
                self.pollution.emit(pos, k.emit_per_min / 60.0 / TPS);
                if o.progress >= k.recipe.seconds * TPS {
                    o.progress = 0.0;
                    o.running = false;
                    o.fired += 1;
                    o.last_fired = cut;
                    o.batches += 1;
                    let item = k.recipe.output.0;
                    let every = self.params.slag_every;
                    if every > 0 && k.class == Class::Furnace && o.batches.is_multiple_of(every) {
                        o.slag += 1;
                        self.tally.created[Item::Slag as usize] += 1;
                    }
                    self.tally.created[item as usize] += k.recipe.output.1;
                    // A drill has no inputs to hoard, so it keeps every fourth ore
                    // while it's running clear.
                    if k.class == Class::Drill
                        && o.batches.is_multiple_of(self.params.drill_keep.max(1))
                        && o.clog == 0
                        && o.larder_wants(item)
                    {
                        o.larder[item as usize] += k.recipe.output.1;
                    } else {
                        o.output += k.recipe.output.1;
                    }
                }
            }
            if !o.running {
                let empty = o.patch.is_some_and(|p| self.patches[p].amount == 0);
                // The batch that leaves slag takes one more ore.
                let every = self.params.slag_every;
                let extra = (every > 0
                    && k.class == Class::Furnace
                    && (o.batches + 1).is_multiple_of(every)) as u32;
                let has = k
                    .recipe
                    .inputs
                    .iter()
                    .all(|(it, n)| o.input[*it as usize] >= *n + extra);
                if o.output >= o.output_limit() || o.slag >= slag::SLAG_HOLD {
                    o.status = Status::OutputFull;
                } else if empty {
                    o.status = Status::Depleted;
                } else if !has {
                    o.status = Status::NoInput;
                } else if o.burns() && o.energy <= 0.0 {
                    o.status = Status::NoFuel;
                } else {
                    for (it, n) in k.recipe.inputs {
                        o.input[*it as usize] -= *n + extra;
                        self.tally.consumed[*it as usize] += *n + extra;
                    }
                    if let Some(p) = o.patch {
                        self.patches[p].amount -= 1;
                    }
                    o.running = true;
                    o.status = Status::Working;
                }
            } else if !powered {
                o.status = Status::NoFuel;
            }
            // A coal drill feeds itself first.
            if k.recipe.output.0 == Item::Coal && o.fuel == 0 && o.output > 0 {
                o.output -= 1;
                o.fuel += 1;
            }

            // Spit one item out of the skin, on the side that's wanted.
            if o.spit > 0 {
                o.spit -= 1;
            }
            let item = k.recipe.output.0;
            // With no taker anywhere it stays inside, so back-pressure reaches the machine.
            if o.output > 0 && o.spit == 0 && self.demand[item as usize].live {
                let f = Self::flow(&self.demand[item as usize], self.w, self.h, pos);
                let a = self.rng_angle();
                let f = f.unwrap_or([a.cos(), a.sin()]);
                let spread = (self.rand() - 0.5) * 1.2;
                let (s, co) = spread.sin_cos();
                let d = [f[0] * co - f[1] * s, f[0] * s + f[1] * co];
                let at = [
                    pos[0] + d[0] * (k.size / 2.0 + 0.45),
                    pos[1] + d[1] * (k.size / 2.0 + 0.45),
                ];
                if self.crowd_near(at) < 9 && self.own_near(at, item) < self.params.mouth {
                    self.spawn_mote(at, item);
                    let o = &mut self.orgs[i];
                    o.output -= 1;
                    o.spit = MOUTH;
                }
            }

            // Slag leaves by the same mouth, whenever there's a pit to go to.
            let o = &self.orgs[i];
            if o.slag > 0 && o.spit == 0 && self.demand[Item::Slag as usize].live {
                let f = Self::flow(&self.demand[Item::Slag as usize], self.w, self.h, pos);
                let a = self.rng_angle();
                let d = f.unwrap_or([a.cos(), a.sin()]);
                let at = [
                    pos[0] + d[0] * (k.size / 2.0 + 0.45),
                    pos[1] + d[1] * (k.size / 2.0 + 0.45),
                ];
                if self.crowd_near(at) < 9 {
                    self.spawn_mote(at, Item::Slag);
                    let o = &mut self.orgs[i];
                    o.slag -= 1;
                    o.spit = MOUTH;
                }
            }

            // Life: clogged and starved clocks, and a bud from surplus. Standing
            // still for want of a pit isn't the machine's fault, so it doesn't count.
            let o = &mut self.orgs[i];
            let bad_out = o.status == Status::OutputFull && o.slag < slag::SLAG_HOLD;
            let bad_in = matches!(
                o.status,
                Status::NoInput | Status::NoFuel | Status::Depleted
            );
            o.clog = if bad_out && o.age > self.params.grace * tps {
                o.clog + 1
            } else {
                o.clog.saturating_sub(3)
            };
            o.starve = if bad_in && o.age > self.params.grace * tps {
                o.starve + 1
            } else {
                o.starve.saturating_sub(2)
            };
            let (clog, starve, status, age) = (o.clog, o.starve, o.status, o.age);
            if status == Status::Depleted && age > 30 * tps && starve > 30 * tps {
                o.dead = true;
                self.tally.deaths_empty[kind] += 1;
            } else if clog > self.params.clog_die * tps {
                o.dead = true;
                self.tally.deaths_clog[kind] += 1;
            } else if starve > self.params.starve_die * tps {
                o.dead = true;
                self.tally.deaths_starve[kind] += 1;
            }

            // Reach out: clogged towards whoever wants this, starved towards whoever makes it.
            if self.tips.len() < self.params.tips_max {
                let roll = self.rand();
                let clog = self.orgs[i].clog;
                if clog > 10 * tps && clog.is_multiple_of(30 * tps) {
                    self.tip_from(pos, item, true);
                }
                let o = &self.orgs[i];
                if o.status == Status::NoInput && roll < 1.0 / (45.0 * TPS as f32) {
                    let need = k
                        .recipe
                        .inputs
                        .iter()
                        .find(|(it, n)| o.input[*it as usize] < *n)
                        .map(|(it, _)| *it);
                    if let Some(it) = need {
                        self.tip_from(pos, it, false);
                    }
                }
                let o = &self.orgs[i];
                if o.status == Status::NoFuel && roll < 1.0 / (45.0 * TPS as f32) {
                    self.tip_from(pos, Item::Coal, false);
                }
            }

            let o = &self.orgs[i];
            if !o.dead
                && o.larder_full()
                && o.since_bud > self.params.bud_every * tps
                && o.clog == 0
                && o.status == Status::Working
                && o.util >= self.params.bud_util
                && self.orgs.len() + self.seeds.len() < self.params.machines_max
                && !self.glut(item)
            {
                let kin = self
                    .orgs
                    .iter()
                    .filter(|q| q.kind == kind && dist(q.pos, pos) < self.params.kin_radius)
                    .count();
                if kin < self.params.kin_max {
                    let cargo = self.orgs[i].larder;
                    self.orgs[i].larder = [0; N_ITEMS];
                    self.orgs[i].since_bud = 0;
                    let a = self.rng_angle();
                    let at = [
                        pos[0] + a.cos() * (k.size / 2.0 + 0.6),
                        pos[1] + a.sin() * (k.size / 2.0 + 0.6),
                    ];
                    self.lay_seed(kind, at, cargo);
                    self.seeds.last_mut().unwrap().genes = self.orgs[i].genes.inherit();
                }
            }
        }
    }

    /// Plants repress root growth system-wide once they're well fed. Here: don't
    /// bud while this product is already lying around unused, however far away.
    fn glut(&self, item: Item) -> bool {
        let takers = self
            .orgs
            .iter()
            .filter(|o| {
                o.k().recipe.inputs.iter().any(|(i, _)| *i == item)
                    || (item == Item::Coal && o.burns())
            })
            .count()
            + if item == Item::Red {
                self.labs.len()
            } else {
                0
            };
        let lying = self
            .motes
            .iter()
            .filter(|m| m.item == item && m.idle > 180)
            .count();
        lying > self.params.glut * takers.max(1)
    }

    fn rng_angle(&mut self) -> f32 {
        self.rand() * std::f32::consts::TAU
    }

    fn tip_from(&mut self, p: [f32; 2], item: Item, to_demand: bool) {
        let a = self.rng_angle();
        self.tips.push(Tip {
            p,
            h: [a.cos(), a.sin()],
            item,
            to_demand,
            life: 40 * TPS as u32,
        });
    }

    pub fn lay_seed(&mut self, kind: usize, p: [f32; 2], cargo: Stock) {
        let phase = self.rng_angle();
        self.seeds.push(Seed {
            kind,
            p,
            v: [0.0; 2],
            fuel: self.params.seed_fuel,
            cargo,
            stage: Stage::Crawl,
            phase,
            genes: labs::Genes::default(),
        });
    }

    fn step_labs(&mut self) {
        for i in 0..self.labs.len() {
            let (pos, reach) = (self.labs[i].pos, self.labs[i].size / 2.0 + 0.9);
            // Once it can cast, a lab with a queue at its door puts packs by.
            if self.lab_can(i, colony::SPORES)
                && self.labs[i].open
                && self.labs[i].bank < 8
                && self.tick.is_multiple_of(60)
                && let Some(j) = self.nearest(pos, reach, Item::Red)
            {
                self.motes[j].dead = true;
                self.labs[i].bank += 1;
            }
            if self.labs[i].cool > 0 {
                self.labs[i].cool -= 1;
                continue;
            }
            if !self.labs[i].open {
                continue;
            }
            if let Some(j) = self.nearest(pos, reach, Item::Red) {
                self.motes[j].dead = true;
                self.belts.ate += 1;
                self.belts.ate_age += self.motes[j].age as u64;
                self.tally.consumed[Item::Red as usize] += 1;
                let tick = self.tick;
                let l = &mut self.labs[i];
                l.cool = l.every;
                l.taken += 1;
                l.last_taken = tick;
                if self.lab_mode.is_some() {
                    self.lab_pack(i);
                } else {
                    self.add_pack();
                }
            }
        }
    }

    /// How good a place is: how close to all of a kind's inputs, from 0 to 1.
    fn score(&self, kind: usize, p: [f32; 2]) -> f32 {
        let k = &KINDS[kind];
        if k.class == Class::Drill {
            let item = k.recipe.output.0;
            return self
                .patches
                .iter()
                .filter(|q| q.item == item && q.amount > 0)
                .map(|q| (1.0 - dist(q.pos, p) / q.radius).clamp(0.0, 1.0))
                .fold(0.0, f32::max)
                .sqrt();
        }
        // How long the input would take to get here: a vein makes a far source close.
        let c = self.cell(p);
        let mut worst: f32 = 1.0;
        for (it, _) in k.recipe.inputs {
            let map = &self.supply[*it as usize];
            let t = if map.live { map.t[c] } else { f32::INFINITY };
            worst = worst.min(1.0 / (1.0 + t / self.params.site_t));
        }
        worst
    }

    fn step_seeds(&mut self) {
        let dt = 1.0 / TPS as f32;
        let mut done = vec![];
        for i in 0..self.seeds.len() {
            let (kind, p, stage, fuel) = {
                let s = &self.seeds[i];
                (s.kind, s.p, s.stage, s.fuel)
            };
            if let Stage::Cure(t) = stage {
                if t == 0 {
                    done.push(i);
                } else {
                    self.seeds[i].stage = Stage::Cure(t - 1);
                }
                continue;
            }
            // Thrown: an arc over everything, then it searches on foot.
            if let Stage::Fly(to) = stage {
                let l = dist(to, p);
                let s = &mut self.seeds[i];
                if l < 0.5 {
                    s.stage = Stage::Crawl;
                } else {
                    let step = (FLY * dt).min(l);
                    s.v = [(to[0] - p[0]) / l, (to[1] - p[1]) / l];
                    s.p = [p[0] + s.v[0] * step, p[1] + s.v[1] * step];
                }
                continue;
            }
            let k = &KINDS[kind];
            let mut d = [0.0f32; 2];
            if k.class == Class::Drill {
                let item = k.recipe.output.0;
                for q in &self.patches {
                    if q.item == item && q.amount > 0 {
                        let l = dist(q.pos, p).max(1.0);
                        let kin = self
                            .orgs
                            .iter()
                            .filter(|o| o.kind == kind && dist(o.pos, q.pos) < q.radius * 1.3)
                            .count() as f32;
                        let w = (q.amount as f32 / q.start as f32).sqrt() / l / (1.0 + kin * kin);
                        d[0] += (q.pos[0] - p[0]) / l * w;
                        d[1] += (q.pos[1] - p[1]) / l * w;
                    }
                }
            } else {
                for (it, _) in k.recipe.inputs {
                    if let Some(f) = Self::flow(&self.supply[*it as usize], self.w, self.h, p) {
                        d[0] += f[0];
                        d[1] += f[1];
                    }
                }
                if k.class == Class::Furnace
                    && let Some(f) =
                        Self::flow(&self.supply[Item::Coal as usize], self.w, self.h, p)
                {
                    d[0] += 0.5 * f[0];
                    d[1] += 0.5 * f[1];
                }
            }
            // Keep off everyone already rooted, and off your own kind further out.
            let mut clear = true;
            for o in &self.orgs {
                let l = dist(o.pos, p).max(0.1);
                let room = (o.k().size + k.size) / 2.0 + 1.2;
                let far = if o.kind == kind { room + 3.0 } else { room };
                if l < far {
                    let w = (far - l) / far * 4.0;
                    d[0] += (p[0] - o.pos[0]) / l * w;
                    d[1] += (p[1] - o.pos[1]) / l * w;
                }
                if l < room {
                    clear = false;
                }
            }
            for lab in &self.labs {
                if dist(lab.pos, p) < lab.size / 2.0 + k.size / 2.0 + 1.0 + self.lab_moat() {
                    clear = false;
                }
            }
            if self.belts.on && self.over_trunk(p, k.size / 2.0) {
                clear = false;
            }
            let a = self.rng_angle();
            let v = norm(d).unwrap_or([0.0; 2]);
            let wander = if v == [0.0; 2] { 1.0 } else { 0.55 };
            let s = &self.seeds[i];
            let target = [v[0] + a.cos() * wander, v[1] + a.sin() * wander];
            let (vx, vy) = (
                s.v[0] + (target[0] - s.v[0]) * 0.05,
                s.v[1] + (target[1] - s.v[1]) * 0.05,
            );
            let sp = self.params.seed_speed * dt;
            let np = [
                (p[0] + vx * sp).clamp(1.0, self.size[0] - 1.0),
                (p[1] + vy * sp).clamp(1.0, self.size[1] - 1.0),
            ];
            let score = self.score(kind, p);
            let s = &mut self.seeds[i];
            s.v = [vx, vy];
            s.p = np;
            s.fuel -= dt;
            // The barnacle rule: picky when fed, desperate when running out.
            let threshold = 0.25 + 0.45 * (fuel / self.params.seed_fuel).max(0.0);
            if clear && score > threshold {
                s.stage = Stage::Cure(self.params.cure * TPS as u32);
            } else if fuel <= 0.0 {
                self.tally.seeds_lost[kind] += 1;
                let cargo = s.cargo;
                for it in ITEMS {
                    for _ in 0..cargo[it as usize] {
                        self.spawn_mote(p, it);
                    }
                }
                self.seeds[i].fuel = f32::NEG_INFINITY;
            }
        }
        for &i in done.iter().rev() {
            let s = self.seeds.swap_remove(i);
            self.root(s);
        }
        self.seeds.retain(|s| s.fuel != f32::NEG_INFINITY);
    }

    fn root(&mut self, s: Seed) {
        let k = &KINDS[s.kind];
        let patch = (k.class == Class::Drill).then(|| {
            self.patches
                .iter()
                .enumerate()
                .filter(|(_, q)| q.item == k.recipe.output.0)
                .min_by(|a, b| dist(a.1.pos, s.p).total_cmp(&dist(b.1.pos, s.p)))
                .map(|(i, _)| i)
        });
        let patch = patch.flatten();
        let roots = self.grow_roots(s.p, k.size, if k.class == Class::Drill { 9 } else { 6 });
        self.tally.births[s.kind] += 1;
        self.next_id += 1;
        self.orgs.push(Org {
            id: self.next_id,
            util: 0.5,
            kind: s.kind,
            pos: s.p,
            input: [0; N_ITEMS],
            output: 0,
            slag: 0,
            fuel: 0,
            // A seed lands with enough reserve to do some work first.
            energy: if k.watts > 0.0 { COAL_J } else { 0.0 },
            progress: 0.0,
            running: false,
            status: Status::NoInput,
            body: s.cargo,
            larder: [0; N_ITEMS],
            mouths: [0; 3],
            spit: 0,
            age: 0,
            clog: 0,
            starve: 0,
            since_bud: 0,
            batches: 0,
            taken: 0,
            fired: 0,
            last_fired: 0,
            patch,
            phase: s.phase,
            roots,
            dead: false,
            genes: s.genes,
        });
        self.stamp(self.orgs.len() - 1, true);
        // New roots look for what this kind wants and for who wants its product.
        self.tip_from(s.p, k.recipe.output.0, true);
        for (it, _) in k.recipe.inputs {
            self.tip_from(s.p, *it, false);
        }
    }

    fn stamp(&mut self, i: usize, on: bool) {
        let (pos, r) = (self.orgs[i].pos, self.orgs[i].k().size / 2.0);
        let (cx, cy) = (pos[0] / CELL, pos[1] / CELL);
        let rr = r / CELL;
        for y in (cy - rr) as i32..=(cy + rr) as i32 {
            for x in (cx - rr) as i32..=(cx + rr) as i32 {
                if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
                    let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                    if dx * dx + dy * dy <= rr * rr {
                        self.occ[y as usize * self.w + x as usize] =
                            if on { i as u32 + 1 } else { 0 };
                    }
                }
            }
        }
    }

    fn grow_roots(&mut self, p: [f32; 2], size: f32, n: usize) -> Vec<Root> {
        let mut out = vec![];
        for r in 0..n {
            let mut a = r as f32 / n as f32 * std::f32::consts::TAU + self.rand() * 0.6;
            let len = 8 + (self.rand() * 10.0) as usize;
            let mut q = [p[0] + a.cos() * size * 0.3, p[1] + a.sin() * size * 0.3];
            let mut path = vec![q];
            for _ in 0..len {
                a += (self.rand() - 0.5) * 0.9;
                q = [q[0] + a.cos() * 0.3, q[1] + a.sin() * 0.3];
                path.push(q);
            }
            let w = 0.08 + self.rand() * 0.07;
            out.push(Root { path, width: w });
        }
        out
    }

    fn step_tips(&mut self) {
        let dt = 1.0 / TPS as f32;
        let mut i = 0;
        while i < self.tips.len() {
            let (a, b, c) = (self.rand(), self.rand(), self.rand());
            let t = &self.tips[i];
            let (p, h, item, to_demand) = (t.p, t.h, t.item, t.to_demand);
            let map = if to_demand {
                &self.demand[item as usize]
            } else {
                &self.supply[item as usize]
            };
            let f = Self::flow(map, self.w, self.h, p);
            let noise = (a - 0.5) * 1.6;
            let (s, co) = noise.sin_cos();
            let turned = [h[0] * co - h[1] * s, h[0] * s + h[1] * co];
            let goal = f.unwrap_or(turned);
            let nh = norm([
                h[0] * 0.9 + turned[0] * 0.07 + goal[0] * 0.03,
                h[1] * 0.9 + turned[1] * 0.07 + goal[1] * 0.03,
            ])
            .unwrap_or(h);
            let np = [
                p[0] + nh[0] * self.params.tip_speed * dt,
                p[1] + nh[1] * self.params.tip_speed * dt,
            ];
            let ahead = [np[0] + nh[0] * 1.2, np[1] + nh[1] * 1.2];
            let out = np[0] < 0.5
                || np[1] < 0.5
                || np[0] > self.size[0] - 0.5
                || np[1] > self.size[1] - 0.5;
            let hit = !out && self.tube_at(ahead) > 0.1 && self.tube_at(np) < 0.1 && b < 0.3;
            let home = !out && {
                let oc = self.occ[self.cell(np)];
                oc != 0 && self.tips[i].life < 39 * TPS as u32 - 120
            };
            let lay = self.params.tip_lay;
            self.lay(np, lay, item);
            let tip = &mut self.tips[i];
            tip.p = np;
            tip.h = nh;
            tip.life = tip.life.saturating_sub(1);
            let life = tip.life;
            if life == 0 || out || hit || home {
                self.tips.swap_remove(i);
                continue;
            }
            // Fork now and then, while there's budget.
            if c < self.params.tip_fork && self.tips.len() < self.params.tips_max {
                let side = if b < 0.5 { 0.6 } else { -0.6 };
                let (s, co) = (side as f32).sin_cos();
                let bh = [nh[0] * co - nh[1] * s, nh[0] * s + nh[1] * co];
                self.tips.push(Tip {
                    p: np,
                    h: bh,
                    item,
                    to_demand,
                    life: life / 2,
                });
            }
            i += 1;
        }
    }

    fn step_eggs(&mut self) {
        if self.labs.is_empty() {
            return;
        }
        let at = self.labs[0].pos;
        let tick = self.tick;
        let due: Vec<usize> = self
            .eggs
            .iter()
            .filter(|e| e.0 == tick)
            .map(|e| e.1)
            .collect();
        for kind in due {
            let a = self.rng_angle();
            self.lay_seed(
                kind,
                [at[0] + a.cos() * 3.0, at[1] + a.sin() * 3.0],
                [0; N_ITEMS],
            );
        }
        // A kind that's gone returns from the lab's bank, or the chain could never recover.
        if self.relay > 0 && tick.is_multiple_of(self.relay as u64 * TPS as u64) {
            for kind in 0..KINDS.len() {
                let alive = self.orgs.iter().any(|o| o.kind == kind)
                    || self.seeds.iter().any(|s| s.kind == kind);
                if !alive && self.eggs.iter().all(|e| e.0 < tick) {
                    let a = self.rng_angle();
                    self.lay_seed(
                        kind,
                        [at[0] + a.cos() * 3.0, at[1] + a.sin() * 3.0],
                        [0; N_ITEMS],
                    );
                }
            }
        }
    }

    /// Twice a second. Thin tube is lost at a flat rate as well as a proportional
    /// one, so unused threads vanish first. Tube only spreads where it's thick, so
    /// threads stay crisp and a busy trunk swells.
    #[allow(clippy::needless_range_loop)]
    fn step_tube(&mut self) {
        let keep = 1.0 - self.params.decay * 0.5;
        let flat = self.params.decay_flat * 0.5;
        let blur = self.params.blur;
        let (w, h) = (self.w, self.h);
        self.scratch.copy_from_slice(&self.tube);
        self.scratch_tint.copy_from_slice(&self.tint);
        let old = &self.scratch;
        let tint = &self.scratch_tint;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let t = old[i];
                let mut sum = 0.0;
                for j in [i - 1, i + 1, i - w, i + w] {
                    let b = blur * (t + old[j]).min(1.0);
                    sum += b * (old[j] - t);
                    let out = (t + old[j]).max(1e-4);
                    for k in 0..3 {
                        self.tint[i][k] += b * (old[j] * tint[j][k] - t * tint[i][k]) / out;
                    }
                }
                let v = (t + sum) * keep - flat;
                self.tube[i] = v.max(0.0);
                for v in self.tint[i].iter_mut() {
                    *v = (*v * keep).max(0.0);
                }
            }
        }
        // Streams feel each other a little way off, so lanes run side by side.
        self.scratch_traffic.copy_from_slice(&self.traffic);
        let old = &self.scratch_traffic;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                for k in 0..N_ITEMS {
                    let around = old[i - 1][k] + old[i + 1][k] + old[i - w][k] + old[i + w][k];
                    self.traffic[i][k] = TRAFFIC_KEEP * (old[i][k] * 0.8 + around * 0.05);
                }
            }
        }
    }

    fn reap(&mut self) {
        for i in 0..self.orgs.len() {
            if self.orgs[i].dead {
                self.stamp(i, false);
                let o = &self.orgs[i];
                let (pos, size) = (o.pos, o.k().size);
                let mut drop = vec![];
                for it in ITEMS {
                    let n = o.input[it as usize] + o.body[it as usize] + o.larder[it as usize];
                    for _ in 0..n {
                        drop.push(it);
                    }
                }
                for _ in 0..o.output {
                    drop.push(o.k().recipe.output.0);
                }
                for _ in 0..o.fuel {
                    drop.push(Item::Coal);
                }
                for _ in 0..o.slag {
                    drop.push(Item::Slag);
                }
                for it in drop {
                    let a = self.rng_angle();
                    let r = self.rand() * size * 0.5 + size * 0.5 + 0.3;
                    self.spawn_mote([pos[0] + a.cos() * r, pos[1] + a.sin() * r], it);
                }
            }
        }
        if self.orgs.iter().any(|o| o.dead) {
            self.orgs.retain(|o| !o.dead);
            self.occ.iter_mut().for_each(|o| *o = 0);
            for i in 0..self.orgs.len() {
                self.stamp(i, true);
            }
        }
        self.motes.retain(|m| !m.dead);
    }

    /// The way towards whoever makes an item, as far as the map reaches.
    pub fn scent(&self, item: Item, p: [f32; 2]) -> Option<[f32; 2]> {
        Self::flow(&self.supply[item as usize], self.w, self.h, p)
    }

    /// The way towards whoever wants an item.
    pub fn scent_of_need(&self, item: Item, p: [f32; 2]) -> Option<[f32; 2]> {
        Self::flow(&self.demand[item as usize], self.w, self.h, p)
    }

    /// Sever whatever tube is under a point, as a hand would.
    pub fn cut(&mut self, p: [f32; 2], radius: f32) {
        let r = (radius / CELL).ceil() as i32;
        let (cx, cy) = ((p[0] / CELL) as i32, (p[1] / CELL) as i32);
        for y in (cy - r).max(0)..=(cy + r).min(self.h as i32 - 1) {
            for x in (cx - r).max(0)..=(cx + r).min(self.w as i32 - 1) {
                if ((x - cx).pow(2) + (y - cy).pow(2)) <= r * r {
                    self.tube[y as usize * self.w + x as usize] = 0.0;
                }
            }
        }
    }

    /// Length of tube above a visibility threshold, in tiles.
    pub fn vein_length(&self, threshold: f32) -> f32 {
        // Area over a typical width would need a width; count ridge cells instead.
        let (w, h) = (self.w, self.h);
        let mut n = 0;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let t = self.tube[i];
                if t < threshold {
                    continue;
                }
                let ridge_x = t >= self.tube[i - 1] && t >= self.tube[i + 1];
                let ridge_y = t >= self.tube[i - w] && t >= self.tube[i + w];
                if ridge_x || ridge_y {
                    n += 1;
                }
            }
        }
        n as f32 * CELL
    }

    /// How separate the streams are. `purity` is the share of traffic that belongs
    /// to the main item of its own cell. `alongside` is the share with some other
    /// item's stream close by, which is what a bus looks like if purity is also high.
    /// `overlap` is the share of items sitting nearly on top of a different item.
    pub fn lanes(&mut self) -> Lanes {
        self.hash();
        let (w, h) = (self.w, self.h);
        let (mut total, mut top, mut near) = (0.0f32, 0.0f32, 0.0f32);
        for y in 3..h - 3 {
            for x in 3..w - 3 {
                let i = y * w + x;
                let t = &self.traffic[i];
                let sum: f32 = t.iter().sum();
                if sum < 0.03 {
                    continue;
                }
                let (m, best) = t
                    .iter()
                    .enumerate()
                    .fold((0, 0.0f32), |a, (k, v)| if *v > a.1 { (k, *v) } else { a });
                total += sum;
                top += best;
                let mut other = 0.0f32;
                for (dx, dy) in [(3isize, 0isize), (-3, 0), (0, 3), (0, -3)] {
                    let q = &self.traffic[(i as isize + dy * w as isize + dx) as usize];
                    other = other.max(q.iter().sum::<f32>() - q[m]);
                }
                if other > 0.03 {
                    near += sum;
                }
            }
        }
        let live = self.motes.iter().filter(|m| !m.dead).count().max(1);
        let mut on_top = 0;
        for (i, m) in self.motes.iter().enumerate() {
            if m.dead {
                continue;
            }
            let c = self.cell(m.p);
            let (cx, cy) = (c % w, c / w);
            'scan: for yy in cy.saturating_sub(1)..=(cy + 1).min(h - 1) {
                for xx in cx.saturating_sub(1)..=(cx + 1).min(w - 1) {
                    let mut j = self.head[yy * w + xx];
                    while j != u32::MAX {
                        let o = self.motes.get(j as usize);
                        if let Some(o) = o
                            && j as usize != i
                            && !o.dead
                            && o.item != m.item
                            && dist(o.p, m.p) < 0.15
                        {
                            on_top += 1;
                            break 'scan;
                        }
                        j = self.next[j as usize];
                    }
                }
            }
        }
        Lanes {
            purity: top / total.max(1e-6),
            alongside: near / total.max(1e-6),
            overlap: on_top as f32 / live as f32,
        }
    }

    /// Minimum spanning tree over rooted machines and labs, tiles.
    pub fn mst(&self) -> f32 {
        let mut pts: Vec<[f32; 2]> = self.orgs.iter().map(|o| o.pos).collect();
        pts.extend(self.labs.iter().map(|l| l.pos));
        if pts.len() < 2 {
            return 0.0;
        }
        let mut best = vec![f32::MAX; pts.len()];
        let mut done = vec![false; pts.len()];
        best[0] = 0.0;
        let mut total = 0.0;
        for _ in 0..pts.len() {
            let i = (0..pts.len())
                .filter(|i| !done[*i])
                .min_by(|a, b| best[*a].total_cmp(&best[*b]))
                .unwrap();
            done[i] = true;
            total += best[i];
            for j in 0..pts.len() {
                if !done[j] {
                    best[j] = best[j].min(dist(pts[i], pts[j]));
                }
            }
        }
        total
    }

    pub fn counts(&self) -> [u32; 7] {
        let mut c = [0; 7];
        for o in &self.orgs {
            c[o.kind] += 1;
        }
        c
    }
}

fn speed(p: &Params, tube: f32, rough: f32) -> f32 {
    let vein = tube / (tube + p.half);
    p.ground * rough + (1.0 - p.ground * rough) * vein
}

fn wants(o: &Org, item: Item) -> bool {
    if o.output >= o.output_limit() {
        return false;
    }
    if o.input_limit(item) > 0 && o.input[item as usize] < o.input_limit(item) {
        return true;
    }
    if item == Item::Coal && o.burns() && o.fuel < 5 {
        return true;
    }
    o.larder_wants(item) && o.k().class != Class::Drill
}

fn wants_at(s: &Sprawl, oc: u32, item: Item) -> bool {
    s.orgs.get(oc as usize - 1).is_some_and(|o| wants(o, item))
}

/// The authored start: patches around one lab, and a clutch of seeds from it.
pub fn garden(seed: u64) -> Sprawl {
    let mut s = Sprawl::new([120.0, 72.0], Params::default(), seed);
    s.patch([18.0, 16.0], 10.0, Item::IronOre, 40_000);
    s.patch([101.0, 15.0], 9.0, Item::CopperOre, 30_000);
    s.patch([20.0, 58.0], 9.0, Item::Coal, 30_000);
    s.patch([100.0, 58.0], 7.0, Item::IronOre, 20_000);
    s.lab([66.0, 38.0], 120);
    let sec = TPS as u64;
    s.eggs = vec![
        (1, 0),
        (sec, 0),
        (2 * sec, 1),
        (3 * sec, 1),
        (4 * sec, 2),
        (40 * sec, 3),
        (45 * sec, 4),
        (70 * sec, 5),
        (100 * sec, 6),
    ];
    s
}

/// More of everything: enough demand for a hundred-odd machines.
pub fn big_garden(seed: u64) -> Sprawl {
    let mut s = Sprawl::new([200.0, 120.0], Params::default(), seed);
    s.patch([28.0, 24.0], 14.0, Item::IronOre, 200_000);
    s.patch([170.0, 22.0], 13.0, Item::CopperOre, 150_000);
    s.patch([30.0, 96.0], 12.0, Item::Coal, 150_000);
    s.patch([165.0, 96.0], 11.0, Item::IronOre, 100_000);
    s.patch([100.0, 12.0], 8.0, Item::Coal, 40_000);
    s.patch([96.0, 108.0], 8.0, Item::CopperOre, 40_000);
    s.lab([100.0, 60.0], 30);
    let sec = TPS as u64;
    s.eggs = vec![
        (1, 0),
        (sec, 0),
        (2 * sec, 1),
        (3 * sec, 1),
        (4 * sec, 2),
        (40 * sec, 3),
        (45 * sec, 4),
        (70 * sec, 5),
        (100 * sec, 6),
    ];
    s.params.seed_fuel = 180.0;
    s
}

/// Nothing placed and no lab: one constructor cell on open ground. Research and
/// the rest of the factory are up to whatever is driving it.
pub fn frontier(seed: u64) -> Sprawl {
    let mut s = Sprawl::new([200.0, 120.0], Params::default(), seed);
    // A starting area with everything close, then richer ground to expand to.
    s.patch([78.0, 44.0], 10.0, Item::IronOre, 25_000);
    s.patch([122.0, 46.0], 9.0, Item::Coal, 20_000);
    s.patch([102.0, 84.0], 9.0, Item::CopperOre, 20_000);
    s.patch([22.0, 22.0], 15.0, Item::IronOre, 300_000);
    s.patch([178.0, 20.0], 14.0, Item::CopperOre, 200_000);
    s.patch([24.0, 100.0], 13.0, Item::Coal, 200_000);
    s.patch([176.0, 100.0], 13.0, Item::IronOre, 200_000);
    s.params = Params::tuned();
    s.relay = 0;
    s.research = Research::fresh();
    s
}

/// Machines of each kind that a steady rate of packs needs, from the recipes.
pub fn ideal(packs_per_s: f64) -> [f64; 7] {
    // Science: 10 s at speed 0.5. Gears: 1 s. Plates: 3.2 s. Ore: 4 s. One pack is
    // one gear (two iron plates) and one copper plate. Coal: 6.67 ore per coal, 13.9
    // plates per coal, and coal drills burn their own.
    let sci = packs_per_s * 10.0;
    let gear = packs_per_s * 1.0;
    let iron_furn = packs_per_s * 2.0 * 3.2;
    let cu_furn = packs_per_s * 3.2;
    let iron_drill = packs_per_s * 2.0 * 4.0;
    let cu_drill = packs_per_s * 4.0;
    let coal_rate = (iron_drill + cu_drill) * 0.25 / 6.67 + (iron_furn + cu_furn) / 3.2 / 13.9;
    let coal_drill = coal_rate * 4.0 * (1.0 + 0.15);
    [
        coal_drill, iron_drill, cu_drill, iron_furn, cu_furn, gear, sci,
    ]
}
