//! A planner that has to belt up what it builds, the way an auto-belt mod would: it
//! finds machines not yet on a trunk of what they use or make, plans the cheapest
//! tile route over the map, gathers the plates, and sends a spore to lay it. All of
//! the routing is here, outside the sim, using only what a player could see.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::brain::{Brain, Planner, forage};
use crate::sprawl::Sprawl;
use crate::sprawl::belts::{PLATES_PER_PAIR, PLATES_PER_TILE, Route, Step, TUNNEL_REACH};
use crate::sprawl::colony::AUTOMATION;
use crate::{Item, N_ITEMS, TPS};

/// Search costs, in tiles of plain belt. Tile prices come from the game; these
/// preferences are hand-set: a crossing has to save a real detour, and long straight
/// runs look and read like belts.
const TURN: f32 = 0.3;
const REUSE: f32 = 0.1;
const CROSS: f32 = 6.0;
/// A route has to be laid in one go, so a longer one has to wait for its turn.
const LONGEST: u32 = 100;
/// Seconds the constructor goes back to building between routes, and the longest it
/// will gather for one. Hand-set. Sharing out plain time slices didn't work: whatever
/// was gathered for a belt got spent on the next machine.
const BUILD: u64 = 5;
const GATHER: u64 = 60;
/// Most of the plates ever made that may go on belts. Hand-set; with no limit a first
/// test spent 58% of them on belts and science stopped.
const BUDGET: f32 = 0.3;

const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn tile_of(p: [f32; 2]) -> (i32, i32) {
    (p[0] as i32, p[1] as i32)
}

struct Grid {
    w: i32,
    h: i32,
    blocked: Vec<bool>,
}

impl Grid {
    fn at(&self, x: i32, y: i32) -> usize {
        (y * self.w + x) as usize
    }
    fn inside(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }
    fn of(s: &Sprawl) -> Self {
        let (w, h) = ((s.w / 2) as i32, (s.h / 2) as i32);
        let mut g = Self {
            w,
            h,
            blocked: vec![false; (w * h) as usize],
        };
        let mut block = |p: [f32; 2], r: f32| {
            let reach = r.ceil() as i32 + 1;
            let (cx, cy) = tile_of(p);
            for y in cy - reach..=cy + reach {
                for x in cx - reach..=cx + reach {
                    if x >= 0
                        && y >= 0
                        && x < w
                        && y < h
                        && (x as f32 + 0.5 - p[0]).hypot(y as f32 + 0.5 - p[1]) < r + 0.3
                    {
                        g.blocked[(y * w + x) as usize] = true;
                    }
                }
            }
        };
        for o in &s.orgs {
            block(o.pos, o.k().size / 2.0);
        }
        for l in &s.labs {
            block(l.pos, l.size / 2.0);
        }
        g
    }
    /// Free tiles around a footprint, close enough for its mouth to reach.
    fn ring(&self, p: [f32; 2], r: f32) -> Vec<(i32, i32)> {
        let reach = r.ceil() as i32 + 2;
        let (cx, cy) = tile_of(p);
        let mut out = vec![];
        for y in cy - reach..=cy + reach {
            for x in cx - reach..=cx + reach {
                if self.inside(x, y) && !self.blocked[self.at(x, y)] {
                    let d = (x as f32 + 0.5 - p[0]).hypot(y as f32 + 0.5 - p[1]);
                    if d < r + 1.0 {
                        out.push((x, y));
                    }
                }
            }
        }
        out
    }
}

/// Is there a trunk of this item within a machine's easy reach?
fn linked(s: &Sprawl, p: [f32; 2], r: f32, item: Item) -> bool {
    let reach = r + 2.0;
    let (cx, cy) = tile_of(p);
    let n = reach.ceil() as i32;
    for y in (cy - n).max(0)..=(cy + n).min(s.h as i32 / 2 - 1) {
        for x in (cx - n).max(0)..=(cx + n).min(s.w as i32 / 2 - 1) {
            if (x as f32 + 0.5 - p[0]).hypot(y as f32 + 0.5 - p[1]) <= reach
                && s.belts.tile_has(s.w, x, y, item, 0.2)
            {
                return true;
            }
        }
    }
    false
}

/// A* with no heuristic, because the goal is a whole set of tiles: from the site to
/// the nearest maker, taker or trunk of the same item. State is tile and heading, so
/// turns can cost something.
fn plan(s: &Sprawl, g: &Grid, item: Item, starts: &[(i32, i32)], goals: &[bool]) -> Option<Route> {
    let tunnels = s.belts.tunnels;
    let n = (g.w * g.h) as usize * 4;
    let mut best = vec![u32::MAX; n];
    let mut from = vec![u32::MAX; n];
    let mut heap = BinaryHeap::new();
    let scale = |c: f32| (c * 100.0) as u32;
    for (x, y) in starts {
        for d in 0..4 {
            let st = g.at(*x, *y) * 4 + d;
            best[st] = 0;
            heap.push(Reverse((0u32, st as u32)));
        }
    }
    let mut end = None;
    while let Some(Reverse((cost, st))) = heap.pop() {
        let st = st as usize;
        if cost > best[st] {
            continue;
        }
        let (tile, d) = (st / 4, st % 4);
        let (x, y) = ((tile as i32) % g.w, (tile as i32) / g.w);
        if goals[tile] && cost > 0 {
            end = Some(st);
            break;
        }
        let mut go = |nx: i32, ny: i32, nd: usize, step: f32| {
            let ns = g.at(nx, ny) * 4 + nd;
            let c = cost + scale(step);
            if c < best[ns] {
                best[ns] = c;
                from[ns] = st as u32;
                heap.push(Reverse((c, ns as u32)));
            }
        };
        for (nd, (dx, dy)) in DIRS.iter().enumerate() {
            let (nx, ny) = (x + dx, y + dy);
            if !g.inside(nx, ny) || g.blocked[g.at(nx, ny)] {
                continue;
            }
            let turn = if nd == d { 0.0 } else { TURN };
            let price = if s.belts.tile_has(s.w, nx, ny, item, 0.5) {
                REUSE
            } else if s.belts.tile_foreign(s.w, nx, ny, item) {
                if tunnels {
                    continue;
                }
                1.0 + CROSS
            } else {
                1.0
            };
            go(nx, ny, nd, price + turn);
        }
        if tunnels {
            // Straight on, under whatever is there.
            let (dx, dy) = DIRS[d];
            for k in 2..=TUNNEL_REACH {
                let (nx, ny) = (x + dx * k, y + dy * k);
                if g.inside(nx, ny)
                    && !g.blocked[g.at(nx, ny)]
                    && !s.belts.tile_foreign(s.w, nx, ny, item)
                {
                    go(nx, ny, d, PLATES_PER_PAIR / PLATES_PER_TILE);
                }
            }
        }
    }
    let mut st = end?;
    let mut steps = vec![];
    loop {
        let (tile, _) = (st / 4, st % 4);
        let (x, y) = ((tile as i32) % g.w, (tile as i32) / g.w);
        steps.push(Step { x, y, jump: false });
        let p = from[st];
        if p == u32::MAX {
            break;
        }
        st = p as usize;
    }
    steps.reverse();
    let mut plates = 0.0;
    for i in 0..steps.len() {
        if i > 0 {
            let (a, b) = (steps[i - 1], steps[i]);
            if (a.x - b.x).abs() + (a.y - b.y).abs() > 1 {
                steps[i].jump = true;
                plates += PLATES_PER_PAIR;
                continue;
            }
        }
        if !s.belts.tile_has(s.w, steps[i].x, steps[i].y, item, 0.5) {
            plates += PLATES_PER_TILE;
        }
    }
    Some(Route {
        item,
        steps,
        plates: plates.ceil() as u32,
    })
}

pub struct Surveyor {
    planner: Planner,
    job: Option<Route>,
    /// Start before the first research is done.
    early: bool,
    /// When the current route has to be paid for by, and when the next may start.
    due: u64,
    rest: u64,
    /// Links that have failed to route, and when to try them again.
    cool: HashMap<(u32, u8), u64>,
    pub thoughts: u64,
}

impl Surveyor {
    fn next_job(&mut self, s: &Sprawl) -> Option<Route> {
        let tps = TPS as u32;
        // (how far by the live maps, id, position, radius, item, is an input)
        let mut needs: Vec<(f32, u32, [f32; 2], f32, Item, bool)> = vec![];
        let c = |p: [f32; 2]| s.cell_of(p);
        let mut ask = |t: f32, id: u32, p: [f32; 2], r: f32, it: Item, input: bool| {
            if t.is_finite() && !linked(s, p, r, it) {
                needs.push((t, id, p, r, it, input));
            }
        };
        for o in &s.orgs {
            if o.age < 20 * tps {
                continue;
            }
            let r = o.k().size / 2.0;
            let out = o.k().recipe.output.0;
            // A site is only belted once it shows it needs to be: short of something,
            // or backing up. What walks there well enough is left to the capillaries.
            // Further down the chain counts as nearer, so science connects before
            // the tenth drill does.
            let near = if o.kind >= 5 { 0.25 } else { 1.0 };
            for (it, n) in o.k().recipe.inputs {
                let m = &s.supply[*it as usize];
                if m.live && o.input[*it as usize] < *n {
                    ask(near * m.t[c(o.pos)], o.id, o.pos, r, *it, true);
                }
            }
            if o.burns_fuel() && out != Item::Coal && o.fuel == 0 {
                let m = &s.supply[Item::Coal as usize];
                if m.live {
                    ask(m.t[c(o.pos)], o.id, o.pos, r, Item::Coal, true);
                }
            }
            let m = &s.demand[out as usize];
            if m.live && o.output >= 2 {
                ask(near * m.t[c(o.pos)], o.id, o.pos, r, out, false);
            }
        }
        let m = &s.supply[Item::Red as usize];
        if m.live {
            for (i, l) in s.labs.iter().enumerate() {
                ask(
                    0.25 * m.t[c(l.pos)],
                    u32::MAX - i as u32,
                    l.pos,
                    l.size / 2.0,
                    Item::Red,
                    true,
                );
            }
        }
        // The nearest first, so the network grows outwards from what's there.
        needs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let g = Grid::of(s);
        let mut tries = 0;
        for (_, id, p, r, item, input) in needs {
            let key = (id, item as u8);
            if self.cool.get(&key).is_some_and(|until| *until > s.tick) {
                continue;
            }
            tries += 1;
            if tries > 4 {
                break;
            }
            let starts = g.ring(p, r);
            let mut goals = vec![false; (g.w * g.h) as usize];
            for y in 0..g.h {
                for x in 0..g.w {
                    if s.belts.tile_has(s.w, x, y, item, 0.5) {
                        goals[g.at(x, y)] = true;
                    }
                }
            }
            for o in &s.orgs {
                let hit = if input {
                    o.k().recipe.output.0 == item
                } else {
                    o.k().recipe.inputs.iter().any(|(i, _)| *i == item)
                        || (item == Item::Coal && o.burns_fuel())
                };
                if hit && o.id != id {
                    for (x, y) in g.ring(o.pos, o.k().size / 2.0) {
                        goals[g.at(x, y)] = true;
                    }
                }
            }
            if !input && item == Item::Red {
                for l in &s.labs {
                    for (x, y) in g.ring(l.pos, l.size / 2.0) {
                        goals[g.at(x, y)] = true;
                    }
                }
            }
            let route = plan(s, &g, item, &starts, &goals);
            match route {
                Some(r)
                    if r.steps.len() > 1
                        && r.plates > 0
                        && (r.plates as f32) <= LONGEST as f32 * PLATES_PER_TILE =>
                {
                    self.cool.insert(key, s.tick + 60 * TPS as u64);
                    return Some(r);
                }
                _ => {
                    self.cool.insert(key, s.tick + 120 * TPS as u64);
                }
            }
        }
        None
    }
}

impl Brain for Surveyor {
    fn name(&self) -> &'static str {
        "surveyor"
    }

    fn think(&mut self, s: &Sprawl, me: usize) -> crate::sprawl::Orders {
        let mut o = self.planner.think(s, me);
        self.thoughts += 1;
        // Belts come after hand science, as they do in a real opening. With no veins
        // to fall back on, the opening can't wait that long: two of four seeds
        // collapsed, so there they start with the first furnace.
        let started = if self.early {
            s.orgs
                .iter()
                .any(|q| q.k().recipe.output.0 == Item::IronPlate)
        } else {
            s.research.has(AUTOMATION)
        };
        if !started {
            return o;
        }
        // A link in the chain missing altogether matters more than any belt.
        let c = s.counts();
        let lost = s.research.has(AUTOMATION)
            && (0..c.len())
                .any(|k| s.kind_open(k) && c[k] == 0 && !s.seeds.iter().any(|q| q.kind == k));
        let made = s.tally.created[Item::IronPlate as usize] as f32;
        if lost || (s.belts.plates_spent as f32) > BUDGET * made {
            return o;
        }
        let sec = TPS as u64;
        if s.tick < self.rest {
            return o;
        }
        if self.job.is_none() {
            self.job = self.next_job(s);
            self.due = s.tick + GATHER * sec;
        }
        let Some(job) = &self.job else {
            return o;
        };
        let have = s.players[me].inv[Item::IronPlate as usize];
        if have >= job.plates {
            // Paid for and thrown from wherever the cell stands.
            o.lay = self.job.take();
            self.rest = s.tick + BUILD * sec;
            return o;
        }
        if s.tick > self.due {
            self.job = None;
            self.rest = s.tick + BUILD * sec;
            return o;
        }
        // Nothing else gets built while it gathers, so the plates stay gathered.
        let mut need = [0; N_ITEMS];
        need[Item::IronPlate as usize] = job.plates - have;
        let mut p = crate::sprawl::Orders::default();
        forage(s, me, &need, &mut p);
        // Stand among the most furnaces rather than by the nearest one.
        let plates: Vec<[f32; 2]> = s
            .orgs
            .iter()
            .filter(|q| q.k().recipe.output.0 == Item::IronPlate)
            .map(|q| q.pos)
            .collect();
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 8.0;
        if let Some(q) = plates
            .iter()
            .max_by_key(|a| plates.iter().filter(|b| near(**a, **b)).count())
        {
            p.go = Some([q[0] + 2.0, q[1] + 2.0]);
        }
        p
    }
}

/// Set a colony up for one of the modes, and hand back who drives it. `-only` has
/// pressure growth nearly off: a tenth of the deposit and of what tips lay.
pub fn fit(s: &mut Sprawl, who: &str) -> Box<dyn Brain> {
    s.belts_on(who.starts_with("tunnels"));
    if who.ends_with("-only") {
        s.params.deposit *= 0.1;
        s.params.tip_lay *= 0.1;
    }
    // Between the two, for a colony that keeps its veins but leans on trunks.
    if who.ends_with("-thin") {
        s.params.deposit *= 0.35;
        s.params.tip_lay *= 0.35;
    }
    Box::new(Surveyor {
        planner: Planner,
        job: None,
        early: who.ends_with("-only"),
        due: 0,
        rest: 0,
        cool: HashMap::new(),
        thoughts: 0,
    })
}
